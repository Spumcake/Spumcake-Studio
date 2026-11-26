//! A chain's step cells as a recipe draws them: each filled from its step,
//! as the Prompt page's card is, with its references and its gallery of
//! reference assets, each at its latest iteration with its per-take facts.
//! Every step, canon, and the project's assets are read in one go, off the
//! window's thread, and read again only when canon.sql, the reports, or the
//! records change, so a long chain never runs a script per cell or frame.
//! Its images are decoded there too, once, as small thumbnails, so drawing
//! never decodes a file; a video or a sound is never decoded at all.

use crate::assets::Asset;
use eframe::egui;
use crate::prompt_page::{Canon, living_pipeline, read_canon, script, step_cell, step_makes};
use protocol::Cell;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Every step, as `pipeline.py step --show` prints one, one row each.
const STEPS: &str = "SELECT json_object('chain', chain, 'ord', ord, 'name', name, 'skill', skill, 'endpoint', endpoint, 'template', template, \
                     'refs', refs, 'script', script, 'request', request, 'artifact', artifact, 'deliver', deliver) FROM step";

/// How tall a thumbnail is kept: twice a tile's height, so it stays sharp.
const THUMB_H: usize = 220;

/// One asset in a cell's gallery, at its latest iteration.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tile {
    /// Its latest iteration, the file shown.
    pub path: String,
    /// Its thumbnail's size, when it is an image that could be read.
    pub size: Option<egui::Vec2>,
    /// Counted from 1 in the cell, as "Take N" reads.
    pub number: usize,
    /// How many iterations it has, the first take counted.
    pub iterations: usize,
    pub in_use: bool,
    pub outlined: bool,
    pub unverified: bool,
    /// What a finishing of the shot is, its role as canon names it, such as
    /// "final shot, 60 fps, mixed", shown in place of "Take N".
    pub finishing: Option<String>,
}

/// A step's own artifact when it is no asset in its gallery, such as a
/// written document or research: its current file and its marks.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Own {
    pub file: String,
    pub outlined: bool,
    pub unverified: bool,
    /// A written document's text, which its cell shows to edit.
    pub text: Option<String>,
}

/// One of a cell's references: its file, its role, and what it is, the
/// canon artifact whose file it is, or else the file's name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shown {
    pub path: String,
    pub size: Option<egui::Vec2>,
    pub role: Option<String>,
    pub name: String,
}

/// A step's cell as the recipe draws it.
#[derive(Debug, Clone)]
pub(crate) struct Filled {
    pub cell: Cell,
    /// Its own artifact, when that is no asset in its gallery.
    pub own: Option<Own>,
    pub references: Vec<Shown>,
    /// Its assets, then the shot's finishing.
    pub tiles: Vec<Tile>,
}

impl Filled {
    /// Whether what it has in use is out of date, so the cell is outlined
    /// in red.
    pub(crate) fn outlined(&self) -> bool {
        self.tiles.iter().any(|tile| tile.in_use && tile.outlined) || self.own.as_ref().is_some_and(|own| own.outlined)
    }
}

/// What one read found.
#[derive(Clone, Default)]
struct Read {
    steps: HashMap<(String, String), Value>,
    makes: HashMap<(String, String), Option<String>>,
    canon: Canon,
    assets: Vec<Asset>,
    /// What Skills' `touches --json` finds out of date and unverified.
    touches: protocol::canon::Touches,
    /// Each written document a step's cell shows, its text, by its file.
    texts: HashMap<String, String>,
    /// Each image a cell shows, as a thumbnail, by its path.
    thumbnails: HashMap<String, egui::ColorImage>,
}

/// Thumbnails made so far, by path, kept across reads: Skills never rewrites
/// a file it filed, so each is made once, and a read after a change is quick.
type Made = Arc<Mutex<HashMap<String, Option<egui::ColorImage>>>>;

#[derive(Default)]
pub(crate) struct ChainCells {
    /// The thumbnails uploaded so far, by path.
    textures: HashMap<String, egui::TextureHandle>,
    made: Made,
    /// The workspace and tab last shown, so a chain shown again is read
    /// again at once.
    shown: Option<(usize, String)>,
    /// The project and the files whose times say a read is due, as last read.
    seen: Option<(PathBuf, Vec<Option<SystemTime>>)>,
    reading: Option<Receiver<Phase>>,
    read: Option<Read>,
}

