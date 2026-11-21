//! A project's chains and steps as `read_canon` reads them from `canon.sql`,
//! and Skills' `touches --json` answer as `read_touches` gives it: pure
//! helpers any workspace uses alike, never messages. A chain opens as a
//! recipe, and each of its cells is the chain's steps at one order, one step
//! per asset, as the 0.15 plan's rule "How publishing maps onto Skills" sets
//! out. Ignore keeps an artifact with `crate::IGNORED_REASON`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Every chain, in order: one `json_object` per row, `{name, order, title}`.
pub const CHAINS: &str = "SELECT json_object('name', name, 'order', ord, 'title', coalesce(title, '')) FROM chain ORDER BY ord, name";

/// The project's film elements, by name: one `json_object` per row, `{name}`.
pub const FILMS: &str = "SELECT json_object('name', name) FROM element WHERE kind = 'film' ORDER BY name";

/// The film a new step's artifact is named for, "<film>: <step>", as an
/// imported sound's is: the first film element in a `canon_rows` answer to
/// [`FILMS`], or none.
pub fn film_of(rows: &[Value]) -> Option<String> {
    rows.iter().find_map(|row| row.get("name").and_then(Value::as_str)).filter(|name| !name.is_empty()).map(str::to_string)
}

/// Each published artifact with its current file: one `json_object` per
/// row, `{artifact, file}`.
pub const ARTIFACT_FILES: &str = "SELECT json_object('artifact', id, 'file', file) FROM artifact WHERE coalesce(file, '') != '' ORDER BY id";

/// The artifact whose current file each file is, from a `canon_rows`
/// answer to [`ARTIFACT_FILES`], so a reference to that file can name the
/// artifact, as a step names canon.
pub fn artifacts_by_file(rows: &[Value]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for row in rows {
        if let (Some(artifact), Some(file)) = (row.get("artifact").and_then(Value::as_str), row.get("file").and_then(Value::as_str)) {
            found.entry(file.to_string()).or_insert_with(|| artifact.to_string());
        }
    }
    found
}

/// A chain of a project's living pipeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chain {
    pub name: String,
    #[serde(default)]
    pub order: u32,
    #[serde(default)]
    pub title: String,
}

/// One step of a chain, with the artifact it makes and that artifact's
/// current file, its latest canon version, when it has one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub chain: String,
    #[serde(default)]
    pub order: u32,
    pub name: String,
    #[serde(default)]
    pub skill: String,
    #[serde(default)]
    pub artifact: String,
    /// The endpoint's kind, such as "openrouter", "fal", or "script".
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub file: String,
}

/// The steps of `chain`, in order: one `json_object` per row.
pub fn chain_steps(chain: &str) -> String {
    format!(
        "SELECT json_object('chain', s.chain, 'order', s.ord, 'name', s.name, 'skill', coalesce(s.skill, ''), 'artifact', coalesce(s.artifact, ''), \
         'endpoint', coalesce(CASE WHEN json_valid(s.endpoint) THEN json_extract(s.endpoint, '$.kind') END, ''), 'file', coalesce(a.file, '')) \
         FROM step s LEFT JOIN artifact a ON a.id = s.artifact WHERE s.chain = {} ORDER BY s.ord, s.name",
        quoted(chain)
    )
}

/// The living pipeline among a project's `pipeline/` folder names: the
/// highest-numbered, as the owner set on 2026-11-16.
pub fn living_pipeline<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<String> {
    names.into_iter().filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_digit())).max_by_key(|name| name.parse::<u32>().unwrap_or(0)).map(str::to_string)
}

/// Where a chain's recipe is kept as a tab, relative to the project:
/// `pipeline/<n>/canon.sql#<chain>`, so it comes back after a restart as
/// every tab does, read again from `canon.sql`.
pub fn chain_path(pipeline: &str, chain: &str) -> String {
    format!("pipeline/{pipeline}/canon.sql#{chain}")
}

