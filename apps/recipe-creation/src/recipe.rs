//! A recipe: the cells, which one is active, every cell's runs, the file,
//! and the undo.
//!
//! The host draws the cells and runs them. This process only keeps them.
//! A run is kept for good: the runs live apart from the undo history, so no
//! undo or redo ever adds or removes one, as the owner set on 2026-10-28.
//!
//! Inside a project, which the host names with `project`, every recipe is
//! written into the project's folder by itself, a second after it changes,
//! and before its tab closes, a `keep` is answered, or the host quits. Save
//! and Save As are not offered there, and nothing asks to save.

use protocol::{
    Action, AppMessage, Ask, AskButton, Cell, CellPart, CellState, CellVersion, Chord,
    ContentsKind, FileFilter, FileKind, HostMessage, IMAGE_KIND, Keys, MARKDOWN_KIND, MenuEntry, TEXT_KIND,
    TabEntry, Tabs, ToolItem, Toolbar,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How long a change waits before it is written, so a burst of edits is
/// written once.
mod assist;
mod brief;

const WRITE_AFTER: Duration = Duration::from_secs(1);
/// How long a failed write waits before it is tried again by itself.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// The file format's version, which 0.13 also wrote.
const VERSION: u32 = 2;
/// The word a new recipe is named with, as the conventions guide sets it.
const WORD: &str = "Recipe";

#[derive(Clone)]
struct Snap {
    cells: Vec<Cell>,
    selected: Option<String>,
}

struct Recipe {
    id: String,
    label: String,
    path: Option<PathBuf>,
    cells: Vec<Cell>,
    selected: Option<String>,
    /// Every run of every cell, by cell id, including cells since deleted,
    /// so undoing a delete brings a cell back with all its runs.
    runs: HashMap<String, Vec<CellVersion>>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    dirty: bool,
    /// Inside a project: when its change was first seen unwritten, and its
    /// last failed write, why and when.
    unwritten_since: Option<Instant>,
    write_failed: Option<(String, Instant)>,
    /// A chain of the project's living pipeline opened as this recipe: its
    /// cells are the chain's steps, read from `canon.sql` each time it
    /// opens, and it is never written to a file of its own.
    chain: Option<String>,
    /// A chain's steps as last read, which give a new cell its place.
    steps: Vec<protocol::canon::Step>,
    /// A new recipe's chain not recorded yet: the order it takes once its
    /// first step is recorded.
    unrecorded: Option<u32>,
    /// The project's brief, its cells its pages, each written back to its
    /// page and never to a file of the recipe's own.
    brief: bool,
}

/// A canon read waiting for its answer.
enum Asked {
    Chains,
    /// The film a new step's artifact is named for.
    Film,
    /// Which artifact each file is, for a brought cell's references.
    Artifacts,
    /// The steps of the chain an ordinary recipe is becoming, by its tab.
    Adopt(String),
    /// A chain's steps, and whether `open` asked for it, so a chain that is
    /// gone answers as a missing file does.
    Steps(String, bool),
}

/// A step asked for in a chain's recipe, before it is recorded: a new cell,
/// or a cell brought in, whose files in `work/` are filed first, since a
/// step never names `work/`.
struct NewStep {
    tab: String,
    chain: String,
    order: u32,
    name: String,
    artifact: String,
    template: Option<String>,
    /// Its references, in order.
    refs: Vec<Reference>,
    /// Where the brought cell ran, so the step runs there too.
    runs_as: Option<protocol::RunsAs>,
    /// Skills' own endpoint, for a step Studio's endpoints do not run.
    endpoint: Option<String>,
    /// What the cell made, the first put in use as the step's first asset
    /// once the step is recorded.
    takes: Vec<String>,
    /// Its files still being filed, by the `file_resource` id: each file as
    /// the cell named it.
    filing: HashMap<String, String>,
    /// What the cell made has been sent to be filed, after its references.
    takes_filed: bool,
    /// A draft cell of an ordinary recipe that becomes this step on its
    /// first run, and runs once it has.
    adopt: Option<String>,
    /// For a step whose chain is not recorded yet, the chain's order: the
    /// chain is recorded only once the step is, so a step refused leaves no
    /// empty chain behind, since Skills removes none.
    new_chain: Option<u32>,
}

/// A new step's reference: its file, and the canon artifact whose current
/// file it is, which the step names instead, as steps name canon, so a
/// change to that artifact outlines what was made from it.
struct Reference {
    file: String,
    artifact: Option<String>,
    role: Option<String>,
    field: Option<String>,
}

/// An ordinary recipe of a project becoming its chain's recipe.
struct Adoption {
    chain: String,
    /// The chain's steps, as read before and made since.
    steps: Vec<protocol::canon::Step>,
    /// Whether the chain is recorded; when not, `order` is the one it takes
    /// once its first step is.
    recorded: bool,
    order: u32,
    /// The cell whose run began it, which runs once it is done.
    run: String,
}

/// The chain a recipe's cells all became steps of, when every cell with
/// something in it is a step of that one chain.
fn adopted_chain(cells: &[Cell]) -> Option<String> {
    let mut chain: Option<&str> = None;
    for cell in cells.iter().filter(|cell| cell.step.is_some() || !blank(cell)) {
        let of = cell.step.as_ref()?.chain.as_str();
        if chain.is_some_and(|known| known != of) {
            return None;
        }
        chain = Some(of);
    }
    chain.map(str::to_string)
}

/// A cell with nothing in it to make a step of.
fn blank(cell: &Cell) -> bool {
    cell.prompt().trim().is_empty() && cell.output.is_empty() && !cell.input.iter().any(|part| matches!(part, CellPart::Path { .. }))
}

/// What a save during quit is waiting on.
struct Saving {
    recipe: usize,
    /// The quit continues after the write.
    then_quit: bool,
}

pub struct Session {
    recipes: Vec<Recipe>,
    active: usize,
    next: u64,
    ask: Option<Ask>,
    /// Recipe indices still to ask about, after the one `ask` names.
    quit_rest: Vec<usize>,
    quitting: bool,
    /// Blocks' filings asked of the host and not yet answered, each its
    /// answer's key, so a quit waits until each is filed.
    block_waits: Vec<String>,
    /// A quit came while blocks were being filed: it is ready once they are.
    quit_after_blocks: bool,
    /// A close of one recipe is asking, rather than the window's quit.
    closing: bool,
    saving: Option<Saving>,
    /// The file request's id, when one is open.
    file_id: Option<String>,
    next_file: u64,
    /// The kind + adds, which the toolbar's dropdown shows.
    adding: String,
    /// The cell cut or copied last, with its runs.
    clipboard: Option<Cell>,
    /// The project's folder, when the host runs this inside a project.
    project: Option<PathBuf>,
    /// The project's chains, as last read, for Open chain.
    chains: Vec<protocol::canon::Chain>,
    /// Canon reads asked of the host, by their id.
    asked: HashMap<String, Asked>,
    next_read: u64,
    /// The project's film, as last read, or none.
    film: Option<String>,
    /// The artifact whose current file each file is, as last read.
    artifact_files: std::collections::BTreeMap<String, String>,
    /// Chains recorded once their first step was, by their `edit_chain` id:
    /// the step, which goes on once both are.
    adopting: HashMap<String, NewStep>,
    /// Ordinary recipes of a project becoming their chains', by tab.
    adoptions: HashMap<String, Adoption>,
    /// The step to run once its chain's recipe shows it: the chain and the
    /// step, for the cell whose run began an adoption.
    run_after: Option<(String, String)>,
    /// New steps in a chain's recipe not yet recorded, by their `edit_step`
    /// id, and the files of theirs being filed, by the `file_resource` id.
    new_steps: HashMap<String, NewStep>,
    filing: HashMap<String, String>,
    /// New blocks' first words being filed, by the `file_resource` id: the
    /// tab and the block, whose step they are put in use as once filed.
    block_filings: HashMap<String, (String, protocol::ItemRef)>,
    /// Each block's text last sent to be filed, so the same words are never
    /// filed twice, as by Run before the runner answers.
    block_sent: HashMap<String, String>,
    /// The assistant's tool calls waiting on the host, each with what it
    /// waits for.
    waiting: Vec<(String, assist::Await)>,
    next_edit: u64,
    /// The cell a chain's next read shows as active, such as a new step's.
    select_next: Option<String>,
    /// What a brought cell made, put in use once the chain's next read
    /// shows its cell, since the host finds a cell's step among the cells
    /// declared: the chain, the cell, and the file.
    uses: Vec<(String, String, String)>,
    /// The living pipeline's canon.sql and when it last changed, as last
    /// seen, so a change made elsewhere, such as in Claude Code, is read.
    canon_seen: Option<(PathBuf, SystemTime)>,
    /// The brief's pages as last read, while it is open.
    brief_seen: Option<brief::Stamp>,
    /// The Audio cells' player.
    audio: crate::audio::Audio,
}

#[derive(Serialize, Deserialize)]
struct RecipeFile {
    version: u32,
    cells: Vec<Cell>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected: Option<String>,
}

/// A recipe as read from its file: its cells and its active cell.
pub struct Read {
    pub cells: Vec<Cell>,
    pub selected: Option<String>,
}

impl Session {
    /// The recipe a person gets on launch: one empty recipe, already declared.
    pub fn launch() -> Self {
        let mut session = Self::empty();
        session.push_recipe(None);
        session
    }

    /// Started with `--restore`: no recipe until the host sends `open`.
    pub fn restored() -> Self {
        Self::empty()
    }

    fn empty() -> Self {
        Self {
            recipes: Vec::new(),
            active: 0,
            next: 1,
            ask: None,
            quit_rest: Vec::new(),
            quitting: false,
            block_waits: Vec::new(),
            quit_after_blocks: false,
            closing: false,
            saving: None,
            file_id: None,
            next_file: 1,
            adding: String::from(TEXT_KIND),
            clipboard: None,
            project: None,
            chains: Vec::new(),
            asked: HashMap::new(),
            next_read: 1,
            film: None,
            artifact_files: std::collections::BTreeMap::new(),
            adopting: HashMap::new(),
            adoptions: HashMap::new(),
            run_after: None,
            new_steps: HashMap::new(),
            filing: HashMap::new(),
            block_filings: HashMap::new(),
            block_sent: HashMap::new(),
            waiting: Vec::new(),
            next_edit: 1,
            select_next: None,
            uses: Vec::new(),
            canon_seen: None,
            brief_seen: None,
            audio: crate::audio::Audio::default(),
        }
    }

    pub fn greeting(&self) -> Vec<AppMessage> {
        let mut messages = vec![AppMessage::Hello {
            protocol: protocol::PROTOCOL_VERSION,
        }];
        if let Some(recipe) = self.recipes.first() {
            messages.push(AppMessage::Tab {
                id: recipe.id.clone(),
                label: recipe.label.clone(),
            });
            messages.push(AppMessage::Contents {
                tab: recipe.id.clone(),
                kind: ContentsKind::Cells,
            });
        }
        messages.push(AppMessage::Tools { groups: assist::tool_groups() });
        messages.push(AppMessage::End);
        if let Some(recipe) = self.recipes.first() {
            // A new recipe's first cell, so the host draws it at once.
            messages.push(AppMessage::Cells {
                tab: recipe.id.clone(),
                cells: recipe.cells.clone(),
                selected: recipe.selected.clone(),
            });
            messages.extend(self.declared());
        }
        messages
    }

    /// One message from the host, and every reply.
    pub fn handle(&mut self, message: HostMessage) -> Vec<AppMessage> {
        // An answer a tool call waits for is read once its own work is done.
        let awaited = matches!(message, HostMessage::TouchesRead { .. } | HostMessage::IterationSaved { .. } | HostMessage::TakeUsed { .. } | HostMessage::TakeIgnored { .. }).then(|| message.clone());
        // A block's filing answered, whatever it says.
        let filed = match &message {
            HostMessage::IterationSaved { tab, path, .. } => Some(format!("save:{tab}:{path}")),
            HostMessage::TakeUsed { tab, path, .. } => Some(format!("use:{tab}:{path}")),
            HostMessage::Filed { id, .. } => Some(format!("file:{id}")),
            _ => None,
        };
        let mut out = self.handle_message(message);
        if let Some(message) = awaited {
            self.answered(&message, &mut out);
        }
        if let Some(key) = filed {
            self.block_waits.retain(|known| *known != key);
            if self.block_waits.is_empty() && self.quit_after_blocks {
                self.quit_after_blocks = false;
                self.note_quit(&mut out);
            }
        }
        out
    }

    fn handle_message(&mut self, message: HostMessage) -> Vec<AppMessage> {
        let mut out = Vec::new();
        match message {
            HostMessage::Shutdown => return Vec::new(),
            HostMessage::Ping => return vec![AppMessage::Pong],
            HostMessage::Quit => {
                if self.project.is_some() {
                    // Everything is written first, so the quit asks nothing.
                    for index in 0..self.recipes.len() {
                        let _ = self.write_into_project(index);
                    }
                }
                self.note_quit(&mut out)
            }
            HostMessage::Project { folder, .. } => {
                let folder = PathBuf::from(folder);
                self.project = Some(folder.canonicalize().unwrap_or(folder));
                // A recipe made before the project was named takes a name
                // free in its folder too.
                for index in 0..self.recipes.len() {
                    if self.recipes[index].path.is_none() {
                        let label = self.free_label(&self.recipes[index].label, Some(index));
                        self.recipes[index].label = label;
                    }
                }
                // The project's chains, each of which opens as a recipe.
                self.chains.clear();
                self.film = None;
                self.canon_seen = self.canon_stamp();
                self.read_canon(protocol::canon::CHAINS.to_string(), Asked::Chains, &mut out);
                self.read_canon(protocol::canon::FILMS.to_string(), Asked::Film, &mut out);
                self.read_canon(protocol::canon::ARTIFACT_FILES.to_string(), Asked::Artifacts, &mut out);
                out.extend(self.declared());
            }
            HostMessage::CanonRows { id, rows, error } => self.canon_rows(&id, &rows, error.as_deref(), &mut out),
            HostMessage::StepEdited { id, error } => self.step_edited(&id, error, &mut out),
            HostMessage::CanonEdited { id, error } => self.chain_recorded(&id, error, &mut out),
            HostMessage::Filed { id, file, error } => self.filed(&id, file, error, &mut out),
            HostMessage::TakeUsed { tab, error: Some(error), .. } | HostMessage::TakeIgnored { tab, error: Some(error), .. } if !error.is_empty() => {
                if let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) {
                    self.refuse(index, &error, &mut out);
                }
            }
            HostMessage::Command { id, arg, .. } if id == "cell_play" || id == "cell_step" || id == "cell_seek" => self.audio_command(&id, arg.as_ref(), &mut out),
            HostMessage::IterationSaved { tab, path, error, .. } => self.document_saved(&tab, &path, error, &mut out),
            HostMessage::Command { id, arg, .. } if id == "open_chain" => {
                if let Some(chain) = arg.as_ref().and_then(|arg| arg.get("value").or(Some(arg))).and_then(serde_json::Value::as_str) {
                    let query = protocol::canon::chain_steps(chain);
                    self.read_canon(query, Asked::Steps(chain.to_string(), false), &mut out);
                }
            }
            // A path outside the project opens nothing.
            HostMessage::Open { path } if path.as_deref().is_some_and(|path| !self.in_project(Path::new(path))) => {}
            HostMessage::Open { path } => self.open_path(path, &mut out),
            HostMessage::Command { id, tab, .. } => self.command(&id, tab.as_deref(), &mut out),
            HostMessage::Answer { button, .. } => {
                self.ask = None;
                self.answer(&button, &mut out);
            }
            HostMessage::FileResult { id, path } => self.file_result(&id, path, &mut out),
            HostMessage::EditCell { tab, cell, input, .. } => self.edit(&tab, &cell, input, &mut out),
            HostMessage::CellResult {
                tab,
                cell,
                input,
                endpoint,
                model,
                effort,
                state,
                output,
                error,
                settings,
                used,
                ..
            } => self.finish(&tab, &cell, Run { input, endpoint, model, effort, state, output, error, settings, used }, &mut out),
            HostMessage::InsertCell { tab, index, cell } => self.insert(&tab, index, cell, &mut out),
            HostMessage::SelectCell { tab, cell } => self.select(&tab, &cell, &mut out),
            HostMessage::SetVersion { tab, cell, index } => self.set_version(&tab, &cell, index, &mut out),
            HostMessage::MoveCell { tab, cell, to } => self.move_cell(&tab, &cell, to, &mut out),
            HostMessage::DeleteCell { tab, cell } => self.delete(&tab, &cell, &mut out),
            HostMessage::ShowSource { tab, cell } => self.show_source(&tab, &cell, &mut out),
            HostMessage::Claim { id, path } => out.push(AppMessage::Claimed {
                id,
                yours: claims(Path::new(&path)) && self.in_project(Path::new(&path)),
            }),
            // Items come with the lifecycle's recipe work.
            HostMessage::Render { id, .. } => out.push(protocol::no_items(id)),
            HostMessage::Provided { .. } | HostMessage::Stale { .. } | HostMessage::Picked { .. } | HostMessage::Takes { .. } => {}
            HostMessage::Preview { id, .. } => out.push(AppMessage::Previewed {
                id,
                thumbnail: None,
                badge: String::new(),
                length: None,
                cues: Vec::new(),
                error: Some("This workspace makes no previews.".into()),
            }),
            HostMessage::Invoke { call, tab, tool, input, .. } => out.extend(self.invoke(call, &tab, &tool, &input)),
            HostMessage::Keep { tab } => {
                let kept = match self.recipes.iter().position(|recipe| recipe.id == tab) {
                    Some(index) if self.project.is_some() => self.write_into_project(index),
                    Some(index) => Ok(self.recipes[index].path.clone()),
                    None => Ok(None),
                };
                out.extend(self.declared());
                out.push(match kept {
                    Ok(path) => AppMessage::Kept {
                        tab,
                        path: path.map(|path| path.display().to_string()),
                        error: None,
                    },
                    Err(error) => AppMessage::Kept { tab, path: None, error: Some(error) },
                });
            }
            _ => {}
        }
        if self.project.is_some() && self.write_due(Instant::now()) {
            out.extend(self.declared());
        }
        out
    }

    /// The loop's wake with no message: writes what is due inside a project,
    /// and sends what that changed, such as a tab's new name.
    pub fn tick(&mut self) -> Vec<AppMessage> {
        let mut out = Vec::new();
        self.check_canon(&mut out);
        self.check_brief(&mut out);
        // An Audio cell playing: its time, read from the Player.
        if let Some(cell) = self.audio.tick() {
            self.show_transport(&cell, &mut out);
        }
        if self.project.is_some() && self.write_due(Instant::now()) {
            out.extend(self.declared());
        }
        out
    }

    /// The living pipeline's canon.sql and when it last changed, or none
    /// when the project has none yet.
    fn canon_stamp(&self) -> Option<(PathBuf, SystemTime)> {
        let project = self.project.as_ref()?;
        let file = project.join("pipeline").join(self.living_pipeline()?).join("canon.sql");
        let at = std::fs::metadata(&file).and_then(|metadata| metadata.modified()).ok()?;
        Some((file, at))
    }

    /// When canon.sql changed since last seen, by Studio or elsewhere, the
    /// chains and every open chain are read again, each in place.
    fn check_canon(&mut self, out: &mut Vec<AppMessage>) {
        let stamp = self.canon_stamp();
        if stamp == self.canon_seen {
            return;
        }
        self.canon_seen = stamp;
        if self.canon_seen.is_none() {
            return;
        }
        self.read_canon(protocol::canon::CHAINS.to_string(), Asked::Chains, out);
        self.read_canon(protocol::canon::ARTIFACT_FILES.to_string(), Asked::Artifacts, out);
        let open: Vec<String> = self.recipes.iter().filter_map(|recipe| recipe.chain.clone()).collect();
        for chain in open {
            self.read_canon(protocol::canon::chain_steps(&chain), Asked::Steps(chain, false), out);
        }
    }

    /// Inside a project, writes every recipe not yet written, as when the
    /// host has gone.
    pub fn write_all(&mut self) {
        if self.project.is_some() {
            for index in 0..self.recipes.len() {
                let _ = self.write_into_project(index);
            }
        }
    }

    /// Whether `path` is inside the project's folder. Always true outside a
    /// project.
    fn in_project(&self, path: &Path) -> bool {
        let Some(project) = &self.project else {
            return true;
        };
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        path.starts_with(project)
    }

    /// Writes every recipe whose change is a second old, and tries a failed
    /// one again after a while. Returns whether any was written.
    fn write_due(&mut self, now: Instant) -> bool {
        let mut wrote = false;
        for index in 0..self.recipes.len() {
            let recipe = &mut self.recipes[index];
            if !recipe.dirty {
                recipe.unwritten_since = None;
                continue;
            }
            let since = *recipe.unwritten_since.get_or_insert(now);
            if now.duration_since(since) < WRITE_AFTER {
                continue;
            }
            if recipe.write_failed.as_ref().is_some_and(|(_, failed)| now.duration_since(*failed) < RETRY_AFTER) {
                continue;
            }
            wrote |= self.write_into_project(index).is_ok();
        }
        wrote
    }

    /// Writes one recipe into the project's folder: to its own file, or,
    /// for one never written, to a new file named after it that replaces
    /// nothing, such as `Untitled Recipe.smx`, then `Untitled Recipe
    /// 2.smx`. Returns the file, or none for an untouched recipe.
    fn write_into_project(&mut self, index: usize) -> Result<Option<PathBuf>, String> {
        let Some(folder) = self.project.clone() else {
            return Err("No project folder.".into());
        };
        let Some(recipe) = self.recipes.get(index) else {
            return Ok(None);
        };
        // A chain's recipe is its steps in canon.sql, and the brief's its
        // pages, never a file of its own.
        if recipe.chain.is_some() || recipe.brief {
            return Ok(recipe.path.clone());
        }
        if !recipe.dirty {
            return Ok(recipe.path.clone());
        }
        let path = match &recipe.path {
            Some(path) => path.clone(),
            None => match protocol::free_names(&recipe.label)
                .map(|name| folder.join(format!("{name}.smx")))
                .find(|path| !path.exists())
            {
                Some(path) => path,
                None => return Err("No free file name.".into()),
            },
        };
        let recipe = &mut self.recipes[index];
        match write_recipe(&path, &recipe.cells, recipe.selected.as_deref()) {
            Ok(()) => {
                recipe.label = file_title(&path);
                recipe.path = Some(path.clone());
                recipe.dirty = false;
                recipe.unwritten_since = None;
                recipe.write_failed = None;
                Ok(Some(path))
            }
            Err(reason) => {
                recipe.write_failed = Some((reason.clone(), Instant::now()));
                Err(reason)
            }
        }
    }

    fn command(&mut self, id: &str, tab: Option<&str>, out: &mut Vec<AppMessage>) {
        if let Some(tab) = tab {
            self.activate(tab);
        }
        match id {
            // In a project with a pipeline, a new recipe is a new chain of
            // it; a folder with none has nowhere to start one, so its new
            // recipe is a draft, as outside a project.
            "new_recipe" if self.living_pipeline().is_some() => self.start_chain(out),
            "new_recipe" => {
                self.push_recipe(None);
                out.push(AppMessage::Contents {
                    tab: self.recipes[self.active].id.clone(),
                    kind: ContentsKind::Cells,
                });
                // Its first cell, so the host draws it at once.
                self.emit_cells(out);
            }
            "add_above" => self.add_near(0, out),
            "add_below" => self.add_near(1, out),
            "kind_text" => {
                self.adding = String::from(TEXT_KIND);
                out.extend(self.declared());
            }
            "kind_markdown" => {
                self.adding = String::from(MARKDOWN_KIND);
                out.extend(self.declared());
            }
            // An Image cell makes an image from its prompt, as the owner
            // set on 2026-10-30.
            "kind_image" => {
                self.adding = String::from(IMAGE_KIND);
                out.extend(self.declared());
            }
            "cut" => {
                self.copy_active();
                self.delete_cell(out);
            }
            "copy" => self.copy_active(),
            "paste" => self.paste(out),
            "open" => self.ask_file(FileKind::Open, None, false, out),
            "save" if self.project.is_some() => {
                let _ = self.write_into_project(self.active);
                out.extend(self.declared());
            }
            "save_as" if self.project.is_some() => {}
            "save" => self.save_active(false, out),
            "save_as" => self.save_active(true, out),
            "add_cell" => self.add_cell(out),
            "open_brief" => {
                self.open_brief(out);
            }
            "audit_brief" => out.push(AppMessage::AskAssistant { text: String::from(brief::AUDIT), items: Vec::new() }),
            "delete_cell" => self.delete_cell(out),
            "run" => self.request_run(out),
            "stop" => self.request_stop(out),
            "undo" => self.undo(out),
            "redo" => self.redo(out),
            "close_tab" => self.close_tab(tab, out),
            // A notice's close mark.
            "notice_close" => {
                if let Some(recipe) = self.recipes.get(self.active) {
                    out.push(notices(&recipe.id, None));
                }
            }
            "select_tab" => {
                if let Some(tab) = tab {
                    self.activate(tab);
                    out.extend(self.declared());
                }
            }
            _ => {}
        }
    }

    fn push_recipe(&mut self, path: Option<PathBuf>) -> usize {
        let id = self.next.to_string();
        self.next += 1;
        let label = match &path {
            Some(path) => file_title(path),
            None => self.free_label(&protocol::untitled(WORD), None),
        };
        // A new recipe opens with one empty cell, which is active.
        let first = self.empty_cell();
        self.recipes.push(Recipe {
            id,
            label,
            path,
            selected: Some(first.id.clone()),
            cells: vec![first],
            runs: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
            unwritten_since: None,
            write_failed: None,
            chain: None,
            steps: Vec::new(),
            unrecorded: None,
            brief: false,
        });
        self.active = self.recipes.len() - 1;
        self.active
    }

    /// Asks the host to read the project's canon.
    fn read_canon(&mut self, query: String, asked: Asked, out: &mut Vec<AppMessage>) {
        let id = format!("canon-{}", self.next_read);
        self.next_read += 1;
        self.asked.insert(id.clone(), asked);
        out.push(AppMessage::ReadCanon { id, query });
    }

    /// The host's answer to a canon read: the chains Open chain lists, or a
    /// chain's steps, shown as its recipe. A read that failed leaves things
    /// as they are; the host says why where it can.
    fn canon_rows(&mut self, id: &str, rows: &[serde_json::Value], error: Option<&str>, out: &mut Vec<AppMessage>) {
        let Some(asked) = self.asked.remove(id) else {
            return;
        };
        if let Some(error) = error {
            // A tool call waiting on the chain is told why.
            if let Asked::Steps(chain, _) = &asked {
                self.chain_shown(chain, Some(error.to_string()), out);
            }
            return;
        }
        match asked {
            Asked::Chains => {
                self.chains = protocol::canon::chains_of(rows);
                out.extend(self.declared());
            }
            Asked::Film => self.film = protocol::canon::film_of(rows),
            Asked::Artifacts => self.artifact_files = protocol::canon::artifacts_by_file(rows),
            Asked::Adopt(tab) => {
                if let Some(adoption) = self.adoptions.get_mut(&tab) {
                    adoption.steps = protocol::canon::steps_of(rows);
                }
                self.next_adoption(&tab, out);
            }
            Asked::Steps(chain, opened) => {
                let steps = protocol::canon::steps_of(rows);
                if steps.is_empty() && opened {
                    out.push(unreadable(format!("{chain} is not a chain of the project's pipeline.")));
                    return;
                }
                self.show_chain(&chain, &steps, out);
                self.chain_shown(&chain, None, out);
            }
        }
    }

    /// Where a chain's recipe is kept as a tab: `pipeline/<n>/canon.sql#<chain>`
    /// in the living pipeline.
    fn chain_file(&self, chain: &str) -> Option<PathBuf> {
        let project = self.project.as_ref()?;
        Some(project.join(protocol::canon::chain_path(&self.living_pipeline()?, chain)))
    }

    /// The project's living pipeline, the highest-numbered folder in
    /// `pipeline/`.
    fn living_pipeline(&self) -> Option<String> {
        let project = self.project.as_ref()?;
        let names: Vec<String> = std::fs::read_dir(project.join("pipeline")).ok()?.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        protocol::canon::living_pipeline(names.iter().map(String::as_str))
    }

    /// Shows a chain as its recipe: one cell per order, each the step at its
    /// place, which the host fills from the step, and nothing else, as a
    /// step's cell must be. A chain already open is read again in place.
    fn show_chain(&mut self, chain: &str, steps: &[protocol::canon::Step], out: &mut Vec<AppMessage>) {
        let cells: Vec<Cell> = protocol::canon::cells_of(steps)
            .into_iter()
            .filter_map(|assets| {
                let place = assets.first()?;
                let mut cell = Cell::text(format!("{}/{}", place.chain, place.order), "");
                cell.input.clear();
                // What the step makes, as far as canon.sql says; the host, which
                // finds Skills, refines it from the skill when it draws the cell.
                cell.kind = protocol::canon::kind_of(place, None).to_string();
                // A written step is a Markdown block, shown rendered, as the
                // owner set on 2026-11-21: "The recipe acts as a document in
                // and of itself".
                if cell.kind == protocol::canon::DOCUMENT_KIND {
                    cell.kind = String::from(MARKDOWN_KIND);
                    cell.state = CellState::Done;
                }
                cell.step = Some(protocol::StepRef { chain: place.chain.clone(), step: place.name.clone() });
                Some(cell)
            })
            .collect();
        let title = self.chains.iter().find(|known| known.name == chain).map(|known| if known.title.is_empty() { known.name.clone() } else { known.title.clone() }).unwrap_or_else(|| chain.to_string());
        let index = match self.recipes.iter().position(|recipe| recipe.chain.as_deref() == Some(chain)) {
            Some(index) => index,
            None => {
                let index = self.push_recipe(None);
                self.recipes[index].chain = Some(chain.to_string());
                out.push(AppMessage::Contents { tab: self.recipes[index].id.clone(), kind: ContentsKind::Cells });
                index
            }
        };
        let path = self.chain_file(chain);
        let next = self.select_next.take();
        let recipe = &mut self.recipes[index];
        recipe.path = path;
        recipe.label = title;
        // A new step's cell is shown active; a chain read again in place
        // keeps the active cell while it is still there.
        let shown = |id: &String| cells.iter().any(|cell| &cell.id == id);
        recipe.selected = next.filter(shown).or_else(|| recipe.selected.clone().filter(shown)).or_else(|| cells.first().map(|cell| cell.id.clone()));
        recipe.cells = cells;
        recipe.steps = steps.to_vec();
        let tab = recipe.id.clone();
        recipe.undo.clear();
        recipe.redo.clear();
        recipe.dirty = false;
        // Each Audio cell's sound, its take in use, plays in its cell.
        if let Some(project) = self.project.clone() {
            let cache = project.join(protocol::PROJECT_DIR).join("cache").join("recipe-creation");
            let recipe = &mut self.recipes[index];
            for cell in recipe.cells.iter_mut().filter(|cell| cell.kind == protocol::SOUND_KIND) {
                let file = cell.step.as_ref().and_then(|step| recipe.steps.iter().find(|known| known.name == step.step)).map(|known| known.file.clone()).unwrap_or_default();
                if !file.is_empty() {
                    self.audio.load(&project, &cache, &cell.id, &file);
                }
                cell.transport = self.audio.transport(&cell.id);
            }
        }
        self.active = index;
        self.emit_cells(out);
        out.extend(self.declared());
        // The cell whose run began an adoption runs, now it is its step's.
        if let Some((_, name)) = self.run_after.clone().filter(|(of, _)| of == chain) {
            if let Some(cell) = self.recipes[index].cells.iter().find(|cell| cell.step.as_ref().is_some_and(|step| step.step == name)) {
                out.push(AppMessage::RunCell { tab: tab.clone(), cell: cell.id.clone(), content: None, at: None });
                self.run_after = None;
            }
        }
        // What a brought cell made goes in use now that its cell is shown.
        let shown: Vec<String> = self.recipes[index].cells.iter().map(|cell| cell.id.clone()).collect();
        let pipeline = self.living_pipeline();
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.uses).into_iter().partition(|(of, cell, _)| of == chain && shown.contains(cell));
        self.uses = waiting;
        if let Some(pipeline) = pipeline {
            for (_, cell, take) in ready {
                let at = protocol::ItemRef { path: protocol::canon::chain_path(&pipeline, chain), item: Some(cell) };
                out.push(AppMessage::UseTake { tab: tab.clone(), cell: at, path: take });
            }
        }
    }

    /// New recipe in a project: a new chain of the living pipeline, named as
    /// a new recipe is, free among the chains, the open tabs, and the
    /// project's `.smx` files, after the last chain. It opens at once as a
    /// recipe of no cells, and the chain is recorded with `edit_chain` only
    /// when its first step is, so one closed empty leaves nothing in canon.
    fn start_chain(&mut self, out: &mut Vec<AppMessage>) {
        let name = protocol::free_name(&protocol::untitled(WORD), |candidate| {
            self.chains.iter().any(|chain| chain.name == candidate)
                || self.recipes.iter().any(|recipe| recipe.label == candidate || recipe.chain.as_deref() == Some(candidate))
                || self.project.as_ref().is_some_and(|folder| folder.join(format!("{candidate}.smx")).exists())
        });
        let order = self.next_chain_order();
        let index = self.push_recipe(None);
        let recipe = &mut self.recipes[index];
        recipe.label = name.clone();
        recipe.chain = Some(name);
        recipe.cells.clear();
        recipe.selected = None;
        recipe.unrecorded = Some(order);
        out.push(AppMessage::Contents { tab: recipe.id.clone(), kind: ContentsKind::Cells });
        self.emit_cells(out);
        out.extend(self.declared());
    }

    /// The order a chain not yet recorded takes: after the last chain, and
    /// after any other waiting for its first step.
    fn next_chain_order(&self) -> u32 {
        let waiting = self.recipes.iter().filter(|recipe| recipe.unrecorded.is_some()).count() + self.adoptions.values().filter(|adoption| !adoption.recorded).count();
        self.chains.iter().map(|chain| chain.order).max().unwrap_or(0) + 1 + waiting as u32
    }

    /// The host's answer to a chain recorded once its first step was: the
    /// step goes on as recorded; a chain refused is said.
    fn chain_recorded(&mut self, id: &str, error: Option<String>, out: &mut Vec<AppMessage>) {
        let Some(step) = self.adopting.remove(id) else {
            return;
        };
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == step.tab) else { return };
        if let Some(error) = error.filter(|error| !error.is_empty()) {
            self.adoptions.remove(&step.tab);
            self.refuse(index, &error, out);
            return;
        }
        self.read_canon(protocol::canon::CHAINS.to_string(), Asked::Chains, out);
        // A new recipe's chain, recorded, is kept as its tab from now on.
        let path = self.chain_file(&step.chain);
        for recipe in self.recipes.iter_mut().filter(|recipe| recipe.chain.as_deref() == Some(step.chain.as_str()) && recipe.unrecorded.is_some()) {
            recipe.unrecorded = None;
            recipe.path = path.clone();
        }
        if let Some(adoption) = self.adoptions.get_mut(&step.tab) {
            adoption.recorded = true;
        }
        self.step_recorded(index, step, out);
    }

    /// A draft cell's first run in an ordinary recipe of a project: the whole
    /// recipe becomes its chain's, each of its cells in order a step of it,
    /// one after another, and then the cell asked for runs. The chain is the
    /// one its cells already name, or one named after the recipe, free among
    /// the chains, chosen once: "Otis" becomes "Otis 2", and renaming the
    /// recipe later moves nothing.
    fn adopt(&mut self, tab: String, run: String, out: &mut Vec<AppMessage>) {
        if self.adoptions.contains_key(&tab) {
            return;
        }
        let Some(recipe) = self.recipes.iter().find(|recipe| recipe.id == tab) else { return };
        let chosen = recipe.cells.iter().find_map(|cell| cell.step.as_ref().map(|step| step.chain.clone()));
        let chain = chosen.unwrap_or_else(|| {
            protocol::free_name(&recipe.label, |candidate| {
                self.chains.iter().any(|chain| chain.name == candidate) || self.recipes.iter().any(|other| other.chain.as_deref() == Some(candidate))
            })
        });
        let recorded = self.chains.iter().any(|known| known.name == chain);
        let order = if recorded { 0 } else { self.next_chain_order() };
        self.adoptions.insert(tab.clone(), Adoption { chain: chain.clone(), steps: Vec::new(), recorded, order, run });
        if recorded {
            let query = protocol::canon::chain_steps(&chain);
            self.read_canon(query, Asked::Adopt(tab), out);
        } else {
            self.next_adoption(&tab, out);
        }
    }

    /// The next of a recipe's draft cells, in order, made a step; once none
    /// is left, the recipe opens as its chain's, and the cell asked for runs.
    fn next_adoption(&mut self, tab: &str, out: &mut Vec<AppMessage>) {
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) else {
            self.adoptions.remove(tab);
            return;
        };
        let Some(adoption) = self.adoptions.get(tab) else { return };
        let next = self.recipes[index].cells.iter().find(|cell| cell.step.is_none() && !blank(cell)).cloned();
        if let Some(cell) = next {
            let word = format!("Untitled {}", step_word(&cell.kind));
            let (chain, steps, new_chain) = (adoption.chain.clone(), adoption.steps.clone(), (!adoption.recorded).then_some(adoption.order));
            let Some(mut step) = self.new_step_in(tab, chain, &steps, &word) else {
                self.adoptions.remove(tab);
                return;
            };
            step.adopt = Some(cell.id.clone());
            step.new_chain = new_chain;
            self.bring_step(step, cell, out);
            return;
        }
        let Some(adoption) = self.adoptions.remove(tab) else { return };
        // Every cell is a step: the recipe is its chain's from now on. Its
        // file is written once more, as its steps, so opened again it opens
        // as the chain's recipe and is never adopted twice.
        if let Some(file) = self.recipes[index].path.clone().filter(|file| protocol::canon::chain_of_path(&file.to_string_lossy()).is_none()) {
            let recipe = &self.recipes[index];
            let _ = write_recipe(&file, &recipe.cells, recipe.selected.as_deref());
        }
        let ran = self.recipes[index].cells.iter().find(|cell| cell.id == adoption.run).and_then(|cell| cell.step.clone());
        let path = self.chain_file(&adoption.chain);
        let recipe = &mut self.recipes[index];
        recipe.chain = Some(adoption.chain.clone());
        recipe.path = path;
        recipe.dirty = false;
        recipe.undo.clear();
        recipe.redo.clear();
        self.run_after = ran.map(|step| (adoption.chain.clone(), step.step));
        self.read_canon(protocol::canon::chain_steps(&adoption.chain), Asked::Steps(adoption.chain, false), out);
    }

    /// A draft cell made a step: it holds the step alone from now on, and
    /// what it made is put in use.
    fn adopted(&mut self, index: usize, cell: &str, step: &NewStep, out: &mut Vec<AppMessage>) {
        let at = self.recipes[index].path.as_ref().map(|path| self.relative(&path.display().to_string())).unwrap_or_default();
        let recipe = &mut self.recipes[index];
        let Some(found) = recipe.cells.iter_mut().find(|known| known.id == cell) else {
            return;
        };
        found.step = Some(protocol::StepRef { chain: step.chain.clone(), step: step.name.clone() });
        found.input.clear();
        found.output.clear();
        found.versions.clear();
        found.current = None;
        found.endpoint = None;
        found.model = None;
        found.effort = None;
        found.settings = None;
        found.error = None;
        found.state = CellState::Idle;
        recipe.runs.remove(cell);
        recipe.touched();
        let tab = recipe.id.clone();
        self.emit_tab(&tab, out);
        if let Some(take) = step.takes.first() {
            out.push(AppMessage::UseTake { tab, cell: protocol::ItemRef { path: at, item: Some(cell.to_string()) }, path: take.clone() });
        }
    }

    /// A step recorded, with its chain: an adopted cell holds it and the
    /// recipe's next cell follows; a chain's recipe reads its chain again
    /// and shows the new cell, putting what it made in use.
    fn step_recorded(&mut self, index: usize, step: NewStep, out: &mut Vec<AppMessage>) {
        if let Some(cell) = step.adopt.clone() {
            self.adopted(index, &cell, &step, out);
            let tab = step.tab.clone();
            if let Some(adoption) = self.adoptions.get_mut(&tab) {
                adoption.steps.push(protocol::canon::Step {
                    chain: step.chain.clone(),
                    order: step.order,
                    name: step.name.clone(),
                    skill: String::new(),
                    artifact: step.artifact.clone(),
                    endpoint: String::new(),
                    file: String::new(),
                });
            }
            self.next_adoption(&tab, out);
            return;
        }
        let cell = format!("{}/{}", step.chain, step.order);
        if let Some(take) = step.takes.first() {
            self.uses.push((step.chain.clone(), cell.clone(), take.clone()));
        }
        self.select_next = Some(cell);
        self.read_canon(protocol::canon::chain_steps(&step.chain), Asked::Steps(step.chain, false), out);
    }

    /// A chain's written step, a Markdown block, edited in place: its text,
    /// once the block loses focus, written into the project's `work/` under
    /// the step's file's own name, and filed and published as the step's
    /// next version through the runner's `save_iteration`, quietly, from its
    /// current file, which is never changed, as the owner set on 2026-11-21.
    fn save_block(&mut self, index: usize, cell: &str, out: &mut Vec<AppMessage>) {
        let Some(folder) = self.project.clone() else { return };
        let recipe = &self.recipes[index];
        let Some(found) = recipe.cells.iter().find(|known| known.id == cell) else { return };
        let Some(step) = found.step.as_ref() else { return };
        let file = recipe.steps.iter().find(|known| known.name == step.step).map(|known| known.file.clone()).filter(|file| !file.is_empty());
        let text = found.prompt();
        if self.block_sent.get(cell) == Some(&text) {
            return;
        }
        // A block with no file yet, a new written step's, is written under
        // its step's name; its words are its first file.
        let name = match &file {
            Some(file) => Path::new(file).file_name().map_or_else(|| String::from("block.md"), |name| name.to_string_lossy().into_owned()),
            None if text.trim().is_empty() => return,
            None => format!("{}.md", slug(&step.step)),
        };
        let source = format!("work/{name}");
        let written = std::fs::create_dir_all(folder.join("work")).and_then(|()| std::fs::write(folder.join(&source), &text));
        if let Err(error) = written {
            self.refuse(index, &format!("The block could not be written: {error}"), out);
            return;
        }
        let at = recipe.path.as_ref().map(|path| self.relative(&path.display().to_string())).unwrap_or_default();
        let item = protocol::ItemRef { path: at, item: Some(cell.to_string()) };
        let tab = recipe.id.clone();
        self.block_sent.insert(cell.to_string(), text);
        match file {
            Some(file) => {
                self.block_waits.push(format!("save:{tab}:{file}"));
                out.push(AppMessage::SaveIteration { tab, cell: item, path: file, source });
            }
            // Filed with `request.py resource`, then put in use as its
            // step's artifact, as a brought cell's take is.
            None => {
                let filing = format!("file-{}", self.next_edit);
                self.next_edit += 1;
                self.block_filings.insert(filing.clone(), (tab.clone(), item));
                self.block_waits.push(format!("file:{filing}"));
                out.push(AppMessage::FileResource { tab, path: source, from: Vec::new(), id: Some(filing) });
            }
        }
    }

    /// Whether `cell` of the recipe at `index` is a chain's written step,
    /// shown as a Markdown block.
    fn is_block(&self, index: usize, cell: &str) -> bool {
        self.recipes.get(index).is_some_and(|recipe| recipe.chain.is_some() && recipe.cells.iter().any(|known| known.id == cell && known.step.is_some() && known.kind == MARKDOWN_KIND))
    }

    /// The runner's answer to a block's filing: filed, so its draft is done
    /// with, it shows rendered, and the chain's next read shows its text;
    /// or not, and said.
    fn document_saved(&mut self, tab: &str, path: &str, error: Option<String>, out: &mut Vec<AppMessage>) {
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) else { return };
        let recipe = &self.recipes[index];
        let names: Vec<String> = recipe.steps.iter().filter(|step| step.file == path).map(|step| step.name.clone()).collect();
        if let Some(error) = error.filter(|error| !error.is_empty()) {
            // Refused, the same words may be filed again.
            let cells: Vec<String> = recipe.cells.iter().filter(|cell| cell.step.as_ref().is_some_and(|step| names.contains(&step.step))).map(|cell| cell.id.clone()).collect();
            for cell in cells {
                self.block_sent.remove(&cell);
            }
            self.refuse(index, &error, out);
            return;
        }
        let recipe = &mut self.recipes[index];
        for cell in recipe.cells.iter_mut().filter(|cell| cell.step.as_ref().is_some_and(|step| names.contains(&step.step))) {
            cell.input.clear();
            cell.state = CellState::Done;
        }
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    /// An Audio cell's player: play or pause (`cell_play` with `value`), a
    /// frame back or on (`cell_step`), or a scrub (`cell_seek` with the
    /// time), each naming its cell.
    fn audio_command(&mut self, id: &str, arg: Option<&serde_json::Value>, out: &mut Vec<AppMessage>) {
        let Some(arg) = arg else { return };
        let Some(cell) = arg.get("cell").and_then(serde_json::Value::as_str).map(String::from) else { return };
        let value = arg.get("value");
        match id {
            "cell_play" => self.audio.play(&cell, value.and_then(serde_json::Value::as_bool).unwrap_or(true)),
            "cell_step" => self.audio.step(&cell, value.and_then(serde_json::Value::as_f64).unwrap_or(1.0)),
            _ => self.audio.seek(&cell, value.and_then(serde_json::Value::as_f64).unwrap_or(0.0)),
        }
        // Another cell that was playing stopped: its player shows it too.
        let shown: Vec<String> = self.recipes.iter().flat_map(|recipe| recipe.cells.iter()).filter(|known| known.transport.is_some()).map(|known| known.id.clone()).collect();
        for known in shown {
            self.show_transport(&known, out);
        }
    }

    /// A cell's player as it stands, sent with its recipe's cells.
    fn show_transport(&mut self, cell: &str, out: &mut Vec<AppMessage>) {
        let transport = self.audio.transport(cell);
        let Some(recipe) = self.recipes.iter_mut().find(|recipe| recipe.cells.iter().any(|known| known.id == cell)) else { return };
        let Some(found) = recipe.cells.iter_mut().find(|known| known.id == cell) else { return };
        if found.transport == transport {
            return;
        }
        found.transport = transport;
        let tab = recipe.id.clone();
        self.emit_tab(&tab, out);
    }

    /// Whether the recipe at `index` is a chain's.
    fn in_chain(&self, index: usize) -> bool {
        self.recipes.get(index).is_some_and(|recipe| recipe.chain.is_some())
    }

    /// The index of the tab `tab` when it is a chain's recipe.
    fn chain_index(&self, tab: &str) -> Option<usize> {
        self.recipes.iter().position(|recipe| recipe.id == tab && recipe.chain.is_some())
    }

    /// A new cell in a chain's recipe: a new step at the chain's end, named
    /// as a new item is, "Untitled <kind>", recorded with `edit_step` on the
    /// user's yes on the runner's card. The cell shows once the step is
    /// recorded and the chain read again.
    fn add_step(&mut self, out: &mut Vec<AppMessage>) {
        let word = format!("Untitled {}", step_word(&self.adding));
        let Some(mut step) = self.new_step(self.active, &word) else {
            return;
        };
        // A new Image cell runs where a new Image cell does, which the host
        // knows, so it reads Image and can run at once.
        if self.adding == IMAGE_KIND {
            step.runs_as = Some(protocol::RunsAs { endpoint: String::new(), model: None, settings: None, kind: IMAGE_KIND.to_string() });
        } else {
            // A written document is the agent's, as Last order records its
            // beat sheet and style guide, so Claude Code can make it too.
            step.endpoint = Some(String::from(AGENT_ENDPOINT));
        }
        let id = self.next_step_id();
        self.new_steps.insert(id.clone(), step);
        self.ask_step(&id, out);
    }

    /// A cell from the conversation or another recipe brought into a
    /// chain's recipe: the cell gains canonical identity as a new step at
    /// the chain's end, holding its prompt and references, and what it made
    /// becomes the step's first asset, as the data model guide has it. Its
    /// files in `work/`, which a step never names, are filed with
    /// `request.py resource` first. A reference to a published artifact's
    /// file names the artifact, and the step runs where the cell ran,
    /// `runs_as`, which the host records as Skills' request.
    fn bring(&mut self, index: usize, cell: Cell, out: &mut Vec<AppMessage>) {
        let word = format!("Untitled {}", step_word(&cell.kind));
        let Some(step) = self.new_step(index, &word) else {
            return;
        };
        self.bring_step(step, cell, out);
    }

    /// A new step made from `cell`: its prompt, references, where it ran,
    /// and what it made, its files filed before the step is asked for.
    fn bring_step(&mut self, mut step: NewStep, cell: Cell, out: &mut Vec<AppMessage>) -> String {
        let prompt: Vec<&str> = cell.input.iter().filter_map(|part| match part {
            CellPart::Text { text } => Some(text.as_str()),
            _ => None,
        }).collect();
        let prompt = prompt.join("\n");
        step.template = (!prompt.trim().is_empty()).then_some(prompt);
        step.refs = cell.input.iter().filter_map(|part| match part {
            CellPart::Path { path, role, field, .. } => {
                let file = self.relative(path);
                let artifact = self.artifact_files.get(&file).cloned();
                Some(Reference { file, artifact, role: role.clone(), field: field.clone() })
            }
            _ => None,
        }).collect();
        // Where it ran, or, never run, where a new cell of its kind runs,
        // which the host knows.
        step.runs_as = match cell.endpoint.clone() {
            Some(endpoint) => Some(protocol::RunsAs { endpoint, model: cell.model.clone(), settings: cell.settings.clone(), kind: cell.kind.clone() }),
            // A note runs nowhere; any other cell never run runs where a new
            // cell of its kind does, or is refused by the host when no such
            // place is known, so no step is recorded that cannot run.
            None if cell.kind == MARKDOWN_KIND => None,
            None => Some(protocol::RunsAs { endpoint: String::new(), model: cell.model.clone(), settings: cell.settings.clone(), kind: cell.kind.clone() }),
        };
        // A Markdown cell is a written document, the agent's, as a new
        // document step is.
        if cell.kind == MARKDOWN_KIND {
            step.endpoint = Some(String::from(AGENT_ENDPOINT));
        }
        step.takes = cell.output.iter().filter_map(|part| match part {
            CellPart::Path { path, .. } => Some(self.relative(path)),
            _ => None,
        }).collect();
        let id = self.next_step_id();
        self.new_steps.insert(id.clone(), step);
        // Its references first, so what it made is filed from them.
        let mut files: Vec<String> = self.new_steps[&id].refs.iter().map(|reference| reference.file.clone()).filter(|file| file.starts_with("work/")).collect();
        files.sort();
        files.dedup();
        self.file(&id, files, Vec::new(), out);
        self.next_filing(&id, out);
        id
    }

    /// Files each of `files` for the new step `id` with `file_resource`,
    /// `--from` each of `from`.
    fn file(&mut self, id: &str, files: Vec<String>, from: Vec<String>, out: &mut Vec<AppMessage>) {
        for file in files {
            let filing = format!("file-{}", self.next_edit);
            self.next_edit += 1;
            let Some(step) = self.new_steps.get_mut(id) else {
                return;
            };
            step.filing.insert(filing.clone(), file.clone());
            self.filing.insert(filing.clone(), id.to_string());
            out.push(AppMessage::FileResource { tab: step.tab.clone(), path: file, from: from.clone(), id: Some(filing) });
        }
    }

    /// What a brought cell's step does once nothing of it is being filed:
    /// with its references filed, it files what the cell made in `work/`,
    /// `--from` the files its references name, as Skills' check of a take
    /// asks; with that filed too, it asks for the step.
    fn next_filing(&mut self, id: &str, out: &mut Vec<AppMessage>) {
        let Some(step) = self.new_steps.get_mut(id) else {
            return;
        };
        if !step.filing.is_empty() {
            return;
        }
        if !step.takes_filed {
            step.takes_filed = true;
            let mut takes: Vec<String> = step.takes.iter().filter(|file| file.starts_with("work/")).cloned().collect();
            takes.sort();
            takes.dedup();
            if !takes.is_empty() {
                let from: Vec<String> = step.refs.iter().map(|reference| reference.file.clone()).collect();
                self.file(id, takes, from, out);
                return;
            }
        }
        self.ask_step(id, out);
    }

    /// A new step's place and name in the chain's recipe at `index`: the
    /// chain's end, since Skills numbers places one after another and a
    /// cell between two others would move every step after it; and `word`,
    /// numbered when taken, free among the chain's steps and those asked
    /// for. It makes the artifact "<film>: <step>".
    fn new_step(&self, index: usize, word: &str) -> Option<NewStep> {
        let recipe = self.recipes.get(index)?;
        let mut step = self.new_step_in(&recipe.id, recipe.chain.clone()?, &recipe.steps, word)?;
        step.new_chain = recipe.unrecorded;
        Some(step)
    }

    /// A new step at the end of `chain`, whose steps are `steps`, asked from
    /// the tab `tab`.
    fn new_step_in(&self, tab: &str, chain: String, steps: &[protocol::canon::Step], word: &str) -> Option<NewStep> {
        let asked: Vec<&NewStep> = self.new_steps.values().filter(|step| step.chain == chain).collect();
        let order = steps.iter().map(|step| step.order).chain(asked.iter().map(|step| step.order)).max().unwrap_or(0) + 1;
        let name = protocol::free_name(word, |candidate| steps.iter().any(|step| step.name == candidate) || asked.iter().any(|step| step.name == candidate));
        let film = self.film.clone().or_else(|| self.project.as_ref().and_then(|folder| folder.file_name()).map(|name| name.to_string_lossy().into_owned()))?;
        Some(NewStep {
            tab: tab.to_string(),
            chain,
            order,
            artifact: format!("{film}: {name}"),
            name,
            template: None,
            refs: Vec::new(),
            runs_as: None,
            endpoint: None,
            takes: Vec::new(),
            filing: HashMap::new(),
            takes_filed: false,
            adopt: None,
            new_chain: None,
        })
    }

    fn next_step_id(&mut self) -> String {
        let id = format!("step-{}", self.next_edit);
        self.next_edit += 1;
        id
    }

    /// A path as the project names it: relative to the project's folder.
    fn relative(&self, path: &str) -> String {
        match &self.project {
            Some(folder) => Path::new(path).strip_prefix(folder).map(|inside| inside.display().to_string()).unwrap_or_else(|_| path.to_string()),
            None => path.to_string(),
        }
    }

    /// Asks the host to record the new step `id`.
    fn ask_step(&self, id: &str, out: &mut Vec<AppMessage>) {
        let Some(step) = self.new_steps.get(id) else {
            return;
        };
        let refs = (!step.refs.is_empty()).then(|| {
            let refs: Vec<serde_json::Value> = step.refs.iter().map(|each| {
                let mut reference = match &each.artifact {
                    Some(artifact) => serde_json::json!({ "artifact": artifact }),
                    None => serde_json::json!({ "file": each.file }),
                };
                if let Some(role) = &each.role {
                    reference["role"] = serde_json::json!(role);
                }
                if let Some(field) = &each.field {
                    reference["field"] = serde_json::json!(field);
                }
                reference
            }).collect();
            serde_json::Value::Array(refs).to_string()
        });
        out.push(AppMessage::EditStep {
            id: id.to_string(),
            tab: step.tab.clone(),
            step: protocol::StepRef { chain: step.chain.clone(), step: step.name.clone() },
            script: None,
            refs,
            template: step.template.clone(),
            order: Some(step.order),
            skill: None,
            artifact: Some(step.artifact.clone()),
            endpoint: step.endpoint.clone(),
            runs_as: step.runs_as.clone(),
        });
    }

    /// The host's answer to filing one of a brought cell's files: the cell
    /// names it where it was filed, and once every file is, its step is
    /// asked for. A file that could not be filed stops it, and says why.
    fn filed(&mut self, id: &str, file: String, error: Option<String>, out: &mut Vec<AppMessage>) {
        // A new block's first words, filed: put in use as its step's.
        if let Some((tab, cell)) = self.block_filings.remove(id) {
            let error = error.filter(|error| !error.is_empty());
            if error.is_some()
                && let Some(item) = cell.item.as_ref()
            {
                self.block_sent.remove(item);
            }
            self.block_filed(id, &tab, &file, error.as_deref(), out);
            match error {
                Some(error) => {
                    if let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) {
                        self.refuse(index, &error, out);
                    }
                }
                None => {
                    self.block_waits.push(format!("use:{tab}:{file}"));
                    out.push(AppMessage::UseTake { tab, cell, path: file });
                }
            }
            return;
        }
        let Some(step_id) = self.filing.remove(id) else {
            return;
        };
        let Some(step) = self.new_steps.get_mut(&step_id) else {
            return;
        };
        let Some(was) = step.filing.remove(id) else {
            return;
        };
        if let Some(error) = error.filter(|error| !error.is_empty()) {
            let tab = step.tab.clone();
            self.new_steps.remove(&step_id);
            self.step_answered(&step_id, None, Some(&error), out);
            if let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) {
                self.refuse(index, &error, out);
            }
            return;
        }
        for reference in &mut step.refs {
            if reference.file == was {
                reference.file = file.clone();
            }
        }
        for take in &mut step.takes {
            if *take == was {
                *take = file.clone();
            }
        }
        self.next_filing(&step_id, out);
    }

    /// The host's answer to a new step: recorded, so the chain is read again
    /// and shows it active, and what a brought cell made is put in use as
    /// its first asset; or refused, the user's no included, and said.
    fn step_edited(&mut self, id: &str, error: Option<String>, out: &mut Vec<AppMessage>) {
        let Some(step) = self.new_steps.remove(id) else {
            return;
        };
        // A tool call that added it is answered.
        let failed = error.clone().filter(|error| !error.is_empty());
        self.step_answered(id, Some((step.name.clone(), step.order)), failed.as_deref(), out);
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == step.tab) else {
            return;
        };
        if let Some(error) = error.filter(|error| !error.is_empty()) {
            // An adoption stops at a step refused; the cells made steps so
            // far stay steps, and the next run goes on from there. Its notice
            // names the cell that blocks it, whichever cell was run, so the
            // user knows what to change.
            if self.adoptions.remove(&step.tab).is_some()
                && let Some(number) = step.adopt.as_ref().and_then(|cell| self.recipes[index].cells.iter().position(|known| &known.id == cell))
            {
                self.refuse_with(index, &blocks_adoption(number + 1), &error, out);
                return;
            }
            self.refuse(index, &error, out);
            return;
        }
        // A chain not recorded yet is recorded now that its first step is.
        if let Some(order) = step.new_chain {
            let ask = format!("chain-{}", self.next_edit);
            self.next_edit += 1;
            out.push(AppMessage::EditChain { id: ask.clone(), tab: step.tab.clone(), chain: step.chain.clone(), order });
            self.adopting.insert(ask, step);
            return;
        }
        self.step_recorded(index, step, out);
    }

    /// Says why a change to the recipe at `index` was not made, on a notice
    /// in the working area's bottom left, which can be closed.
    fn refuse(&self, index: usize, reason: &str, out: &mut Vec<AppMessage>) {
        self.refuse_with(index, reason, "", out);
    }

    /// A refusal's notice, with a line of detail under it.
    fn refuse_with(&self, index: usize, reason: &str, detail: &str, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get(index) else {
            return;
        };
        let notice = protocol::Notice {
            id: String::from("chain"),
            text: reason.to_string(),
            detail: detail.to_string(),
            progress: None,
            state: protocol::NoticeState::Failed,
            actions: Vec::new(),
            close: Some(Action::new("notice_close")),
        };
        out.push(notices(&recipe.id, Some(notice)));
    }

    /// The first free name of `name`'s: free among the open tabs, other than
    /// `except`, and the `.smx` files in the project's folder.
    fn free_label(&self, name: &str, except: Option<usize>) -> String {
        protocol::free_name(name, |candidate| {
            self.recipes.iter().enumerate().any(|(index, recipe)| Some(index) != except && recipe.label == candidate)
                || self.project.as_ref().is_some_and(|folder| folder.join(format!("{candidate}.smx")).exists())
        })
    }

    /// An empty cell of the kind + adds.
    fn empty_cell(&self) -> Cell {
        let mut cell = Cell::text(protocol::cell_id(), "");
        cell.kind = self.adding.clone();
        cell
    }

    fn recipe_mut(&mut self, tab: &str) -> Option<&mut Recipe> {
        self.recipes.iter_mut().find(|recipe| recipe.id == tab)
    }

    fn activate(&mut self, tab: &str) {
        if let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) {
            self.active = index;
        }
    }

    /// + adds an empty cell of the dropdown's kind below the active cell.
    fn add_cell(&mut self, out: &mut Vec<AppMessage>) {
        self.add_near(1, out);
    }

    /// An empty cell above (`after` 0) or below (`after` 1) the active cell,
    /// which becomes active.
    fn add_near(&mut self, after: usize, out: &mut Vec<AppMessage>) {
        // The brief's pages are project-brief's to add.
        if self.in_brief(self.active) {
            return;
        }
        if self.in_chain(self.active) {
            self.add_step(out);
            return;
        }
        let cell = self.empty_cell();
        let Some(recipe) = self.recipes.get_mut(self.active) else {
            return;
        };
        recipe.snapshot();
        let at = recipe.active_index().map_or(recipe.cells.len(), |index| index + after);
        recipe.selected = Some(cell.id.clone());
        recipe.cells.insert(at.min(recipe.cells.len()), cell);
        recipe.touched();
        self.emit_cells(out);
    }

    fn copy_active(&mut self) {
        let Some(recipe) = self.recipes.get(self.active) else {
            return;
        };
        if let Some(index) = recipe.active_index() {
            self.clipboard = Some(recipe.cells[index].clone());
        }
    }

    /// A copy of the clipboard's cell below the active cell, with a new id,
    /// `from` naming the cell it came from, and its runs under new ids.
    fn paste(&mut self, out: &mut Vec<AppMessage>) {
        let Some(source) = self.clipboard.clone() else {
            return;
        };
        if self.in_brief(self.active) {
            return;
        }
        if self.in_chain(self.active) {
            match source.step {
                None => self.bring(self.active, source, out),
                Some(_) => self.refuse(self.active, STEP_NOT_COPIED, out),
            }
            return;
        }
        let Some(recipe) = self.recipes.get_mut(self.active) else {
            return;
        };
        let mut cell = source.clone();
        cell.id = protocol::cell_id();
        cell.from = Some(source.id.clone());
        for version in &mut cell.versions {
            version.id = protocol::cell_id();
        }
        recipe.snapshot();
        recipe.runs.insert(cell.id.clone(), cell.versions.clone());
        let at = recipe.active_index().map_or(recipe.cells.len(), |index| index + 1);
        recipe.selected = Some(cell.id.clone());
        recipe.cells.insert(at.min(recipe.cells.len()), cell);
        recipe.touched();
        self.emit_cells(out);
    }

    fn set_version(&mut self, tab: &str, id: &str, index: usize, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        let Some(position) = recipe.cells.iter().position(|cell| cell.id == id) else {
            return;
        };
        if recipe.cells[position].current == Some(index) && recipe.cells[position].input == recipe.cells[position].versions.get(index).map(|v| v.input.clone()).unwrap_or_default() {
            return;
        }
        if index >= recipe.cells[position].versions.len() {
            return;
        }
        if recipe.chain.is_none() {
            recipe.snapshot();
        }
        recipe.cells[position].show_version(index);
        recipe.selected = Some(id.to_string());
        recipe.touched();
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    fn move_cell(&mut self, tab: &str, id: &str, to: usize, out: &mut Vec<AppMessage>) {
        if self.recipes.iter().any(|recipe| recipe.id == tab && recipe.brief) {
            return;
        }
        if let Some(index) = self.chain_index(tab) {
            self.refuse(index, NOT_MOVED, out);
            return;
        }
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        let Some(from) = recipe.cells.iter().position(|cell| cell.id == id) else {
            return;
        };
        let to = to.min(recipe.cells.len() - 1);
        if from == to {
            return;
        }
        recipe.snapshot();
        let cell = recipe.cells.remove(from);
        recipe.cells.insert(to, cell);
        recipe.selected = Some(id.to_string());
        recipe.touched();
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    fn delete(&mut self, tab: &str, id: &str, out: &mut Vec<AppMessage>) {
        if let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) {
            self.active = index;
        }
        if self.in_brief(self.active) {
            return;
        }
        if self.in_chain(self.active) {
            self.refuse(self.active, NOT_DELETED, out);
            return;
        }
        let Some(recipe) = self.recipes.get_mut(self.active) else {
            return;
        };
        if !recipe.cells.iter().any(|cell| cell.id == id) {
            return;
        }
        recipe.selected = Some(id.to_string());
        self.delete_cell(out);
    }

    /// A rendered Markdown cell shows its source again. Not an undo step.
    fn show_source(&mut self, tab: &str, id: &str, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        let Some(cell) = recipe.cells.iter_mut().find(|cell| cell.id == id && cell.kind == MARKDOWN_KIND) else {
            return;
        };
        // A brief's kept audit is read, never edited.
        if recipe.brief && Self::is_audit(id) {
            return;
        }
        if cell.state == CellState::Idle {
            return;
        }
        cell.state = CellState::Idle;
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    fn delete_cell(&mut self, out: &mut Vec<AppMessage>) {
        if self.in_brief(self.active) {
            return;
        }
        if self.in_chain(self.active) {
            self.refuse(self.active, NOT_DELETED, out);
            return;
        }
        let Some(recipe) = self.recipes.get_mut(self.active) else {
            return;
        };
        let Some(selected) = recipe.selected.clone() else {
            return;
        };
        let Some(index) = recipe.cells.iter().position(|cell| cell.id == selected) else {
            return;
        };
        recipe.snapshot();
        recipe.cells.remove(index);
        recipe.touched();
        // There is always one active cell: the last one deleted leaves an
        // empty one.
        if recipe.cells.is_empty() {
            let mut cell = Cell::text(protocol::cell_id(), "");
            cell.kind = self.adding.clone();
            recipe.cells.push(cell);
        }
        recipe.selected = recipe.cells.get(index).or_else(|| recipe.cells.last()).map(|cell| cell.id.clone());
        self.emit_cells(out);
    }

    fn edit(&mut self, tab: &str, id: &str, input: Vec<CellPart>, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        let same = recipe.cells.iter().any(|cell| cell.id == id && cell.input == input);
        let known = recipe.cells.iter().any(|cell| cell.id == id);
        if !known || same {
            return;
        }
        // A step's cell is saved into its step by the host, so a chain's
        // recipe keeps no undo of its own, nor does the brief, whose pages
        // are written at once.
        if recipe.chain.is_none() && !recipe.brief {
            recipe.snapshot();
        }
        if let Some(cell) = recipe.cells.iter_mut().find(|cell| cell.id == id) {
            cell.input = input;
        }
        recipe.touched();
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
        // A chain's Markdown block is filed as its step's next version now:
        // an edit arrives only once the block loses focus, never per key. A
        // brief's page is written back to its page.
        if let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) {
            if self.is_block(index, id) {
                self.save_block(index, id, out);
            } else if self.in_brief(index) {
                self.save_page(index, id, out);
            }
        }
    }

    /// A run ended. A Markdown cell shows rendered. Any other cell keeps the
    /// run for good as a new version, made from the prompt that actually ran,
    /// and shows it. A run is never an undo step.
    fn finish(&mut self, tab: &str, id: &str, run: Run, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        let Some(cell) = recipe.cells.iter_mut().find(|cell| cell.id == id) else {
            // The cell was deleted while it ran. The run is still kept, so
            // undoing the delete brings it back with this run.
            if run.endpoint.is_empty() {
                return;
            }
            recipe.runs.entry(id.to_string()).or_default().push(CellVersion {
                id: protocol::cell_id(),
                input: run.input,
                endpoint: Some(run.endpoint),
                model: Some(run.model),
                effort: run.effort,
                output: run.output,
                state: run.state,
                error: run.error,
                time: now(),
                settings: run.settings,
                used: run.used,
            });
            recipe.touched();
            return;
        };
        if cell.kind == MARKDOWN_KIND {
            cell.state = CellState::Done;
        } else {
            let runs = recipe.runs.entry(id.to_string()).or_default();
            runs.push(CellVersion {
                id: protocol::cell_id(),
                input: run.input,
                endpoint: Some(run.endpoint),
                model: Some(run.model),
                effort: run.effort,
                output: run.output,
                state: run.state,
                error: run.error,
                time: now(),
                settings: run.settings,
                used: run.used,
            });
            cell.versions = runs.clone();
            cell.current = Some(cell.versions.len() - 1);
            cell.agree();
            recipe.touched();
        }
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    /// A dragged cell, or, with none, an empty one of the dropdown's kind,
    /// as Shift+Enter at the last cell asks for.
    fn insert(&mut self, tab: &str, index: usize, cell: Option<Cell>, out: &mut Vec<AppMessage>) {
        // In a chain's recipe a new cell, or one brought in from elsewhere,
        // is a new step at the chain's end; a step's cell is never copied.
        if let Some(chain) = self.chain_index(tab) {
            self.active = chain;
            match cell {
                None => self.add_step(out),
                Some(cell) if cell.step.is_none() => self.bring(chain, cell, out),
                Some(_) => self.refuse(chain, STEP_NOT_COPIED, out),
            }
            return;
        }
        let cell = cell.unwrap_or_else(|| self.empty_cell());
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        if cell.kind.is_empty() {
            return;
        }
        recipe.snapshot();
        recipe.runs.insert(cell.id.clone(), cell.versions.clone());
        let index = index.min(recipe.cells.len());
        recipe.selected = Some(cell.id.clone());
        recipe.cells.insert(index, cell);
        recipe.touched();
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    fn select(&mut self, tab: &str, id: &str, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipe_mut(tab) else {
            return;
        };
        if !recipe.cells.iter().any(|cell| cell.id == id) {
            return;
        }
        recipe.selected = Some(id.to_string());
        let tab = tab.to_string();
        self.emit_tab(&tab, out);
    }

    fn request_run(&mut self, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get(self.active) else {
            return;
        };
        let Some(id) = recipe.selected.clone() else {
            return;
        };
        let Some(cell) = recipe.cells.iter().find(|cell| cell.id == id) else {
            return;
        };
        // A chain's Markdown block runs as any Markdown block does: it shows
        // rendered, its edit filed if one is waiting. It never runs its step.
        if self.in_brief(self.active) {
            let index = self.active;
            if let Some(found) = self.recipes[index].cells.iter_mut().find(|known| known.id == id) {
                found.state = CellState::Done;
            }
            let tab = self.recipes[index].id.clone();
            self.emit_tab(&tab, out);
            return;
        }
        if self.is_block(self.active, &id) {
            let waiting = !cell.input.is_empty();
            let index = self.active;
            if let Some(found) = self.recipes[index].cells.iter_mut().find(|known| known.id == id) {
                found.state = CellState::Done;
            }
            let tab = self.recipes[index].id.clone();
            self.emit_tab(&tab, out);
            if waiting {
                self.save_block(index, &id, out);
            }
            return;
        }
        // A step's cell runs as its step, through request.py, whatever it
        // holds. In a chain's recipe nothing else runs: a cell there that is
        // no step would go straight to its endpoint, outside the record.
        let runs = cell.step.is_some()
            || (recipe.chain.is_none()
                && (cell.kind == MARKDOWN_KIND
                    || ((cell.kind == TEXT_KIND || cell.kind == IMAGE_KIND) && !cell.prompt().trim().is_empty())));
        if !runs {
            return;
        }
        // In a project with a pipeline, a draft that would make something
        // becomes a step of the chain named after its recipe first, and then
        // runs through request.py, as the Studio session manager settled.
        if cell.step.is_none() && cell.kind != MARKDOWN_KIND && self.living_pipeline().is_some() {
            let tab = recipe.id.clone();
            self.adopt(tab, id, out);
            return;
        }
        out.push(AppMessage::RunCell {
            tab: recipe.id.clone(),
            cell: id,
            content: None,
            at: None,
        });
    }

    fn request_stop(&mut self, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get(self.active) else {
            return;
        };
        let Some(id) = recipe.selected.clone() else {
            return;
        };
        out.push(AppMessage::StopCell {
            tab: recipe.id.clone(),
            cell: id,
        });
    }

    fn undo(&mut self, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get_mut(self.active) else {
            return;
        };
        let Some(snap) = recipe.undo.pop() else {
            return;
        };
        recipe.redo.push(Snap {
            cells: recipe.cells.clone(),
            selected: recipe.selected.clone(),
        });
        recipe.cells = snap.cells;
        recipe.selected = snap.selected;
        recipe.attach_runs();
        recipe.touched();
        self.emit_cells(out);
    }

    fn redo(&mut self, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get_mut(self.active) else {
            return;
        };
        let Some(snap) = recipe.redo.pop() else {
            return;
        };
        recipe.undo.push(Snap {
            cells: recipe.cells.clone(),
            selected: recipe.selected.clone(),
        });
        recipe.cells = snap.cells;
        recipe.selected = snap.selected;
        recipe.attach_runs();
        recipe.touched();
        self.emit_cells(out);
    }

    fn close_tab(&mut self, tab: Option<&str>, out: &mut Vec<AppMessage>) {
        let Some(tab) = tab.or_else(|| self.recipes.get(self.active).map(|recipe| recipe.id.as_str())) else {
            return;
        };
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) else {
            return;
        };
        if self.project.is_some() {
            // Written first, so closing asks nothing. A recipe that could
            // not be written still asks.
            let _ = self.write_into_project(index);
        }
        if self.recipes[index].dirty {
            self.ask = Some(keep_ask());
            self.saving = None;
            self.quitting = false;
            self.closing = true;
            self.quit_rest.clear();
            self.active = index;
            out.push(AppMessage::Ask(keep_ask()));
            return;
        }
        self.remove_recipe(index);
        out.extend(self.declared());
    }

    fn remove_recipe(&mut self, index: usize) {
        self.recipes.remove(index);
        if self.recipes.is_empty() {
            self.push_recipe(None);
        } else if self.active >= self.recipes.len() {
            self.active = self.recipes.len() - 1;
        }
    }

    fn save_active(&mut self, copy: bool, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get(self.active) else {
            return;
        };
        if !copy && let Some(path) = recipe.path.clone() {
            self.write_at(self.active, &path, false, out);
            return;
        }
        let name = recipe
            .path
            .as_ref()
            .map(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| Some(format!("{}.smx", recipe.label)));
        self.ask_file(FileKind::Save, name, false, out);
    }

    fn ask_file(&mut self, kind: FileKind, name: Option<String>, then_quit: bool, out: &mut Vec<AppMessage>) {
        let id = format!("file-{}", self.next_file);
        self.next_file += 1;
        if kind == FileKind::Save {
            self.saving = Some(Saving {
                recipe: self.active,
                then_quit,
            });
        }
        self.file_id = Some(id.clone());
        out.push(AppMessage::File {
            id,
            kind,
            name,
            folder: self.project.as_ref().map(|folder| folder.display().to_string()),
            filter: Some(FileFilter {
                name: "Recipe".into(),
                extensions: vec!["smx".into()],
            }),
        });
    }

    fn file_result(&mut self, id: &str, path: Option<String>, out: &mut Vec<AppMessage>) {
        if self.file_id.as_deref() != Some(id) {
            return;
        }
        self.file_id = None;
        let Some(path) = path else {
            if self.saving.take().is_some_and(|saving| saving.then_quit) || self.quitting {
                self.cancel_quit(out);
            }
            self.saving = None;
            return;
        };
        let path = PathBuf::from(path);
        if let Some(saving) = self.saving.take() {
            self.write_at(saving.recipe, &path, saving.then_quit, out);
            return;
        }
        if !self.in_project(&path) {
            return;
        }
        // An Open.
        match read_recipe(&path) {
            Ok(read) => {
                let index = self.push_recipe(Some(path));
                self.recipes[index].load(read);
                out.push(AppMessage::Contents {
                    tab: self.recipes[index].id.clone(),
                    kind: ContentsKind::Cells,
                });
                self.emit_cells(out);
            }
            Err(reason) => out.push(unreadable(reason)),
        }
    }

    fn write_at(&mut self, index: usize, path: &Path, then_quit: bool, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get(index) else {
            return;
        };
        if let Err(reason) = write_recipe(path, &recipe.cells, recipe.selected.as_deref()) {
            out.push(AppMessage::Ask(Ask {
                id: "recipe-unwritten".into(),
                title: "This recipe could not be saved".into(),
                lines: vec![reason],
                buttons: vec![AskButton {
                    id: "ok".into(),
                    label: "OK".into(),
                }],
                dismiss: Some("ok".into()),
            }));
            return;
        }
        if let Some(recipe) = self.recipes.get_mut(index) {
            recipe.path = Some(path.to_path_buf());
            recipe.label = file_title(path);
            recipe.dirty = false;
        }
        out.extend(self.declared());
        if self.closing {
            self.closing = false;
            self.remove_recipe(index);
            out.extend(self.declared());
        } else if then_quit {
            self.advance_quit(out);
        }
    }

    fn note_quit(&mut self, out: &mut Vec<AppMessage>) {
        if self.quitting {
            return;
        }
        // A block still being filed is waited for, so its words are kept.
        if !self.block_waits.is_empty() {
            self.quit_after_blocks = true;
            return;
        }
        let dirty: Vec<usize> = self
            .recipes
            .iter()
            .enumerate()
            .filter(|(_, recipe)| recipe.dirty)
            .map(|(index, _)| index)
            .collect();
        if dirty.is_empty() {
            out.push(AppMessage::QuitReady);
            return;
        }
        self.quitting = true;
        self.active = dirty[0];
        self.quit_rest = dirty.into_iter().skip(1).collect();
        self.ask = Some(keep_ask());
        out.push(AppMessage::Ask(keep_ask()));
    }

    fn answer(&mut self, button: &str, out: &mut Vec<AppMessage>) {
        match button {
            "save" => self.save_active_for_quit(out),
            "discard" => {
                if self.closing {
                    self.closing = false;
                    self.remove_recipe(self.active);
                    out.extend(self.declared());
                } else if self.quitting {
                    self.advance_quit(out);
                }
            }
            _ => self.cancel_quit(out),
        }
    }

    fn save_active_for_quit(&mut self, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.get(self.active) else {
            return;
        };
        if let Some(path) = recipe.path.clone() {
            self.write_at(self.active, &path, self.quitting, out);
            return;
        }
        let name = Some(format!("{}.smx", recipe.label));
        self.ask_file(FileKind::Save, name, self.quitting, out);
    }

    fn advance_quit(&mut self, out: &mut Vec<AppMessage>) {
        if !self.quitting {
            if self.recipes.get(self.active).is_some_and(|recipe| recipe.dirty) {
                self.remove_recipe(self.active);
                out.extend(self.declared());
            }
            return;
        }
        let Some(next) = self.quit_rest.first().copied() else {
            self.quitting = false;
            out.push(AppMessage::QuitReady);
            return;
        };
        self.quit_rest.remove(0);
        self.active = next;
        self.ask = Some(keep_ask());
        out.push(AppMessage::Ask(keep_ask()));
    }

    fn cancel_quit(&mut self, out: &mut Vec<AppMessage>) {
        self.quitting = false;
        self.closing = false;
        self.quit_rest.clear();
        self.ask = None;
        out.extend(self.declared());
    }

    fn open_path(&mut self, path: Option<String>, out: &mut Vec<AppMessage>) {
        let Some(path) = path else {
            self.push_recipe(None);
            out.push(AppMessage::Contents {
                tab: self.recipes[self.active].id.clone(),
                kind: ContentsKind::Cells,
            });
            self.emit_cells(out);
            return;
        };
        // The brief, kept as its folder, opens read again from its pages.
        if self.is_brief_path(&path) {
            if self.open_brief(out).is_none() {
                out.push(unreadable(String::from("The project has no brief.")));
            }
            return;
        }
        // A chain's recipe, kept as `pipeline/<n>/canon.sql#<chain>`, opens
        // read again from the project's canon.
        if let Some((_, chain)) = protocol::canon::chain_of_path(&path) {
            let query = protocol::canon::chain_steps(chain);
            self.read_canon(query, Asked::Steps(chain.to_string(), true), out);
            return;
        }
        let path = PathBuf::from(path);
        match read_recipe(&path) {
            // A recipe whose cells all became steps of one chain opens as
            // that chain's recipe, so it is never adopted a second time.
            Ok(read) if adopted_chain(&read.cells).is_some() && self.living_pipeline().is_some() => {
                if let Some(chain) = adopted_chain(&read.cells) {
                    let query = protocol::canon::chain_steps(&chain);
                    self.read_canon(query, Asked::Steps(chain, true), out);
                }
            }
            Ok(read) => {
                let index = self.push_recipe(Some(path));
                self.recipes[index].load(read);
                out.push(AppMessage::Contents {
                    tab: self.recipes[index].id.clone(),
                    kind: ContentsKind::Cells,
                });
                self.emit_cells(out);
            }
            Err(reason) => out.push(unreadable(reason)),
        }
    }

    fn emit_cells(&mut self, out: &mut Vec<AppMessage>) {
        if let Some(recipe) = self.recipes.get(self.active) {
            let tab = recipe.id.clone();
            self.emit_tab(&tab, out);
        }
    }

    fn emit_tab(&self, tab: &str, out: &mut Vec<AppMessage>) {
        let Some(recipe) = self.recipes.iter().find(|recipe| recipe.id == tab) else {
            return;
        };
        out.push(AppMessage::Cells {
            tab: recipe.id.clone(),
            cells: recipe.cells.clone(),
            selected: recipe.selected.clone(),
        });
        out.extend(self.declared());
    }

    fn declared(&self) -> Vec<AppMessage> {
        let mut messages = vec![
            AppMessage::Toolbar(toolbar(&self.adding, self.in_chain(self.active), self.in_brief(self.active))),
            AppMessage::Menu { rows: menu(self.project.is_some(), &self.chains, !self.brief_pages().is_empty()) },
            AppMessage::Keys(keys()),
        ];
        if let Some(recipe) = self.recipes.get(self.active) {
            messages.push(AppMessage::Tabs(Tabs {
                tabs: self
                    .recipes
                    .iter()
                    .map(|recipe| TabEntry {
                        id: recipe.id.clone(),
                        label: recipe.label.clone(),
                        dirty: recipe.dirty,
                        close_waits: false,
                        path: recipe.path.as_ref().map(|path| path.display().to_string()),
                        saves: recipe.chain.is_none() && !recipe.brief,
                    })
                    .collect(),
                active: recipe.id.clone(),
                new_tab: Some(Action::new("new_recipe")),
                new_tab_tip: "New recipe".into(),
            }));
        }
        messages
    }
}

/// A run as the host reports it.
struct Run {
    input: Vec<CellPart>,
    endpoint: String,
    model: String,
    effort: Option<String>,
    state: CellState,
    output: Vec<CellPart>,
    error: Option<String>,
    settings: Option<serde_json::Value>,
    used: Vec<protocol::UsedItem>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

impl Recipe {
    fn active_index(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        self.cells.iter().position(|cell| cell.id == selected)
    }

    /// Every cell carries all its runs, whatever snapshot it came back
    /// from, and agrees with its current one.
    fn attach_runs(&mut self) {
        for cell in &mut self.cells {
            let runs = self.runs.get(&cell.id).cloned().unwrap_or_default();
            // A run made after this snapshot stays current: undo takes back
            // the steps around a run, never the run itself, so the newest
            // result keeps showing. Only a step that switched versions puts
            // an older one back.
            if runs.len() > cell.versions.len() {
                cell.current = Some(runs.len() - 1);
            }
            cell.versions = runs;
            cell.agree();
        }
        if self.active_index().is_none() {
            self.selected = self.cells.first().map(|cell| cell.id.clone());
        }
    }

    /// A recipe read from its file.
    fn load(&mut self, read: Read) {
        self.runs = read
            .cells
            .iter()
            .map(|cell| (cell.id.clone(), cell.versions.clone()))
            .collect();
        if !read.cells.is_empty() {
            self.cells = read.cells;
        }
        self.selected = read.selected;
        self.attach_runs();
    }

    /// A change that is the recipe's to write. A chain's recipe is its
    /// steps in canon.sql, so nothing of it is ever unwritten.
    fn touched(&mut self) {
        if self.chain.is_none() && !self.brief {
            self.dirty = true;
        }
    }

    fn snapshot(&mut self) {
        self.undo.push(Snap {
            cells: self.cells.clone(),
            selected: self.selected.clone(),
        });
        self.redo.clear();
    }
}

fn keep_ask() -> Ask {
    Ask {
        id: "keep-recipe".into(),
        title: "Keep this recipe?".into(),
        lines: vec!["The recipe has changes that are not saved.".into()],
        buttons: vec![
            AskButton {
                id: "save".into(),
                label: "Save".into(),
            },
            AskButton {
                id: "discard".into(),
                label: "Discard".into(),
            },
            AskButton {
                id: "cancel".into(),
                label: "Cancel".into(),
            },
        ],
        dismiss: Some("cancel".into()),
    }
}

/// The toolbar, as the owner's reference binds it from its start up to the
/// type dropdown: the pointer, +, cut, copy, paste, delete, run, stop, Run
/// All, and the dropdown, which shows the kind + adds.
/// The toolbar. In a chain's recipe, `chain`, + adds a step, which makes
/// an image or a written document, so its kinds are those, never "LLM".
fn toolbar(adding: &str, chain: bool, brief: bool) -> Toolbar {
    let button = |icon: &str, tip: &str, action: Option<&str>, enabled: bool, selected: bool| ToolItem::Button {
        icon: icon.into(),
        tip: tip.into(),
        enabled,
        selected,
        action: action.map(Action::new),
        menu: Vec::new(),
    };
    Toolbar {
        items: vec![
            // The only tool for now, always selected.
            button("cursor-pointer", "Select", None, true, true),
            // The brief's pages are project-brief's to add and remove.
            button("plus", "Add cell", Some("add_cell"), !brief, false),
            ToolItem::Separator,
            button("scissor", "Cut cell", Some("cut"), !brief, false),
            button("copy", "Copy cell", Some("copy"), true, false),
            button("paste-clipboard", "Paste cell", Some("paste"), !brief, false),
            button("trash", "Delete cell", Some("delete_cell"), !brief, false),
            ToolItem::Separator,
            button("play", "Run", Some("run"), true, false),
            button("square", "Stop", Some("stop"), true, false),
            // Run All waits for a later version.
            button("forward", "Run all", None, false, false),
            ToolItem::Separator,
        ]
        .into_iter()
        // What a new cell is; the brief adds none, so it has no such menu
        // and asks the assistant for project-brief's audit instead, as
        // rc-brief shows.
        .chain(std::iter::once(match (brief, chain) {
            (true, _) => ToolItem::Push { label: "Ask the assistant".into(), dark: false, enabled: true, action: Action::new("audit_brief") },
            (false, true) => ToolItem::Menu {
                icon: String::new(),
                label: if adding == IMAGE_KIND { "Image" } else { "Markdown" }.into(),
                enabled: true,
                rows: vec![row("Image", "kind_image"), row("Markdown", "kind_markdown")],
            },
            (false, false) => ToolItem::Menu {
                icon: String::new(),
                label: kind_label(adding).into(),
                enabled: true,
                rows: vec![row("LLM", "kind_text"), row("Markdown", "kind_markdown"), row("Image", "kind_image")],
            },
        }))
        .collect(),
        trailing: Vec::new(),
        options: Vec::new(),
        options_trailing: Vec::new(),
    }
}

/// A step the agent writes, as Skills records one.
const AGENT_ENDPOINT: &str = r#"{"kind": "agent"}"#;

/// Refusals in a chain's recipe, whose cells are the chain's steps: they
/// keep their places, as Skills numbers them, and are kept, since Skills
/// removes no step.
const NOT_MOVED: &str = "A chain's cells keep their places.";
const NOT_DELETED: &str = "A chain's cells are its steps, so they can't be deleted.";
const STEP_NOT_COPIED: &str = "A step's cell can't be copied into a chain.";

/// The notice when a recipe's cell cannot become a step, so the recipe
/// cannot join its chain, whichever cell was run: the cell, by its number,
/// with the reason under it.
fn blocks_adoption(number: usize) -> String {
    format!("Cell {number} keeps this recipe from joining its chain.")
}

/// A file name for `name`: lowercase letters and digits, words joined by
/// hyphens, as Last order's files are named.
fn slug(name: &str) -> String {
    let words: Vec<String> = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect();
    if words.is_empty() { String::from("block") } else { words.join("-") }
}

/// The word a new step is named with, "Untitled <word>", for the kind +
/// adds, in the conventions guide's cell kinds: an image, or else a written
/// document. "Page" is a brief page's alone.
fn step_word(kind: &str) -> &'static str {
    match kind {
        IMAGE_KIND => "Image",
        _ => "Document",
    }
}

/// A tab's notice cards, in the working area's bottom left: this one, or
/// none.
fn notices(tab: &str, notice: Option<protocol::Notice>) -> AppMessage {
    AppMessage::Notices { tab: tab.to_string(), notices: notice.into_iter().collect(), corner: protocol::NoticeCorner::BottomLeft }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        MARKDOWN_KIND => "Markdown",
        IMAGE_KIND => "Image",
        _ => "LLM",
    }
}

