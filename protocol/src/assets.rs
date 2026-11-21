//! A reference asset's iterations, read from a project's own plain files the
//! same way for every asset, in canon or not, as the data model guide and
//! the 0.15 plan's rule "The storyboard's timeline" set out:
//! - a version published as an edit of the artifact itself, `edited_from` on
//!   a `publish` event in a pipeline's `runs.jsonl`, or made again to fix it,
//!   `fixes`;
//! - a file filed with Spumcake-Skills' `request.py resource --iterates`,
//!   whose line in `prompts/resources/records.jsonl` names the file it
//!   iterates as `"iterates": {"file", "sha256"}`.
//!
//! A file filed only `--from` others, such as a drawn hold over a keyframe, is
//! made from them and never their iteration; another take put in use for a
//! step, a publish that only `replaced`, is another asset. Pure: the callers
//! read the files and pass their text, so a workspace and the host read
//! iterations alike.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The field a filed file's record names the file it iterates in.
pub const ITERATES: &str = "iterates";

/// Where a project keeps the records of what it filed, relative to it.
pub const RESOURCE_RECORDS: &str = "prompts/resources/records.jsonl";

/// One iteration of a file: when it was filed or published, its file, and
/// whether it was a fix, made again because it was out of date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iterated {
    pub at: String,
    pub file: String,
    pub fix: bool,
}

/// Each file, by the files filed or published as its iterations, oldest
/// first, and each iteration by every file it iterates or fixes, in the
/// order they were read, as one filed `--iterates` one file and later
/// published to fix another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Iterations {
    next: HashMap<String, Vec<Iterated>>,
    before: HashMap<String, Vec<String>>,
    /// Each file a script step's `run` filed, by the step's chain and name.
    ran: HashMap<String, (String, String)>,
    /// Each publish that only `replaced` a version, as its time, file, the
    /// version it replaced, and its artifact: an iteration when the file is
    /// a rebuild by the step that makes that artifact (`with_steps`).
    replaced: Vec<(String, String, String, String)>,
}