/// A chain's recipe's path, split into the `canon.sql` file and the chain.
pub fn chain_of_path(path: &str) -> Option<(&str, &str)> {
    let (file, chain) = path.split_once('#')?;
    (file.ends_with("canon.sql") && !chain.is_empty()).then_some((file, chain))
}

/// A text as an SQL string.
pub fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The chains in a `canon_rows` answer to [`CHAINS`].
pub fn chains_of(rows: &[Value]) -> Vec<Chain> {
    rows.iter().filter_map(|row| serde_json::from_value(row.clone()).ok()).collect()
}

/// The steps in a `canon_rows` answer to [`chain_steps`].
pub fn steps_of(rows: &[Value]) -> Vec<Step> {
    rows.iter().filter_map(|row| serde_json::from_value(row.clone()).ok()).collect()
}

/// The cells of a chain: its steps grouped by their order, each group one
/// cell whose steps are its assets. The cell's place, first, is its own step;
/// an alternative step Generate again added, "<step> (N)", comes after it.
pub fn cells_of(steps: &[Step]) -> Vec<Vec<Step>> {
    let mut by_order: BTreeMap<u32, Vec<Step>> = BTreeMap::new();
    for step in steps {
        by_order.entry(step.order).or_default().push(step.clone());
    }
    by_order
        .into_values()
        .map(|mut cell| {
            cell.sort_by_key(|step| (alternative(&step.name), step.name.clone()));
            cell
        })
        .collect()
}

/// An alternative step's number, "<step> (N)", as Skills names one; none for
/// a step of its own.
pub fn alternative(step: &str) -> Option<u32> {
    let (_, rest) = step.rsplit_once(" (")?;
    rest.strip_suffix(')')?.parse().ok()
}

/// Whether a step runs as a script, such as `build-animatic`'s, rather
/// than as a request to a model.
pub fn runs_as_script(step: &Step) -> bool {
    step.endpoint == "script"
}

/// The cell kind a step shows as: what it makes, an image, a video, a
/// sound, or a written document, whatever runs it. It is read from its
/// artifact's file; before it has one, from what its skill makes,
/// `skill_makes`, as [`skill_makes`] reads it; and failing both, a script
/// step is a script and any other step a document.
pub fn kind_of(step: &Step, skill_makes: Option<&str>) -> &'static str {
    if let Some(kind) = kind_of_file(&step.file) {
        return kind;
    }
    match skill_makes {
        Some("image") => crate::IMAGE_KIND,
        Some("video") => crate::VIDEO_KIND,
        Some("sound") => crate::SOUND_KIND,
        Some("document" | "text") => DOCUMENT_KIND,
        _ if runs_as_script(step) => SCRIPT_KIND,
        // Skills' own request kinds say what they make: "openrouter-image",
        // "openai-image-edit", "openai-text", and the like.
        _ if step.endpoint.ends_with("-image") || step.endpoint.ends_with("-image-edit") => crate::IMAGE_KIND,
        _ => DOCUMENT_KIND,
    }
}

/// The kind of what a file holds, by its extension, or none.
pub fn kind_of_file(file: &str) -> Option<&'static str> {
    let extension = file.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase())?;
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "webp" => Some(crate::IMAGE_KIND),
        "mp4" | "mov" | "webm" => Some(crate::VIDEO_KIND),
        "wav" | "mp3" | "flac" | "ogg" | "m4a" => Some(crate::SOUND_KIND),
        "md" | "txt" | "json" | "html" => Some(DOCUMENT_KIND),
        _ => None,
    }
}