/// The menu. In a project every change is written by itself, so Save and
/// Save As are not offered.
fn menu(in_project: bool, chains: &[protocol::canon::Chain], brief: bool) -> Vec<MenuEntry> {
    let mut rows = vec![row("New recipe", "new_recipe"), row("Open recipe…", "open")];
    // Each chain of the project's living pipeline, in order, opens as a
    // recipe, as the 3D Viewport's Open place lists its places.
    if in_project {
        let listed: Vec<MenuEntry> = chains
            .iter()
            .map(|chain| MenuEntry {
                action: Some(Action { id: "open_chain".into(), arg: Some(serde_json::Value::String(chain.name.clone())) }),
                ..row(if chain.title.is_empty() { &chain.name } else { &chain.title }, "open_chain")
            })
            .collect();
        rows.push(MenuEntry { enabled: !listed.is_empty(), action: None, submenu: listed, ..row("Open chain", "open_chain") });
        rows.push(MenuEntry { enabled: brief, ..row("Open brief", "open_brief") });
    }
    if !in_project {
        rows.push(row("Save", "save"));
        rows.push(row("Save as", "save_as"));
    }
    rows.push(row("Undo", "undo"));
    rows.push(row("Redo", "redo"));
    rows
}

fn row(label: &str, id: &str) -> MenuEntry {
    MenuEntry {
        tip: None,
        label: label.into(),
        icon: None,
        enabled: true,
        divider: false,
        action: Some(Action::new(id)),
        submenu: Vec::new(),
        rename: false,
    }
}

