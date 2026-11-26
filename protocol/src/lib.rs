//! Messages between the host and a sub-application.
//!
//! JSON Lines: one JSON object per line, ended by `\n`. A trailing `\r` is
//! stripped. Every object has a `type` field naming the message. Strings are
//! JSON strings, so a label may hold spaces, quotes, or any other text.

use serde::{Deserialize, Serialize};

mod assets;
pub mod canon;
mod cell;
mod declare;
mod items;
mod raster;
mod timeline;
mod tools;
mod transport;
mod view3d;
pub use assets::*;
pub use cell::*;
pub use declare::*;
pub use items::*;
pub use raster::*;
pub use timeline::*;
pub use tools::*;
pub use transport::*;
pub use view3d::*;

/// The version this crate speaks. A sub-application's first message says
/// which version it speaks; the host accepts only this one.
pub const PROTOCOL_VERSION: u32 = 1;

/// Studio's own folder inside every project, relative to the project.
pub const PROJECT_DIR: &str = ".spumcake";

/// The name that folder had before 2026-11-16; Studio moves it to
/// [`PROJECT_DIR`] when it opens the project.
pub const OLD_PROJECT_DIR: &str = ".inpainter";

/// What a sub-application writes to the host, on its standard output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppMessage {
    /// Always first. Names the protocol version the sub-application speaks.
    Hello { protocol: u32 },
    /// One document the sub-application has open. `label` is the name of the
    /// file it manages or, when it manages no file, the sub-application's name.
    Tab { id: String, label: String },
    /// What the host draws in that tab's contents area.
    Contents { tab: String, kind: ContentsKind },
    /// Words for the host to put on the system clipboard, such as a text's
    /// selection copied.
    Clipboard { text: String },
    /// This application edits files of these media types, such as
    /// `image/png`: the host may offer to edit one there, with `open_as_new`.
    Edits { media_types: Vec<String> },
    /// This application answers `preview` for files of these media types,
    /// such as a video's first frame or a sound's waveform, without editing
    /// them. The host asks it before one whose `edits` covers the type.
    Previews { media_types: Vec<String> },
    /// That tab uses the host's properties panel, on this side.
    Panel { tab: String, side: PanelSide },
    /// The whole drawing after a change. `camera` is present when a drawing
    /// is opened or created.
    Document {
        tab: String,
        drawing: serde_json::Value,
        selection: Vec<u64>,
        active_canvas: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera: Option<DocumentCamera>,
    },
    /// A file dialog for the host to open.
    File {
        id: String,
        kind: FileKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<FileFilter>,
    },
    /// The declaration is complete.
    End,
    /// Every shortcut, replacing the ones declared before.
    Keys(Keys),
    /// The selected tab's toolbar.
    Toolbar(Toolbar),
    /// The hamburger menu of this sub-application's tabs.
    Menu { rows: Vec<MenuEntry> },
    /// The selected tab's properties panel.
    Properties(Properties),
    /// The tab list, which replaces the tabs reported before.
    Tabs(Tabs),
    /// The drawing surface's current tool and the text being typed.
    Canvas(Canvas),
    /// A raster tab's image, tool, selection, crop box, and layer box.
    Raster(RasterView),
    /// A question for the host to show. The host answers once.
    Ask(Ask),
    /// Every unsaved document has been resolved after `quit`. The host may exit.
    QuitReady,
    /// The answer to `ping`.
    Pong,
    /// Every tool group the sub-application offers the assistant, replacing
    /// those sent before. Before the hierarchy of 2026-11-04 this message was
    /// `skills`, with its groups under `skills`: the stored spelling, still read.
    #[serde(alias = "skills")]
    Tools {
        #[serde(alias = "skills")]
        groups: Vec<ToolGroup>,
    },
    /// The answer to one `invoke`, after any message the call caused.
    #[serde(rename = "result")]
    ToolResult(ToolResult),
    /// The answer to `keep`: the file that tab now has, or none when the
    /// tab is untouched, or `error` when the change could not be written.
    Kept {
        tab: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The whole cell list of a tab that keeps cells, after any change.
    Cells {
        tab: String,
        cells: Vec<Cell>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<String>,
    },
    /// Asks the host to run that cell, as the toolbar's Run does. With
    /// `content` and `at`, the host runs the cell given, which lives at `at`
    /// in a file no tab has open, and answers `cell_result` with `at`.
    RunCell {
        tab: String,
        cell: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Cell>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<ItemRef>,
    },
    /// Asks the host to stop that cell. The host keeps what had arrived.
    StopCell { tab: String, cell: String },
    /// Whether this application can open `path` as its own work.
    Claimed { id: String, yours: bool },
    /// Every item of one file, replacing what was declared for it before.
    /// Sent for each of its files after `project`, and again whenever a
    /// file's items change. An empty list says the file is gone.
    Items { path: String, items: Vec<Item> },
    /// The answer to `render`: the file written, inside the project, and the
    /// item's fingerprint as declared in `items`, not a hash of the file; or
    /// `error`, a sentence.
    Rendered {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Asks for another item as a file of `media_type`, for this
    /// application's own work. The host answers `provided`.
    Need { id: String, item: ItemRef, media_type: String },
    /// Asks the host to let the person choose an item of one of these media
    /// types. The host answers `picked`.
    Pick { id: String, media_types: Vec<String> },
    /// That tab's timeline, docked under its contents, replaced whole.
    Timeline(Timeline),
    /// What a canvas tab's stage shows besides its drawing, replaced whole.
    Stage(Stage),
    /// That tab's notice cards, replaced whole, in `corner`.
    Notices {
        tab: String,
        notices: Vec<Notice>,
        #[serde(default, skip_serializing_if = "NoticeCorner::is_default")]
        corner: NoticeCorner,
    },
    /// The answer to `preview`: a small image of the file, words for its
    /// corner such as "8.0 s", for a video or a sound its `length` in
    /// seconds, and, for a sound, its cues; or `error`, a sentence.
    Previewed {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thumbnail: Option<Thumbnail>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        badge: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cues: Vec<Cue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Puts a prepared request, such as "use this take", in the
    /// conversation's composer with these items, for the user to send.
    AskAssistant {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<ItemRef>,
    },
    /// What a tab whose contents are `view3d` shows, replaced whole: the
    /// scene file's path in the project, its look, the camera, a published
    /// render to show with it, the time in seconds into the scene's
    /// animation, whether objects' names show, and what a drag does. The
    /// host reads the scene file itself.
    View3d {
        tab: String,
        #[serde(default)]
        scene: String,
        #[serde(default)]
        look: View3dLook,
        #[serde(default)]
        camera: CameraChoice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference: Option<View3dReference>,
        #[serde(default, skip_serializing_if = "is_zero")]
        time: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        names: bool,
        #[serde(default, skip_serializing_if = "View3dTool::is_default")]
        tool: View3dTool,
        /// The scene's animation, played under the view.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transport: Option<Transport>,
        /// A line under the view, such as which builder the scene came from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
    },
    /// Asks the host to show that request's report, `requests/<request>.html`
    /// in the project.
    OpenReport { request: String },
    /// Asks the host's runner to file a plain file the workspace wrote, such
    /// as a layer written out as a PNG, with `request.py resource <path>`
    /// and one `--from` for each entry of `from`: `path` is the plain file's
    /// path in the project, and `from` lists the workspace's file in `work/`
    /// it came from, recorded as where it came from, then every linked file
    /// beneath it, recorded as inputs so `touches` follows the edit back.
    /// With an `id`, the host answers `filed` with the path it was filed as.
    FileResource {
        tab: String,
        #[serde(default)]
        path: String,
        #[serde(default)]
        from: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Asks the host's runner to file `source`, a plain file the workspace
    /// wrote in the project, with `request.py resource <source>` and one
    /// `--from` for each entry of `from`, as `file_resource` does, then to
    /// publish it as the canon artifact `artifact`, "<element>: <role>",
    /// together with the artifacts named in `with`. The host shows the
    /// publish card first: all of it runs on the user's one yes, then a
    /// commit by path when the card's Commit choice is on. The answer is
    /// `published`.
    Publish {
        tab: String,
        #[serde(default)]
        artifact: String,
        #[serde(default)]
        source: String,
        #[serde(default)]
        from: Vec<String>,
        #[serde(default)]
        with: Vec<String>,
    },
    /// Asks for every version of the canon artifact `artifact`, "<element>:
    /// <role>". The answer is `history`.
    CanonHistory {
        tab: String,
        #[serde(default)]
        artifact: String,
    },
    /// Asks the host to publish `file`, an earlier version of the canon
    /// artifact `artifact`, again, through the same publish card as
    /// `publish`. The answer is `published`.
    Revert {
        tab: String,
        #[serde(default)]
        artifact: String,
        #[serde(default)]
        file: String,
    },
    /// The take menu's Use this take: put the take at `path`, one of that
    /// cell's, in use beside those already in use, as its own step's
    /// artifact, as the data model guide has it. The answer is `take_used`,
    /// then a fresh `takes`.
    UseTake {
        tab: String,
        cell: ItemRef,
        #[serde(default)]
        path: String,
    },
    /// Save in a workspace: `source`, the file the workspace wrote in the
    /// project, is the next iteration of the take at `path`, the take the
    /// asset started from. The host warns first when the asset is in use and
    /// something uses it, files `source` from the asset's latest iteration,
    /// and publishes it as the next version when the asset is in use. The
    /// answer is `iteration_saved`, then a fresh `takes`.
    SaveIteration {
        tab: String,
        cell: ItemRef,
        #[serde(default)]
        path: String,
        #[serde(default)]
        source: String,
    },
    /// The take menu's Ignore: clear the take's outline, kept with Skills'
    /// `pipeline.py keep` and the reason `IGNORED_REASON`. The answer is
    /// `take_ignored`, then a fresh `takes`.
    IgnoreTake {
        tab: String,
        cell: ItemRef,
        #[serde(default)]
        path: String,
    },
    /// Asks the host to read the project's canon with `pipeline.py sql
    /// <living pipeline> <query> --read-only`. The
    /// answer is `canon_rows`, under the same `id`.
    ReadCanon {
        id: String,
        #[serde(default)]
        query: String,
    },
    /// Asks the host's runner to record or edit a chain step with
    /// `pipeline.py step`, giving only what is set: `script`, `refs` (a JSON
    /// list, as the step holds it), `template` (its prompt, as a template
    /// naming canon), and, for a new step, its `order` in the chain, the
    /// `skill` it follows, and the `artifact` it makes. The user approves the
    /// command on the runner's card first. The answer is `step_edited`.
    EditStep {
        id: String,
        tab: String,
        step: StepRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refs: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        template: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skill: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        /// The step's endpoint, as `pipeline.py step --endpoint` takes it,
        /// such as `{"kind": "script", "outputs": [".build/animatic.mp4"]}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
        /// In place of `endpoint`, where a cell ran: a cell brought into a
        /// chain names Studio's endpoint, which the host records as the
        /// request Skills makes there.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runs_as: Option<RunsAs>,
    },
    /// Asks the host to record a canon element, `pipeline.py element
    /// <name> --kind <kind>`, such as the film a new project's animatic
    /// belongs to. The answer is `canon_edited`.
    EditElement {
        id: String,
        tab: String,
        name: String,
        #[serde(default)]
        kind: String,
    },
    /// Asks the host what is out of date, with `pipeline.py touches <n>
    /// --json`: with an `artifact`, everything a change to it reaches; with
    /// none, everything out of date now and what is unverified. It runs at
    /// once, as a read. The answer is `touches_read`.
    ReadTouches {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
    },
    /// Asks the host to keep canon artifacts as they are against their
    /// changed inputs, with `pipeline.py keep <n> <artifact>… --reason`, on
    /// the user's own Keep, at once. The answer is `canon_edited`.
    KeepCanon {
        id: String,
        tab: String,
        artifacts: Vec<String>,
        reason: String,
    },
    /// Asks the host to record a chain that does not exist yet, `pipeline.py
    /// chain <n> <chain> --order <order>`; a chain that exists is never
    /// asked for, since this replaces its order. The answer is
    /// `canon_edited`.
    EditChain {
        id: String,
        tab: String,
        chain: String,
        order: u32,
    },
    /// Asks the host's runner to run a chain step again, as a take, on the
    /// user's yes on the plan card. The answer is `step_ran`.
    RunStep {
        id: String,
        tab: String,
        step: StepRef,
    },
    /// Asks the host to run one of a skill's own scripts from the user's
    /// Spumcake-Skills checkout, `skills/<skill>/scripts/<script>`, inside
    /// the project with `args`, given no key, such as `build-animatic`'s
    /// `write-assembly.py`, which writes and files a Skills format so the
    /// workspace never writes it. The answer is `skill_script_ran`.
    RunSkillScript {
        id: String,
        #[serde(default)]
        skill: String,
        #[serde(default)]
        script: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Asks the host to open `path`, a file in the project, in the
    /// workspace whose `edits` names `media_type`, which hears it as
    /// `open_as_new`, as an Image cell's Edit opens its image.
    OpenIn {
        path: String,
        #[serde(default)]
        media_type: String,
    },
    /// Asks the host to deliver `file`, a finished film the workspace
    /// filed in the project, such as a mix: on the user's yes on the
    /// Deliver card, it is published as the canon artifact `artifact` and
    /// copied into `output/` with `pipeline.py deliver`. `uses` is the
    /// card's line saying what it holds, for the user to read, never
    /// parsed; `size`, `frame_rate`, and `format` are the card's lines of
    /// the film as the workspace read it, such as "3840 × 2160", "60 fps",
    /// and "H.264 with AAC sound", since the host never decodes it. The
    /// answer is `delivered`.
    Deliver {
        tab: String,
        #[serde(default)]
        artifact: String,
        #[serde(default)]
        file: String,
        #[serde(default)]
        uses: String,
        #[serde(default)]
        size: String,
        #[serde(default)]
        frame_rate: String,
        #[serde(default)]
        format: String,
    },
}

/// The cell, and its image's path relative to the project, that new work
/// was opened from, and where the cell lives: a conversation session, or a
/// recipe's file relative to the project. Files written before 0.14 call
/// these by their stored spelling, `picture` and `notebook`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenedFrom {
    pub cell: String,
    #[serde(alias = "picture")]
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, alias = "notebook", skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
}

/// What the host writes to a sub-application, on its standard input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    /// A menu row, toolbar button, shortcut, the plus, a tab's close mark,
    /// selecting a tab, or an outliner action. `new_storyboard` creates a storyboard.
    Command {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arg: Option<serde_json::Value>,
        /// The object a canvas menu row was chosen on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<u64>,
        viewport: [f64; 2],
    },
    /// One finished gesture.
    Gesture {
        tab: String,
        gesture: serde_json::Value,
    },
    /// One finished gesture on a raster tab.
    RasterGesture { tab: String, gesture: RasterGesture },
    /// A click, a marquee, or a cancelled drag on the drawing surface. The
    /// host shows the selection the next `document` states.
    Select { tab: String, op: SelectOp },
    /// The tab's camera after a pan, zoom, fit, rotation, or flip. Not a
    /// history step.
    Camera {
        tab: String,
        origin: [f64; 2],
        zoom: f64,
        /// The view's rotation, in degrees.
        #[serde(default, skip_serializing_if = "is_zero")]
        rotation: f64,
        /// The view mirrored left to right.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flip: bool,
    },
    /// One finished gesture on a tab's timeline.
    TimelineGesture { tab: String, gesture: TimelineGesture },
    /// Show that frame. `live` while the playhead is held, as a slider's
    /// `preview`, and false once more when it is let go.
    Seek { tab: String, frame: u32, live: bool },
    /// The host drew this revision of that tab's image or stage frame, at
    /// `at`, milliseconds since the Unix epoch, so a workspace playing sound
    /// can keep its image's lead true on any computer and display. Sent
    /// once for each revision drawn.
    Shown { tab: String, revision: u64, at: u64 },
    /// The contents area's size, once it is first known.
    Viewport { viewport: [f64; 2] },
    /// The button the person chose on an `ask`.
    Answer { id: String, button: String },
    /// A panel or toolbar edit. `preview` is true while a slider is held.
    Property {
        prop: serde_json::Value,
        value: serde_json::Value,
        preview: bool,
    },
    /// The path the host's file dialog returned. Absent when the person cancelled.
    FileResult {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// The window's close was pressed. The window stays until `quit_ready`.
    Quit,
    /// Sent every second. The answer is `pong`.
    Ping,
    /// Run one tool of a declared tool group on that tab. `tool` is the
    /// tool's key, `<application id>__<group id>__<tool name>`. Every change made
    /// under one `group`, the assistant's request, is one undo step.
    Invoke {
        call: String,
        tab: String,
        tool: String,
        input: serde_json::Value,
        group: String,
    },
    /// Open that file in a new tab or, with no path, the tab the
    /// sub-application opens of its own at start. Used to restore a workspace.
    Open {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// The keyboard, while a raster tab's text is being typed in.
    RasterText { tab: String, input: TextInput },
    /// Open that file as new work, as `edits` declared: a new tab called
    /// `name`, never the file itself. `from` says what it came from.
    OpenAsNew {
        path: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<OpenedFrom>,
    },
    /// Make sure that tab's file is written. The answer is `kept`.
    Keep { tab: String },
    /// The project's folder, as an absolute path. New activities are created
    /// in it, and paths outside it are refused. Every project is organized
    /// the way Last order is.
    Project {
        folder: String,
    },
    /// The window is closing. Exit.
    Shutdown,
    /// The person's edit of a cell's prompt, when it loses focus and before
    /// a run. Never per keystroke. One undo step for the cell's owner. A
    /// draft's edit on the Prompt page also carries its `settings`,
    /// `endpoint`, and `model`, kept with the draft until its first run;
    /// an edit to a step goes to the step, never here.
    EditCell {
        tab: String,
        cell: String,
        input: Vec<CellPart>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// A run finished, failed, or was stopped. The owner keeps it as a new
    /// version, made from `input`, the prompt that actually ran. A run is
    /// never an undo step. A Markdown cell's run has no input or output: it
    /// shows the cell rendered and makes no version.
    CellResult {
        tab: String,
        cell: String,
        #[serde(default)]
        input: Vec<CellPart>,
        endpoint: String,
        model: String,
        /// The reasoning effort it ran at, if one was set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        state: CellState,
        output: Vec<CellPart>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The settings it ran with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings: Option<serde_json::Value>,
        /// Each item part, with the fingerprint it resolved to.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        used: Vec<UsedItem>,
        /// Where the cell lives, for a run asked for with `at`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<ItemRef>,
    },
    /// A dragged cell, already given a new id and `from` by the host, or,
    /// with no cell, an empty one the owner makes, of the kind it would add.
    InsertCell {
        tab: String,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<Cell>,
    },
    /// The cell the person selected.
    SelectCell { tab: String, cell: String },
    /// Make that version of the cell current. One undo step.
    SetVersion { tab: String, cell: String, index: usize },
    /// Move the cell to that position. One undo step.
    MoveCell { tab: String, cell: String, to: usize },
    /// Delete the cell. One undo step. Deleting the last cell leaves an
    /// empty one.
    DeleteCell { tab: String, cell: String },
    /// A Markdown cell shows its source again. Not an undo step.
    ShowSource { tab: String, cell: String },
    /// Asks whether `path` is this application's own work.
    Claim { id: String, path: String },
    /// Render that item of one of this application's files as a file of
    /// `media_type`, under `render_path`. For a cell, `use` says whether its
    /// prompt or its result. The answer is `rendered`.
    Render {
        id: String,
        item: ItemRef,
        media_type: String,
        #[serde(default, rename = "use", skip_serializing_if = "Option::is_none")]
        part: Option<CellUse>,
    },
    /// The answer to `need`: the file, and the item's fingerprint; or
    /// `error`, a sentence.
    Provided {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The items of that file that are out of date, and which items they
    /// were made from changed. Sent whenever that set changes; an empty list
    /// when none are.
    Stale { path: String, items: Vec<StaleItem> },
    /// The answer to `pick`: the item the person chose, and which of the
    /// media types asked for it is, or none when they cancelled.
    Picked {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<ItemRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        media_type: Option<String>,
    },
    /// Every round that cell has made, oldest first, replacing those sent
    /// before. In a project it takes the place of `cell_result`.
    Takes { cell: ItemRef, rounds: Vec<Round> },
    /// Asks a workspace whose `edits` covers `media_type` for a small image
    /// of that file, such as a video or sound reference's. The answer is
    /// `previewed`.
    Preview { id: String, path: String, media_type: String },
    /// The user stopped turning a 3D view's free camera, here: where it
    /// stands, what it looks at, and its horizontal field of view in degrees.
    View3dCamera {
        tab: String,
        #[serde(default)]
        position: [f64; 3],
        #[serde(default)]
        target: [f64; 3],
        #[serde(default)]
        fov: f64,
    },
    /// The object the user pointed at in a 3D view: its node's name, and its
    /// label group's key, empty when it has none.
    View3dPicked {
        tab: String,
        #[serde(default)]
        object: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
    },
    /// The user scrubbed a tab's transport to `time`, in seconds, or the
    /// host's clock stopped there.
    TransportTime {
        tab: String,
        #[serde(default)]
        time: f64,
    },
    /// A draft cell is now that chain step: keep only the pointer, as a
    /// step's cell does, with empty `input`, `versions`, and `output`.
    /// `artifact` is the canon artifact the step makes, "<element>: <role>",
    /// when it names one.
    CellBecameStep {
        tab: String,
        cell: String,
        step: StepRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
    },
    /// The answer to `publish` and `revert`: the canon artifact, and the
    /// file now published as it, or, when the runner refused or the user
    /// declined, the refusal's sentence in `error`.
    Published {
        tab: String,
        #[serde(default)]
        artifact: String,
        #[serde(default)]
        file: String,
        /// The version number the run log gives this publish, 1 for the
        /// artifact's first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `canon_history`: every version of that canon artifact,
    /// newest first.
    History {
        tab: String,
        #[serde(default)]
        artifact: String,
        #[serde(default)]
        versions: Vec<CanonVersion>,
    },
    /// The answer to `use_take`: the canon artifact the take is now, or,
    /// when the runner refused, the refusal's sentence in `error`.
    TakeUsed {
        tab: String,
        #[serde(default)]
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `save_iteration`: the file filed as the iteration, or,
    /// when the runner refused or the user cancelled the warning, a sentence
    /// in `error`.
    IterationSaved {
        tab: String,
        #[serde(default)]
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `ignore_take`, with a sentence in `error` when it could
    /// not be kept.
    TakeIgnored {
        tab: String,
        #[serde(default)]
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `read_canon`: each line the query printed. A line
    /// holding a JSON object or list, as SQLite's `json_object` makes, is
    /// that JSON; any other line is the whole line as a string, never split,
    /// since a script or a reference can hold `pipeline.py`'s " | ".
    CanonRows {
        id: String,
        #[serde(default)]
        rows: Vec<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to a `file_resource` with an `id`: the path, relative to
    /// the project, the file was filed as, or why it was not.
    Filed {
        id: String,
        #[serde(default)]
        file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `read_touches`: `pipeline.py touches --json`'s answer as
    /// it printed it, or why there is none.
    TouchesRead {
        id: String,
        #[serde(default)]
        touches: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `edit_element`, `edit_chain`, and `keep_canon`:
    /// recorded, or why not.
    CanonEdited {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `edit_step`: the step was edited, or why not, the
    /// user's no included.
    StepEdited {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `run_skill_script`: what the script printed, or why
    /// it failed.
    SkillScriptRan {
        id: String,
        #[serde(default)]
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `deliver`: the delivered file in `output/`, relative to
    /// the project, or empty with why not, the user's Cancel included.
    Delivered {
        tab: String,
        #[serde(default)]
        file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `run_step`: the take it made, relative to the
    /// project, or why there is none.
    StepRan {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        take: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// What a selection message does, as the drawing surface's select tool does it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SelectOp {
    /// A click on an object. `add` toggles it in the selection.
    Click { node: u64, add: bool },
    /// A click on nothing.
    Clear,
    /// Everything a marquee touches, added to `base` when `add`.
    Marquee {
        min: [f64; 2],
        max: [f64; 2],
        add: bool,
        base: Vec<u64>,
    },
    /// Puts a selection back, as Escape during a drag does.
    Replace { nodes: Vec<u64> },
}

/// The camera sent with a document when a drawing is opened or created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentCamera {
    pub origin: [f64; 2],
    pub zoom: f64,
    /// The view's rotation, in degrees.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
    /// The view mirrored left to right.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

/// Which file dialog the host should open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Open,
    Save,
}

/// A shared component the host draws in a contents area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentsKind {
    Grid,
    /// The drawing surface: the grid, the document, and its tools.
    Canvas,
    /// A list of cells. The host draws them; the sub-application keeps them.
    Cells,
    /// An image of pixels the sub-application composites: see `RasterView`.
    Raster,
    /// A scene file, which the host reads and draws itself: see
    /// `AppMessage::View3d`.
    View3d,
}

/// Where the properties panel sits. Only the right side has a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelSide {
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabReport {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentsReport {
    pub tab: String,
    pub kind: ContentsKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelReport {
    pub tab: String,
    pub side: PanelSide,
}

/// Everything a sub-application has declared. The host draws only a
/// declaration that `accept` has returned `Ready` for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub tabs: Vec<TabReport>,
    pub contents: Vec<ContentsReport>,
    pub panels: Vec<PanelReport>,
    greeted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accept {
    More,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: String,
}

impl Declaration {
    pub fn empty() -> Self {
        Self {
            tabs: Vec::new(),
            contents: Vec::new(),
            panels: Vec::new(),
            greeted: false,
        }
    }

    fn knows_tab(&self, id: &str) -> bool {
        self.tabs.iter().any(|tab| tab.id == id)
    }

    /// Adds one message. `Hello` with this crate's version must come first,
    /// and only once. A tab id is new; contents and a panel name a known tab,
    /// at most one of each per tab.
    pub fn accept(&mut self, message: AppMessage) -> Accept {
        if !self.greeted {
            return match message {
                AppMessage::Hello { protocol } if protocol == PROTOCOL_VERSION => {
                    self.greeted = true;
                    Accept::More
                }
                _ => Accept::Failed,
            };
        }
        match message {
            AppMessage::Hello { .. } => Accept::Failed,
            AppMessage::Tab { id, label } => {
                if self.knows_tab(&id) {
                    Accept::Failed
                } else {
                    self.tabs.push(TabReport { id, label });
                    Accept::More
                }
            }
            AppMessage::Contents { tab, kind } => {
                let vacant = self.contents.iter().all(|contents| contents.tab != tab);
                if self.knows_tab(&tab) && vacant {
                    self.contents.push(ContentsReport { tab, kind });
                    Accept::More
                } else {
                    Accept::Failed
                }
            }
            AppMessage::Panel { tab, side } => {
                let vacant = self.panels.iter().all(|panel| panel.tab != tab);
                if self.knows_tab(&tab) && vacant {
                    self.panels.push(PanelReport { tab, side });
                    Accept::More
                } else {
                    Accept::Failed
                }
            }
            // Later messages. They do not change the declaration the window draws.
            AppMessage::Document { .. }
            | AppMessage::File { .. }
            | AppMessage::Keys(_)
            | AppMessage::Toolbar(_)
            | AppMessage::Menu { .. }
            | AppMessage::Properties(_)
            | AppMessage::Tabs(_)
            | AppMessage::Canvas(_)
            | AppMessage::Raster(_)
            | AppMessage::Ask(_)
            | AppMessage::QuitReady
            | AppMessage::Pong
            | AppMessage::Tools { .. }
            | AppMessage::ToolResult(_)
            | AppMessage::Kept { .. }
            | AppMessage::Cells { .. }
            | AppMessage::RunCell { .. }
            | AppMessage::StopCell { .. }
            | AppMessage::Claimed { .. }
            | AppMessage::Items { .. }
            | AppMessage::Rendered { .. }
            | AppMessage::Need { .. }
            | AppMessage::Pick { .. }
            | AppMessage::Timeline(_)
            | AppMessage::Stage(_)
            | AppMessage::Notices { .. }
            | AppMessage::Previewed { .. }
            | AppMessage::AskAssistant { .. }
            | AppMessage::View3d { .. }
            | AppMessage::OpenReport { .. }
            | AppMessage::FileResource { .. }
            | AppMessage::Publish { .. }
            | AppMessage::CanonHistory { .. }
            | AppMessage::Revert { .. }
            | AppMessage::UseTake { .. }
            | AppMessage::SaveIteration { .. }
            | AppMessage::IgnoreTake { .. }
            | AppMessage::ReadCanon { .. }
            | AppMessage::EditStep { .. }
            | AppMessage::EditElement { .. }
            | AppMessage::EditChain { .. }
            | AppMessage::ReadTouches { .. }
            | AppMessage::KeepCanon { .. }
            | AppMessage::RunStep { .. }
            | AppMessage::RunSkillScript { .. }
            | AppMessage::OpenIn { .. }
            | AppMessage::Deliver { .. }
            | AppMessage::Edits { .. }
            | AppMessage::Previews { .. }
            | AppMessage::Clipboard { .. } => Accept::More,
            AppMessage::End => Accept::Ready,
        }
    }
}

fn strip(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

pub fn parse_app_message(line: &str) -> Result<AppMessage, ParseError> {
    let line = strip(line);
    let refused = || ParseError {
        line: line.to_string(),
    };
    let message: AppMessage = serde_json::from_str(line).map_err(|_| refused())?;
    // A running cell is the host's to draw, never a sub-application's to say.
    if let AppMessage::Cells { cells, .. } = &message
        && cells.iter().any(|cell| cell.state == CellState::Running)
    {
        return Err(refused());
    }
    // A step lives in `canon.sql` alone: a cell never carries a second copy.
    let copies = match &message {
        AppMessage::Cells { cells, .. } => cells.iter().any(Cell::copies_its_step),
        AppMessage::RunCell { content: Some(cell), .. } => cell.copies_its_step(),
        _ => false,
    };
    if copies {
        return Err(refused());
    }
    Ok(message)
}

pub fn parse_host_message(line: &str) -> Result<HostMessage, ParseError> {
    let line = strip(line);
    serde_json::from_str(line).map_err(|_| ParseError {
        line: line.to_string(),
    })
}

/// One line, including the trailing newline. Compact JSON escapes any
/// newline inside a string, so the message stays on one line.
pub fn encode_app_message(message: &AppMessage) -> String {
    let mut line = serde_json::to_string(message).expect("an app message always encodes");
    line.push('\n');
    line
}

pub fn encode_host_message(message: &HostMessage) -> String {
    let mut line = serde_json::to_string(message).expect("a host message always encodes");
    line.push('\n');
    line
}

/// The file that registers a sub-application with the host. Each one lives
/// in its own folder under `apps/`: `apps/<id>/manifest.json`.
pub const MANIFEST_FILE: &str = "manifest.json";

/// A new item's name, as Studio's conventions guide sets it: "Untitled" and
/// the item's word, such as "Untitled Image".
pub fn untitled(word: &str) -> String {
    format!("Untitled {word}")
}

/// `name`, then the names after it: "Untitled Image" gives "Untitled Image",
/// "Untitled Image 2", and on; "Beach 3" gives "Beach 3", "Beach 4". The
/// first is never numbered.
pub fn free_names(name: &str) -> impl Iterator<Item = String> {
    let (stem, first) = match name.rsplit_once(' ') {
        Some((stem, number)) if !stem.is_empty() => match number.parse::<u32>() {
            Ok(number) => (stem.to_string(), Some(number)),
            Err(_) => (name.to_string(), None),
        },
        _ => (name.to_string(), None),
    };
    let start = first.unwrap_or(1);
    (start..start + 10_000).map(move |number| match first {
        None if number == 1 => stem.clone(),
        _ => format!("{stem} {number}"),
    })
}

/// The first of `free_names(name)` that `taken` does not hold, such as among
/// a workspace's open tabs and the files in the project's folder.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    free_names(name).find(|candidate| !taken(candidate)).unwrap_or_else(|| name.to_string())
}

/// What the host reads about a sub-application before it starts the program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Lowercase letters, digits, and hyphens. It is the folder name under
    /// `apps/` and the value the host's `--app` option takes.
    pub id: String,
    /// The sub-application's name as people see it.
    pub name: String,
    /// The program's file name, found beside the host's executable.
    pub executable: String,
    /// The protocol version the program speaks. Must be `PROTOCOL_VERSION`.
    pub protocol: u32,
    /// Left out of the new-tab menu and not started with the others; only
    /// `--app` or a session's tab of it starts it. A workspace copied from
    /// the template drops it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The ids this sub-application had before, so what was stored under
    /// them, such as a session's tabs or its data folder, is its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formerly: Vec<String>,
    /// A folder of agent skills it ships, each a `SKILL.md` in a folder of
    /// its own, relative to the manifest. The host loads them beside its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Reads a manifest and checks the rules the host relies on.
pub fn parse_manifest(text: &str) -> Result<Manifest, ManifestError> {
    let manifest: Manifest =
        serde_json::from_str(text).map_err(|error| ManifestError(error.to_string()))?;
    let id_ok = !manifest.id.is_empty()
        && manifest
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !id_ok {
        return Err(ManifestError(format!(
            "id {:?} must be lowercase letters, digits, and hyphens",
            manifest.id
        )));
    }
    if manifest.executable.is_empty() || manifest.executable.contains(['/', '\\']) {
        return Err(ManifestError(format!(
            "executable {:?} must be a file name, not a path",
            manifest.executable
        )));
    }
    if manifest.formerly.iter().any(|old| *old == manifest.id) {
        return Err(ManifestError(format!("formerly {:?} is its own id", manifest.id)));
    }
    if manifest.protocol != PROTOCOL_VERSION {
        return Err(ManifestError(format!(
            "protocol {} is not this host's version {PROTOCOL_VERSION}",
            manifest.protocol
        )));
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Catches a naming rule that numbers the first item, or skips a number:
    /// the conventions guide's "Untitled Image", then "Untitled Image 2".
    #[test]
    fn the_first_new_item_is_not_numbered_and_the_next_are() {
        let names: Vec<String> = free_names(&untitled("Image")).take(3).collect();
        assert_eq!(names, ["Untitled Image", "Untitled Image 2", "Untitled Image 3"]);
        let names: Vec<String> = free_names("Beach 3").take(2).collect();
        assert_eq!(names, ["Beach 3", "Beach 4"]);
        let taken = ["Untitled Recipe", "Untitled Recipe 2"];
        assert_eq!(free_name(&untitled("Recipe"), |name| taken.contains(&name)), "Untitled Recipe 3");
    }

    fn manifest_text(id: &str, executable: &str, protocol: u32) -> String {
        serde_json::json!({
            "id": id,
            "name": "Storyboard",
            "executable": executable,
            "protocol": protocol,
        })
        .to_string()
    }

    /// Catches a framing that splits on spaces and drops the rest of the label.
    #[test]
    fn tab_label_with_spaces_round_trips() {
        let label = "Canvas 1".to_string();
        let message = AppMessage::Tab {
            id: "canvas-1".to_string(),
            label: label.clone(),
        };
        let encoded = encode_app_message(&message);
        let line = encoded
            .strip_suffix('\n')
            .expect("encoded message ends with one newline");
        let parsed = parse_app_message(line).expect("label with spaces parses as one message");
        assert_eq!(parsed, message);

        let mut declaration = Declaration::empty();
        assert_eq!(
            declaration.accept(AppMessage::Hello { protocol: 1 }),
            Accept::More
        );
        assert_eq!(declaration.accept(parsed), Accept::More);
        assert_eq!(declaration.tabs[0].label, label);
    }

    /// Catches a declaration the host would draw without agreeing the version.
    #[test]
    fn declaration_fails_without_hello_version_1() {
        let mut declaration = Declaration::empty();
        assert_eq!(
            declaration.accept(AppMessage::Tab {
                id: "canvas-1".to_string(),
                label: "Canvas 1".to_string(),
            }),
            Accept::Failed
        );

        let mut declaration = Declaration::empty();
        assert_eq!(
            declaration.accept(AppMessage::Hello { protocol: 2 }),
            Accept::Failed
        );
    }

    /// Catches an id that is not lowercase letters, digits, and hyphens.
    #[test]
    fn manifest_refuses_id_outside_lowercase_digits_and_hyphens() {
        let text = manifest_text("Storyboard", "storyboard", 1);
        assert!(parse_manifest(&text).is_err(), "uppercase id was accepted");
    }

    /// Catches an executable that is a path.
    #[test]
    fn manifest_refuses_executable_path() {
        for executable in ["bin/storyboard", "bin\\storyboard"] {
            let text = manifest_text("storyboard", executable, 1);
            assert!(
                parse_manifest(&text).is_err(),
                "path executable {executable:?} was accepted"
            );
        }
    }

    /// Catches a protocol version other than 1.
    #[test]
    fn manifest_refuses_protocol_other_than_1() {
        let text = manifest_text("storyboard", "storyboard", 2);
        assert!(parse_manifest(&text).is_err(), "protocol 2 was accepted");
    }

    /// Catches a result sent under another type name than `result`, or a
    /// tool key that splits wrongly at an application id's hyphen.
    #[test]
    fn invoke_and_result_round_trip() {
        let key = tool_key("storyboard-generator", "make", "add_shape");
        assert_eq!(split_tool_key(&key), Some(("storyboard-generator", "make", "add_shape")));
        assert_eq!(split_tool_key("storyboard-generator__make"), None);

        let invoke = HostMessage::Invoke {
            call: "c1".to_string(),
            tab: "7".to_string(),
            tool: key,
            input: serde_json::json!({"kind": "ellipse"}),
            group: "r1".to_string(),
        };
        let line = encode_host_message(&invoke);
        assert_eq!(parse_host_message(&line).unwrap(), invoke);

        let result = AppMessage::ToolResult(ToolResult {
            call: "c1".to_string(),
            ok: true,
            output: serde_json::json!({"id": 12}),
            images: Vec::new(),
        });
        let line = encode_app_message(&result);
        assert!(line.contains("\"type\":\"result\""), "{line}");
        assert_eq!(parse_app_message(&line).unwrap(), result);
    }

    /// Catches a tab list from before 0.3, without `path` or `saves`, that
    /// no longer parses.
    #[test]
    fn tabs_without_workspace_fields_still_parse() {
        let line = r#"{"type":"tabs","tabs":[{"id":"1","label":"Untitled 1"}],"active":"1"}"#;
        let AppMessage::Tabs(tabs) = parse_app_message(line).unwrap() else {
            panic!("not a tab list");
        };
        assert_eq!(tabs.tabs[0].path, None);
        assert!(!tabs.tabs[0].saves);
    }

    /// Catches `open` without a path being refused: a workspace reopens a
    /// tab that has no file this way.
    #[test]
    fn open_without_path_parses() {
        assert_eq!(
            parse_host_message(r#"{"type":"open"}"#).unwrap(),
            HostMessage::Open { path: None }
        );
    }

    fn round_trip_app(message: AppMessage) {
        let line = encode_app_message(&message);
        assert_eq!(parse_app_message(&line).unwrap(), message);
    }

    fn round_trip_host(message: HostMessage) {
        let line = encode_host_message(&message);
        assert_eq!(parse_host_message(&line).unwrap(), message);
    }

    /// A cell whose prompt and result hold a file, and one of a kind this
    /// build does not run, both survive a round trip. Dropping either would
    /// lose a later kind.
    /// Catches a cells message from a later version refused whole: a part
    /// and a state this build does not know are kept, and the rest reads.
    #[test]
    fn a_later_part_and_state_still_read() {
        let line = r#"{"type":"cells","tab":"recipe","cells":[{"id":"x","kind":"text","input":[{"text":"north"},{"image_ref":3}],"state":"queued"}]}"#;
        let AppMessage::Cells { cells, .. } = parse_app_message(line).expect("a later cell was refused") else {
            panic!("not a cells message");
        };
        assert_eq!(cells[0].state, CellState::Other);
        assert_eq!(cells[0].input.len(), 2);
        assert!(matches!(cells[0].input[1], CellPart::Other(_)));
        assert_eq!(cells[0].prompt(), "north");
    }

    #[test]
    fn a_cell_with_a_path_and_an_unknown_kind_round_trip() {
        let path = Cell {
            id: "11111111-1111-4111-8111-111111111111".into(),
            from: Some("00000000-0000-4000-8000-000000000000".into()),
            kind: "text".into(),
            input: vec![
                CellPart::Text { text: "Describe this.".into() },
                CellPart::Path {
                    path: "/tmp/still.png".into(),
                    media_type: "image/png".into(),
                    role: None,
                    field: None,
                },
            ],
            endpoint: Some("openrouter".into()),
            model: Some("stand-in/model".into()),
            effort: Some("low".into()),
            output: vec![CellPart::Path {
                path: "/tmp/out.png".into(),
                media_type: "image/png".into(),
                role: None,
                field: None,
            }],
            state: CellState::Done,
            error: None,
            versions: vec![CellVersion {
                id: "33333333-3333-4333-8333-333333333333".into(),
                input: vec![CellPart::Text { text: "Describe this.".into() }],
                endpoint: Some("openrouter".into()),
                model: Some("stand-in/model".into()),
                effort: Some("low".into()),
                output: vec![CellPart::Path { path: "/tmp/out.png".into(), media_type: "image/png".into(), role: None, field: None }],
                state: CellState::Done,
                error: None,
                time: 1_793_146_000,
                settings: None,
                used: Vec::new(),
            }],
            settings: None,
            current: Some(0),
            step: None,
            transport: None,
        };
        let unknown = Cell {
            id: "22222222-2222-4222-8222-222222222222".into(),
            from: None,
            kind: "plot".into(),
            input: vec![CellPart::Text { text: "a rising line".into() }],
            endpoint: None,
            model: None,
            effort: None,
            output: Vec::new(),
            state: CellState::Idle,
            error: None,
            versions: Vec::new(),
            settings: None,
            current: None,
            step: None,
            transport: None,
        };
        round_trip_app(AppMessage::Cells {
            tab: "recipe".into(),
            cells: vec![path.clone(), unknown.clone()],
            selected: Some(unknown.id.clone()),
        });
        round_trip_host(HostMessage::InsertCell {
            tab: "recipe".into(),
            index: 1,
            cell: Some(unknown),
        });
        round_trip_host(HostMessage::InsertCell { tab: "recipe".into(), index: 2, cell: None });
        round_trip_host(HostMessage::SetVersion { tab: "recipe".into(), cell: path.id.clone(), index: 0 });
        round_trip_host(HostMessage::MoveCell { tab: "recipe".into(), cell: path.id.clone(), to: 1 });
        round_trip_host(HostMessage::DeleteCell { tab: "recipe".into(), cell: path.id.clone() });
        round_trip_host(HostMessage::ShowSource { tab: "recipe".into(), cell: path.id.clone() });
        round_trip_host(HostMessage::CellResult {
            tab: "recipe".into(),
            cell: path.id.clone(),
            input: path.input.clone(),
            endpoint: "openrouter".into(),
            model: "stand-in/model".into(),
            effort: Some("high".into()),
            state: CellState::Failed,
            output: path.output.clone(),
            error: Some("The model failed.".into()),
            settings: Some(serde_json::json!({"seconds": 4})),
            used: vec![UsedItem { item: ItemRef { path: "Beach.ipx".into(), item: Some("2".into()) }, fingerprint: "00ff".into() }],
            at: Some(ItemRef { path: "Shots.vid".into(), item: Some("c1".into()) }),
        });
        assert!(parse_app_message(r#"{"type":"cells","tab":"recipe","cells":[{"id":"x","kind":"plot","state":"running"}]}"#).is_err());
    }

    /// Catches the rename of 2026-11-05 stranding a sub-application or a
    /// stored line that still says `skills`: it reads as `tools`.
    #[test]
    fn the_stored_spelling_of_tools_still_reads() {
        let old = r#"{"type":"skills","skills":[{"id":"quill","name":"Quill","description":"Stamps.","tools":[{"name":"stamp","description":"Stamp.","input":{"type":"object"}}]}]}"#;
        let Ok(AppMessage::Tools { groups }) = parse_app_message(old) else {
            panic!("the stored spelling did not read");
        };
        assert_eq!(groups[0].tools[0].name, "stamp");
        assert!(groups[0].tools[0].implements.is_empty());
        round_trip_app(AppMessage::Tools { groups });
    }

    /// Every message of the lifecycle's contract round-trips, so a field
    /// cannot be dropped quietly.
    #[test]
    fn item_messages_round_trip() {
        let board = ItemRef { path: "Pilot.smx".into(), item: Some("b3".into()) };
        let reference = ItemRef { path: "Cast.ipx".into(), item: Some("7".into()) };
        round_trip_app(AppMessage::Items {
            path: "Shots.vid".into(),
            items: vec![Item {
                id: "s1".into(),
                name: "Shot 1".into(),
                media_types: vec!["video/mp4".into()],
                fingerprint: "a1".into(),
                made: Some(Made {
                    cell: Some(ItemRef { path: "Shots.vid".into(), item: Some("c1".into()) }),
                    version: Some("v1".into()),
                    used: vec![UsedItem { item: board.clone(), fingerprint: "b1".into() }],
                    sources: vec![UsedItem { item: reference.clone(), fingerprint: "r1".into() }],
                }),
            }],
        });
        round_trip_app(AppMessage::Items { path: "Gone.vid".into(), items: Vec::new() });
        round_trip_app(AppMessage::Rendered { id: "r".into(), path: Some(".spumcake/renders/x/b3-b1.png".into()), fingerprint: Some("b1".into()), error: None });
        round_trip_app(AppMessage::Rendered { id: "r".into(), path: None, fingerprint: None, error: Some("No such board.".into()) });
        round_trip_app(AppMessage::Need { id: "n".into(), item: board.clone(), media_type: "image/png".into() });
        round_trip_app(AppMessage::Pick { id: "p".into(), media_types: vec!["image/png".into()] });
        round_trip_app(AppMessage::RunCell {
            tab: String::new(),
            cell: "c1".into(),
            content: Some(Cell::text("c1", "A wave.")),
            at: Some(ItemRef { path: "Shots.vid".into(), item: Some("c1".into()) }),
        });
        round_trip_host(HostMessage::Render { id: "r".into(), item: board.clone(), media_type: "image/png".into(), part: None });
        round_trip_host(HostMessage::Render { id: "r".into(), item: board.clone(), media_type: "text/plain".into(), part: Some(CellUse::Prompt) });
        round_trip_host(HostMessage::Provided { id: "n".into(), path: Some("x.png".into()), fingerprint: Some("b1".into()), error: None });
        round_trip_host(HostMessage::Stale { path: "Shots.vid".into(), items: vec![StaleItem { id: "s1".into(), changed: vec![reference.clone()] }] });
        round_trip_host(HostMessage::Stale { path: "Shots.vid".into(), items: Vec::new() });
        round_trip_host(HostMessage::Picked { id: "p".into(), item: Some(reference), media_type: Some("image/png".into()) });
        round_trip_host(HostMessage::Picked { id: "p".into(), item: None, media_type: None });
        // An item part reads as an item, not as a path or an unknown part.
        let part: CellPart = serde_json::from_str(r#"{"item":{"path":"Pilot.smx","item":"b3"},"media_type":"image/png","use":"result"}"#).unwrap();
        assert_eq!(part, CellPart::Item { item: board, media_type: "image/png".into(), part: Some(CellUse::Result), role: None, field: None });
    }

    /// Every timeline, stage, and notice message round-trips, so a field
    /// cannot be dropped quietly, and a camera without rotation reads as
    /// one that never turned.
    #[test]
    fn timeline_stage_and_notice_messages_round_trip() {
        let film = TimelineRow {
            id: "v1".into(),
            name: "Video 1".into(),
            color: [120, 140, 220],
            icon: None,
            indent: 0,
            open: None,
            disclose: None,
            selected: false,
            toggles: vec![RowToggle { icon: "lock".into(), tip: "Lock".into(), on: false, action: Action::new("lock") }],
            read_only: false,
            menu: Vec::new(),
            drop: DropRule::Push,
            accepts: None,
            content: RowContent::Items {
                items: vec![TimelineItem {
                    id: "c1".into(),
                    start: 0,
                    length: 48,
                    fill: [200, 210, 240],
                    border: Some(Border { rgb: [40, 60, 120], width: 1.0 }),
                    style: ItemStyle::Dashed,
                    label: "Shot 1".into(),
                    icon: None,
                    selected: true,
                    thumbnail: Some(Thumbnail { path: "/run/t.rgba".into(), width: 4, height: 3, revision: 2 }),
                    waveform: vec![0.1, 0.8],
                    progress: Some(0.5),
                    end_mark: Some(EndMark { icon: "warning".into(), tip: "Out of date".into() }),
                    tip: String::new(),
                    menu: Vec::new(),
                    open: Some(Action::new("edit_clip")),
                    movable: true,
                    kind: None,
                    earliest_start: None,
                    latest_end: None,
                }],
            },
        };
        let mut layer = film.clone();
        layer.id = "l1".into();
        layer.content = RowContent::Cells {
            marks: vec![
                CellMark { frame: 0, kind: MarkKind::Key, selected: false },
                CellMark { frame: 12, kind: MarkKind::Label { text: "Turn".into() }, selected: true },
            ],
            spans: vec![CellSpan { start: 0, length: 12, kind: SpanKind::Tween }],
        };
        round_trip_app(AppMessage::Timeline(Timeline {
            tab: "1".into(),
            header: vec![ToolItem::Popover { icon: "onion".into(), tip: "Onion skin".into(), rows: Vec::new(), action: None, selected: false, enabled: true }],
            pages: vec![TimelinePage { label: "Timeline".into(), selected: true, action: Action::new("page") }],
            back: Some(TimelineBack { path: vec!["Film".into(), "Shot 1".into()], action: Action::new("back") }),
            ruler: Ruler { fps: 24.0, length: 240, unit: RulerUnit::Timecode },
            rows: vec![film, layer],
            playhead: 6,
            ranges: vec![TimelineRange { id: "onion".into(), kind: RangeKind::OnionSkin, start: 4, end: 8 }],
            add_row: Some(Action::new("add_track")),
            empty_hint: String::new(),
        }));
        round_trip_app(AppMessage::Stage(Stage {
            tab: "1".into(),
            image: Some(Thumbnail { path: "/run/f.rgba".into(), width: 1920, height: 1080, revision: 9 }),
            fill: None,
            field: Some([0.0, 0.0, 1920.0, 1080.0]),
            veil: true,
            underlays: vec![
                Underlay { drawing: serde_json::json!({"nodes": []}), tint: Some([220, 60, 60]), opacity: 0.3, above: false, outline: true, offset: [12.0, 0.0], rotation: 5.0, tag: Some("Key 3".into()) },
                Underlay { drawing: serde_json::json!({"nodes": []}), tint: None, opacity: 1.0, above: true, outline: false, offset: [0.0, 0.0], rotation: 0.0, tag: None },
            ],
            overlays: vec![
                Overlay::Rect { min: [0.0, 0.0], max: [10.0, 10.0], dashed: true },
                Overlay::Path { points: vec![[0.0, 0.0], [5.0, 5.0]] },
                Overlay::Label { at: [1.0, 1.0], text: "Start".into() },
                Overlay::Dim { min: [0.0, 0.0], max: [5.0, 5.0] },
            ],
            active: ActiveDrawing { visible: false, opacity: 0.5, outline: Some([40, 90, 200]) },
        }));
        let Ok(AppMessage::Stage(plain)) = parse_app_message(r#"{"type":"stage","tab":"1"}"#) else {
            panic!("a bare stage did not read");
        };
        assert_eq!(plain.active, ActiveDrawing::default());
        round_trip_app(AppMessage::Notices {
            tab: "1".into(),
            notices: vec![Notice {
                id: "export".into(),
                text: "Exporting the film".into(),
                detail: "Frame 120 of 480".into(),
                progress: Some(0.25),
                state: NoticeState::Working,
                actions: vec![NoticeAction { label: "Cancel".into(), action: Action::new("cancel_export") }],
                close: None,
            }],
            corner: NoticeCorner::BottomRight,
        });
        round_trip_host(HostMessage::TimelineGesture {
            tab: "1".into(),
            gesture: TimelineGesture::Move {
                picks: vec![TimelinePick { row: "v1".into(), item: Some("c1".into()), frame: None }],
                frames: 8,
                row: Some("v2".into()),
                push: true,
            },
        });
        round_trip_host(HostMessage::TimelineGesture {
            tab: "1".into(),
            gesture: TimelineGesture::Resize { pick: TimelinePick { row: "v1".into(), item: Some("c1".into()), frame: None }, edge: Edge::End, frames: -4 },
        });
        round_trip_host(HostMessage::Seek { tab: "1".into(), frame: 30, live: true });
        round_trip_host(HostMessage::Shown { tab: "1".into(), revision: 41, at: 1_793_146_000_123 });
        round_trip_host(HostMessage::Camera { tab: "1".into(), origin: [0.0, 0.0], zoom: 1.0, rotation: 15.0, flip: true });
        let Ok(HostMessage::Camera { rotation, flip, .. }) = parse_host_message(r#"{"type":"camera","tab":"1","origin":[0,0],"zoom":1}"#) else {
            panic!("a camera without rotation did not read");
        };
        assert_eq!((rotation, flip), (0.0, false));
        let paragraph = Row { prop: serde_json::json!("notes"), label: "Action".into(), kind: RowKind::Paragraph { lines: 4 }, value: PropValue::Text("She turns.".into()) };
        let text: Row = serde_json::from_str(&serde_json::to_string(&paragraph).unwrap()).unwrap();
        assert_eq!(text, paragraph);
    }

    /// Every cell message round-trips, so a field cannot be dropped quietly.
    #[test]
    fn cell_messages_round_trip() {
        round_trip_app(AppMessage::RunCell {
            tab: "recipe".into(),
            cell: "c1".into(),
            content: None,
            at: None,
        });
        round_trip_app(AppMessage::StopCell {
            tab: "recipe".into(),
            cell: "c1".into(),
        });
        round_trip_app(AppMessage::Edits { media_types: vec!["image/png".into(), "image/jpeg".into()] });
        round_trip_app(AppMessage::Previews { media_types: vec!["video/mp4".into(), "audio/wav".into()] });
        round_trip_host(HostMessage::RasterText { tab: "1".into(), input: TextInput::Insert { text: "Hi".into() } });
        round_trip_host(HostMessage::RasterText { tab: "1".into(), input: TextInput::Key { key: TextKey::Left, shift: true, word: false } });
        round_trip_host(HostMessage::RasterText { tab: "1".into(), input: TextInput::Place { at: [1.0, 2.0], extend: true } });
        round_trip_app(AppMessage::Clipboard { text: "Hi".into() });
        round_trip_host(HostMessage::OpenAsNew {
            path: "/p/images/a.png".into(),
            name: "A girl on a beach".into(),
            from: Some(OpenedFrom { cell: "c1".into(), image: "images/a.png".into(), session: Some("s1".into()), recipe: None }),
        });
        round_trip_app(AppMessage::Claimed {
            id: "claim-1".into(),
            yours: true,
        });
        round_trip_host(HostMessage::EditCell {
            tab: "recipe".into(),
            cell: "c1".into(),
            input: vec![CellPart::Text { text: "A lighthouse.".into() }],
            settings: None,
            endpoint: None,
            model: None,
        });
        round_trip_host(HostMessage::SelectCell {
            tab: "recipe".into(),
            cell: "c1".into(),
        });
        round_trip_host(HostMessage::Claim {
            id: "claim-1".into(),
            path: "/tmp/recipe.smx".into(),
        });
    }

    /// Every declaration and message of the Prompt page and its rounds
    /// round-trips, so a field cannot be dropped quietly.
    #[test]
    fn prompt_page_and_rounds_round_trip() {
        let cell = ItemRef { path: "work/Keeper.ipx".into(), item: Some("c1".into()) };
        let mut step = Cell::text("c1", "");
        step.input = Vec::new();
        step.step = Some(StepRef { chain: "keeper".into(), step: "3".into() });
        let mut draft = Cell::text("c2", "The keeper at the door.");
        draft.kind = IMAGE_KIND.into();
        draft.input.push(CellPart::Path { path: "library/door.png".into(), media_type: "image/png".into(), role: Some("Start frame, the keeper".into()), field: Some("image_url".into()) });
        draft.input.push(CellPart::Item { item: cell.clone(), media_type: "image/png".into(), part: None, role: Some("Reference".into()), field: None });
        round_trip_app(AppMessage::Cells { tab: "1".into(), cells: vec![step.clone(), draft], selected: None });
        round_trip_app(AppMessage::RunCell { tab: String::new(), cell: "c1".into(), content: Some(step.clone()), at: Some(cell.clone()) });
        let page = Properties {
            open: true,
            toggle: Action::new("toggle"),
            tip: "Properties".into(),
            finish: Action::new("finish"),
            back: None,
            layers: None,
            sections: Vec::new(),
            pages: vec![PanelPage { label: "Prompt".into(), active: true, enabled: true, action: None }],
            cell: Some(PanelCell {
                cell: "c1".into(),
                hint: "Describe the image…".into(),
                roles: vec![
                    ReferenceRole { label: "Reference".into(), field: None, slot: false },
                    ReferenceRole { label: "Start frame".into(), field: Some("image_url".into()), slot: true },
                ],
                reference_types: vec!["image/png".into(), "video/mp4".into()],
                reference_menu: vec![MenuEntry { tip: None, label: "Open".into(), icon: None, enabled: true, divider: false, action: Some(Action::new("open_reference")), submenu: Vec::new(), rename: false }],
                settings: vec![
                    CellSetting { key: "seconds".into(), label: "Duration".into(), kind: RowKind::Number { min: 1.0, max: 10.0, percent: false, places: 1, centered: false } },
                    CellSetting { key: "size".into(), label: "Size".into(), kind: RowKind::Choice { options: vec!["1024".into()], segmented: true, preview: ChoicePreview::Label } },
                    CellSetting { key: "seed".into(), label: "Seed".into(), kind: RowKind::Field { min: 0.0, max: 4_294_967_295.0, places: 0 } },
                ],
                menu: Vec::new(),
            }),
        };
        round_trip_app(AppMessage::Properties(page));
        let Ok(AppMessage::Properties(plain)) = parse_app_message(r#"{"type":"properties","open":true,"toggle":{"id":"t"},"tip":"","finish":{"id":"f"},"sections":[]}"#) else {
            panic!("a panel without a cell did not read");
        };
        assert_eq!(plain.cell, None);
        // A field with no places given reads as whole numbers.
        let field: RowKind = serde_json::from_str(r#"{"kind":"field","min":0,"max":8}"#).expect("a field row did not read");
        assert_eq!(field, RowKind::Field { min: 0.0, max: 8.0, places: 0 });
        round_trip_host(HostMessage::EditCell {
            tab: "1".into(),
            cell: "c2".into(),
            input: vec![CellPart::Text { text: "A darker keeper.".into() }],
            settings: Some(serde_json::json!({"seconds": 8})),
            endpoint: Some("fal".into()),
            model: Some("stand-in/video".into()),
        });
        round_trip_host(HostMessage::Project { folder: "/p".into() });
        // An older host's flag, which told two kinds of project apart, is
        // read and ignored.
        assert_eq!(parse_host_message(r#"{"type":"project","folder":"/p","skills":true}"#).unwrap(), HostMessage::Project { folder: "/p".into() });
        let sent = SentReference { path: "library/door.png".into(), role: Some("Start frame, the keeper".into()) };
        round_trip_host(HostMessage::Takes {
            cell: cell.clone(),
            rounds: vec![
                Round {
                    request: "r-14".into(),
                    number: 14,
                    model: "openai/gpt-image-2.5".into(),
                    model_name: "GPT Image 2.5".into(),
                    prompt: "The keeper at the door.".into(),
                    references: vec![sent.clone()],
                    left_out: vec![SentReference { path: "library/hat.png".into(), role: None }],
                    state: RoundState::Done,
                    started: Some(1_793_146_000),
                    count: None,
                    takes: vec![
                        TakeFile {
                            path: "library/keeper-14-1.png".into(),
                            media_type: "image/png".into(),
                            canon: true,
                            iterations: vec![
                                Iteration { file: "library/keeper-14-1-edit.png".into(), published: Some(1_793_146_600), fix: false },
                                Iteration { file: "library/keeper-14-1-fix.png".into(), published: Some(1_793_150_000), fix: true },
                            ],
                            outlined: true,
                            unverified: false,
                            artifact: Some("the keeper: portrait".into()),
                        },
                        TakeFile { path: "library/keeper-14-2.png".into(), media_type: "image/png".into(), unverified: true, ..Default::default() },
                    ],
                    error: None,
                    report: Some("requests/r-14.md".into()),
                    artifact: Some("the keeper: portrait".into()),
                },
                Round {
                    request: "r-15".into(),
                    number: 15,
                    model: "openai/gpt-image-2.5".into(),
                    model_name: String::new(),
                    prompt: String::new(),
                    references: Vec::new(),
                    left_out: Vec::new(),
                    state: RoundState::Running,
                    started: None,
                    count: Some(4),
                    takes: Vec::new(),
                    error: None,
                    report: None,
                    artifact: None,
                },
            ],
        });
        for state in [RoundState::Pending, RoundState::Failed, RoundState::Cancelled] {
            let text = serde_json::to_string(&state).unwrap();
            assert_eq!(serde_json::from_str::<RoundState>(&text).unwrap(), state);
        }
        round_trip_host(HostMessage::Preview { id: "v1".into(), path: "library/beat.wav".into(), media_type: "audio/wav".into() });
        round_trip_app(AppMessage::Previewed {
            id: "v1".into(),
            thumbnail: Some(Thumbnail { path: "/run/w.rgba".into(), width: 120, height: 40, revision: 1 }),
            badge: "8.0 s".into(),
            length: Some(8.0),
            cues: vec![Cue { at: 3.25, label: "Door".into(), colour: None }],
            error: None,
        });
        round_trip_app(AppMessage::Previewed { id: "v2".into(), thumbnail: None, badge: String::new(), length: None, cues: Vec::new(), error: Some("This file could not be read.".into()) });
        round_trip_app(AppMessage::AskAssistant { text: "Use this take.".into(), items: vec![cell] });
        round_trip_app(AppMessage::Notices { tab: "1".into(), notices: Vec::new(), corner: NoticeCorner::BottomLeft });
        let Ok(AppMessage::Notices { corner, .. }) = parse_app_message(r#"{"type":"notices","tab":"1","notices":[]}"#) else {
            panic!("notices without a corner did not read");
        };
        assert_eq!(corner, NoticeCorner::BottomRight);
        // The existing dialog question keeps its own type.
        let line = encode_app_message(&AppMessage::AskAssistant { text: "x".into(), items: Vec::new() });
        assert!(line.contains("\"type\":\"ask_assistant\""), "{line}");
    }

    /// Catches a second copy of a step: a cell with a step that also
    /// carries a prompt, versions, a result, settings, an endpoint, or a
    /// model is refused, in `cells` and in `run_cell`.
    #[test]
    fn a_cell_with_a_step_and_a_copy_of_it_is_refused() {
        let step = r#""step":{"chain":"keeper","step":"3"}"#;
        let bare = format!(r#"{{"type":"cells","tab":"1","cells":[{{"id":"c1","kind":"image","state":"idle",{step}}}]}}"#);
        assert!(parse_app_message(&bare).is_ok(), "a bare step was refused");
        for copy in [
            r#""input":[{"text":"A copy."}]"#,
            r#""output":[{"path":"a.png","media_type":"image/png"}]"#,
            r#""versions":[{"id":"v","state":"done"}]"#,
            r#""settings":{"seed":1}"#,
            r#""endpoint":"fal""#,
            r#""model":"stand-in/image""#,
        ] {
            let cells = format!(r#"{{"type":"cells","tab":"1","cells":[{{"id":"c1","kind":"image","state":"idle",{step},{copy}}}]}}"#);
            assert!(parse_app_message(&cells).is_err(), "a step with {copy} was read");
            let run = format!(r#"{{"type":"run_cell","tab":"","cell":"c1","content":{{"id":"c1","kind":"image","state":"idle",{step},{copy}}}}}"#);
            assert!(parse_app_message(&run).is_err(), "a run of a step with {copy} was read");
        }
        // A draft carries its own prompt and settings.
        let draft = r#"{"type":"cells","tab":"1","cells":[{"id":"c2","kind":"image","state":"idle","input":[{"text":"A draft."}],"settings":{"seed":1},"model":"stand-in/image"}]}"#;
        assert!(parse_app_message(draft).is_ok());
    }

    /// `project` and `kept`, including a failed `keep`, survive a round trip.
    #[test]
    fn project_and_kept_round_trip() {
        round_trip_host(HostMessage::Project {
            folder: "/home/someone/Inpainter/Lighthouse".into(),
        });
        round_trip_app(AppMessage::Kept {
            tab: "1".into(),
            path: Some("/home/someone/Inpainter/Lighthouse/Untitled 1.smx".into()),
            error: None,
        });
        round_trip_app(AppMessage::Kept {
            tab: "1".into(),
            path: None,
            error: None,
        });
        round_trip_app(AppMessage::Kept {
            tab: "1".into(),
            path: Some("/home/someone/Inpainter/Lighthouse/Untitled 1.smx".into()),
            error: Some("This location is read-only.".into()),
        });
    }

    /// The 3D view's messages, each camera and way of showing a render,
    /// survive a round trip, and a `view3d` with only its tab reads with
    /// every default: grey, the free camera, no render, orbit.
    #[test]
    fn view3d_messages_round_trip() {
        let reference = View3dReference {
            image: "/p/.spumcake/cache/far-end-wall.rgba".into(),
            width: 1664,
            height: 928,
            show: ReferenceShow::Beside,
            caption: Some(View3dCaption { view: "3D view".into(), reference: "Pre-vis render · 10 Nov".into() }),
        };
        round_trip_app(AppMessage::View3d {
            tab: "1".into(),
            scene: "prompts/resources/diner-scene.glb".into(),
            look: View3dLook::Coded,
            camera: CameraChoice::Named { name: "far-end-wall".into() },
            reference: Some(reference.clone()),
            time: 3.5,
            names: true,
            tool: View3dTool::Pan,
            transport: None,
            status: Some("far-end-wall · Scene from build-previs 4195103 · 105 objects".into()),
        });
        round_trip_app(AppMessage::View3d {
            tab: "1".into(),
            scene: "diner.glb".into(),
            look: View3dLook::Simple,
            camera: CameraChoice::Free { start: Some(CameraPose { position: [1.0, 2.0, 1.6], target: [6.0, 3.0, 1.0], fov: 70.0 }) },
            reference: Some(View3dReference { show: ReferenceShow::Over { opacity: 0.4 }, caption: None, ..reference }),
            time: 0.0,
            names: false,
            tool: View3dTool::Orbit,
            transport: Some(Transport {
                length: 8.0,
                fps: 24.0,
                time: 3.4,
                playing: true,
                clock: TransportClock::Host,
                cues: vec![Cue { at: 3.0, label: "door".into(), colour: Some([234, 88, 12]) }],
                rows: vec![TransportRow {
                    label: "Door".into(),
                    image: Thumbnail { path: "/run/door.rgba".into(), width: 600, height: 20, revision: 2 },
                }],
                play: Action::new("transport.play"),
                step: Action::new("transport.step"),
            }),
            status: None,
        });
        assert_eq!(
            parse_app_message(r#"{"type":"view3d","tab":"1"}"#).unwrap(),
            AppMessage::View3d {
                tab: "1".into(),
                scene: String::new(),
                look: View3dLook::Grey,
                camera: CameraChoice::Free { start: None },
                reference: None,
                time: 0.0,
                names: false,
                tool: View3dTool::Orbit,
                transport: None,
                status: None,
            }
        );
        let transport: Transport = serde_json::from_str(r#"{"length":8,"play":{"id":"p"},"step":{"id":"s"}}"#).unwrap();
        assert_eq!((transport.fps, transport.clock, transport.playing), (24.0, TransportClock::Host, false));
        let cue: Cue = serde_json::from_str(r#"{"at":3}"#).unwrap();
        assert_eq!(cue.colour, None);
        round_trip_host(HostMessage::TransportTime { tab: "1".into(), time: 3.375 });
        let over: View3dReference = serde_json::from_str(r#"{"image":"r.rgba","width":2,"height":1,"show":{"kind":"over"}}"#).unwrap();
        assert_eq!(over.show, ReferenceShow::Over { opacity: 0.5 });
        round_trip_app(AppMessage::Contents { tab: "1".into(), kind: ContentsKind::View3d });
        round_trip_host(HostMessage::View3dCamera { tab: "1".into(), position: [1.0, 2.0, 1.6], target: [6.0, 3.0, 1.0], fov: 70.0 });
        round_trip_host(HostMessage::View3dPicked { tab: "1".into(), object: "stool 3".into(), label: "stools".into() });
        round_trip_host(HostMessage::View3dPicked { tab: "1".into(), object: "north wall".into(), label: String::new() });
    }

    /// A report asked for, a resource to file, and a draft that became a
    /// step survive a round trip.
    #[test]
    fn report_resource_and_step_messages_round_trip() {
        round_trip_app(AppMessage::OpenReport { request: "2026-11-16T10-00-00Z-a1b2".into() });
        round_trip_app(AppMessage::FileResource {
            tab: "1".into(),
            path: "library/layers/door-glow.png".into(),
            from: vec!["work/door.ipx".into(), "library/2026-11-14_19-02-door-take.png".into()],
            id: None,
        });
        round_trip_host(HostMessage::CellBecameStep {
            tab: "1".into(),
            cell: "c1".into(),
            step: StepRef { chain: "door".into(), step: "glow".into() },
            artifact: None,
        });
        round_trip_host(HostMessage::CellBecameStep {
            tab: "1".into(),
            cell: "c1".into(),
            step: StepRef { chain: "door".into(), step: "glow".into() },
            artifact: Some("the door: glow".into()),
        });
        let Ok(HostMessage::CellBecameStep { artifact, .. }) =
            parse_host_message(r#"{"type":"cell_became_step","tab":"1","cell":"c1","step":{"chain":"door","step":"glow"}}"#)
        else {
            panic!("a step without an artifact did not read");
        };
        assert_eq!(artifact, None);
    }

    /// Publishing, a canon artifact's history, and a revert survive a round
    /// trip, a refusal included, and each reads with only its tab.
    #[test]
    fn publish_history_and_revert_messages_round_trip() {
        round_trip_app(AppMessage::Publish {
            tab: "1".into(),
            artifact: "the door: glow".into(),
            source: "library/layers/door-glow.png".into(),
            from: vec!["work/door.ipx".into(), "library/2026-11-14_19-02-door-take.png".into()],
            with: vec!["the door: layout".into()],
        });
        round_trip_app(AppMessage::CanonHistory { tab: "1".into(), artifact: "the door: glow".into() });
        round_trip_app(AppMessage::Revert {
            tab: "1".into(),
            artifact: "the door: glow".into(),
            file: "library/2026-11-12_10-40-door-glow.png".into(),
        });
        round_trip_host(HostMessage::Published {
            tab: "1".into(),
            artifact: "the door: glow".into(),
            file: "library/layers/door-glow.png".into(),
            version: Some(4),
            error: None,
        });
        let keeper = ItemRef { path: "work/Keeper.ipx".into(), item: Some("c1".into()) };
        round_trip_app(AppMessage::UseTake { tab: "1".into(), cell: keeper.clone(), path: "library/keeper-14-2.png".into() });
        round_trip_app(AppMessage::SaveIteration {
            tab: "1".into(),
            cell: keeper.clone(),
            path: "library/keeper-14-2.png".into(),
            source: "work/keeper-14-2-edit.png".into(),
        });
        round_trip_app(AppMessage::IgnoreTake { tab: "1".into(), cell: keeper, path: "library/keeper-14-2.png".into() });
        round_trip_host(HostMessage::TakeUsed {
            tab: "1".into(),
            path: "library/keeper-14-2.png".into(),
            artifact: Some("the keeper: model sheet, 2".into()),
            error: None,
        });
        round_trip_host(HostMessage::IterationSaved {
            tab: "1".into(),
            path: "library/keeper-14-2.png".into(),
            file: None,
            error: Some("Cancelled: two cells use it.".into()),
        });
        round_trip_host(HostMessage::TakeIgnored { tab: "1".into(), path: "library/keeper-14-2.png".into(), error: None });
        round_trip_host(HostMessage::Published {
            tab: "1".into(),
            artifact: "the door: glow".into(),
            file: String::new(),
            version: None,
            error: Some("The door has no element called that.".into()),
        });
        round_trip_host(HostMessage::History {
            tab: "1".into(),
            artifact: "the door: glow".into(),
            versions: vec![
                CanonVersion {
                    file: "library/layers/door-glow.png".into(),
                    published: 1_794_823_200,
                    note: "Warmer glow.".into(),
                    canon: true,
                    request: Some("2026-11-16T09-58-00Z-a1b2".into()),
                },
                CanonVersion {
                    file: "library/2026-11-12_10-40-door-glow.png".into(),
                    published: 1_794_480_000,
                    note: String::new(),
                    canon: false,
                    request: None,
                },
            ],
        });
        assert_eq!(
            parse_app_message(r#"{"type":"publish","tab":"1"}"#).unwrap(),
            AppMessage::Publish { tab: "1".into(), artifact: String::new(), source: String::new(), from: Vec::new(), with: Vec::new() }
        );
        assert_eq!(
            parse_app_message(r#"{"type":"canon_history","tab":"1"}"#).unwrap(),
            AppMessage::CanonHistory { tab: "1".into(), artifact: String::new() }
        );
        assert_eq!(
            parse_app_message(r#"{"type":"revert","tab":"1"}"#).unwrap(),
            AppMessage::Revert { tab: "1".into(), artifact: String::new(), file: String::new() }
        );
        assert_eq!(
            parse_host_message(r#"{"type":"published","tab":"1"}"#).unwrap(),
            HostMessage::Published { tab: "1".into(), artifact: String::new(), file: String::new(), version: None, error: None }
        );
        assert_eq!(
            parse_host_message(r#"{"type":"history","tab":"1","versions":[{}]}"#).unwrap(),
            HostMessage::History {
                tab: "1".into(),
                artifact: String::new(),
                versions: vec![CanonVersion { file: String::new(), published: 0, note: String::new(), canon: false, request: None }],
            }
        );
    }

    /// Reading canon, a file filed under an id, a step edited, and a step
    /// run again survive a round trip, failures included, and each reads
    /// with only its id and what it must name.
    #[test]
    fn canon_reads_filing_and_step_messages_round_trip() {
        let animatic = StepRef { chain: "Last order".into(), step: "the animatic".into() };
        round_trip_app(AppMessage::ReadCanon { id: "r1".into(), query: "SELECT json_object('script', script) FROM step WHERE skill = 'build-animatic'".into() });
        round_trip_app(AppMessage::FileResource {
            tab: "1".into(),
            path: "work/assembly.json".into(),
            from: vec!["work/last-order.smx".into()],
            id: Some("f1".into()),
        });
        round_trip_app(AppMessage::EditStep {
            id: "e1".into(),
            tab: "1".into(),
            step: animatic.clone(),
            script: Some("python3 assemble.py prompts/resources/2026-11-17_10-00-animatic-assembly.json".into()),
            refs: Some(r#"[{"artifact":"shot 1: keyframe","role":"frame, 0.0 to 3.0 s"}]"#.into()),
            template: None,
            order: None,
            skill: None,
            artifact: None,
            endpoint: None,
            runs_as: None,
        });
        round_trip_app(AppMessage::EditStep {
            id: "e2".into(),
            tab: "1".into(),
            step: StepRef { chain: "the animatic".into(), step: "animatic".into() },
            script: Some("python3 assemble.py a.json".into()),
            refs: Some("[]".into()),
            template: Some("The keeper at the counter, wiping a glass.".into()),
            order: Some(1),
            skill: Some("build-animatic".into()),
            artifact: Some("The Last Signal: animatic".into()),
            endpoint: Some(r#"{"kind": "script", "outputs": [".build/animatic.mp4"]}"#.into()),
            runs_as: Some(RunsAs { endpoint: "openrouter".into(), model: Some("openai/gpt-image-2.5-sunburst".into()), settings: None, kind: IMAGE_KIND.into() }),
        });
        round_trip_app(AppMessage::EditElement { id: "c1".into(), tab: "1".into(), name: "The Last Signal".into(), kind: "film".into() });
        round_trip_app(AppMessage::EditChain { id: "c2".into(), tab: "1".into(), chain: "the animatic".into(), order: 7 });
        round_trip_host(HostMessage::CanonEdited { id: "c1".into(), error: None });
        round_trip_app(AppMessage::ReadTouches { id: "t1".into(), artifact: Some("the keeper: model sheet".into()) });
        round_trip_app(AppMessage::KeepCanon { id: "k1".into(), tab: "1".into(), artifacts: vec!["the diner: plate".into()], reason: "The change is to the door only.".into() });
        round_trip_host(HostMessage::TouchesRead { id: "t1".into(), touches: serde_json::json!({"out_of_date": []}), error: None });
        round_trip_app(AppMessage::RunStep { id: "s1".into(), tab: "1".into(), step: animatic.clone() });
        round_trip_app(AppMessage::RunSkillScript {
            id: "w1".into(),
            skill: "build-animatic".into(),
            script: "write-assembly.py".into(),
            args: vec!["--length".into(), "8.0".into(), "--json".into()],
        });
        round_trip_host(HostMessage::SkillScriptRan { id: "w1".into(), output: r#"{"path": "prompts/resources/a.json"}"#.into(), error: None });
        round_trip_app(AppMessage::OpenIn { path: "work/start-frame.png".into(), media_type: "image/png".into() });
        round_trip_app(AppMessage::Deliver {
            tab: "1".into(),
            artifact: "Last order: final shot".into(),
            file: "library/2026-11-15_08-20-final-shot-mix.mp4".into(),
            uses: "Take 3 · 60 fps · 4K, with Voice, Bed and Door".into(),
            size: "3840 × 2160".into(),
            frame_rate: "60 fps".into(),
            format: "H.264 with AAC sound".into(),
        });
        round_trip_host(HostMessage::Delivered { tab: "1".into(), file: "output/2026-11-15_08-25-002-last-order.mp4".into(), error: None });
        round_trip_host(HostMessage::Delivered { tab: "1".into(), file: String::new(), error: Some("Its inputs aren't canon.".into()) });
        assert_eq!(
            parse_app_message(r#"{"type":"deliver","tab":"1"}"#).unwrap(),
            AppMessage::Deliver {
                tab: "1".into(),
                artifact: String::new(),
                file: String::new(),
                uses: String::new(),
                size: String::new(),
                frame_rate: String::new(),
                format: String::new(),
            }
        );
        round_trip_host(HostMessage::CanonRows { id: "r1".into(), rows: vec![serde_json::json!({"script": "python3 assemble.py"}), serde_json::json!(["8.0"])], error: None });
        round_trip_host(HostMessage::CanonRows { id: "r1".into(), rows: Vec::new(), error: Some("refused: --read-only, and this query writes".into()) });
        round_trip_host(HostMessage::Filed { id: "f1".into(), file: "prompts/resources/2026-11-17_10-00-assembly.json".into(), error: None });
        round_trip_host(HostMessage::StepEdited { id: "e1".into(), error: Some("Not run.".into()) });
        round_trip_host(HostMessage::StepRan { id: "s1".into(), take: Some("library/2026-11-17_10-01-animatic.mp4".into()), error: None });
        assert_eq!(
            parse_app_message(r#"{"type":"file_resource","tab":"1"}"#).unwrap(),
            AppMessage::FileResource { tab: "1".into(), path: String::new(), from: Vec::new(), id: None }
        );
        assert_eq!(parse_app_message(r#"{"type":"read_canon","id":"r1"}"#).unwrap(), AppMessage::ReadCanon { id: "r1".into(), query: String::new() });
        assert_eq!(
            parse_app_message(r#"{"type":"edit_step","id":"e1","tab":"1","step":{"chain":"Last order","step":"the animatic"}}"#).unwrap(),
            AppMessage::EditStep { id: "e1".into(), tab: "1".into(), step: animatic, script: None, refs: None, template: None, order: None, skill: None, artifact: None, endpoint: None, runs_as: None }
        );
        let off: MenuEntry = serde_json::from_str(r#"{"label":"The animatic's frame at the playhead","enabled":false,"tip":"Add the shot's animatic as a Motion reference first."}"#).unwrap();
        assert_eq!(off.tip.as_deref(), Some("Add the shot's animatic as a Motion reference first."));
        assert_eq!(serde_json::from_str::<MenuEntry>(&serde_json::to_string(&off).unwrap()).unwrap(), off);
        assert_eq!(serde_json::from_str::<MenuEntry>(r#"{"label":"Open"}"#).unwrap().tip, None);
        assert_eq!(
            parse_app_message(r#"{"type":"open_in","path":"a.png"}"#).unwrap(),
            AppMessage::OpenIn { path: "a.png".into(), media_type: String::new() }
        );
        assert_eq!(parse_host_message(r#"{"type":"filed","id":"f1"}"#).unwrap(), HostMessage::Filed { id: "f1".into(), file: String::new(), error: None });
        assert_eq!(parse_host_message(r#"{"type":"step_ran","id":"s1"}"#).unwrap(), HostMessage::StepRan { id: "s1".into(), take: None, error: None });
    }
}