impl Iterations {
    /// From the text of `records.jsonl` and of each pipeline's `runs.jsonl`.
    /// Lines that are not JSON, or name no iteration, are passed over.
    pub fn from_text(records: &str, run_logs: &[&str]) -> Self {
        let mut found = Self::default();
        for record in json_lines(records) {
            // The iterated file, as Skills writes it, or a plain path.
            let of = record.get(ITERATES).and_then(|iterates| text(iterates, "file").or_else(|| iterates.as_str()));
            if let (Some(of), Some(file)) = (of, text(&record, "file")) {
                found.add(of, file, text(&record, "at").unwrap_or_default(), false);
            }
        }
        for event in run_logs.iter().flat_map(|log| json_lines(log)) {
            if text(&event, "event") == Some("run")
                && let (Some(chain), Some(step)) = (text(&event, "chain"), text(&event, "step"))
            {
                for file in event.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    found.ran.insert(file.to_string(), (chain.to_string(), step.to_string()));
                }
            }
            if text(&event, "event") != Some("publish") {
                continue;
            }
            let Some(file) = text(&event, "file") else {
                continue;
            };
            let at = text(&event, "at").unwrap_or_default();
            if let Some(of) = text(&event, "edited_from") {
                found.add(of, file, at, false);
            }
            if let Some(of) = text(&event, "fixes") {
                found.add(of, file, at, true);
            }
            if let (Some(of), None, None, Some(artifact)) = (text(&event, "replaced"), text(&event, "edited_from"), text(&event, "fixes"), text(&event, "artifact")) {
                found.replaced.push((at.to_string(), file.to_string(), of.to_string(), artifact.to_string()));
            }
        }
        found.order();
        found
    }

    /// With which step makes which artifact, as canon has it, by chain,
    /// step, and artifact: a script step's rebuild, filed by a `run` of the
    /// step that makes the artifact and published in place of its last
    /// version, is that version's next iteration, never a fix. A request's
    /// take put in use stays an asset of its own.
    pub fn with_steps<'a>(mut self, makes: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>) -> Self {
        let makes: HashMap<(&str, &str), &str> = makes.into_iter().map(|(chain, step, artifact)| ((chain, step), artifact)).collect();
        for (at, file, of, artifact) in std::mem::take(&mut self.replaced) {
            let rebuilt = self.ran.get(&file).and_then(|(chain, step)| makes.get(&(chain.as_str(), step.as_str()))).is_some_and(|made| *made == artifact);
            if rebuilt {
                self.add(&of, &file, &at, false);
            }
        }
        self.order();
        self
    }

    /// Each file's iterations oldest first, each once.
    fn order(&mut self) {
        for later in self.next.values_mut() {
            later.sort_by(|a, b| (&a.at, &a.file).cmp(&(&b.at, &b.file)));
            // A file filed and then published as an iteration is one
            // iteration, at its first, and a fix when either says so.
            let mut kept: Vec<Iterated> = Vec::new();
            for next in later.drain(..) {
                match kept.iter_mut().find(|known| known.file == next.file) {
                    Some(known) => known.fix |= next.fix,
                    None => kept.push(next),
                }
            }
            *later = kept;
        }
    }

    fn add(&mut self, of: &str, file: &str, at: &str, fix: bool) {
        if of != file {
            self.next.entry(of.to_string()).or_default().push(Iterated { at: at.to_string(), file: file.to_string(), fix });
            let before = self.before.entry(file.to_string()).or_default();
            if !before.iter().any(|known| known == of) {
                before.push(of.to_string());
            }
        }
    }

    /// The files filed or published as iterations of `file` itself, oldest
    /// first, each once.
    pub fn next(&self, file: &str) -> &[Iterated] {
        self.next.get(file).map_or(&[], Vec::as_slice)
    }

    /// Every file that iterates another, with each file it iterates or
    /// fixes.
    pub fn iterated(&self) -> impl Iterator<Item = (&str, &str)> {
        self.before.iter().flat_map(|(file, before)| before.iter().map(move |of| (file.as_str(), of.as_str())))
    }

    /// Every file that has iterations of its own.
    pub fn with_iterations(&self) -> impl Iterator<Item = &str> {
        self.next.keys().map(String::as_str)
    }

    /// The latest iteration of `file`: its newest iteration's latest, and
    /// so on, or `file` itself when it has none.
    pub fn latest(&self, file: &str) -> String {
        let mut at = file.to_string();
        let mut seen = HashSet::new();
        while seen.insert(at.clone()) {
            match self.next.get(&at).and_then(|later| later.last()) {
                Some(newer) => at = newer.file.clone(),
                None => break,
            }
        }
        at
    }

    /// The asset's first file, the one `file` is an iteration of, through
    /// every iteration before it, or `file` itself. A file that iterates
    /// more than one follows the last read.
    pub fn first(&self, file: &str) -> String {
        let mut at = file.to_string();
        let mut seen = HashSet::new();
        while seen.insert(at.clone()) {
            match self.before.get(&at).and_then(|before| before.last()) {
                Some(older) => at = older.clone(),
                None => break,
            }
        }
        at
    }

    /// The asset `file` belongs to, as its stack: its first file, then each
    /// iteration after it, oldest first, to the latest.
    pub fn stack(&self, file: &str) -> Vec<String> {
        let mut stack = vec![self.first(file)];
        let mut seen: HashSet<String> = stack.iter().cloned().collect();
        let mut at = stack[0].clone();
        while let Some(newer) = self.next.get(&at).and_then(|later| later.last()) {
            if !seen.insert(newer.file.clone()) {
                break;
            }
            stack.push(newer.file.clone());
            at = newer.file.clone();
        }
        stack
    }
}

