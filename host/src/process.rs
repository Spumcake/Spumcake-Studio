//! A sub-application's process. The host draws a declaration only after
//! `end`. Later messages replace what the sub-application declared: its tabs,
//! documents, keys, toolbar, menu, panel, drawing surface, and questions.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use draw::document::{Camera, NodeId, Drawing};
use protocol::{
    Accept, AppMessage, Ask, Canvas, Declaration, FileFilter, FileKind, HostMessage, Keys,
    MenuEntry, Properties, RasterView, ToolGroup, TabEntry, Tabs, Toolbar, ToolResult,
};

/// How long a closing window waits for the sub-application to exit after
/// `shutdown` before it stops the process.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// A ping goes out this often.
const PING_EVERY: Duration = Duration::from_secs(1);
/// With no answer for this long, the sub-application is not responding.
const NO_ANSWER: Duration = Duration::from_secs(3);

/// What the reader thread sends. The frame thread is the only writer of the
/// declaration that is drawn.
enum PipeEvent {
    Line(AppMessage),
    Invalid,
    Closed,
}

/// A document as the host shows it: the copy it replaces whole on each
/// `document`, and the camera the host keeps while the tab is shown.
pub struct Display {
    pub drawing: Drawing,
    pub camera: Camera,
    /// Counts the documents this tab has received, so a preview held for a
    /// sent gesture ends when the answer arrives.
    pub version: u64,
}

/// A raster tab as the host shows it: the latest view, and the camera the
/// host keeps while the tab is shown.
pub struct RasterDisplay {
    pub view: RasterView,
    /// None until the tab is first drawn, which fits the image to it.
    pub camera: Option<Camera>,
    /// Counts the views this tab has received, so a preview held for a sent
    /// gesture ends when the answer arrives.
    pub version: u64,
    /// The changes the latest views brought, oldest first, each with its
    /// image file and revision, so none is lost when several views come
    /// between two frames.
    pub patches: Vec<(String, u64, protocol::RasterPatch)>,
}

/// How many of a tab's latest changes are kept for its image.
const KEPT_PATCHES: usize = 64;

/// What a 3D view tab shows, as its sub-application last declared it with
/// `view3d`. 3D Viewport Work's view draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct View3dShown {
    pub scene: String,
    pub look: protocol::View3dLook,
    pub camera: protocol::CameraChoice,
    pub reference: Option<protocol::View3dReference>,
    pub time: f64,
    pub names: bool,
    pub tool: protocol::View3dTool,
    pub transport: Option<protocol::Transport>,
    pub status: Option<String>,
}

/// A file dialog a sub-application asked for.
pub struct FileRequest {
    pub id: String,
    pub kind: FileKind,
    pub name: Option<String>,
    pub folder: Option<String>,
    pub filter: Option<FileFilter>,
}

/// What a workspace asked of one take of a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum TakeAsk {
    /// Use this take: put it in use beside those already in use.
    Use,
    /// Save: `source` is the take's next iteration.
    SaveIteration { source: String },
    /// Ignore: clear its outline.
    Ignore,
}