/// The recipe's own keys, as Jupyter's command mode has them. The host
/// sends them only while no text is being edited.
fn keys() -> Keys {
    let chord = |key: &str, command: bool, shift: bool| Chord {
        key: key.into(),
        command,
        shift: Some(shift),
        alt: false,
    };
    let bind = |chord: Chord, then: Vec<Chord>, action: &str| protocol::Binding {
        chord,
        then,
        action: Action::new(action),
    };
    Keys {
        bindings: vec![
            bind(chord("Z", true, false), Vec::new(), "undo"),
            bind(chord("Z", true, true), Vec::new(), "redo"),
            bind(chord("Z", false, false), Vec::new(), "undo"),
            bind(chord("Z", false, true), Vec::new(), "redo"),
            bind(chord("A", false, false), Vec::new(), "add_above"),
            bind(chord("B", false, false), Vec::new(), "add_below"),
            bind(chord("M", false, false), Vec::new(), "kind_markdown"),
            bind(chord("L", false, false), Vec::new(), "kind_text"),
            bind(chord("D", false, false), vec![chord("D", false, false)], "delete_cell"),
        ],
        copy: Some(Action::new("copy")),
        cut: Some(Action::new("cut")),
        paste: Some(Action::new("paste")),
    }
}

fn file_title(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| protocol::untitled(WORD))
}

