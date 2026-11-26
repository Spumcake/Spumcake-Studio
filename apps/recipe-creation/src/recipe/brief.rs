//! The brief as a recipe: Open brief shows each page of the project's
//! `brief/` as a Markdown block, in order, edited in place, and each edit
//! is written back to its page when the block loses focus, since `brief/`
//! is the one folder the agent and the user write by hand. No link to canon
//! is inferred: "Ask the assistant" asks for Skills' `project-brief` audit,
//! what the brief asks for that canon does not show yet. A page added or
//! changed elsewhere, such as by Claude Code, shows when it is next seen.
//! Pages are never added, moved, or deleted here.

use super::{AppMessage, Cell, CellPart, CellState, ContentsKind, MARKDOWN_KIND, Session};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The brief's tab's name, the folder it shows.
pub(super) const BRIEF: &str = "brief";

/// What "Ask the assistant" asks of the assistant in the brief.
pub(super) const AUDIT: &str = "Audit the brief against canon: what it asks for that canon does not show yet.";

/// The refusal when a page changed outside Studio while its block was open.
pub(super) const CHANGED_OUTSIDE: &str = "The page changed outside Studio since it was opened, so the edit was not written.";

/// Over a kept audit when the brief or canon changed since it was made, as
/// `project-brief` says an audit is current only while both still match.
pub(super) const AUDIT_STALE: &str = "The brief or canon changed since this audit was made";

/// Where `project-brief` keeps each audit, and how each is named.
const AUDITS: &str = "agent";
const AUDIT_NAME: &str = "-brief-audit-";

/// The brief's pages and when each last changed.
pub(super) type Stamp = Vec<(String, Option<SystemTime>)>;

impl Session {
    /// The project's brief folder.
    fn brief_folder(&self) -> Option<PathBuf> {
        Some(self.project.as_ref()?.join(BRIEF))
    }