/// Everything declared after the greeting.
#[derive(Default)]
pub struct Declared {
    pub tabs: Option<Tabs>,
    pub documents: HashMap<String, Display>,
    /// The raster tabs' images, by tab.
    pub rasters: HashMap<String, RasterDisplay>,
    pub keys: Keys,
    pub toolbar: Option<Toolbar>,
    pub menu: Vec<MenuEntry>,
    pub properties: Option<Properties>,
    pub canvas: Option<Canvas>,
    pub ask: Option<Ask>,
    pub files: VecDeque<FileRequest>,
    pub quit_ready: bool,
    /// The tool groups it offers the assistant, as last declared.
    pub tool_groups: Vec<ToolGroup>,
    /// Counts the `tools` messages, so a change is noticed.
    pub tool_groups_version: u64,
    /// The media types it edits, as its `edits` declared.
    pub edits: Vec<String>,
    /// The media types it previews, as its `previews` declared.
    pub previews: Vec<String>,
    /// Its answers to `preview`, by the id asked with.
    pub previewed: VecDeque<(String, crate::panel::ReferencePreview)>,
    /// Answers to `invoke` not yet passed to the assistant.
    pub results: VecDeque<ToolResult>,
    /// Answers to `keep`: the tab, and its file or none when cancelled.
    pub kept: VecDeque<(String, Option<String>, Option<String>)>,
    /// The cells a tab reported, and which one is selected.
    pub cells: HashMap<String, (Vec<protocol::Cell>, Option<String>)>,
    /// Files whose items were declared since the window last took them.
    pub items: VecDeque<(String, Vec<protocol::Item>)>,
    /// Answers to `render`: the id, the file, the item's fingerprint, or why not.
    pub rendered: VecDeque<(String, Option<String>, Option<String>, Option<String>)>,
    /// Items it asked for as files: the id, the item, and the media type.
    pub needs: VecDeque<(String, protocol::ItemRef, String)>,
    /// Each tab's timeline, as last declared.
    pub timelines: HashMap<String, protocol::Timeline>,
    /// What each canvas tab's stage shows besides its drawing.
    pub stages: HashMap<String, protocol::Stage>,
    /// Each tab's notice cards.
    pub notices: HashMap<String, Vec<protocol::Notice>>,
    /// The corner each tab's notices sit in, when it is not the default.
    pub notice_corners: HashMap<String, protocol::NoticeCorner>,
    /// Each 3D view tab's scene, look, and camera, as last declared.
    pub views3d: HashMap<String, View3dShown>,
    /// Requests whose reports it asked to see, oldest first.
    pub reports: VecDeque<String>,
    /// Plain files it asked the runner to file: the tab, the file, and what
    /// it came from, the workspace file first, then the linked files beneath,
    /// and the id to answer `filed` under, when it gave one. Chat Assistant
    /// Work's runner takes them.
    pub resources: VecDeque<(String, String, Vec<String>, Option<String>)>,
    /// Canon queries it asked the host to read: the id and the query.
    pub canon_reads: VecDeque<(String, String)>,
    /// Step edits it asked for: the id, the tab, the step, and what to set.
    pub step_edits: VecDeque<(String, String, protocol::StepRef, crate::window::StepFields)>,
    /// What is out of date that it asked for: the id, and the artifact a
    /// change is named for, if any.
    pub touches_reads: VecDeque<(String, Option<String>)>,
    /// Canon it asked to record: the id, and `pipeline.py`'s command after
    /// the pipeline's number, such as `element <name> --kind film`.
    pub canon_edits: VecDeque<(String, Vec<String>)>,
    /// Steps it asked to run again: the id, the tab, and the step. Chat
    /// Assistant Work's runner takes them.
    pub step_runs: VecDeque<(String, String, protocol::StepRef)>,
    /// Files it asked to open in the workspace that edits their media type:
    /// the path and the media type.
    pub open_ins: VecDeque<(String, String)>,
    /// Films it asked to deliver: the tab, the artifact, the file, and the
    /// card's Uses line.
    pub delivers: VecDeque<(String, String, String, String, String, String, String)>,
    /// Skill scripts it asked to run: the id, the skill, the script, and
    /// its arguments.
    pub skill_scripts: VecDeque<(String, String, String, Vec<String>)>,
    /// Plain files it asked the runner to file and publish as canon, each on
    /// the publish card's one yes: the tab, the artifact, the file, what it
    /// came from as `resources` has it, and the artifacts published with it.
    pub publishes: VecDeque<(String, String, String, Vec<String>, Vec<String>)>,
    /// Canon artifacts whose versions it asked for: the tab and the artifact.
    pub canon_histories: VecDeque<(String, String)>,
    /// Earlier versions it asked to publish again through the publish card:
    /// the tab, the artifact, and the file.
    pub reverts: VecDeque<(String, String, String)>,
    /// What it asked of a take of a cell, as the data model guide has it:
    /// the tab, the cell, the take's path, and the ask. Chat Assistant Work's
    /// runner answers them.
    pub take_asks: VecDeque<(String, protocol::ItemRef, String, TakeAsk)>,
    /// Cells the toolbar asked the host to run.
    pub run_cells: VecDeque<(String, String)>,
    /// Each tab whose cells were declared since the host last looked, so a
    /// draft's rounds reach it with no card asked for.
    pub cells_declared: VecDeque<String>,
    /// Cells the toolbar asked the host to stop.
    pub stop_cells: VecDeque<(String, String)>,
    /// Answers to `claim`.
    pub claimed: VecDeque<(String, bool)>,
    /// Words to put on the system clipboard, as Copy and Cut answered.
    pub clipboard: VecDeque<String>,
    /// Prepared requests, such as "use this take", for the conversation's
    /// composer, each with the items it names.
    pub ask_assistant: VecDeque<(String, Vec<protocol::ItemRef>)>,
    /// Every tab report, each as its tabs' ids and files, while the host
    /// follows a quit. None when it is not following one.
    pub tab_log: Option<Vec<Vec<(String, Option<String>, String)>>>,
}