/// True when the file is a recipe this application can open.
pub fn claims(path: &Path) -> bool {
    protocol::canon::chain_of_path(&path.to_string_lossy()).is_some_and(|(file, _)| Path::new(file).is_file()) || read_recipe(path).is_ok()
}

/// The question a recipe that cannot be opened asks, saying why.
fn unreadable(reason: String) -> AppMessage {
    AppMessage::Ask(Ask {
        id: "recipe-unreadable".into(),
        title: "This recipe could not be opened".into(),
        lines: vec![reason],
        buttons: vec![AskButton { id: "ok".into(), label: "OK".into() }],
        dismiss: Some("ok".into()),
    })
}

/// A recipe file: version 2, or version 1, as 0.5 saved it, whose
/// cells with a result each become one run.
pub fn read_recipe(path: &Path) -> Result<Read, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let file: RecipeFile = serde_json::from_str(&text).map_err(|_| {
        String::from("It is not a recipe, or it is damaged.")
    })?;
    let mut cells = file.cells;
    match file.version {
        1 => {
            for cell in &mut cells {
                if cell.versions.is_empty() && !cell.output.is_empty() {
                    cell.versions.push(CellVersion {
                        id: protocol::cell_id(),
                        input: cell.input.clone(),
                        endpoint: cell.endpoint.clone(),
                        model: cell.model.clone(),
                        effort: cell.effort.clone(),
                        output: cell.output.clone(),
                        state: cell.state,
                        error: cell.error.clone(),
                        time: 0,
                        settings: cell.settings.clone(),
                        used: Vec::new(),
                    });
                    cell.current = Some(0);
                }
            }
        }
        VERSION => {}
        other => {
            return Err(format!(
                "It is version {other} of a recipe, and this Recipe Creation reads version {VERSION}."
            ));
        }
    }
    for cell in &mut cells {
        cell.agree();
    }
    Ok(Read { cells, selected: file.selected })
}