    /// Each page of the brief, by its path in the project, in order: its
    /// HTML pages, as `project-brief` writes them, and any Markdown page.
    pub(super) fn brief_pages(&self) -> Stamp {
        let Some(folder) = self.brief_folder() else { return Vec::new() };
        let mut pages: Stamp = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let page = !name.starts_with('.') && (name.ends_with(".html") || name.ends_with(".md"));
                page.then(|| (format!("{BRIEF}/{name}"), entry.metadata().and_then(|metadata| metadata.modified()).ok()))
            })
            .collect();
        pages.sort();
        pages
    }

    /// What the brief's recipe shows besides its pages, and when each last
    /// changed: the newest kept audit, and canon.sql, which the audit is
    /// checked against.
    fn audit_stamp(&self) -> Stamp {
        let mut stamp: Stamp = self.newest_audit().into_iter().map(|audit| {
            let at = self.project.as_ref().and_then(|project| std::fs::metadata(project.join(&audit)).and_then(|metadata| metadata.modified()).ok());
            (audit, at)
        }).collect();
        if let Some(canon) = self.living_pipeline().map(|pipeline| format!("pipeline/{pipeline}/canon.sql")) {
            let at = self.project.as_ref().and_then(|project| std::fs::metadata(project.join(&canon)).and_then(|metadata| metadata.modified()).ok());
            stamp.push((canon, at));
        }
        stamp
    }

    /// The newest audit `project-brief` kept, `agent/<time>-brief-audit-<pipeline>.md`,
    /// of the living pipeline when one is named for it.
    fn newest_audit(&self) -> Option<String> {
        let folder = self.project.as_ref()?.join(AUDITS);
        let mut audits: Vec<String> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.contains(AUDIT_NAME) && name.ends_with(".md")).collect();
        audits.sort();
        let living: Option<u32> = self.living_pipeline().and_then(|pipeline| pipeline.parse().ok());
        let of_living = |name: &&String| name.rsplit_once(AUDIT_NAME).and_then(|(_, rest)| rest.trim_end_matches(".md").parse::<u32>().ok()) == living;
        audits.iter().rev().find(of_living).or(audits.last()).map(|name| format!("{AUDITS}/{name}"))
    }

    /// The newest audit as its block: its text as kept, under a line saying
    /// so when a file it was made against changed since.
    fn audit_cell(&self) -> Option<Cell> {
        let project = self.project.as_ref()?;
        let audit = self.newest_audit()?;
        let text = std::fs::read_to_string(project.join(&audit)).ok()?;
        // Its "brief:" and "canon:" lines: each file and its sha256 then.
        let changed = text.lines().filter_map(|line| line.strip_prefix("brief: ").or_else(|| line.strip_prefix("canon: "))).any(|recorded| {
            let Some((file, hash)) = recorded.trim().rsplit_once(' ') else { return true };
            std::fs::read(project.join(file)).map(|bytes| hex(&Sha256::digest(&bytes))).ok().as_deref() != Some(hash.trim())
        });
        let shown = if changed {
            // Its time from its name, "2026-11-21_10-00", as "2026-11-21 10:00".
            let made = audit.trim_start_matches(&format!("{AUDITS}/")).split(AUDIT_NAME).next().unwrap_or_default();
            let date = match (made.get(..10), made.get(11..16)) {
                (Some(day), Some(time)) => format!("{day} {}", time.replace('-', ":")),
                _ => made.to_string(),
            };
            format!("*{AUDIT_STALE}, {date}*.\n\n{text}")
        } else {
            text
        };
        let mut cell = Cell::text(audit, &shown);
        cell.kind = String::from(MARKDOWN_KIND);
        cell.state = CellState::Done;
        Some(cell)
    }

    /// Whether `cell` is the brief's audit, read and never written here.
    pub(super) fn is_audit(cell: &str) -> bool {
        cell.starts_with(&format!("{AUDITS}/")) && cell.contains(AUDIT_NAME)
    }

    /// Whether `path` is the project's brief folder.
    pub(super) fn is_brief_path(&self, path: &str) -> bool {
        let path = Path::new(path);
        let path = if path.is_absolute() { path.to_path_buf() } else { self.project.as_ref().map_or_else(|| path.to_path_buf(), |project| project.join(path)) };
        let (Ok(path), Some(Ok(folder))) = (path.canonicalize(), self.brief_folder().map(|folder| folder.canonicalize())) else { return false };
        path == folder
    }

    /// The brief's recipe, shown, made from its pages when not open yet.
    pub(super) fn open_brief(&mut self, out: &mut Vec<AppMessage>) -> Option<usize> {
        let folder = self.brief_folder()?;
        let index = match self.recipes.iter().position(|recipe| recipe.brief) {
            Some(index) => index,
            None => {
                let index = self.push_recipe(None);
                let recipe = &mut self.recipes[index];
                recipe.brief = true;
                recipe.label = String::from(BRIEF);
                recipe.path = Some(folder);
                recipe.cells.clear();
                recipe.selected = None;
                out.push(AppMessage::Contents { tab: recipe.id.clone(), kind: ContentsKind::Cells });
                index
            }
        };
        self.active = index;
        self.read_brief(index);
        let tab = self.recipes[index].id.clone();
        self.emit_tab(&tab, out);
        out.extend(self.declared());
        Some(index)
    }

    /// The brief's cells read again from its pages, the selection kept.
    /// With `editing` kept, a block showing its source stays as it is, and
    /// its page as last seen, so an edit is never written over a change
    /// made meanwhile.
    fn read_brief_keeping(&mut self, index: usize, editing: bool) {
        let mut pages = self.brief_pages();
        let project = self.project.clone().unwrap_or_default();
        let before = std::mem::take(&mut self.recipes[index].cells);
        let seen = self.brief_seen.clone().unwrap_or_default();
        let cells: Vec<Cell> = pages
            .iter_mut()
            .map(|(page, at)| {
                if editing && let Some(open) = before.iter().find(|cell| &cell.id == page && cell.state == CellState::Idle) {
                    *at = seen.iter().find(|(known, _)| known == page).and_then(|(_, at)| *at);
                    return open.clone();
                }
                let text = std::fs::read_to_string(project.join(page.as_str())).unwrap_or_default();
                let mut cell = Cell::text(page.clone(), &text);
                cell.kind = String::from(MARKDOWN_KIND);
                cell.state = CellState::Done;
                cell
            })
            .collect();
        let mut cells = cells;
        // The newest audit after the pages: what the brief asks for that
        // canon does not show yet, as project-brief found it.
        cells.extend(self.audit_cell());
        pages.extend(self.audit_stamp());
        self.brief_seen = Some(pages);
        let recipe = &mut self.recipes[index];
        if recipe.selected.as_ref().is_none_or(|selected| !cells.iter().any(|cell| &cell.id == selected)) {
            recipe.selected = cells.first().map(|cell| cell.id.clone());
        }
        recipe.cells = cells;
    }

    /// The brief's cells read again from its pages, every one.
    fn read_brief(&mut self, index: usize) {
        self.read_brief_keeping(index, false);
    }

    /// When a page of the open brief changed elsewhere, its cells are read
    /// again, but for a block being edited.
    pub(super) fn check_brief(&mut self, out: &mut Vec<AppMessage>) {
        let Some(index) = self.recipes.iter().position(|recipe| recipe.brief) else { return };
        let mut now = self.brief_pages();
        now.extend(self.audit_stamp());
        if self.brief_seen.as_ref() == Some(&now) {
            return;
        }
        self.read_brief_keeping(index, true);
        let tab = self.recipes[index].id.clone();
        self.emit_tab(&tab, out);
    }

    /// Whether the recipe at `index` is the brief's.
    pub(super) fn in_brief(&self, index: usize) -> bool {
        self.recipes.get(index).is_some_and(|recipe| recipe.brief)
    }

    /// A page's block edited: its text written back to its page.
    pub(super) fn save_page(&mut self, index: usize, cell: &str, out: &mut Vec<AppMessage>) {
        let Some(project) = self.project.clone() else { return };
        // Only a page is written; an audit is never changed once kept.
        if !cell.starts_with(&format!("{BRIEF}/")) {
            return;
        }
        let Some(found) = self.recipes[index].cells.iter().find(|known| known.id == cell) else { return };
        let text: String = found.input.iter().filter_map(|part| match part {
            CellPart::Text { text } => Some(text.as_str()),
            _ => None,
        }).collect();
        let file = project.join(cell);
        if std::fs::read_to_string(&file).ok().as_deref() == Some(text.as_str()) {
            return;
        }
        // A page changed outside Studio since it was read is never written
        // over: the edit is refused, and the page shown as it is now.
        let now = self.brief_pages().into_iter().find(|(page, _)| page == cell).and_then(|(_, at)| at);
        let seen = self.brief_seen.as_ref().and_then(|seen| seen.iter().find(|(page, _)| page == cell)).and_then(|(_, at)| *at);
        if now != seen {
            self.refuse(index, CHANGED_OUTSIDE, out);
            self.read_brief(index);
            let tab = self.recipes[index].id.clone();
            self.emit_tab(&tab, out);
            return;
        }
        match std::fs::write(&file, text) {
            Ok(()) => {
                // Written, it shows rendered, as last seen now.
                let at = self.brief_pages().into_iter().find(|(page, _)| page == cell).and_then(|(_, at)| at);
                if let Some(seen) = self.brief_seen.as_mut().and_then(|seen| seen.iter_mut().find(|(page, _)| page == cell)) {
                    seen.1 = at;
                }
                if let Some(found) = self.recipes[index].cells.iter_mut().find(|known| known.id == cell) {
                    found.state = CellState::Done;
                }
                let tab = self.recipes[index].id.clone();
                self.emit_tab(&tab, out);
            }
            Err(error) => self.refuse(index, &format!("The page could not be written: {error}"), out),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