/// What a model makes, from a skill's `models.json`, a list of model
/// entries, as Skills reads a step's kind: the entry for `model`, or with
/// none named, the skill's entries when they agree. An entry says with its
/// own `"makes"`, "image", "video", "sound", or "text"; an entry from
/// before that field counts as "image" when it counts tokens per image made.
/// None when nothing says.
pub fn skill_makes<'a>(models: &'a Value, model: Option<&str>) -> Option<&'a str> {
    let listed = models.as_array()?;
    let makes = |entry: &'a Value| entry.get("makes").and_then(Value::as_str).or_else(|| entry.pointer("/tokens/per_image_out").map(|_| "image"));
    match model {
        Some(model) => listed.iter().find(|entry| entry.get("model").and_then(Value::as_str) == Some(model)).and_then(makes),
        None => {
            let mut found = listed.iter().filter_map(makes);
            let first = found.next()?;
            found.all(|other| other == first).then_some(first)
        }
    }
}

/// What a script step makes, from the files its endpoint says it outputs:
/// the first one's kind, as Skills reads it, or none.
pub fn script_makes(outputs: &[&str]) -> Option<&'static str> {
    outputs.iter().find_map(|file| kind_of_file(file))
}

/// A chain step run by a script, such as `build-animatic`'s.
pub const SCRIPT_KIND: &str = "script";
/// A chain step whose artifact is a written document or a builder's input.
pub const DOCUMENT_KIND: &str = "document";

/// What Skills' `touches --json` says is out of date and what it cannot
/// verify, by artifact, with its words kept as written: shown, never read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Touches {
    pub out_of_date: BTreeMap<String, Vec<String>>,
    pub unverified: BTreeMap<String, String>,
}