/// The sub-application's process, or the record that it never started.
pub struct Running {
    child: Option<Child>,
    events: Option<Receiver<PipeEvent>>,
    reader: Option<JoinHandle<()>>,
    /// Lines for the sub-application's standard input. A writer thread sends
    /// them, so a sub-application that stops reading never stops the frame.
    writer: Option<Sender<String>>,
    writer_thread: Option<JoinHandle<()>>,
    /// The window, once it exists, which a line from the sub-application wakes.
    wake: Arc<Mutex<Option<eframe::egui::Context>>>,
    /// Empty until `Accept::Ready`, then the accepted value.
    shown: Declaration,
    building: Declaration,
    /// True until Ready, Failed, a closed pipe before `end`, or an exit before `end`.
    pending: bool,
    exited: bool,
    pub declared: Declared,
    last_ping: Instant,
    last_pong: Instant,
}

impl Running {
    /// Spawns the sub-application's program, which `apps::discover` found
    /// from its manifest, with its own folder in Inpainter's data folder.
    /// With `restore`, it opens no document of its own and waits for `open`.
    /// A failed spawn is the same as [`Self::not_started`]: the window still opens.
    pub fn start(executable: &std::path::Path, data_dir: Option<PathBuf>, restore: bool) -> Self {
        let mut command = Command::new(executable);
        if let Some(dir) = data_dir
            && std::fs::create_dir_all(&dir).is_ok()
        {
            command.arg("--data-dir").arg(dir);
        }
        if restore {
            command.arg(protocol::RESTORE_FLAG);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = match spawn(&mut command) {
            Ok(child) => child,
            Err(_) => return Self::not_started(),
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Self::not_started();
        };
        let (tx, rx) = mpsc::channel();
        let wake: Arc<Mutex<Option<eframe::egui::Context>>> = Arc::new(Mutex::new(None));
        let reader_wake = Arc::clone(&wake);
        let reader = thread::spawn(move || {
            let notify = || {
                if let Ok(ctx) = reader_wake.lock()
                    && let Some(ctx) = ctx.as_ref()
                {
                    ctx.request_repaint();
                }
            };
            let lines = std::io::BufReader::new(stdout).lines();
            for line in lines {
                let event = match line {
                    Ok(line) => match protocol::parse_app_message(&line) {
                        Ok(parsed) => PipeEvent::Line(parsed),
                        Err(_) => PipeEvent::Invalid,
                    },
                    Err(_) => {
                        let _ = tx.send(PipeEvent::Closed);
                        notify();
                        return;
                    }
                };
                if tx.send(event).is_err() {
                    return;
                }
                notify();
            }
            let _ = tx.send(PipeEvent::Closed);
            notify();
        });
        let (writer, lines) = mpsc::channel::<String>();
        let writer_thread = child.stdin.take().map(|mut stdin| {
            thread::spawn(move || {
                for line in lines {
                    if stdin.write_all(line.as_bytes()).is_err() || stdin.flush().is_err() {
                        return;
                    }
                }
            })
        });
        let now = Instant::now();
        Self {
            child: Some(child),
            events: Some(rx),
            reader: Some(reader),
            writer: Some(writer),
            writer_thread,
            wake,
            shown: Declaration::empty(),
            building: Declaration::empty(),
            pending: true,
            exited: false,
            declared: Declared::default(),
            last_ping: now,
            last_pong: now,
        }
    }

    /// No process: no sub-application was found, or frame tests that do not
    /// spawn one.
    pub fn not_started() -> Self {
        let now = Instant::now();
        Self {
            child: None,
            events: None,
            reader: None,
            writer: None,
            writer_thread: None,
            wake: Arc::new(Mutex::new(None)),
            shown: Declaration::empty(),
            building: Declaration::empty(),
            pending: false,
            exited: true,
            declared: Declared::default(),
            last_ping: now,
            last_pong: now,
        }
    }

    /// No process, showing what these messages declare. Frame tests use this
    /// to draw a sub-application without spawning one.
    #[cfg(test)]
    pub fn declared(messages: Vec<AppMessage>) -> Self {
        let mut running = Self::not_started();
        running.pending = true;
        running.exited = false;
        for message in messages {
            running.apply(PipeEvent::Line(message));
        }
        running
    }

    /// A line from the sub-application now wakes this window.
    pub fn attach(&self, ctx: &eframe::egui::Context) {
        if let Ok(mut wake) = self.wake.lock() {
            *wake = Some(ctx.clone());
        }
    }

    pub fn declaration(&self) -> &Declaration {
        &self.shown
    }

    /// Drains parsed lines, then checks whether the child has exited.
    /// Lines already queued are applied before that exit is recorded.
    pub fn poll(&mut self) {
        let queued = self.drain_events();
        for event in queued {
            self.apply(event);
        }
        if self.exited {
            return;
        }
        if self.last_ping.elapsed() >= PING_EVERY && !self.pending {
            self.last_ping = Instant::now();
            self.send(&HostMessage::Ping);
        }
        let Some(child) = self.child.as_mut() else {
            return;
        };
        match child.try_wait() {
            Ok(None) => {}
            Ok(Some(_)) | Err(_) => self.note_exit(),
        }
    }

    /// Writes one message to the sub-application. A process that has
    /// exited, or never started, receives nothing.
    pub fn send(&mut self, message: &HostMessage) {
        if self.exited {
            return;
        }
        if let Some(writer) = &self.writer {
            let line = protocol::encode_host_message(message);
            if trace() {
                eprint!("inpainter → {line}");
            }
            let _ = writer.send(line);
        }
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    /// A program is running and can answer: not a stand-in a test made, and
    /// not one that has stopped.
    pub fn answers(&self) -> bool {
        self.child.is_some() && !self.exited
    }

    /// No `pong` for three seconds.
    pub fn not_responding(&self) -> bool {
        !self.exited && self.child.is_some() && self.last_pong.elapsed() >= NO_ANSWER
    }

    /// The tabs to draw: the latest `tabs`, or the ones the greeting reported,
    /// with the first one active.
    pub fn tabs(&self) -> (Vec<TabEntry>, Option<String>) {
        if let Some(tabs) = &self.declared.tabs {
            return (tabs.tabs.clone(), Some(tabs.active.clone()));
        }
        let tabs: Vec<TabEntry> = self
            .shown
            .tabs
            .iter()
            .map(|tab| TabEntry {
                id: tab.id.clone(),
                label: tab.label.clone(),
                dirty: false,
                close_waits: false,
                path: None,
                saves: false,
            })
            .collect();
        let active = tabs.first().map(|tab| tab.id.clone());
        (tabs, active)
    }

    /// Tells a still-running sub-application to exit and waits up to
    /// `SHUTDOWN_GRACE`. One that has not exited by then is stopped, so a stuck process
    /// cannot keep the window from closing.
    pub fn shutdown(mut self) {
        if !self.exited {
            if let Some(mut child) = self.child.take() {
                if let Some(writer) = self.writer.take() {
                    let _ = writer.send(protocol::encode_host_message(&HostMessage::Shutdown));
                }
                let deadline = Instant::now() + SHUTDOWN_GRACE;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                    }
                }
            }
            self.exited = true;
        }
        self.writer = None;
        if let Some(writer) = self.writer_thread.take() {
            let _ = writer.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    fn drain_events(&self) -> Vec<PipeEvent> {
        let Some(events) = &self.events else {
            return Vec::new();
        };
        let mut queued = Vec::new();
        while let Ok(event) = events.try_recv() {
            queued.push(event);
        }
        queued
    }

    fn apply(&mut self, event: PipeEvent) {
        let PipeEvent::Line(line) = event else {
            // A line that does not parse is not drawn. Before `end` it, or a
            // closed pipe, abandons the declaration.
            if self.pending {
                self.abandon();
            }
            return;
        };
        if self.pending {
            match self.building.accept(line.clone()) {
                Accept::More => {}
                Accept::Ready => {
                    self.shown = std::mem::replace(&mut self.building, Declaration::empty());
                    self.pending = false;
                    self.last_pong = Instant::now();
                    return;
                }
                Accept::Failed => {
                    self.abandon();
                    return;
                }
            }
        }
        self.update(line);
    }

    /// A message after the greeting replaces what it declares.
    fn update(&mut self, message: AppMessage) {
        if trace() {
            let line = protocol::encode_app_message(&message);
            let shown: String = line.chars().take(160).collect();
            eprintln!("inpainter ← {}", shown.trim_end());
        }
        let declared = &mut self.declared;
        match message {
            AppMessage::Document {
                tab,
                drawing,
                selection,
                active_canvas,
                camera,
            } => {
                let Some(snapshot) = draw::document::snapshot::drawing_from_value(&drawing) else {
                    return;
                };
                let mut shown = snapshot.drawing;
                let ids = |ids: &[u64]| -> Vec<NodeId> {
                    ids.iter()
                        .filter(|id| **id != 0)
                        .map(|id| NodeId::new(*id))
                        .collect()
                };
                shown.show_state(
                    &ids(&selection),
                    active_canvas.filter(|id| *id != 0).map(NodeId::new),
                );
                let previous = declared.documents.remove(&tab);
                let version = previous.as_ref().map_or(1, |previous| previous.version + 1);
                let camera = match (camera, &previous) {
                    (Some(camera), _) => Camera {
                        origin: camera.origin,
                        zoom: camera.zoom,
                    },
                    (None, Some(previous)) => previous.camera,
                    (None, None) => shown.camera(),
                };
                declared.documents.insert(
                    tab,
                    Display {
                        drawing: shown,
                        camera,
                        version,
                    },
                );
            }
            AppMessage::File {
                id,
                kind,
                name,
                folder,
                filter,
            } => declared.files.push_back(FileRequest {
                id,
                kind,
                name,
                folder,
                filter,
            }),
            AppMessage::Keys(keys) => declared.keys = keys,
            AppMessage::Toolbar(toolbar) => declared.toolbar = Some(toolbar),
            AppMessage::Menu { rows } => declared.menu = rows,
            AppMessage::Properties(properties) => declared.properties = Some(properties),
            AppMessage::Tabs(tabs) => {
                declared
                    .documents
                    .retain(|id, _| tabs.tabs.iter().any(|tab| tab.id == *id));
                declared
                    .rasters
                    .retain(|id, _| tabs.tabs.iter().any(|tab| tab.id == *id));
                declared
                    .views3d
                    .retain(|id, _| tabs.tabs.iter().any(|tab| tab.id == *id));
                if let Some(log) = &mut declared.tab_log {
                    log.push(
                        tabs.tabs
                            .iter()
                            .map(|tab| (tab.id.clone(), tab.path.clone(), tab.label.clone()))
                            .collect(),
                    );
                }
                declared.tabs = Some(tabs);
            }
            AppMessage::Canvas(canvas) => declared.canvas = Some(canvas),
            // The camera a view carries is taken only when an image is
            // opened or made; otherwise the host's own camera stays.
            AppMessage::Raster(view) => {
                let mut previous = declared.rasters.remove(&view.tab);
                let version = previous.as_ref().map_or(1, |previous| previous.version + 1);
                let mut patches = previous.as_mut().map(|previous| std::mem::take(&mut previous.patches)).unwrap_or_default();
                if let Some(patch) = &view.patch {
                    patches.push((view.image.clone(), view.revision, patch.clone()));
                    let over = patches.len().saturating_sub(KEPT_PATCHES);
                    patches.drain(..over);
                }
                let camera = match (&view.camera, previous) {
                    (Some(camera), _) => Some(Camera {
                        origin: camera.origin,
                        zoom: camera.zoom,
                    }),
                    (None, Some(previous)) => previous.camera,
                    (None, None) => None,
                };
                declared.rasters.insert(
                    view.tab.clone(),
                    RasterDisplay {
                        view,
                        camera,
                        version,
                        patches,
                    },
                );
            }
            AppMessage::Ask(ask) => declared.ask = Some(ask),
            AppMessage::QuitReady => declared.quit_ready = true,
            AppMessage::Pong => self.last_pong = Instant::now(),
            // A tab opened after the greeting, such as one a workspace reopens
            // under `--restore`, declares its contents and panel this way.
            AppMessage::Contents { tab, kind } => {
                self.shown.contents.retain(|contents| contents.tab != tab);
                self.shown.contents.push(protocol::ContentsReport { tab, kind });
            }
            AppMessage::Panel { tab, side } => {
                self.shown.panels.retain(|panel| panel.tab != tab);
                self.shown.panels.push(protocol::PanelReport { tab, side });
            }
            AppMessage::Hello { .. } | AppMessage::Tab { .. } | AppMessage::End => {}
            AppMessage::Tools { groups } => {
                declared.tool_groups = groups;
                declared.tool_groups_version += 1;
            }
            AppMessage::Edits { media_types } => declared.edits = media_types,
            AppMessage::Previews { media_types } => declared.previews = media_types,
            AppMessage::Clipboard { text } => declared.clipboard.push_back(text),
            AppMessage::ToolResult(result) => declared.results.push_back(result),
            AppMessage::Kept { tab, path, error } => declared.kept.push_back((tab, path, error)),
            AppMessage::Cells { tab, cells, selected } => {
                declared.cells_declared.push_back(tab.clone());
                declared.cells.insert(tab, (cells, selected));
            }
            // A cell given with `at` runs with the host's lifecycle work.
            AppMessage::RunCell { tab, cell, .. } => declared.run_cells.push_back((tab, cell)),
            AppMessage::StopCell { tab, cell } => declared.stop_cells.push_back((tab, cell)),
            AppMessage::Claimed { id, yours } => declared.claimed.push_back((id, yours)),
            // The items index, rendering, and the picker come with the host's
            // lifecycle work.
            AppMessage::Items { path, items } => declared.items.push_back((path, items)),
            AppMessage::Rendered { id, path, fingerprint, error } => declared.rendered.push_back((id, path, fingerprint, error)),
            AppMessage::Need { id, item, media_type } => declared.needs.push_back((id, item, media_type)),
            // The picker is drawn once its view is approved.
            AppMessage::Pick { .. } => {}
            AppMessage::Timeline(timeline) => {
                declared.timelines.insert(timeline.tab.clone(), timeline);
            }
            AppMessage::Stage(stage) => {
                declared.stages.insert(stage.tab.clone(), stage);
            }
            AppMessage::Notices { tab, notices, corner } => {
                if corner.is_default() {
                    declared.notice_corners.remove(&tab);
                } else {
                    declared.notice_corners.insert(tab.clone(), corner);
                }
                if notices.is_empty() {
                    declared.notices.remove(&tab);
                } else {
                    declared.notices.insert(tab, notices);
                }
            }
            AppMessage::View3d { tab, scene, look, camera, reference, time, names, tool, transport, status } => {
                declared.views3d.insert(tab, View3dShown { scene, look, camera, reference, time, names, tool, transport, status });
            }
            AppMessage::OpenReport { request } => declared.reports.push_back(request),
            AppMessage::FileResource { tab, path, from, id } => declared.resources.push_back((tab, path, from, id)),
            AppMessage::Publish { tab, artifact, source, from, with } => declared.publishes.push_back((tab, artifact, source, from, with)),
            AppMessage::CanonHistory { tab, artifact } => declared.canon_histories.push_back((tab, artifact)),
            AppMessage::Revert { tab, artifact, file } => declared.reverts.push_back((tab, artifact, file)),
            AppMessage::UseTake { tab, cell, path } => declared.take_asks.push_back((tab, cell, path, TakeAsk::Use)),
            AppMessage::SaveIteration { tab, cell, path, source } => declared.take_asks.push_back((tab, cell, path, TakeAsk::SaveIteration { source })),
            AppMessage::IgnoreTake { tab, cell, path } => declared.take_asks.push_back((tab, cell, path, TakeAsk::Ignore)),
            AppMessage::ReadCanon { id, query } => declared.canon_reads.push_back((id, query)),
            AppMessage::EditStep { id, tab, step, script, refs, template, order, skill, artifact, endpoint, runs_as } => {
                declared.step_edits.push_back((id, tab, step, crate::window::StepFields { script, refs, template, order, skill, artifact, endpoint, runs_as }))
            }
            AppMessage::EditElement { id, name, kind, .. } => declared.canon_edits.push_back((id, vec![String::from("element"), name, String::from("--kind"), kind])),
            AppMessage::KeepCanon { id, artifacts, reason, .. } => {
                let mut args = vec![String::from("keep")];
                args.extend(artifacts);
                args.extend([String::from("--reason"), reason]);
                declared.canon_edits.push_back((id, args));
            }
            AppMessage::ReadTouches { id, artifact } => declared.touches_reads.push_back((id, artifact)),
            AppMessage::EditChain { id, chain, order, .. } => declared.canon_edits.push_back((id, vec![String::from("chain"), chain, String::from("--order"), order.to_string()])),
            AppMessage::RunStep { id, tab, step } => declared.step_runs.push_back((id, tab, step)),
            AppMessage::OpenIn { path, media_type } => declared.open_ins.push_back((path, media_type)),
            AppMessage::Deliver { tab, artifact, file, uses, size, frame_rate, format } => {
                declared.delivers.push_back((tab, artifact, file, uses, size, frame_rate, format))
            }
            AppMessage::RunSkillScript { id, skill, script, args } => declared.skill_scripts.push_back((id, skill, script, args)),
            AppMessage::AskAssistant { text, items } => declared.ask_assistant.push_back((text, items)),
            // A failed preview keeps the row's own icon.
            AppMessage::Previewed { id, thumbnail, badge, length, cues, error: None } => {
                declared.previewed.push_back((id, crate::panel::ReferencePreview { thumbnail, badge, length, cues }));
            }
            AppMessage::Previewed { id, .. } => declared.previewed.push_back((id, crate::panel::ReferencePreview::default())),
        }
    }

    fn note_exit(&mut self) {
        self.exited = true;
        if self.pending {
            self.abandon();
        }
    }

    fn abandon(&mut self) {
        self.building = Declaration::empty();
        self.shown = Declaration::empty();
        self.pending = false;
    }
}

/// `INPAINTER_TRACE` set: every message to and from sub-applications is
/// written to standard error, so the two processes' parts can be read apart.
/// Starts the program. A program file another process still holds open for
/// writing, as a just-written one can be while a fork elsewhere has not yet
/// run its own program, cannot run for a moment ("text file busy"): it is
/// tried again a few times.
fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    /// Linux's ETXTBSY.
    const BUSY: i32 = 26;
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(error) if error.raw_os_error() == Some(BUSY) && tries < 20 => {
                tries += 1;
                thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

fn trace() -> bool {
    std::env::var_os("INPAINTER_TRACE").is_some()
}