fn json_lines(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(values: &[Value]) -> String {
        values.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn iterations_are_read_alike_in_canon_or_not() {
        let records = lines(&[
            // A take no step uses, edited in its workspace twice.
            serde_json::json!({ "at": "2026-11-19T10:00:00Z", "file": "prompts/resources/take-2.png", "inputs": [{ "file": "library/take.png" }], ITERATES: { "file": "library/take.png", "sha256": "a1" } }),
            serde_json::json!({ "at": "2026-11-19T11:00:00Z", "file": "prompts/resources/take-3.png", "inputs": [{ "file": "prompts/resources/take-2.png" }], ITERATES: { "file": "prompts/resources/take-2.png", "sha256": "a2" } }),
            // A drawn hold over it: made from it, never its iteration.
            serde_json::json!({ "at": "2026-11-19T12:00:00Z", "file": "prompts/resources/shot-2-hold-1.png", "inputs": [{ "file": "prompts/resources/take-3.png" }] }),
        ]);
        let runs = lines(&[
            // The bell's keyframe edited, then fixed.
            serde_json::json!({ "event": "publish", "at": "2026-11-19T10:00:00Z", "artifact": "Last order: keyframe, the bell", "file": "prompts/resources/bell-2.png", "edited_from": "library/bell.png" }),
            serde_json::json!({ "event": "publish", "at": "2026-11-19T11:00:00Z", "artifact": "Last order: keyframe, the bell", "file": "library/bell-3.png", "fixes": "prompts/resources/bell-2.png" }),
            // Another take put in use: another asset, not an iteration.
            serde_json::json!({ "event": "publish", "at": "2026-11-19T12:00:00Z", "artifact": "Last order: keyframe, the line", "file": "library/line-take-4.png", "replaced": "library/line.png" }),
        ]);
        let found = Iterations::from_text(&records, &[&runs, "not json"]);
        assert_eq!(found.latest("library/take.png"), "prompts/resources/take-3.png");
        assert_eq!(found.latest("prompts/resources/take-2.png"), "prompts/resources/take-3.png");
        assert_eq!(found.latest("library/bell.png"), "library/bell-3.png");
        assert_eq!(found.latest("library/line.png"), "library/line.png");
        assert_eq!(found.latest("prompts/resources/shot-2-hold-1.png"), "prompts/resources/shot-2-hold-1.png");
        assert_eq!(found.first("prompts/resources/take-3.png"), "library/take.png");
        assert_eq!(found.stack("prompts/resources/take-2.png"), ["library/take.png", "prompts/resources/take-2.png", "prompts/resources/take-3.png"]);
        assert_eq!(found.stack("library/line-take-4.png"), ["library/line-take-4.png"]);
        // Each iteration once, a fix marked.
        assert_eq!(found.next("prompts/resources/bell-2.png"), [Iterated { at: "2026-11-19T11:00:00Z".into(), file: "library/bell-3.png".into(), fix: true }]);
        assert!(!found.next("library/bell.png")[0].fix);
        // Filed as an iteration, then published as one: one iteration.
        let filed_then_published = Iterations::from_text(
            &lines(&[serde_json::json!({ "at": "2026-11-19T10:00:00Z", "file": "prompts/resources/bell-edit.png", ITERATES: { "file": "library/bell.png", "sha256": "a1" } })]),
            &[&lines(&[serde_json::json!({ "event": "publish", "at": "2026-11-19T10:00:01Z", "file": "prompts/resources/bell-edit.png", "edited_from": "library/bell.png" })])],
        );
        assert_eq!(filed_then_published.next("library/bell.png").len(), 1);
        assert_eq!(filed_then_published.iterated().count(), 1);
        // Filed as an iteration of one file, then published to fix another:
        // an iteration of both, and both have iterations.
        let iterates_and_fixes = Iterations::from_text(
            &lines(&[serde_json::json!({ "at": "2026-11-19T10:00:00Z", "file": "prompts/resources/F.png", ITERATES: { "file": "library/A.png", "sha256": "a1" } })]),
            &[&lines(&[serde_json::json!({ "event": "publish", "at": "2026-11-19T11:00:00Z", "file": "prompts/resources/F.png", "fixes": "library/B.png" })])],
        );
        let mut of: Vec<&str> = iterates_and_fixes.iterated().map(|(_, of)| of).collect();
        of.sort();
        assert_eq!(of, ["library/A.png", "library/B.png"]);
        let mut with: Vec<&str> = iterates_and_fixes.with_iterations().collect();
        with.sort();
        assert_eq!(with, ["library/A.png", "library/B.png"]);
        assert_eq!(iterates_and_fixes.latest("library/A.png"), "prompts/resources/F.png");
        assert_eq!(iterates_and_fixes.first("prompts/resources/F.png"), "library/B.png");
        // A script step's rebuild published in place of its last version is
        // its next iteration, not a fix; a request's take put in use in
        // place of another is not, nor a rebuild by another step.
        let rebuilt = Iterations::from_text("", &[&lines(&[
            serde_json::json!({ "event": "run", "at": "2026-11-20T10:00:00Z", "chain": "the line-art shot", "step": "composite", "files": ["prompts/resources/composite-2.mp4"] }),
            serde_json::json!({ "event": "publish", "at": "2026-11-20T10:00:01Z", "artifact": "Last order: composite", "file": "prompts/resources/composite-2.mp4", "replaced": "prompts/resources/composite.mp4" }),
            serde_json::json!({ "event": "run", "at": "2026-11-20T11:00:00Z", "chain": "the line-art shot", "step": "other", "files": ["prompts/resources/other.mp4"] }),
            serde_json::json!({ "event": "publish", "at": "2026-11-20T11:00:01Z", "artifact": "Last order: composite", "file": "prompts/resources/other.mp4", "replaced": "prompts/resources/composite-2.mp4" }),
            serde_json::json!({ "event": "publish", "at": "2026-11-20T12:00:00Z", "artifact": "Last order: keyframe", "file": "library/take-4.png", "replaced": "library/take-3.png" }),
        ])]);
        assert_eq!(rebuilt.next("prompts/resources/composite.mp4"), [], "read as an iteration before the steps were known");
        let rebuilt = rebuilt.with_steps([("the line-art shot", "composite", "Last order: composite"), ("the line-art shot", "keyframe", "Last order: keyframe")]);
        assert_eq!(rebuilt.stack("prompts/resources/composite.mp4"), ["prompts/resources/composite.mp4", "prompts/resources/composite-2.mp4"]);
        assert!(!rebuilt.next("prompts/resources/composite.mp4")[0].fix, "a rebuild was marked a fix");
        assert_eq!(rebuilt.stack("library/take-4.png"), ["library/take-4.png"], "a request's take was read as an iteration");
    }
}