pub fn write_recipe(path: &Path, cells: &[Cell], selected: Option<&str>) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    let file = RecipeFile {
        version: VERSION,
        cells: cells.to_vec(),
        selected: selected.map(String::from),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    std::fs::write(&partial, text).map_err(|error| error.to_string())?;
    std::fs::rename(&partial, path).map_err(|error| {
        let _ = std::fs::remove_file(&partial);
        error.to_string()
    })
}

/// One line of the protocol, and the lines to write back.
pub fn respond(session: &mut Session, line: &str) -> Vec<String> {
    let Ok(message) = protocol::parse_host_message(line) else {
        return Vec::new();
    };
    if matches!(message, HostMessage::Shutdown) {
        return Vec::new();
    }
    session
        .handle(message)
        .iter()
        .map(protocol::encode_app_message)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(messages: &[AppMessage]) -> Vec<String> {
        messages.iter().map(protocol::encode_app_message).collect()
    }

    fn cells_of(message: &AppMessage) -> Option<&[Cell]> {
        match message {
            AppMessage::Cells { cells, .. } => Some(cells),
            _ => None,
        }
    }

    fn command(session: &mut Session, id: &str) -> Vec<AppMessage> {
        session.handle(HostMessage::Command {
            id: id.into(),
            tab: Some("1".into()),
            arg: None,
            node: None,
            viewport: [800.0, 600.0],
        })
    }

    /// The last cells report, and the selected cell's id.
    fn last_cells(messages: &[AppMessage]) -> (Vec<Cell>, Option<String>) {
        messages
            .iter()
            .rev()
            .find_map(|message| match message {
                AppMessage::Cells { cells, selected, .. } => Some((cells.clone(), selected.clone())),
                _ => None,
            })
            .expect("no cells report")
    }

    fn text(words: &str) -> Vec<CellPart> {
        vec![CellPart::Text { text: words.into() }]
    }

    fn run(session: &mut Session, cell: &str, prompt: &str, result: &str) -> Vec<AppMessage> {
        session.handle(HostMessage::CellResult {
            tab: "1".into(),
            cell: cell.into(),
            input: text(prompt),
            endpoint: "openrouter".into(),
            model: "stand-in/model".into(),
            effort: Some("medium".into()),
            state: CellState::Done,
            output: text(result),
            error: None,
            settings: None,
            used: Vec::new(),
            at: None,
        })
    }

    /// No host: a recipe keeps every run as a version, made from the prompt
    /// that ran; back and forward switch versions; undo and redo never add or
    /// remove a run; a deleted cell comes back with its runs; cut and paste,
    /// Markdown, saving with the active cell, and reopening all hold.
    #[test]
    fn a_recipe_is_kept_with_no_host() {
        let dir = std::env::temp_dir().join(format!("inpainter-recipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keeper.smx");
        let mut session = Session::launch();
        let greeting = session.greeting();
        assert!(greeting.iter().any(|message| matches!(message, AppMessage::Contents { kind: ContentsKind::Cells, .. })));
        assert!(greeting.iter().any(|message| matches!(
            message,
            AppMessage::Tabs(tabs) if tabs.tabs[0].label == "Untitled Recipe"
        )));

        // A new recipe has one empty LLM cell, active.
        let (cells, selected) = last_cells(&session.handle(HostMessage::EditCell {
            tab: "1".into(),
            cell: session.recipes[0].cells[0].id.clone(),
            input: text("A lighthouse keeper."),
            settings: None,
            endpoint: None,
            model: None,
        }));
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].kind, TEXT_KIND);
        let first = cells[0].id.clone();
        assert_eq!(selected.as_deref(), Some(first.as_str()));

        // Three runs, three versions, the last current.
        run(&mut session, &first, "A lighthouse keeper.", "One.");
        run(&mut session, &first, "A lighthouse keeper.", "Two.");
        let (cells, _) = last_cells(&run(&mut session, &first, "A lighthouse keeper.", "Three."));
        assert_eq!(cells[0].versions.len(), 3);
        assert_eq!(cells[0].current, Some(2));
        assert_eq!(cells[0].result_text(), "Three.");

        // Back to version 2; an edit; a run from there adds a 4th at the end,
        // holding the prompt that ran, not a later edit.
        let (cells, _) = last_cells(&session.handle(HostMessage::SetVersion { tab: "1".into(), cell: first.clone(), index: 1 }));
        assert_eq!((cells[0].current, cells[0].result_text().as_str()), (Some(1), "Two."));
        session.handle(HostMessage::EditCell { tab: "1".into(), cell: first.clone(), input: text("A darker keeper."), settings: None, endpoint: None, model: None });
        let (cells, _) = last_cells(&run(&mut session, &first, "A darker keeper.", "Four."));
        assert_eq!(cells[0].versions.len(), 4);
        assert_eq!(cells[0].current, Some(3));
        assert_eq!(cells[0].versions[3].input, text("A darker keeper."));
        let ids: std::collections::HashSet<_> = cells[0].versions.iter().map(|version| version.id.clone()).collect();
        assert_eq!(ids.len(), 4, "versions share an id");

        // Undo and redo, every step back to the start and forward again,
        // never change the number of runs.
        // The three steps: the first edit, the switch to version 2, and the
        // second edit.
        for _ in 0..3 {
            let (cells, _) = last_cells(&command(&mut session, "undo"));
            assert_eq!(cells[0].versions.len(), 4, "undo removed a run");
        }
        assert!(command(&mut session, "undo").is_empty(), "a run was an undo step");
        for _ in 0..3 {
            let (cells, _) = last_cells(&command(&mut session, "redo"));
            assert_eq!(cells[0].versions.len(), 4, "redo changed the runs");
        }

        // Add a Markdown cell below; running it shows it rendered, makes no
        // version, and showing its source again is not a version either.
        command(&mut session, "kind_markdown");
        let (cells, selected) = last_cells(&command(&mut session, "add_cell"));
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[1].kind, MARKDOWN_KIND);
        let notes = cells[1].id.clone();
        assert_eq!(selected.as_deref(), Some(notes.as_str()));
        session.handle(HostMessage::EditCell { tab: "1".into(), cell: notes.clone(), input: text("# The Last Signal"), settings: None, endpoint: None, model: None });
        let (cells, _) = last_cells(&session.handle(HostMessage::CellResult {
            tab: "1".into(),
            cell: notes.clone(),
            input: Vec::new(),
            endpoint: String::new(),
            model: String::new(),
            effort: None,
            state: CellState::Done,
            output: Vec::new(),
            error: None,
            settings: None,
            used: Vec::new(),
            at: None,
        }));
        assert_eq!((cells[1].state, cells[1].versions.len()), (CellState::Done, 0));
        let (cells, _) = last_cells(&session.handle(HostMessage::ShowSource { tab: "1".into(), cell: notes.clone() }));
        assert_eq!(cells[1].state, CellState::Idle);

        // Move the LLM cell below the Markdown cell, then delete it and undo:
        // it comes back with all four runs.
        let (cells, _) = last_cells(&session.handle(HostMessage::MoveCell { tab: "1".into(), cell: first.clone(), to: 1 }));
        assert_eq!(cells[1].id, first);
        let (cells, _) = last_cells(&session.handle(HostMessage::DeleteCell { tab: "1".into(), cell: first.clone() }));
        assert_eq!(cells.len(), 1);
        let (cells, _) = last_cells(&command(&mut session, "undo"));
        let back = cells.iter().find(|cell| cell.id == first).expect("the deleted cell did not come back");
        assert_eq!(back.versions.len(), 4);

        // Copy and paste: a new id, `from` the source, runs under new ids.
        session.handle(HostMessage::SelectCell { tab: "1".into(), cell: first.clone() });
        command(&mut session, "copy");
        let (cells, selected) = last_cells(&command(&mut session, "paste"));
        let pasted = cells.iter().find(|cell| Some(&cell.id) == selected.as_ref()).unwrap();
        assert_ne!(pasted.id, first);
        assert_eq!(pasted.from.as_deref(), Some(first.as_str()));
        assert_eq!(pasted.versions.len(), 4);
        assert!(pasted.versions.iter().all(|version| !ids.contains(&version.id)));

        // Save with the active cell, and reopen as it was.
        let saved = command(&mut session, "save");
        let AppMessage::File { id, kind: FileKind::Save, .. } = &saved[0] else {
            panic!("save asked for a file, got {}", lines_of(&saved).join(""));
        };
        session.handle(HostMessage::FileResult { id: id.clone(), path: Some(path.display().to_string()) });
        let read = read_recipe(&path).unwrap();
        assert_eq!(read.selected, selected);
        let mut again = Session::restored();
        let (cells, reselected) = last_cells(&again.handle(HostMessage::Open { path: Some(path.display().to_string()) }));
        assert_eq!(reselected, selected);
        let reopened = cells.iter().find(|cell| cell.id == first).unwrap();
        assert_eq!((reopened.versions.len(), reopened.current), (4, Some(3)));
        assert_eq!(reopened.prompt(), "A darker keeper.");
        assert_eq!(reopened.effort.as_deref(), Some("medium"), "the effort a run had was lost");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Undo after a run keeps that run's result showing, and a run that ends
    /// after its cell was deleted comes back with the cell.
    #[test]
    fn undo_never_hides_or_loses_a_run() {
        let mut session = Session::launch();
        let id = session.recipes[0].cells[0].id.clone();
        session.handle(HostMessage::EditCell { tab: "1".into(), cell: id.clone(), input: text("p1"), settings: None, endpoint: None, model: None });
        run(&mut session, &id, "p1", "R1");
        session.handle(HostMessage::EditCell { tab: "1".into(), cell: id.clone(), input: text("p2"), settings: None, endpoint: None, model: None });
        run(&mut session, &id, "p2", "R2");
        let (cells, _) = last_cells(&command(&mut session, "undo"));
        assert_eq!(cells[0].result_text(), "R2", "undo showed an older run");
        assert_eq!(cells[0].current, Some(1));

        command(&mut session, "add_cell");
        let doomed = session.recipes[0].cells[1].id.clone();
        session.handle(HostMessage::DeleteCell { tab: "1".into(), cell: doomed.clone() });
        run(&mut session, &doomed, "late", "Arrived after the delete.");
        let (cells, _) = last_cells(&command(&mut session, "undo"));
        let back = cells.iter().find(|cell| cell.id == doomed).expect("the cell did not come back");
        assert_eq!(back.versions.len(), 1, "the run that ended after the delete was lost");
    }

    /// A recipe made with + reports its one cell.
    #[test]
    fn a_new_recipe_reports_its_cell() {
        let mut session = Session::launch();
        let (cells, selected) = last_cells(&command(&mut session, "new_recipe"));
        assert_eq!(cells.len(), 1);
        assert_eq!(selected.as_deref(), Some(cells[0].id.as_str()));
        let (cells, _) = last_cells(&session.handle(HostMessage::Open { path: None }));
        assert_eq!(cells.len(), 1);
    }

    /// Deleting the last cell leaves one empty cell, active.
    #[test]
    fn the_last_cell_deleted_leaves_an_empty_one() {
        let mut session = Session::launch();
        let only = session.recipes[0].cells[0].id.clone();
        let (cells, selected) = last_cells(&session.handle(HostMessage::DeleteCell { tab: "1".into(), cell: only.clone() }));
        assert_eq!(cells.len(), 1);
        assert_ne!(cells[0].id, only);
        assert_eq!(selected.as_deref(), Some(cells[0].id.as_str()));
    }

    /// A recipe saved by 0.5, version 1, opens, each result as one version.
    #[test]
    fn a_version_one_recipe_opens() {
        let dir = std::env::temp_dir().join(format!("inpainter-recipe-v1-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.smx");
        let mut cell = Cell::text("old-1", "A keeper.");
        cell.output = text("He kept it.");
        cell.state = CellState::Done;
        std::fs::write(&path, serde_json::json!({"version": 1, "cells": [cell]}).to_string()).unwrap();
        let read = read_recipe(&path).unwrap();
        assert_eq!(read.cells[0].versions.len(), 1);
        assert_eq!(read.cells[0].current, Some(0));
        assert_eq!(read.cells[0].result_text(), "He kept it.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Catches a change to the file's keys or version: a recipe that 0.13
    /// saved, a real file from its programs, opens with every cell, run, and
    /// the active cell. The file is only read.
    #[test]
    fn a_recipe_0_13_saved_opens_with_its_cells() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../host/tests/fixtures/v0.13/project/pitch.smx");
        let before = std::fs::read(&path).unwrap();
        let mut session = Session::restored();
        let replies = session.handle(HostMessage::Open { path: Some(path.display().to_string()) });
        let (cells, selected) = last_cells(&replies);
        assert_eq!(cells.len(), 2, "{}", lines_of(&replies).join(""));
        assert_eq!(cells[0].id, "5b7e0c1e-0000-4000-8000-000000000201");
        assert_eq!((cells[0].kind.as_str(), cells[0].versions.len(), cells[0].current), (TEXT_KIND, 3, Some(1)));
        assert!(cells[0].result_text().starts_with("A lonely lighthouse keeper"), "{}", cells[0].result_text());
        assert_eq!(cells[1].kind, MARKDOWN_KIND);
        assert!(cells[1].prompt().starts_with("## The Last Signal"));
        assert_eq!(selected.as_deref(), Some("5b7e0c1e-0000-4000-8000-000000000201"));
        assert_eq!(session.recipes[0].label, "pitch");
        assert!(!session.recipes[0].dirty);
        assert_eq!(std::fs::read(&path).unwrap(), before, "the 0.13 file was changed");
    }

    #[test]
    fn a_storyboard_file_is_not_a_recipe() {
        let dir = std::env::temp_dir().join(format!("inpainter-recipe-claim-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("note.smx");
        std::fs::write(&path, r#"{"format_version":1,"nodes":[]}"#).unwrap();
        assert!(!claims(&path));
        std::fs::write(&path, r#"{"version":1,"cells":[]}"#).unwrap();
        assert!(claims(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn project_folder(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inpainter-recipe-project-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    /// A launched session inside `folder`, its recipe changed.
    fn changed_in(folder: &Path) -> Session {
        let mut session = Session::launch();
        let _ = session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let _ = command(&mut session, "add_cell");
        session
    }

    fn recipes(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".smx"))
            .collect();
        names.sort();
        names
    }

    /// Catches a recipe that waits for Save, or two sessions writing one
    /// file: a second after a change it is in the project's folder, and a
    /// second recipe of the same name gets the next free name.
    #[test]
    fn a_recipe_is_written_into_the_project_by_itself() {
        let folder = project_folder("written");
        let mut first = changed_in(&folder);
        first.write_due(Instant::now());
        assert!(recipes(&folder).is_empty(), "written before a second passed");
        first.write_due(Instant::now() + WRITE_AFTER * 2);
        assert_eq!(recipes(&folder), vec!["Untitled Recipe.smx".to_string()]);
        let written = std::fs::read(folder.join("Untitled Recipe.smx")).unwrap();
        let mut second = changed_in(&folder);
        second.write_due(Instant::now() + WRITE_AFTER * 2);
        assert_eq!(
            recipes(&folder),
            vec!["Untitled Recipe 2.smx".to_string(), "Untitled Recipe.smx".to_string()]
        );
        assert_eq!(std::fs::read(folder.join("Untitled Recipe.smx")).unwrap(), written);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Catches a `keep` that never writes, a failed write reported as kept,
    /// Save offered in a project, and a path from outside it opened.
    #[test]
    fn a_project_recipe_keeps_and_refuses() {
        let folder = project_folder("keep");
        let mut session = changed_in(&folder);
        let replies = session.handle(HostMessage::Keep { tab: "1".into() });
        let expected = folder.join("Untitled Recipe.smx").display().to_string();
        assert!(replies.iter().any(|reply| matches!(reply, AppMessage::Kept { path: Some(path), error: None, .. } if *path == expected)));
        let labels: Vec<String> = menu(true, &[], false).into_iter().map(|row| row.label).collect();
        assert!(!labels.iter().any(|label| label.starts_with("Save")), "{labels:?}");

        let outside = project_folder("outside").join("Elsewhere.smx");
        write_recipe(&outside, &[], None).unwrap();
        let before = session.recipes.len();
        let _ = session.handle(HostMessage::Open { path: Some(outside.display().to_string()) });
        assert_eq!(session.recipes.len(), before, "a recipe from outside the project opened");

        let locked = project_folder("locked");
        let mut failing = changed_in(&locked);
        let mut permissions = std::fs::metadata(&locked).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&locked, permissions.clone()).unwrap();
        let replies = failing.handle(HostMessage::Keep { tab: "1".into() });
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(&locked, permissions);
        assert!(replies.iter().any(|reply| matches!(reply, AppMessage::Kept { error: Some(_), .. })), "a failed write was reported as kept");
        assert!(failing.recipes[0].dirty, "the change was lost");
        for dir in [folder, locked, outside.parent().unwrap().to_path_buf()] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A chain of the project's living pipeline opens as a recipe: listed
    /// under Open chain, its steps read as one cell per order, each a step's
    /// cell with nothing of its own, and never written to a file.
    #[test]
    fn a_chain_opens_as_a_recipe_of_its_steps() {
        let folder = project_folder("chain");
        std::fs::create_dir_all(folder.join("pipeline/001")).unwrap();
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        let mut session = Session::launch();
        let out = session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let Some(AppMessage::ReadCanon { id, query }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else {
            panic!("the chains were not read");
        };
        assert_eq!(query, protocol::canon::CHAINS);
        let out = session.handle(HostMessage::CanonRows { id, rows: vec![serde_json::json!({ "name": "Otis", "order": 3, "title": "" })], error: None });
        let Some(AppMessage::Menu { rows }) = out.iter().find(|message| matches!(message, AppMessage::Menu { .. })).cloned() else {
            panic!("no menu");
        };
        let open = rows.iter().find(|row| row.label == "Open chain").expect("Open chain");
        assert_eq!(open.submenu.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(), ["Otis"]);
        let action = open.submenu[0].action.clone().unwrap();
        let out = session.handle(HostMessage::Command { id: action.id, tab: None, arg: action.arg, node: None, viewport: [0.0, 0.0] });
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else {
            panic!("the chain's steps were not read");
        };
        let steps = vec![
            serde_json::json!({ "chain": "Otis", "order": 1, "name": "model sheet", "skill": "generate-model-sheet", "artifact": "Otis: model sheet", "endpoint": "openai-image-edit", "file": "library/otis.png" }),
            serde_json::json!({ "chain": "Otis", "order": 1, "name": "model sheet (2)", "skill": "generate-model-sheet", "artifact": "Otis: model sheet (2)", "endpoint": "openai-image-edit", "file": "" }),
            serde_json::json!({ "chain": "Otis", "order": 2, "name": "the line, voice take", "skill": "generate-voice", "artifact": "Otis: the line, voice take", "endpoint": "fal", "file": "library/line.wav" }),
        ];
        let out = session.handle(HostMessage::CanonRows { id, rows: steps, error: None });
        let (cells, _) = last_cells(&out);
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].step, Some(protocol::StepRef { chain: "Otis".into(), step: "model sheet".into() }));
        assert_eq!((cells[0].kind.as_str(), cells[1].kind.as_str()), (protocol::IMAGE_KIND, protocol::SOUND_KIND));
        assert!(cells.iter().all(|cell| !cell.copies_its_step()));
        let Some(AppMessage::Tabs(tabs)) = out.iter().rev().find(|message| matches!(message, AppMessage::Tabs(_))).cloned() else {
            panic!("no tabs");
        };
        let shown = tabs.tabs.iter().find(|tab| tab.id == tabs.active).unwrap();
        assert_eq!((shown.label.as_str(), shown.saves), ("Otis", false));
        // Kept as the chain in the living pipeline, so it comes back after a
        // restart, read again from canon.sql.
        assert_eq!(shown.path.as_deref(), Some(folder.join("pipeline/002/canon.sql#Otis").display().to_string()).as_deref());
        let mut restored = Session::restored();
        restored.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = restored.handle(HostMessage::Open { path: shown.path.clone() });
        let Some(AppMessage::ReadCanon { id, query }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else {
            panic!("the chain was not read again");
        };
        assert_eq!(query, protocol::canon::chain_steps("Otis"));
        // A chain that is gone answers as a missing file does.
        let out = restored.handle(HostMessage::CanonRows { id, rows: Vec::new(), error: None });
        assert!(out.iter().any(|message| matches!(message, AppMessage::Ask(ask) if ask.id == "recipe-unreadable")));
        // Never written: its steps are its record.
        session.write_due(Instant::now() + WRITE_AFTER * 2);
        assert!(recipes(&folder).iter().all(|name| name != "Otis.smx"), "{:?}", recipes(&folder));
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A chain's recipe records each edit as a step or refuses it: a new
    /// cell is a new step at the chain's end, asked with `edit_step`;
    /// moving, deleting, and bringing in a cell are refused; and no cell
    /// there runs unless it is a step. Read again, every cell has its step.
    #[test]
    fn a_chains_recipe_records_or_refuses_its_edits() {
        let folder = project_folder("chain-edits");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        let mut session = Session::launch();
        let out = session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let reads: Vec<(String, String)> = out.iter().filter_map(|message| match message {
            AppMessage::ReadCanon { id, query } => Some((id.clone(), query.clone())),
            _ => None,
        }).collect();
        let film = reads.iter().find(|(_, query)| query == protocol::canon::FILMS).expect("the film was not read").0.clone();
        session.handle(HostMessage::CanonRows { id: film, rows: vec![serde_json::json!({ "name": "Last order" })], error: None });
        let artifacts = reads.iter().find(|(_, query)| query == protocol::canon::ARTIFACT_FILES).expect("the artifacts were not read").0.clone();
        session.handle(HostMessage::CanonRows { id: artifacts, rows: vec![serde_json::json!({ "artifact": "Otis: model sheet", "file": "library/otis.png" })], error: None });
        let steps = vec![
            serde_json::json!({ "chain": "Otis", "order": 1, "name": "model sheet", "skill": "generate-model-sheet", "artifact": "Otis: model sheet", "endpoint": "openai-image-edit", "file": "library/otis.png" }),
            serde_json::json!({ "chain": "Otis", "order": 1, "name": "model sheet (2)", "skill": "generate-model-sheet", "artifact": "Otis: model sheet (2)", "endpoint": "openai-image-edit", "file": "" }),
            serde_json::json!({ "chain": "Otis", "order": 2, "name": "the line, voice take", "skill": "generate-voice", "artifact": "Otis: the line, voice take", "endpoint": "fal", "file": "library/line.wav" }),
        ];
        let read_chain = |session: &mut Session, out: &[AppMessage], rows: Vec<serde_json::Value>| {
            let Some(AppMessage::ReadCanon { id, query }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else {
                panic!("the chain was not read");
            };
            assert_eq!(query, protocol::canon::chain_steps("Otis"));
            session.handle(HostMessage::CanonRows { id, rows, error: None })
        };
        let out = session.handle(HostMessage::Command { id: "open_chain".into(), tab: None, arg: Some(serde_json::json!("Otis")), node: None, viewport: [0.0, 0.0] });
        let out = read_chain(&mut session, &out, steps.clone());
        let (cells, _) = last_cells(&out);
        let tab = session.recipes[session.active].id.clone();
        let on = |session: &mut Session, id: &str| session.handle(HostMessage::Command { id: id.into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        let refused = |out: &[AppMessage], reason: &str| {
            assert!(out.iter().any(|message| matches!(message, AppMessage::Notices { notices, .. } if notices.iter().any(|notice| notice.text == reason))), "{out:?}");
            assert!(!out.iter().any(|message| matches!(message, AppMessage::Cells { .. })), "{out:?}");
        };

        // + asks for a new step at the chain's end, and shows nothing until
        // it is recorded.
        on(&mut session, "kind_image");
        let out = on(&mut session, "add_cell");
        let Some(AppMessage::EditStep { id, tab: asked, step, order, artifact, skill, script, refs, endpoint, runs_as, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no step was asked for: {out:?}");
        };
        // It runs where a new Image cell does, which the host fills in.
        assert_eq!(runs_as.map(|runs_as| (runs_as.endpoint, runs_as.kind)), Some((String::new(), protocol::IMAGE_KIND.to_string())));
        assert_eq!((asked.as_str(), step.chain.as_str(), step.step.as_str(), order), (tab.as_str(), "Otis", "Untitled Image", Some(3)));
        assert_eq!(artifact.as_deref(), Some("Last order: Untitled Image"));
        assert_eq!((skill, script, refs, endpoint), (None, None, None, None));
        assert!(!out.iter().any(|message| matches!(message, AppMessage::Cells { .. })));
        // The user's no is said, and nothing changes.
        let out = session.handle(HostMessage::StepEdited { id, error: Some("Not run.".into()) });
        refused(&out, "Not run.");
        // Recorded, the chain is read again and the new cell shows active.
        let out = on(&mut session, "add_below");
        let Some(AppMessage::EditStep { id, step, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no step was asked for");
        };
        assert_eq!(step.step, "Untitled Image");
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        let mut recorded = steps.clone();
        recorded.push(serde_json::json!({ "chain": "Otis", "order": 3, "name": "Untitled Image", "skill": "", "artifact": "Last order: Untitled Image", "endpoint": "", "file": "" }));
        let out = read_chain(&mut session, &out, recorded.clone());
        let (cells_now, selected) = last_cells(&out);
        assert_eq!(cells_now.len(), cells.len() + 1);
        assert_eq!(selected.as_deref(), Some("Otis/3"));
        // A second new cell takes the next free name.
        let out = on(&mut session, "add_above");
        assert!(out.iter().any(|message| matches!(message, AppMessage::EditStep { step, order: Some(4), .. } if step.step == "Untitled Image 2")));

        // Moving, deleting, cutting, and pasting a step's cell are refused.
        let first = cells_now[0].id.clone();
        refused(&session.handle(HostMessage::MoveCell { tab: tab.clone(), cell: first.clone(), to: 1 }), NOT_MOVED);
        refused(&session.handle(HostMessage::DeleteCell { tab: tab.clone(), cell: first.clone() }), NOT_DELETED);
        refused(&on(&mut session, "cut"), NOT_DELETED);
        refused(&on(&mut session, "paste"), STEP_NOT_COPIED);

        // A conversation's cell dropped in becomes a step after those asked
        // for: its files in work/ are filed first, then the step holds its
        // prompt and references, and what it made is put in use.
        let mut dropped = Cell::text(protocol::cell_id(), "The keeper at the counter.");
        dropped.kind = protocol::IMAGE_KIND.to_string();
        dropped.input.push(CellPart::Path { path: "work/images/pose.png".into(), media_type: "image/png".into(), role: Some("Reference, the pose".into()), field: None });
        dropped.input.push(CellPart::Path { path: "library/otis.png".into(), media_type: "image/png".into(), role: None, field: None });
        dropped.output = vec![CellPart::Path { path: folder.join("work/images/keeper.png").display().to_string(), media_type: "image/png".into(), role: None, field: None }];
        dropped.endpoint = Some("openrouter".into());
        dropped.model = Some("openai/gpt-image-2.5-sunburst".into());
        let out = session.handle(HostMessage::InsertCell { tab: tab.clone(), index: 0, cell: Some(dropped) });
        let filing = |out: &[AppMessage]| -> Vec<(String, Vec<String>, String)> {
            out.iter().filter_map(|message| match message {
                AppMessage::FileResource { path, from, id: Some(id), .. } => Some((path.clone(), from.clone(), id.clone())),
                _ => None,
            }).collect()
        };
        let filed = |path: &str| path.replace("work/images/", "prompts/resources/2026-11-20_10-00-");
        // Its reference in work/ first, from nothing.
        let first = filing(&out);
        assert_eq!(first.iter().map(|(path, from, _)| (path.as_str(), from.len())).collect::<Vec<_>>(), [("work/images/pose.png", 0)]);
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditStep { .. })));
        // Then what it made, from the files its references name, as Skills'
        // check of a take asks.
        let out = session.handle(HostMessage::Filed { id: first[0].2.clone(), file: filed(&first[0].0), error: None });
        let second = filing(&out);
        assert_eq!(second.len(), 1);
        assert_eq!((second[0].0.as_str(), second[0].1.clone()), ("work/images/keeper.png", vec!["prompts/resources/2026-11-20_10-00-pose.png".to_string(), "library/otis.png".to_string()]));
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditStep { .. })));
        let out = session.handle(HostMessage::Filed { id: second[0].2.clone(), file: filed(&second[0].0), error: None });
        let Some(AppMessage::EditStep { id, step, order, template, refs, artifact, runs_as, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no step was asked for: {out:?}");
        };
        // Untitled Image 2 at 4 is still asked for, so this is 5.
        assert_eq!((step.step.as_str(), order, artifact.as_deref()), ("Untitled Image 3", Some(5), Some("Last order: Untitled Image 3")));
        assert_eq!(template.as_deref(), Some("The keeper at the counter."));
        let refs: serde_json::Value = serde_json::from_str(&refs.unwrap()).unwrap();
        // A reference to a published artifact's file names the artifact, as
        // steps name canon, so touches follows it; a new file stays a file.
        assert_eq!(refs, serde_json::json!([{ "file": "prompts/resources/2026-11-20_10-00-pose.png", "role": "Reference, the pose" }, { "artifact": "Otis: model sheet" }]));
        // It runs where the cell ran, which the host records as Skills' request.
        let runs_as = runs_as.expect("no endpoint");
        assert_eq!((runs_as.endpoint.as_str(), runs_as.model.as_deref(), runs_as.kind.as_str()), ("openrouter", Some("openai/gpt-image-2.5-sunburst"), protocol::IMAGE_KIND));
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        // Put in use only once the chain's read shows its cell, since the
        // host finds the cell's step among the cells declared.
        assert!(!out.iter().any(|message| matches!(message, AppMessage::UseTake { .. })));
        let mut shown = recorded.clone();
        shown.push(serde_json::json!({ "chain": "Otis", "order": 5, "name": "Untitled Image 3", "skill": "", "artifact": "Last order: Untitled Image 3", "endpoint": "openrouter-image", "file": "" }));
        let out = read_chain(&mut session, &out, shown);
        assert!(out.iter().any(|message| matches!(message, AppMessage::UseTake { cell, path, .. }
            if path == "prompts/resources/2026-11-20_10-00-keeper.png" && cell.path == "pipeline/002/canon.sql#Otis" && cell.item.as_deref() == Some("Otis/5"))), "{out:?}");
        let (shown_cells, _) = last_cells(&out);
        assert_eq!(shown_cells.last().map(|cell| cell.kind.as_str()), Some(protocol::IMAGE_KIND));
        // A refused Use is said.
        refused(&session.handle(HostMessage::TakeUsed { tab: tab.clone(), path: String::new(), artifact: None, error: Some("The take could not be put in use.".into()) }), "The take could not be put in use.");
        // A file that could not be filed stops its cell, and says why.
        let mut failing = Cell::text(protocol::cell_id(), "");
        failing.output = vec![CellPart::Path { path: "work/images/gone.png".into(), media_type: "image/png".into(), role: None, field: None }];
        let out = session.handle(HostMessage::InsertCell { tab: tab.clone(), index: 0, cell: Some(failing) });
        let Some(AppMessage::FileResource { id: Some(id), .. }) = out.iter().find(|message| matches!(message, AppMessage::FileResource { .. })).cloned() else {
            panic!("nothing was filed");
        };
        let out = session.handle(HostMessage::Filed { id, file: String::new(), error: Some("No such file.".into()) });
        refused(&out, "No such file.");
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditStep { .. })));
        let out = on(&mut session, "notice_close");
        assert!(out.iter().any(|message| matches!(message, AppMessage::Notices { notices, .. } if notices.is_empty())));

        // A step's cell runs as its step, whatever its prompt holds: here the
        // brought cell's, active since its chain was read.
        let out = on(&mut session, "run");
        assert!(out.iter().any(|message| matches!(message, AppMessage::RunCell { cell, .. } if cell == "Otis/5")), "{out:?}");
        // A cell with no step never runs in a chain's recipe.
        session.recipes[session.active].cells.push(Cell::text("draft", "a prompt"));
        session.recipes[session.active].selected = Some("draft".into());
        assert!(!on(&mut session, "run").iter().any(|message| matches!(message, AppMessage::RunCell { .. })));

        // Opened again, every cell has its step, and nothing was written.
        let mut restored = Session::restored();
        restored.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = restored.handle(HostMessage::Open { path: Some(folder.join("pipeline/002/canon.sql#Otis").display().to_string()) });
        let out = read_chain(&mut restored, &out, recorded);
        let (cells, _) = last_cells(&out);
        assert_eq!(cells.len(), 3);
        assert!(cells.iter().all(|cell| cell.step.is_some()));
        assert!(!restored.recipes.iter().any(|recipe| recipe.dirty));
        // The chain's kinds are what a step makes, never "LLM".
        let Some(AppMessage::Toolbar(bar)) = session.declared().into_iter().find(|message| matches!(message, AppMessage::Toolbar(_))) else {
            panic!("no toolbar");
        };
        let Some(ToolItem::Menu { label, rows, .. }) = bar.items.last() else { panic!("no kinds") };
        assert_eq!((label.as_str(), rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>()), ("Image", vec!["Image", "Markdown"]));
        // A new written document is the agent's, as Last order records one,
        // so Claude Code can make it too.
        on(&mut session, "kind_text");
        let out = on(&mut session, "add_cell");
        assert!(out.iter().any(|message| matches!(message, AppMessage::EditStep { step, endpoint: Some(endpoint), runs_as: None, .. }
            if step.step == "Untitled Document" && endpoint == AGENT_ENDPOINT)), "{out:?}");
        session.write_due(Instant::now() + WRITE_AFTER * 2);
        assert!(recipes(&folder).iter().all(|name| name != "Otis.smx"), "{:?}", recipes(&folder));
        let _ = std::fs::remove_dir_all(folder);
    }

    /// New recipe in a project opens at once as a recipe of a new chain,
    /// named as a new recipe is, after the last, and records nothing until
    /// its first step is recorded: then its chain, so one closed empty
    /// leaves nothing in canon. In a folder with no pipeline it is a draft
    /// recipe, as outside a project.
    #[test]
    fn a_new_recipe_in_a_project_is_a_chain() {
        let folder = project_folder("new-chain");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        let mut session = Session::launch();
        let out = session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { query, .. } if query == protocol::canon::CHAINS)).cloned() else {
            panic!("the chains were not read");
        };
        session.handle(HostMessage::CanonRows { id, rows: vec![serde_json::json!({ "name": "Otis", "order": 3, "title": "" })], error: None });
        session.film = Some(String::from("Last order"));
        let out = command(&mut session, "new_recipe");
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditChain { .. } | AppMessage::EditStep { .. })), "{out:?}");
        let (cells, _) = last_cells(&out);
        assert!(cells.is_empty());
        let recipe = &session.recipes[session.active];
        assert_eq!((recipe.chain.as_deref(), recipe.unrecorded), (Some("Untitled Recipe 2"), Some(4)), "the launch recipe holds the first name");
        let tab = recipe.id.clone();
        // Closed empty: nothing was asked of canon.
        let out = session.handle(HostMessage::Command { id: "close_tab".into(), tab: Some(tab), arg: None, node: None, viewport: [0.0, 0.0] });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditChain { .. } | AppMessage::EditStep { .. })));
        // Its first step is asked first, then its chain, then it shows.
        command(&mut session, "new_recipe");
        let tab = session.recipes[session.active].id.clone();
        let out = session.handle(HostMessage::Command { id: "add_cell".into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditChain { .. })));
        let Some(AppMessage::EditStep { id, step, order: Some(1), .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no first step was asked for: {out:?}");
        };
        let chain = step.chain.clone();
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        let Some(AppMessage::EditChain { id, chain: asked, order, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditChain { .. })).cloned() else {
            panic!("no chain was asked for: {out:?}");
        };
        assert_eq!((asked.as_str(), order), (chain.as_str(), 4));
        let out = session.handle(HostMessage::CanonEdited { id, error: None });
        assert!(out.iter().any(|message| matches!(message, AppMessage::ReadCanon { query, .. } if *query == protocol::canon::chain_steps(&chain))), "{out:?}");
        let recipe = session.recipes.iter().find(|recipe| recipe.id == tab).unwrap();
        assert_eq!(recipe.unrecorded, None);
        assert_eq!(recipe.path, Some(folder.join(protocol::canon::chain_path("002", &chain))));
        session.write_due(Instant::now() + WRITE_AFTER * 2);
        assert!(recipes(&folder).iter().all(|name| !name.starts_with("Untitled Recipe 2")), "{:?}", recipes(&folder));
        let _ = std::fs::remove_dir_all(&folder);
        // A folder with no pipeline: a draft recipe, as before.
        let bare = project_folder("new-chain-bare");
        let mut session = Session::launch();
        session.handle(HostMessage::Project { folder: bare.display().to_string() });
        let out = command(&mut session, "new_recipe");
        assert!(session.recipes[session.active].chain.is_none());
        assert!(out.iter().any(|message| matches!(message, AppMessage::Contents { .. })));
        let _ = std::fs::remove_dir_all(bare);
    }

    /// The first run of a draft in an ordinary recipe of a project makes the
    /// whole recipe its chain's: each cell with something in it, in order, a
    /// step, the chain named after the recipe, free among the chains, and
    /// recorded once its first step is. A step refused stops it, and the next
    /// run goes on from there. Then the recipe is its chain's, and the cell
    /// asked for runs, as its step, never straight on its endpoint.
    #[test]
    fn a_drafts_first_run_makes_its_recipe_a_chain() {
        let folder = project_folder("adopt");
        std::fs::create_dir_all(folder.join("pipeline/001")).unwrap();
        let mut session = Session::launch();
        session.handle(HostMessage::Project { folder: folder.display().to_string() });
        session.film = Some(String::from("Last order"));
        // A recipe named like an existing chain gets a chain of its own.
        session.chains = vec![protocol::canon::Chain { name: "Otis".into(), order: 1, title: String::new() }];
        session.recipes[0].label = String::from("Otis");
        let tab = session.recipes[0].id.clone();
        let first = session.recipes[0].cells[0].id.clone();
        session.handle(HostMessage::EditCell { tab: tab.clone(), cell: first.clone(), input: text("The beat sheet."), settings: None, endpoint: None, model: None });
        command(&mut session, "kind_image");
        let out = command(&mut session, "add_cell");
        let second = last_cells(&out).0.last().unwrap().id.clone();
        session.handle(HostMessage::EditCell { tab: tab.clone(), cell: second.clone(), input: text("Otis at the counter."), settings: None, endpoint: None, model: None });
        command(&mut session, "add_cell");
        // The image runs: the recipe's first cell is made a step first.
        session.handle(HostMessage::SelectCell { tab: tab.clone(), cell: second.clone() });
        let out = command(&mut session, "run");
        assert!(!out.iter().any(|message| matches!(message, AppMessage::RunCell { .. } | AppMessage::EditChain { .. })), "{out:?}");
        let Some(AppMessage::EditStep { id, step, order, template, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no step was asked for: {out:?}");
        };
        assert_eq!((step.chain.as_str(), step.step.as_str(), order, template.as_deref()), ("Otis 2", "Untitled Document", Some(1), Some("The beat sheet.")));
        // Refused, it stops, and says which cell blocks it and why, though
        // the second cell was run.
        let out = session.handle(HostMessage::StepEdited { id, error: Some("This cell cannot run on “Ollama”.".into()) });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditChain { .. } | AppMessage::EditStep { .. } | AppMessage::RunCell { .. })));
        assert!(out.iter().any(|message| matches!(message, AppMessage::Notices { notices, .. }
            if notices.iter().any(|notice| notice.text == "Cell 1 keeps this recipe from joining its chain." && notice.detail == "This cell cannot run on “Ollama”."))), "{out:?}");
        // Run again: the first step, then its chain, then the next cell.
        let out = command(&mut session, "run");
        let Some(AppMessage::EditStep { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no step was asked for again: {out:?}");
        };
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        let Some(AppMessage::EditChain { id, chain, order, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditChain { .. })).cloned() else {
            panic!("no chain was asked for: {out:?}");
        };
        assert_eq!((chain.as_str(), order), ("Otis 2", 2));
        let out = session.handle(HostMessage::CanonEdited { id, error: None });
        let (cells, _) = last_cells(&out);
        assert_eq!(cells[0].step.as_ref().map(|step| step.step.as_str()), Some("Untitled Document"));
        let Some(AppMessage::EditStep { id, step, order, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("the next cell was not made a step: {out:?}");
        };
        assert_eq!((step.chain.as_str(), step.step.as_str(), order), ("Otis 2", "Untitled Image", Some(2)));
        // The last cell is blank, so this was the last step: the recipe is
        // its chain's, read from canon, and the image runs as its step.
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::EditChain { .. })));
        let Some(AppMessage::ReadCanon { id, query }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else {
            panic!("the chain was not read: {out:?}");
        };
        assert_eq!(query, protocol::canon::chain_steps("Otis 2"));
        assert_eq!(session.recipes[0].chain.as_deref(), Some("Otis 2"));
        let rows = vec![
            serde_json::json!({ "chain": "Otis 2", "order": 1, "name": "Untitled Document", "skill": "", "artifact": "Last order: Untitled Document", "endpoint": "agent", "file": "" }),
            serde_json::json!({ "chain": "Otis 2", "order": 2, "name": "Untitled Image", "skill": "", "artifact": "Last order: Untitled Image", "endpoint": "openrouter-image", "file": "" }),
        ];
        let out = session.handle(HostMessage::CanonRows { id, rows, error: None });
        assert!(out.iter().any(|message| matches!(message, AppMessage::RunCell { cell, .. } if cell == "Otis 2/2")), "{out:?}");
        // From now on a chain's recipe: its cells keep their places.
        let out = session.handle(HostMessage::MoveCell { tab: tab.clone(), cell: String::from("Otis 2/1"), to: 1 });
        assert!(out.iter().any(|message| matches!(message, AppMessage::Notices { notices, .. } if notices.iter().any(|notice| notice.text == NOT_MOVED))));
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A recipe made its chain's is written once more as its steps, so its
    /// file, opened again, opens as the chain's recipe and is never adopted
    /// a second time; and a note adopted with it is the agent's document,
    /// never a step that runs nowhere.
    #[test]
    fn an_adopted_recipe_opens_again_as_its_chain() {
        let folder = project_folder("adopted-again");
        std::fs::create_dir_all(folder.join("pipeline/001")).unwrap();
        let file = folder.join("Notes.smx");
        let mut note = Cell::text("note", "## The beat");
        note.kind = String::from(MARKDOWN_KIND);
        let mut image = Cell::text("image", "Otis at the counter.");
        image.kind = String::from(IMAGE_KIND);
        write_recipe(&file, &[note, image], Some("image")).unwrap();
        let mut session = Session::restored();
        session.handle(HostMessage::Project { folder: folder.display().to_string() });
        session.film = Some(String::from("Last order"));
        session.handle(HostMessage::Open { path: Some(file.display().to_string()) });
        let tab = session.recipes[session.active].id.clone();
        let out = session.handle(HostMessage::Command { id: "run".into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        let Some(AppMessage::EditStep { id, step, endpoint, runs_as, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("no step was asked for: {out:?}");
        };
        assert_eq!((step.chain.as_str(), endpoint.as_deref(), runs_as), ("Notes", Some(AGENT_ENDPOINT), None));
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        let Some(AppMessage::EditChain { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditChain { .. })).cloned() else {
            panic!("no chain was asked for");
        };
        let out = session.handle(HostMessage::CanonEdited { id, error: None });
        let Some(AppMessage::EditStep { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else {
            panic!("the image was not made a step");
        };
        session.handle(HostMessage::StepEdited { id, error: None });
        // Its file now holds its steps; opened again, it is the chain's.
        let read = read_recipe(&file).unwrap();
        assert_eq!(adopted_chain(&read.cells).as_deref(), Some("Notes"));
        let mut again = Session::restored();
        again.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = again.handle(HostMessage::Open { path: Some(file.display().to_string()) });
        assert!(out.iter().any(|message| matches!(message, AppMessage::ReadCanon { query, .. } if *query == protocol::canon::chain_steps("Notes"))), "{out:?}");
        assert!(again.recipes.is_empty(), "it opened as a recipe of drafts");
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A chain's written step is a Markdown block, shown rendered; its edit,
    /// which arrives when the block loses focus, is filed at once through
    /// `save_iteration` from its current file, never changing that file, and
    /// Run on it only renders it, never running its step.
    #[test]
    fn a_markdown_blocks_edit_is_filed_as_its_steps_next_version() {
        let folder = project_folder("markdown-block");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        std::fs::create_dir_all(folder.join("brief")).unwrap();
        std::fs::write(folder.join("brief/beat-sheet.md"), "The beat.").unwrap();
        let mut session = Session::launch();
        session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = session.handle(HostMessage::Command { id: "open_chain".into(), tab: None, arg: Some(serde_json::json!("the story")), node: None, viewport: [0.0, 0.0] });
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else { panic!("not read") };
        let rows = vec![serde_json::json!({ "chain": "the story", "order": 1, "name": "beat sheet", "skill": "", "artifact": "Last order: beat sheet", "endpoint": "agent", "file": "brief/beat-sheet.md" })];
        let out = session.handle(HostMessage::CanonRows { id, rows, error: None });
        let (cells, _) = last_cells(&out);
        assert_eq!((cells[0].kind.as_str(), cells[0].state), (MARKDOWN_KIND, CellState::Done), "a written step is a rendered Markdown block");
        let tab = session.recipes[session.active].id.clone();
        let out = session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "the story/1".into(), input: text("The beat, sharper."), settings: None, endpoint: None, model: None });
        let Some(AppMessage::SaveIteration { cell, path, source, .. }) = out.iter().find(|message| matches!(message, AppMessage::SaveIteration { .. })).cloned() else {
            panic!("the edit was not filed: {out:?}");
        };
        assert_eq!((cell.item.as_deref(), path.as_str(), source.as_str()), (Some("the story/1"), "brief/beat-sheet.md", "work/beat-sheet.md"));
        assert_eq!(std::fs::read_to_string(folder.join("work/beat-sheet.md")).unwrap(), "The beat, sharper.");
        assert_eq!(std::fs::read_to_string(folder.join("brief/beat-sheet.md")).unwrap(), "The beat.", "the old file was changed");
        // Run renders it, never running its step, and files the same words
        // only once.
        session.handle(HostMessage::SelectCell { tab: tab.clone(), cell: "the story/1".into() });
        let out = session.handle(HostMessage::Command { id: "run".into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::RunCell { .. })), "a block ran its step");
        assert!(!out.iter().any(|message| matches!(message, AppMessage::SaveIteration { .. })), "one edit was filed twice");
        // Refused, it says why, and the same words may be filed again; filed,
        // its draft is done with, rendered.
        let out = session.handle(HostMessage::IterationSaved { tab: tab.clone(), path: path.clone(), file: None, error: Some("The iteration could not be saved.".into()) });
        assert!(out.iter().any(|message| matches!(message, AppMessage::Notices { .. })));
        let out = session.handle(HostMessage::Command { id: "run".into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        assert!(out.iter().any(|message| matches!(message, AppMessage::SaveIteration { .. })), "a refused edit could not be filed again");
        let out = session.handle(HostMessage::IterationSaved { tab: tab.clone(), path: path.clone(), file: Some("prompts/resources/beat-sheet.md".into()), error: None });
        let (cells, _) = last_cells(&out);
        assert!(cells[0].input.is_empty());
        assert_eq!(cells[0].state, CellState::Done);
        // A quit while an edit is being filed waits for its answer.
        let out = session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "the story/1".into(), input: text("The beat, sharper still."), settings: None, endpoint: None, model: None });
        assert!(out.iter().any(|message| matches!(message, AppMessage::SaveIteration { .. })), "{out:?}");
        let out = session.handle(HostMessage::Quit);
        assert!(!out.iter().any(|message| matches!(message, AppMessage::QuitReady)), "the quit did not wait for the block");
        let out = session.handle(HostMessage::IterationSaved { tab, path, file: Some("prompts/resources/beat-sheet-2.md".into()), error: None });
        assert!(out.iter().any(|message| matches!(message, AppMessage::QuitReady)), "{out:?}");
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Catches a new block's first words lost: a written step with no file
    /// yet files them with `request.py resource` and puts them in use as its
    /// step's artifact, as a brought cell's take is; an empty block files
    /// nothing.
    #[test]
    fn a_new_blocks_first_words_become_its_steps_file() {
        let folder = project_folder("new-block");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        let mut session = Session::launch();
        session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = session.handle(HostMessage::Command { id: "open_chain".into(), tab: None, arg: Some(serde_json::json!("the story")), node: None, viewport: [0.0, 0.0] });
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else { panic!("not read") };
        let rows = vec![serde_json::json!({ "chain": "the story", "order": 1, "name": "Untitled Document", "skill": "", "artifact": "Last order: untitled document", "endpoint": "agent", "file": "" })];
        session.handle(HostMessage::CanonRows { id, rows, error: None });
        let tab = session.recipes[session.active].id.clone();
        let out = session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "the story/1".into(), input: text(""), settings: None, endpoint: None, model: None });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::FileResource { .. })), "an empty block was filed");
        let out = session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "the story/1".into(), input: text("# Tone note"), settings: None, endpoint: None, model: None });
        let Some(AppMessage::FileResource { path, from, id: Some(filing), .. }) = out.iter().find(|message| matches!(message, AppMessage::FileResource { .. })).cloned() else {
            panic!("the first words were not filed: {out:?}");
        };
        assert_eq!((path.as_str(), from.len()), ("work/untitled-document.md", 0));
        assert_eq!(std::fs::read_to_string(folder.join(&path)).unwrap(), "# Tone note");
        let out = session.handle(HostMessage::Filed { id: filing, file: "prompts/resources/untitled-document.md".into(), error: None });
        let Some(AppMessage::UseTake { cell, path, .. }) = out.iter().find(|message| matches!(message, AppMessage::UseTake { .. })).cloned() else {
            panic!("the filed words were not put in use: {out:?}");
        };
        assert_eq!((cell.item.as_deref(), path.as_str()), (Some("the story/1"), "prompts/resources/untitled-document.md"));
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Catches the assistant's tools taking a path of their own: each runs
    /// as the hand action does, and a call waiting on the host is answered
    /// when the host answers. Lists and opens a chain, reads its cells with
    /// Skills' words, adds a block whose words are filed as its step's,
    /// edits a block quietly, and ignores an asset.
    #[test]
    fn the_assistants_tools_work_a_chains_recipe() {
        let folder = project_folder("tools");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        let mut session = Session::launch();
        let greeting = session.greeting();
        assert!(greeting.iter().any(|message| matches!(message, AppMessage::Tools { groups } if groups.iter().any(|group| group.id == "recipe"))), "no tools declared");
        let out = session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let chains = out.iter().find_map(|message| match message {
            AppMessage::ReadCanon { id, query } if *query == protocol::canon::CHAINS => Some(id.clone()),
            _ => None,
        }).unwrap();
        session.handle(HostMessage::CanonRows { id: chains, rows: vec![serde_json::json!({ "name": "the story", "order": 1, "title": "The story" })], error: None });
        let invoke = |session: &mut Session, call: &str, tab: &str, tool: &str, input: serde_json::Value| {
            session.handle(HostMessage::Invoke { call: call.into(), tab: tab.into(), tool: protocol::tool_key("recipe-creation", "recipe", tool), input, group: "g1".into() })
        };
        let result = |out: &[AppMessage], call: &str| out.iter().find_map(|message| match message {
            AppMessage::ToolResult(result) if result.call == call => Some(result.clone()),
            _ => None,
        });
        let first = session.recipes[0].id.clone();
        let out = invoke(&mut session, "c1", &first, "list_chains", serde_json::json!({}));
        assert_eq!(result(&out, "c1").unwrap().output["chains"][0]["name"], "the story");
        // Opened, it answers once the steps are shown.
        let out = invoke(&mut session, "c2", &first, "open_chain", serde_json::json!({ "chain": "the story" }));
        assert!(result(&out, "c2").is_none(), "answered before the chain was read");
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else { panic!("not read") };
        let rows = vec![
            serde_json::json!({ "chain": "the story", "order": 1, "name": "beat sheet", "skill": "", "artifact": "tools: beat sheet", "endpoint": "agent", "file": "brief/beat-sheet.md" }),
            serde_json::json!({ "chain": "the story", "order": 2, "name": "keyframe", "skill": "generate-keyframe", "artifact": "tools: keyframe", "endpoint": "fal", "file": "library/keyframe.png" }),
        ];
        let out = session.handle(HostMessage::CanonRows { id, rows, error: None });
        let opened = result(&out, "c2").expect("open_chain was not answered");
        let tab = opened.output["tab"].as_str().unwrap().to_string();
        assert_eq!(opened.output["cells"], 2);
        // Read with Skills' words for what is out of date.
        let out = invoke(&mut session, "c3", &tab, "read_recipe", serde_json::json!({}));
        let Some(AppMessage::ReadTouches { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadTouches { .. })).cloned() else { panic!("touches not read: {out:?}") };
        let touches = serde_json::json!({ "out_of_date": [{ "artifact": "tools: keyframe", "why": ["beat sheet changed"] }], "unverified": [] });
        let out = session.handle(HostMessage::TouchesRead { id, touches, error: None });
        let read = result(&out, "c3").expect("read_recipe was not answered").output;
        assert_eq!(read["cells"][1]["steps"][0]["out_of_date"][0], "beat sheet changed");
        assert_eq!(read["cells"][0]["steps"][0]["file"], "brief/beat-sheet.md");
        // A block added: its words written, filed, and the step asked for.
        let out = invoke(&mut session, "c4", &tab, "add_cell", serde_json::json!({ "kind": "markdown", "text": "# Tone note", "name": "tone note" }));
        let Some(AppMessage::FileResource { path, id: Some(filing), .. }) = out.iter().find(|message| matches!(message, AppMessage::FileResource { .. })).cloned() else { panic!("not filed: {out:?}") };
        assert_eq!((path.as_str(), std::fs::read_to_string(folder.join(&path)).unwrap().as_str()), ("work/tone-note.md", "# Tone note"));
        let out = session.handle(HostMessage::Filed { id: filing, file: "prompts/resources/tone-note.md".into(), error: None });
        let Some(AppMessage::EditStep { id, step, .. }) = out.iter().find(|message| matches!(message, AppMessage::EditStep { .. })).cloned() else { panic!("no step asked: {out:?}") };
        assert_eq!(step.step, "tone note");
        let out = session.handle(HostMessage::StepEdited { id, error: None });
        assert_eq!(result(&out, "c4").expect("add_cell was not answered").output["place"], 3);
        // A block edited is filed quietly, answered when filed.
        let out = invoke(&mut session, "c5", &tab, "edit_cell", serde_json::json!({ "cell": "the story/1", "text": "The beat, sharper." }));
        assert!(out.iter().any(|message| matches!(message, AppMessage::SaveIteration { .. })), "{out:?}");
        let out = session.handle(HostMessage::IterationSaved { tab: tab.clone(), path: "brief/beat-sheet.md".into(), file: Some("prompts/resources/beat-sheet.md".into()), error: None });
        assert!(result(&out, "c5").expect("edit_cell was not answered").ok);
        // A step's prompt is not the tool's to change.
        let out = invoke(&mut session, "c6", &tab, "edit_cell", serde_json::json!({ "cell": "the story/2", "text": "Another prompt." }));
        assert!(!result(&out, "c6").unwrap().ok);
        // Ignored as its menu's Ignore does.
        let out = invoke(&mut session, "c7", &tab, "ignore", serde_json::json!({ "cell": "the story/2" }));
        assert!(out.iter().any(|message| matches!(message, AppMessage::IgnoreTake { path, .. } if path == "library/keyframe.png")), "{out:?}");
        let out = session.handle(HostMessage::TakeIgnored { tab: tab.clone(), path: "library/keyframe.png".into(), error: None });
        assert!(result(&out, "c7").expect("ignore was not answered").ok);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Catches the brief shown as anything but its pages: Open brief shows
    /// each page of brief/ as a rendered Markdown block, an edit is written
    /// back to its page and nowhere else, pages are never added, moved, or
    /// deleted, "Ask the assistant" asks for the audit, a page changed
    /// elsewhere shows, and the tab opens again from its folder.
    #[test]
    fn the_brief_opens_as_its_pages() {
        let folder = project_folder("brief");
        std::fs::create_dir_all(folder.join("brief")).unwrap();
        std::fs::write(folder.join("brief/001-film.html"), "<!doctype html><html><body><h1>Film</h1></body></html>").unwrap();
        std::fs::write(folder.join("brief/002-film.md"), "# Film, again").unwrap();
        let mut session = Session::launch();
        let out = session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let Some(AppMessage::Menu { rows }) = out.iter().find(|message| matches!(message, AppMessage::Menu { .. })).cloned() else { panic!("no menu") };
        assert!(rows.iter().any(|row| row.label == "Open brief" && row.enabled));
        let out = session.handle(HostMessage::Command { id: "open_brief".into(), tab: None, arg: None, node: None, viewport: [0.0, 0.0] });
        let (cells, _) = last_cells(&out);
        let ids: Vec<&str> = cells.iter().map(|cell| cell.id.as_str()).collect();
        assert_eq!(ids, ["brief/001-film.html", "brief/002-film.md"]);
        assert!(cells.iter().all(|cell| cell.kind == MARKDOWN_KIND && cell.state == CellState::Done));
        assert_eq!(cells[1].prompt(), "# Film, again");
        assert!(out.iter().any(|message| matches!(message, AppMessage::Toolbar(toolbar) if toolbar.items.iter().any(|item| matches!(item, ToolItem::Push { label, .. } if label == "Ask the assistant")))));
        // It adds no cell, so it has no menu of what a new cell is.
        assert!(!out.iter().any(|message| matches!(message, AppMessage::Toolbar(toolbar) if toolbar.items.iter().any(|item| matches!(item, ToolItem::Menu { .. })))), "the brief offers a kind of cell");
        let tab = session.recipes[session.active].id.clone();
        // Edited, written back to its page alone.
        let out = session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "brief/002-film.md".into(), input: text("# Film, sharper"), settings: None, endpoint: None, model: None });
        assert!(!out.iter().any(|message| matches!(message, AppMessage::SaveIteration { .. } | AppMessage::FileResource { .. })));
        assert_eq!(std::fs::read_to_string(folder.join("brief/002-film.md")).unwrap(), "# Film, sharper");
        session.write_all();
        assert!(!std::fs::read_dir(folder.join("work")).into_iter().flatten().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("brief")), "the brief was written as a recipe");
        // Never added, moved, or deleted.
        session.handle(HostMessage::Command { id: "add_cell".into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        session.handle(HostMessage::MoveCell { tab: tab.clone(), cell: "brief/002-film.md".into(), to: 0 });
        session.handle(HostMessage::DeleteCell { tab: tab.clone(), cell: "brief/001-film.html".into() });
        let ids: Vec<String> = session.recipes[session.active].cells.iter().map(|cell| cell.id.clone()).collect();
        assert_eq!(ids, ["brief/001-film.html", "brief/002-film.md"]);
        // A page changed outside Studio since it was read is not written
        // over: the edit is refused, and the page shown as it is now.
        session.handle(HostMessage::ShowSource { tab: tab.clone(), cell: "brief/002-film.md".into() });
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(folder.join("brief/002-film.md"), "# Film, by Claude Code").unwrap();
        // Seen while the block is open, it is left as it is until the edit
        // ends.
        session.tick();
        let out = session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "brief/002-film.md".into(), input: text("# Film, by hand"), settings: None, endpoint: None, model: None });
        assert_eq!(std::fs::read_to_string(folder.join("brief/002-film.md")).unwrap(), "# Film, by Claude Code", "an outside edit was written over");
        assert!(out.iter().any(|message| matches!(message, AppMessage::Notices { .. })), "{out:?}");
        assert_eq!(session.recipes[session.active].cells[1].prompt(), "# Film, by Claude Code");
        // The audit is asked of the assistant.
        let out = session.handle(HostMessage::Command { id: "audit_brief".into(), tab: Some(tab.clone()), arg: None, node: None, viewport: [0.0, 0.0] });
        assert!(out.iter().any(|message| matches!(message, AppMessage::AskAssistant { text, .. } if text.starts_with("Audit the brief"))));
        // A page changed elsewhere shows.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(folder.join("brief/001-film.html"), "<!doctype html><html><body><h1>Film, by Claude Code</h1></body></html>").unwrap();
        let out = session.tick();
        let (cells, _) = last_cells(&out);
        assert!(cells[0].prompt().contains("by Claude Code"), "{out:?}");
        // The newest kept audit shows after the pages, current while the
        // brief and canon are as it read them, and says so once one changed.
        let hash = |bytes: &[u8]| { use sha2::Digest; sha2::Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>() };
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        std::fs::write(folder.join("pipeline/002/canon.sql"), "-- canon").unwrap();
        std::fs::create_dir_all(folder.join("agent")).unwrap();
        let page = std::fs::read(folder.join("brief/001-film.html")).unwrap();
        std::fs::write(folder.join("agent/2026-11-20_09-00-brief-audit-002.md"), "# Brief audit, pipeline 2\n\nolder").unwrap();
        let audit = format!("# Brief audit, pipeline 2\n\nbrief: brief/001-film.html {}\ncanon: pipeline/002/canon.sql {}\n\n## Asked for, not yet shown\n- The brief: \"a bell\" — none\n", hash(&page), hash(b"-- canon"));
        std::fs::write(folder.join("agent/2026-11-21_10-00-brief-audit-002.md"), &audit).unwrap();
        let out = session.tick();
        let (cells, _) = last_cells(&out);
        let shown = cells.last().unwrap();
        assert_eq!((shown.id.as_str(), shown.prompt()), ("agent/2026-11-21_10-00-brief-audit-002.md", audit.clone()), "the newest audit is not shown as kept");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(folder.join("pipeline/002/canon.sql"), "-- canon, changed").unwrap();
        let out = session.tick();
        let (cells, _) = last_cells(&out);
        assert!(cells.last().unwrap().prompt().starts_with("*The brief or canon changed since this audit was made, 2026-11-21 10:00*."), "{:?}", cells.last());
        // It is read, never edited.
        session.handle(HostMessage::ShowSource { tab: tab.clone(), cell: "agent/2026-11-21_10-00-brief-audit-002.md".into() });
        session.handle(HostMessage::EditCell { tab: tab.clone(), cell: "agent/2026-11-21_10-00-brief-audit-002.md".into(), input: text("changed"), settings: None, endpoint: None, model: None });
        assert_eq!(std::fs::read_to_string(folder.join("agent/2026-11-21_10-00-brief-audit-002.md")).unwrap(), audit);
        // Kept as its folder, it opens again.
        let mut restored = Session::launch();
        restored.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = restored.handle(HostMessage::Open { path: Some(folder.join("brief").display().to_string()) });
        let (cells, _) = last_cells(&out);
        assert_eq!(cells.len(), 3, "the pages and the audit");
        let _ = std::fs::remove_dir_all(folder);
    }

    /// An Audio cell in a chain's recipe plays its take: its transport, with
    /// its length and its waveform, keeps the workspace's clock; play, a
    /// scrub, and a step move it, each naming the cell.
    #[test]
    fn an_audio_cell_plays_its_take() {
        let folder = project_folder("audio");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        std::fs::create_dir_all(folder.join("library")).unwrap();
        // One second of a quiet tone, 48 kHz stereo, 16 bits.
        let (rate, seconds) = (48_000u32, 1u32);
        let samples: Vec<i16> = (0..rate * seconds).flat_map(|n| { let v = ((n as f32 * 0.05).sin() * 3000.0) as i16; [v, v] }).collect();
        let mut wav = Vec::new();
        let data = (samples.len() * 2) as u32;
        wav.extend(b"RIFF"); wav.extend((36 + data).to_le_bytes()); wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes()); wav.extend(1u16.to_le_bytes()); wav.extend(2u16.to_le_bytes());
        wav.extend(rate.to_le_bytes()); wav.extend((rate * 4).to_le_bytes()); wav.extend(4u16.to_le_bytes()); wav.extend(16u16.to_le_bytes());
        wav.extend(b"data"); wav.extend(data.to_le_bytes());
        for sample in samples { wav.extend(sample.to_le_bytes()); }
        std::fs::write(folder.join("library/line.wav"), wav).unwrap();
        let mut session = Session::launch();
        session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = session.handle(HostMessage::Command { id: "open_chain".into(), tab: None, arg: Some(serde_json::json!("the sound")), node: None, viewport: [0.0, 0.0] });
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else { panic!("not read") };
        let rows = vec![serde_json::json!({ "chain": "the sound", "order": 1, "name": "the line, voice take", "skill": "generate-voice", "artifact": "Otis: the line, voice take", "endpoint": "fal", "file": "library/line.wav" })];
        let out = session.handle(HostMessage::CanonRows { id, rows, error: None });
        let (cells, _) = last_cells(&out);
        let transport = cells[0].transport.clone().expect("no player");
        assert!((transport.length - 1.0).abs() < 0.05, "{}", transport.length);
        assert_eq!((transport.clock, transport.rows.len(), transport.playing), (protocol::TransportClock::Workspace, 1, false));
        assert!(std::path::Path::new(&transport.rows[0].image.path).is_file(), "no waveform was drawn");
        let at = |value: serde_json::Value| Some(serde_json::json!({ "cell": "the sound/1", "value": value }));
        let command = |session: &mut Session, id: &str, value: serde_json::Value| session.handle(HostMessage::Command { id: id.into(), tab: None, arg: at(value), node: None, viewport: [0.0, 0.0] });
        let shown = |out: &[AppMessage]| last_cells(out).0[0].transport.clone().unwrap();
        let out = command(&mut session, "cell_play", serde_json::json!(true));
        assert!(shown(&out).playing);
        let out = command(&mut session, "cell_play", serde_json::json!(false));
        assert!(!shown(&out).playing);
        let out = command(&mut session, "cell_seek", serde_json::json!(0.5));
        assert!((shown(&out).time - 0.5).abs() < 1e-9);
        let out = command(&mut session, "cell_step", serde_json::json!(1));
        assert!((shown(&out).time - (0.5 + 1.0 / 24.0)).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A chain or step made elsewhere, such as in Claude Code, shows: when
    /// canon.sql changes, the chains and every open chain are read again.
    #[test]
    fn a_change_to_canon_reads_the_chains_again() {
        let folder = project_folder("chain-refresh");
        std::fs::create_dir_all(folder.join("pipeline/002")).unwrap();
        let canon = folder.join("pipeline/002/canon.sql");
        std::fs::write(&canon, "-- canon\n").unwrap();
        let mut session = Session::launch();
        session.handle(HostMessage::Project { folder: folder.display().to_string() });
        let out = session.handle(HostMessage::Command { id: "open_chain".into(), tab: None, arg: Some(serde_json::json!("Otis")), node: None, viewport: [0.0, 0.0] });
        let Some(AppMessage::ReadCanon { id, .. }) = out.iter().find(|message| matches!(message, AppMessage::ReadCanon { .. })).cloned() else {
            panic!("the chain was not read");
        };
        let step = serde_json::json!({ "chain": "Otis", "order": 1, "name": "model sheet", "skill": "generate-model-sheet", "artifact": "Otis: model sheet", "endpoint": "openai-image-edit", "file": "library/otis.png" });
        session.handle(HostMessage::CanonRows { id, rows: vec![step], error: None });
        // Unchanged, nothing is read.
        assert!(!session.tick().iter().any(|message| matches!(message, AppMessage::ReadCanon { .. })));
        // Changed, the chains and the open chain are read again.
        let file = std::fs::OpenOptions::new().write(true).open(&canon).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(60)).unwrap();
        let queries: Vec<String> = session.tick().into_iter().filter_map(|message| match message {
            AppMessage::ReadCanon { query, .. } => Some(query),
            _ => None,
        }).collect();
        assert_eq!(queries, [protocol::canon::CHAINS.to_string(), protocol::canon::ARTIFACT_FILES.to_string(), protocol::canon::chain_steps("Otis")]);
        assert!(!session.tick().iter().any(|message| matches!(message, AppMessage::ReadCanon { .. })));
        let _ = std::fs::remove_dir_all(folder);
    }
}