/// A read's two parts: its facts first, quickly, then its thumbnails,
/// which on a project's first read take longer, so cells fill at once.
enum Phase {
    /// The steps, canon, and written steps' texts, so a recipe's cells show
    /// at once.
    Steps(Read),
    /// The assets and their marks, for the galleries and outlines.
    Marks(Vec<Asset>, protocol::canon::Touches),
    Thumbnails(HashMap<String, egui::ColorImage>),
}

/// When `path` last changed, or none.
fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

impl ChainCells {
    /// Takes a read that finished, and starts another when canon.sql, the
    /// reports, or the records changed since the last. True when a read
    /// arrived, so the window draws again.
    pub(crate) fn update(&mut self, folder: &Path, scripts: &Path, setup: &[(String, String)], (app, tab): (usize, &str)) -> bool {
        let mut arrived = false;
        while let Some(reading) = &self.reading {
            match reading.try_recv() {
                Ok(Phase::Thumbnails(thumbnails)) => {
                    if let Some(read) = &mut self.read {
                        read.thumbnails = thumbnails;
                    }
                    self.reading = None;
                    arrived = true;
                }
                Ok(Phase::Steps(mut read)) => {
                    // The assets, marks, and thumbnails from before stand
                    // until the new ones come.
                    if let Some(before) = self.read.take() {
                        (read.assets, read.touches, read.thumbnails) = (before.assets, before.touches, before.thumbnails);
                    }
                    self.read = Some(read);
                    arrived = true;
                }
                Ok(Phase::Marks(assets, touches)) => {
                    if let Some(read) = &mut self.read {
                        (read.assets, read.touches) = (assets, touches);
                        // Under INPAINTER_TRACE, what each chain outlines and
                        // marks Unverified, as read, so a scenario can check it.
                        if std::env::var_os("INPAINTER_TRACE").is_some() {
                            for (chain, (outlined, unverified)) in chain_marks(read) {
                                let list = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join("; ");
                                eprintln!("chain cells: {chain} · outlined: {} · unverified: {}", list(&outlined), list(&unverified));
                            }
                        }
                    }
                    arrived = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.reading = None,
            }
        }
        let Some(pipeline) = living_pipeline(folder) else { return arrived };
        let living = folder.join("pipeline").join(&pipeline);
        let times = [living.join("canon.sql"), living.join("runs.jsonl"), folder.join("requests"), folder.join("prompts").join("resources").join("records.jsonl")]
            .iter()
            .map(|path| modified(path))
            .collect();
        let now = (folder.to_path_buf(), times);
        // A recipe of steps shown again, or another one, is read again at
        // once, so moving back from Claude Code never shows what was.
        let showing = Some((app, tab.to_string()));
        if self.shown != showing {
            self.shown = showing;
            self.seen = None;
        }
        if self.reading.is_some() || self.seen.as_ref() == Some(&now) {
            return arrived;
        }
        if self.seen.as_ref().is_some_and(|(seen, _)| seen != folder) {
            self.read = None;
            self.textures.clear();
            self.made = Made::default();
        }
        self.seen = Some(now);
        let (send, reading) = channel();
        let (scripts, folder, setup, made) = (scripts.to_path_buf(), folder.to_path_buf(), setup.to_vec(), self.made.clone());
        std::thread::spawn(move || {
            let mut read = read_steps(&scripts, &folder, &setup, &pipeline);
            let canon = read.canon.clone();
            if send.send(Phase::Steps(read.clone())).is_err() {
                return;
            }
            (read.assets, read.touches) = read_marks(&scripts, &folder, &setup, &pipeline, &canon);
            if send.send(Phase::Marks(read.assets.clone(), read.touches.clone())).is_ok() {
                let _ = send.send(Phase::Thumbnails(thumbnails_of(&read, &folder, &made)));
            }
        });
        self.reading = Some(reading);
        arrived
    }

    /// Every thumbnail read, uploaded once each, by path, for drawing.
    pub(crate) fn textures(&mut self, ctx: &egui::Context) -> &HashMap<String, egui::TextureHandle> {
        if let Some(read) = &self.read {
            for (path, thumbnail) in &read.thumbnails {
                if !self.textures.contains_key(path) {
                    let texture = ctx.load_texture(format!("chain-cell:{path}"), thumbnail.clone(), egui::TextureOptions::LINEAR);
                    self.textures.insert(path.clone(), texture);
                }
            }
        }
        &self.textures
    }

    /// Whether a read is under way, so the window looks again soon.
    pub(crate) fn reading(&self) -> bool {
        self.reading.is_some()
    }

    /// A step's cell filled from its step, with its references and gallery;
    /// none for a draft, or before the step is read.
    pub(crate) fn filled(&self, declared: &Cell) -> Option<Filled> {
        let read = self.read.as_ref()?;
        let step = declared.step.as_ref()?;
        let key = (step.chain.clone(), step.step.clone());
        let row = read.steps.get(&key)?;
        let makes = read.makes.get(&key).cloned().flatten();
        let cell = step_cell(declared, row, &read.canon, makes.as_deref());
        let artifacts: HashMap<&str, &str> = read.canon.files.iter().map(|(artifact, file)| (file.as_str(), artifact.as_str())).collect();
        let references = cell
            .input
            .iter()
            .filter_map(|part| match part {
                protocol::CellPart::Path { path, role, .. } => Some(Shown {
                    path: path.clone(),
                    size: read.thumbnails.get(path).map(thumbnail_size),
                    role: role.clone(),
                    name: artifacts.get(path.as_str()).map_or_else(|| file_name(path), |artifact| artifact.to_string()),
                }),
                _ => None,
            })
            .collect();
        let order = row.get("ord").and_then(Value::as_i64);
        let mut assets: Vec<&Asset> = read.assets.iter().filter(|asset| asset.cell.as_ref().is_some_and(|(chain, at)| chain == &step.chain && Some(*at) == order)).collect();
        // Takes are counted in the order they were made, which their files'
        // dated names keep.
        assets.sort_by(|a, b| a.first.cmp(&b.first));
        let mut tiles: Vec<Tile> = assets
            .iter()
            .enumerate()
            .map(|(index, asset)| Tile {
                path: asset.canonical().to_string(),
                size: read.thumbnails.get(asset.canonical()).map(thumbnail_size),
                number: index + 1,
                iterations: asset.files().count(),
                in_use: asset.in_use,
                outlined: asset.outlined,
                unverified: asset.unverified,
                finishing: None,
            })
            .collect();
        // Its own artifact, when no asset in use is it, such as a written
        // document, with Skills' marks.
        let artifact = row.get("artifact").and_then(Value::as_str).unwrap_or("");
        let drawn = assets.iter().any(|asset| asset.in_use && asset.artifact.as_deref() == Some(artifact));
        // An artifact with no file yet, a new written step's, has no row.
        let own = (!artifact.is_empty() && !drawn && read.canon.files.contains_key(artifact)).then(|| {
            let file = read.canon.files.get(artifact).cloned().unwrap_or_default();
            Own {
                text: read.texts.get(&file).cloned(),
                file,
                outlined: read.touches.out_of_date.contains_key(artifact),
                unverified: read.touches.unverified.contains_key(artifact),
            }
        });
        // A written step is a Markdown block with its text, edited in place,
        // as the owner set on 2026-11-21, in place of the step's prompt.
        let mut cell = cell;
        if let Some(text) = own.as_ref().and_then(|own| own.text.clone()) {
            cell.kind = String::from(protocol::MARKDOWN_KIND);
            cell.input = vec![protocol::CellPart::Text { text }];
        } else if declared.kind == protocol::MARKDOWN_KIND {
            // A new written step, its file not made yet, is an empty block.
            cell.kind = String::from(protocol::MARKDOWN_KIND);
            cell.input.clear();
        }
        // The shot's finishing, after its takes: each asset in use's, as the
        // project's asset grouping finds it from canon's `made_from`.
        for asset in assets.iter().filter(|asset| asset.in_use) {
            for finish in &asset.finishing {
                tiles.push(Tile {
                    size: read.thumbnails.get(&finish.file).map(thumbnail_size),
                    path: finish.file.clone(),
                    number: 0,
                    iterations: 1,
                    in_use: finish.in_use,
                    outlined: finish.outlined,
                    unverified: finish.unverified,
                    finishing: Some(finish.artifact.split_once(": ").map_or(finish.artifact.as_str(), |(_, role)| role).to_string()),
                });
            }
        }
        Some(Filled { cell, own, references, tiles })
    }
}

/// A thumbnail's size.
fn thumbnail_size(thumbnail: &egui::ColorImage) -> egui::Vec2 {
    egui::vec2(thumbnail.size[0] as f32, thumbnail.size[1] as f32)
}

/// An image file as a thumbnail `THUMB_H` tall at most, or none for a file
/// that is not an image or cannot be read.
fn thumbnail(file: &Path) -> Option<egui::ColorImage> {
    if !crate::prompt_page::media_type(&file.to_string_lossy()).starts_with("image/") {
        return None;
    }
    let icon = eframe::icon_data::from_png_bytes(&std::fs::read(file).ok()?).ok()?;
    let (width, height) = (icon.width as usize, icon.height as usize);
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (THUMB_H as f32 / height as f32).min(1.0);
    let (w, h) = (((width as f32 * scale).round() as usize).max(1), ((height as f32 * scale).round() as usize).max(1));
    // Each thumbnail pixel takes the source pixel at its centre.
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let sy = ((y as f32 + 0.5) / scale) as usize;
        for x in 0..w {
            let sx = ((x as f32 + 0.5) / scale) as usize;
            let at = (sy.min(height - 1) * width + sx.min(width - 1)) * 4;
            rgba.extend_from_slice(&icon.rgba[at..at + 4]);
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

/// A path's file name, for a reference that is no canon artifact's file.
fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_string(), |name| name.to_string_lossy().into_owned())
}

/// Each chain's artifacts in use that its cells draw outlined, and those
/// they mark Unverified, as Studio shows them.
fn chain_marks(read: &Read) -> BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> {
    let mut marks: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    for ((chain, _), row) in &read.steps {
        let Some(artifact) = row.get("artifact").and_then(Value::as_str).filter(|artifact| !artifact.is_empty()) else { continue };
        // As the cell draws it: its asset in use, or else its own row.
        let (outlined, unverified) = match read.assets.iter().find(|asset| asset.in_use && asset.artifact.as_deref() == Some(artifact)) {
            Some(asset) => (asset.outlined, asset.unverified),
            None => (read.touches.out_of_date.contains_key(artifact), read.touches.unverified.contains_key(artifact)),
        };
        let entry = marks.entry(chain.clone()).or_default();
        if outlined {
            entry.0.insert(artifact.to_string());
        }
        if unverified {
            entry.1.insert(artifact.to_string());
        }
    }
    marks
}

/// Every step, what each makes, canon, and the project's assets, at once.
#[cfg(test)]
fn read_facts(scripts: &Path, folder: &Path, setup: &[(String, String)], pipeline: &str) -> Read {
    let mut read = read_steps(scripts, folder, setup, pipeline);
    (read.assets, read.touches) = read_marks(scripts, folder, setup, pipeline, &read.canon);
    read
}

/// Every step, what each makes, canon, and each written step's text: what
/// a recipe's cells need to show, read first, in two of Skills' queries.
fn read_steps(scripts: &Path, folder: &Path, setup: &[(String, String)], pipeline: &str) -> Read {
    let mut read = Read { canon: read_canon(scripts, folder, setup, pipeline).unwrap_or_default(), ..Read::default() };
    let rows = script(scripts, folder, setup, "pipeline.py", &["sql", pipeline, STEPS, "--read-only"]).unwrap_or_default();
    for row in rows.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let text = |key: &str| row.get(key).and_then(Value::as_str).map(String::from);
        let (Some(chain), Some(name)) = (text("chain"), text("name")) else { continue };
        let key = (chain, name);
        read.makes.insert(key.clone(), step_makes(scripts, &row));
        read.steps.insert(key, row);
    }
    // Each step's written document, read to show in its cell.
    for row in read.steps.values() {
        let Some(file) = row.get("artifact").and_then(Value::as_str).and_then(|artifact| read.canon.files.get(artifact)) else { continue };
        if protocol::canon::kind_of_file(file) == Some(protocol::canon::DOCUMENT_KIND)
            && let Ok(text) = std::fs::read_to_string(folder.join(file))
        {
            read.texts.insert(file.clone(), text);
        }
    }
    read
}