impl Touches {
    /// From a `touches_read` answer's `touches`.
    pub fn from_value(touches: &Value) -> Self {
        let mut found = Self::default();
        for entry in touches.get("out_of_date").and_then(Value::as_array).into_iter().flatten() {
            let Some(artifact) = entry.get("artifact").and_then(Value::as_str) else { continue };
            let why = match entry.get("why") {
                Some(Value::Array(sentences)) => sentences.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                Some(Value::String(sentence)) => vec![sentence.clone()],
                _ => Vec::new(),
            };
            found.out_of_date.insert(artifact.to_string(), why);
        }
        for entry in touches.get("unverified").and_then(Value::as_array).into_iter().flatten() {
            let Some(artifact) = entry.get("artifact").and_then(Value::as_str) else { continue };
            let why = entry.get("why").and_then(Value::as_str).unwrap_or_default();
            found.unverified.insert(artifact.to_string(), why.to_string());
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_chain_reads_as_cells_by_order() {
        let chains = chains_of(&[json!({ "name": "Otis", "order": 3, "title": "" }), json!("not a chain")]);
        assert_eq!(chains, [Chain { name: "Otis".into(), order: 3, title: String::new() }]);
        let rows = [
            json!({ "chain": "Otis", "order": 1, "name": "model sheet", "skill": "generate-model-sheet", "artifact": "Otis: model sheet", "endpoint": "openai-image-edit", "file": "library/otis.png" }),
            json!({ "chain": "Otis", "order": 1, "name": "model sheet (2)", "skill": "generate-model-sheet", "artifact": "Otis: model sheet (2)", "endpoint": "openai-image-edit", "file": "" }),
            json!({ "chain": "Otis", "order": 2, "name": "the line, voice take", "skill": "generate-voice", "artifact": "Otis: the line, voice take", "endpoint": "fal", "file": "library/line.wav" }),
            json!({ "chain": "Otis", "order": 3, "name": "turnaround", "skill": "build-previs", "artifact": "Otis: turnaround", "endpoint": "script", "file": "prompts/resources/turnaround.png" }),
        ];
        let mut rows = rows.to_vec();
        rows.swap(0, 1);
        let cells = cells_of(&steps_of(&rows));
        assert_eq!(cells.len(), 3);
        // The cell's own step first, wherever the rows put it.
        assert_eq!(cells[0].iter().map(|step| step.name.as_str()).collect::<Vec<_>>(), ["model sheet", "model sheet (2)"]);
        assert_eq!((alternative("model sheet (2)"), alternative("keyframe, the bell"), alternative("model sheet")), (Some(2), None, None));
        // What a step makes, whatever runs it: a script step's image is an
        // image; before a step has a file, its skill says, and failing that a
        // script is a script and anything else a document, never "LLM".
        assert_eq!([kind_of(&cells[0][0], None), kind_of(&cells[1][0], None), kind_of(&cells[2][0], None)], [crate::IMAGE_KIND, crate::SOUND_KIND, crate::IMAGE_KIND]);
        assert!(runs_as_script(&cells[2][0]) && !runs_as_script(&cells[0][0]));
        let unmade = Step { file: String::new(), ..cells[2][0].clone() };
        assert_eq!(kind_of(&unmade, None), SCRIPT_KIND);
        assert_eq!(kind_of(&unmade, Some("image")), crate::IMAGE_KIND);
        // Its request kind says an image; with none, nothing says.
        let unmade = Step { file: String::new(), ..cells[0][1].clone() };
        assert_eq!(kind_of(&unmade, None), crate::IMAGE_KIND);
        let unmade = Step { file: String::new(), endpoint: String::new(), ..cells[0][1].clone() };
        assert_eq!((kind_of(&unmade, None), kind_of(&unmade, Some("sound"))), (DOCUMENT_KIND, crate::SOUND_KIND));
        // A model's entry says what it makes; one from before "makes" that
        // counts tokens per image made is an image.
        let priced = json!([{ "service": "openrouter", "model": "m", "tokens": { "per_image_out": { "1536x864 high": 1078 } } }]);
        let mixed = json!([{ "service": "fal", "model": "seed-audio", "makes": "sound" }, { "service": "fal", "model": "kling", "makes": "video" }]);
        assert_eq!((skill_makes(&priced, Some("m")), skill_makes(&priced, None), skill_makes(&json!([{ "service": "fal", "model": "v" }]), None)), (Some("image"), Some("image"), None));
        assert_eq!((skill_makes(&mixed, Some("kling")), skill_makes(&mixed, Some("other")), skill_makes(&mixed, None)), (Some("video"), None, None));
        assert_eq!(kind_of(&unmade, Some("text")), DOCUMENT_KIND);
        let requested = Step { endpoint: "openrouter-image".into(), ..unmade.clone() };
        assert_eq!((kind_of(&requested, None), kind_of(&Step { endpoint: "openai-text".into(), ..unmade.clone() }, None)), (crate::IMAGE_KIND, DOCUMENT_KIND));
        let files = artifacts_by_file(&[json!({ "artifact": "Otis: model sheet", "file": "library/otis.png" }), json!({ "artifact": "Otis: model sheet (2)", "file": "library/otis.png" })]);
        assert_eq!(files.get("library/otis.png").map(String::as_str), Some("Otis: model sheet"));
        assert_eq!((script_makes(&[".build/animatic.mp4"]), script_makes(&["plan.json", "floor.png"]), script_makes(&[])), (Some(crate::VIDEO_KIND), Some(DOCUMENT_KIND), None));
        assert!(chain_steps("Otis's").contains("'Otis''s'"));
        assert_eq!(living_pipeline(["001", "002", "notes", ""]), Some("002".to_string()));
        assert_eq!(chain_path("002", "the animatic"), "pipeline/002/canon.sql#the animatic");
        assert_eq!(chain_of_path("/p/pipeline/002/canon.sql#the animatic"), Some(("/p/pipeline/002/canon.sql", "the animatic")));
        assert_eq!(chain_of_path("/p/Untitled Recipe.smx"), None);
    }

    #[test]
    fn touches_keeps_skills_words_as_written() {
        let touches = Touches::from_value(&json!({
            "out_of_date": [{ "artifact": "Otis: expressions", "why": ["Otis: model sheet was published again"] }],
            "unverified": [{ "artifact": "Otis: turnaround", "why": "no record of what made it" }],
        }));
        assert_eq!(touches.out_of_date["Otis: expressions"], ["Otis: model sheet was published again"]);
        assert_eq!(touches.unverified["Otis: turnaround"], "no record of what made it");
    }
}
