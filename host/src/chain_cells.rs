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
use std::collections::HashMap;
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
    pub references: Vec<Shown>,
    pub tiles: Vec<Tile>,
}

impl Filled {
    /// Whether an asset in use is out of date, so the cell is outlined in red.
    pub(crate) fn outlined(&self) -> bool {
        self.tiles.iter().any(|tile| tile.in_use && tile.outlined)
    }
}

/// What one read found.
#[derive(Default)]
struct Read {
    steps: HashMap<(String, String), Value>,
    makes: HashMap<(String, String), Option<String>>,
    canon: Canon,
    assets: Vec<Asset>,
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
    reading: Option<Receiver<Read>>,
    read: Option<Read>,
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
        if let Some(reading) = &self.reading {
            match reading.try_recv() {
                Ok(read) => {
                    self.read = Some(read);
                    self.reading = None;
                    arrived = true;
                }
                Err(TryRecvError::Empty) => {}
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
            let _ = send.send(read_all(&scripts, &folder, &setup, &pipeline, &made));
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
        let tiles = assets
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
            })
            .collect();
        Some(Filled { cell, references, tiles })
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

/// Every step, what each makes, canon, and the project's assets, read
/// through Skills' own scripts.
fn read_all(scripts: &Path, folder: &Path, setup: &[(String, String)], pipeline: &str, made: &Made) -> Read {
    let mut read = Read { canon: read_canon(scripts, folder, setup, pipeline).unwrap_or_default(), ..Read::default() };
    let rows = script(scripts, folder, setup, "pipeline.py", &["sql", pipeline, STEPS, "--read-only"]).unwrap_or_default();
    for row in rows.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let text = |key: &str| row.get(key).and_then(Value::as_str).map(String::from);
        let (Some(chain), Some(name)) = (text("chain"), text("name")) else { continue };
        let key = (chain, name);
        read.makes.insert(key.clone(), step_makes(scripts, &row));
        read.steps.insert(key, row);
    }
    read.assets = crate::assets::read_assets(scripts, folder, setup, pipeline).unwrap_or_default();
    // Every image a cell shows: each step's references and each asset at
    // its latest iteration.
    let mut paths: Vec<String> = read.assets.iter().map(|asset| asset.canonical().to_string()).collect();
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
    for path in paths {
        let known = made.lock().ok().and_then(|made| made.get(&path).cloned());
        let thumb = match known {
            Some(thumb) => thumb,
            None => {
                let thumb = thumbnail(&folder.join(&path));
                if let Ok(mut made) = made.lock() {
                    made.insert(path.clone(), thumb.clone());
                }
                thumb
            }
        };
        if let Some(thumb) = thumb {
            read.thumbnails.insert(path, thumb);
        }
    }
    read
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
            filled.tiles.iter().map(|tile| (tile.number, tile.in_use, tile.outlined)).collect::<Vec<_>>(),
            [(1, true, true), (2, false, false)]
        );
        assert!(filled.outlined());
        // A tile's size is its thumbnail's, known without decoding anything.
        assert_eq!((filled.tiles[0].size, filled.tiles[1].size), (Some(egui::vec2(200.0, 100.0)), None));
        // A draft is drawn as declared.
        assert!(cells.filled(&Cell::text("draft", "a prompt")).is_none());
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