/// The project's assets and what Skills' `touches --json` finds out of date
/// and unverified, read once for both.
fn read_marks(scripts: &Path, folder: &Path, setup: &[(String, String)], pipeline: &str, canon: &Canon) -> (Vec<Asset>, protocol::canon::Touches) {
    let touches = script(scripts, folder, setup, "pipeline.py", &["touches", pipeline, "--json"]).ok().and_then(|printed| serde_json::from_str::<Value>(&printed).ok());
    let Some(touches) = touches else { return Default::default() };
    (crate::assets::assets_from(scripts, folder, setup, pipeline, canon, &touches), protocol::canon::Touches::from_value(&touches))
}

/// Each image a read's cells show, as a thumbnail, made once.
fn thumbnails_of(read: &Read, folder: &Path, made: &Made) -> HashMap<String, egui::ColorImage> {
    let mut thumbnails = HashMap::new();
    // Every image a cell shows: each step's references and each asset at
    // its latest iteration.
    let mut paths: Vec<String> = read.assets.iter().map(|asset| asset.canonical().to_string()).collect();
    paths.extend(read.assets.iter().flat_map(|asset| asset.finishing.iter().map(|finish| finish.file.clone())));
    for row in read.steps.values() {
        let refs: Vec<Value> = row.get("refs").and_then(Value::as_str).and_then(|refs| serde_json::from_str(refs).ok()).unwrap_or_default();
        for reference in refs {
            let file = reference.get("file").and_then(Value::as_str).map(String::from);
            let file = file.or_else(|| reference.get("artifact").and_then(Value::as_str).and_then(|artifact| read.canon.files.get(artifact).cloned()));
            paths.extend(file);
        }
    }
    paths.sort();
    paths.dedup();
    // Those not made yet are made on up to four threads at once, as a
    // project such as Last order has hundreds.
    let missing: Vec<&String> = {
        let made = made.lock().map(|made| made.clone()).unwrap_or_default();
        paths.iter().filter(|path| !made.contains_key(*path)).collect()
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 4);
    std::thread::scope(|scope| {
        for share in missing.chunks(missing.len().div_ceil(threads).max(1)) {
            scope.spawn(move || {
                for path in share {
                    let thumb = thumbnail(&folder.join(path));
                    if let Ok(mut made) = made.lock() {
                        made.insert((*path).clone(), thumb);
                    }
                }
            });
        }
    });
    let made = made.lock().map(|made| made.clone()).unwrap_or_default();
    for path in paths {
        if let Some(Some(thumb)) = made.get(&path) {
            thumbnails.insert(path, thumb.clone());
        }
    }
    thumbnails
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Catches a step cell drawn empty, a reference shown by its file when
    /// it is canon, or a gallery missing an asset, its seal, or its outline.
    #[test]
    fn a_step_cell_is_filled_with_its_gallery() {
        let mut canon = Canon::default();
        canon.files.insert(String::from("Otis: model sheet"), String::from("library/otis.png"));
        let mut read = Read { canon, ..Read::default() };
        let key = (String::from("Otis"), String::from("expressions"));
        read.steps.insert(
            key.clone(),
            json!({ "chain": "Otis", "ord": 2, "name": "expressions", "skill": "generate-model-sheet", "artifact": "Otis: expressions",
                    "endpoint": r#"{"kind": "openrouter-image", "model": "openai/gpt-image-2.5-sunburst"}"#, "template": "Six expressions of Otis.",
                    "refs": r#"[{"artifact": "Otis: model sheet", "role": "Reference"}, {"file": "sources/cook.jpg"}]"# }),
        );
        let asset = |first: &str, in_use: bool, outlined: bool, order: i64| Asset {
            first: first.to_string(),
            iterations: Vec::new(),
            cell: Some((String::from("Otis"), order)),
            artifact: in_use.then(|| String::from("Otis: expressions")),
            in_use,
            outlined,
            unverified: false,
            finishing: Vec::new(),
        };
        read.assets = vec![
            asset("library/2026-11-10_12-01-expressions-2.png", false, false, 2),
            asset("library/2026-11-10_12-00-expressions-1.png", true, true, 2),
            asset("library/2026-11-10_11-00-model-sheet.png", true, false, 1),
        ];
        read.thumbnails.insert(String::from("library/2026-11-10_12-00-expressions-1.png"), egui::ColorImage::filled([200, 100], egui::Color32::WHITE));
        // The asset in use's finishing, and one of that, as the grouping
        // gives it.
        let finish = |artifact: &str, file: &str| crate::assets::Finish { artifact: artifact.to_string(), file: file.to_string(), in_use: true, outlined: false, unverified: false };
        read.assets[1].finishing = vec![finish("Otis: expressions, mixed", "library/mixed.mp4"), finish("Otis: expressions, mixed, 4K", "library/mixed-4k.mp4")];
        let cells = ChainCells { read: Some(read), ..ChainCells::default() };
        let mut declared = Cell::text("Otis/2", "");
        declared.input.clear();
        declared.kind = String::from(protocol::IMAGE_KIND);
        declared.step = Some(protocol::StepRef { chain: key.0, step: key.1 });
        let filled = cells.filled(&declared).expect("not filled");
        assert_eq!(filled.cell.prompt(), "Six expressions of Otis.");
        assert_eq!(filled.cell.model.as_deref(), Some("openai/gpt-image-2.5-sunburst"));
        assert_eq!(filled.references.iter().map(|shown| shown.name.as_str()).collect::<Vec<_>>(), ["Otis: model sheet", "cook.jpg"]);
        assert_eq!(filled.references[0].role.as_deref(), Some("Reference"));
        assert_eq!(
            filled.tiles.iter().map(|tile| (tile.number, tile.in_use, tile.outlined, tile.finishing.as_deref())).collect::<Vec<_>>(),
            [(1, true, true, None), (2, false, false, None), (0, true, false, Some("expressions, mixed")), (0, true, false, Some("expressions, mixed, 4K"))]
        );
        assert_eq!(filled.own, None, "its artifact is drawn in its gallery");
        assert!(filled.outlined());
        // A tile's size is its thumbnail's, known without decoding anything.
        assert_eq!((filled.tiles[0].size, filled.tiles[1].size), (Some(egui::vec2(200.0, 100.0)), None));
        // A written document's step shows its own file, with Skills' mark.
        let mut read = cells.read.unwrap();
        let key = (String::from("the story"), String::from("beat sheet"));
        read.steps.insert(key.clone(), json!({ "chain": "the story", "ord": 1, "name": "beat sheet", "artifact": "Last order: beat sheet", "endpoint": r#"{"kind": "agent"}"#, "template": "", "refs": "[]" }));
        read.canon.files.insert(String::from("Last order: beat sheet"), String::from("brief/beat-sheet.md"));
        read.touches.unverified.insert(String::from("Last order: beat sheet"), String::from("no record"));
        let cells = ChainCells { read: Some(read), ..ChainCells::default() };
        let mut declared = Cell::text("the story/1", "");
        declared.input.clear();
        declared.step = Some(protocol::StepRef { chain: key.0, step: key.1 });
        let own = cells.filled(&declared).unwrap().own;
        assert_eq!(own, Some(Own { file: String::from("brief/beat-sheet.md"), outlined: false, unverified: true, text: None }));
        // With its text read, it is a Markdown block holding that text.
        let mut read = cells.read.unwrap();
        read.texts.insert(String::from("brief/beat-sheet.md"), String::from("# Beat sheet"));
        let cells = ChainCells { read: Some(read), ..ChainCells::default() };
        declared.kind = String::from(protocol::MARKDOWN_KIND);
        declared.state = protocol::CellState::Done;
        let block = cells.filled(&declared).unwrap().cell;
        assert_eq!((block.kind.as_str(), block.prompt().as_str(), block.state), (protocol::MARKDOWN_KIND, "# Beat sheet", protocol::CellState::Done));
        // A draft is drawn as declared.
        assert!(cells.filled(&Cell::text("draft", "a prompt")).is_none());
    }

    /// Catches outlines checked only by eye: on Last order, each chain's
    /// artifacts outlined in its cells are exactly those of its steps that
    /// Skills' `touches --json` lists out of date, and those marked
    /// Unverified exactly those it lists unverified. It only reads: set
    /// `LAST_ORDER` and `SPUMCAKE_SKILLS_SCRIPTS`.
    #[test]
    fn last_orders_outlines_are_skills_touches() {
        let (Some(project), Some(scripts)) = (std::env::var_os("LAST_ORDER"), std::env::var_os("SPUMCAKE_SKILLS_SCRIPTS")) else { return };
        let (project, scripts) = (PathBuf::from(project), PathBuf::from(scripts));
        let pipeline = living_pipeline(&project).unwrap();
        let read = read_facts(&scripts, &project, &[], &pipeline);
        assert!(!read.steps.is_empty(), "no steps were read");
        let touches: Value = serde_json::from_str(&script(&scripts, &project, &[], "pipeline.py", &["touches", &pipeline, "--json"]).unwrap()).unwrap();
        let listed = |key: &str| -> BTreeSet<String> {
            touches.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(|entry| entry.get("artifact").and_then(Value::as_str).map(String::from)).collect()
        };
        let (out_of_date, unverified) = (listed("out_of_date"), listed("unverified"));
        // Each chain's steps' artifacts, as Skills lists them.
        let mut expected: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        for ((chain, _), row) in &read.steps {
            let Some(artifact) = row.get("artifact").and_then(Value::as_str) else { continue };
            let entry = expected.entry(chain.clone()).or_default();
            if out_of_date.contains(artifact) {
                entry.0.insert(artifact.to_string());
            }
            if unverified.contains(artifact) {
                entry.1.insert(artifact.to_string());
            }
        }
        expected.retain(|_, (outlined, marked)| !outlined.is_empty() || !marked.is_empty());
        let mut shown = chain_marks(&read);
        shown.retain(|_, (outlined, marked)| !outlined.is_empty() || !marked.is_empty());
        assert_eq!(shown, expected, "Studio's outlines differ from touches --json");
        assert!(expected.values().any(|(outlined, _)| !outlined.is_empty()), "Last order has an outline to compare");
    }

    /// Catches a written step shown empty: Last order's beat sheet, in the
    /// story's chain, fills its cell as a Markdown block with the file's text.
    #[test]
    fn last_orders_beat_sheet_is_a_markdown_block() {
        let (Some(project), Some(scripts)) = (std::env::var_os("LAST_ORDER"), std::env::var_os("SPUMCAKE_SKILLS_SCRIPTS")) else { return };
        let (project, scripts) = (PathBuf::from(project), PathBuf::from(scripts));
        let pipeline = living_pipeline(&project).unwrap();
        let cells = ChainCells { read: Some(read_facts(&scripts, &project, &[], &pipeline)), ..ChainCells::default() };
        let read = cells.read.as_ref().unwrap();
        let (key, _) = read.steps.iter().find(|(_, row)| row.get("artifact").and_then(Value::as_str) == Some("Last order: beat sheet")).expect("the beat sheet's step");
        let mut declared = Cell::text(String::from("the story/1"), "");
        declared.input.clear();
        declared.step = Some(protocol::StepRef { chain: key.0.clone(), step: key.1.clone() });
        let found = cells.filled(&declared).expect("the beat sheet's cell is filled");
        assert_eq!(found.cell.kind, protocol::MARKDOWN_KIND);
        let text = found.cell.input.iter().find_map(|part| match part {
            protocol::CellPart::Text { text } => Some(text.clone()),
            _ => None,
        });
        assert!(text.is_some_and(|text| text.contains("Beat sheet")), "the block holds the file's text");
    }

    /// Catches a recipe shown again with what was read before, as after a
    /// change in Claude Code just before it was opened again: showing a
    /// recipe of steps again reads again at once, while the same one, left
    /// showing with nothing changed, is not read again.
    #[test]
    fn a_recipe_shown_again_is_read_again() {
        let folder = std::env::temp_dir().join(format!("chain-cells-shown-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("pipeline/001")).unwrap();
        std::fs::write(folder.join("pipeline/001/canon.sql"), "").unwrap();
        let scripts = folder.join("no-scripts");
        let mut cells = ChainCells::default();
        let settle = |cells: &mut ChainCells, tab: &str| {
            for _ in 0..200 {
                cells.update(&folder, &scripts, &[], (0, tab));
                if !cells.reading() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("a read never ended");
        };
        settle(&mut cells, "1");
        cells.update(&folder, &scripts, &[], (0, "1"));
        assert!(!cells.reading(), "the same recipe, unchanged, was read again");
        // Shown again, as another tab or reopened, it is read at once.
        cells.update(&folder, &scripts, &[], (0, "2"));
        assert!(cells.reading(), "a recipe shown again was not read again");
        settle(&mut cells, "2");
        let _ = std::fs::remove_dir_all(folder);
    }
}
