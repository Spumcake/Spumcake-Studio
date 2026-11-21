//! The script runner: Spumcake-Skills' scripts, and any other command the
//! assistant asks for, run in the project after the user approves each
//! one, as the Studio-as-a-setup contract says.
//!
//! A command that spends, `request.py run` or `pipeline.py rerun` without
//! `--stand-in`, never runs as a plain command: it is asked for with its
//! plan, which `request.py plan` or `pipeline.py rerun --plan` works out
//! offline, and runs only with `--expect` and the hash of the plan the
//! person approved. Every other command is shown in full and runs on their
//! yes. A command runs off the window's thread; its output streams into its
//! tool row, and its answer reaches the assistant when it ends. Keys reach
//! the scripts as environment variables only, never written anywhere.
//!
//! Research runs here too: a page's text is read at once, since it costs
//! nothing; searches are asked for once per research request, with their
//! cost; and each download is asked for, naming its page and licence, and
//! staged in Studio's own folder until the assistant files it into
//! `sources/` with `request.py`'s research kind.

use crate::workspace::{EndpointKind, Settings};
use protocol::{Tool, ToolResult};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

pub(crate) const RUN_COMMAND: &str = "run_command";
pub(crate) const SEND_REQUEST: &str = "send_request";
pub(crate) const RERUN_STEP: &str = "rerun_step";
/// The assistant's fix of the dependency chain, as the data model guide
/// has it: every out-of-date step made again on one plan card.
pub(crate) const FIX_CHAIN: &str = "fix_dependency_chain";
pub(crate) const WEB_SEARCH: &str = "web_search";
pub(crate) const FETCH_PAGE: &str = "fetch_page";
pub(crate) const DOWNLOAD_FILE: &str = "download_file";

/// What one search costs on Brave Search: $5 for 1,000 requests.
const SEARCH_PRICE: f64 = 0.005;
/// The most searches one research request asks for at once.
const MOST_SEARCHES: usize = 20;
/// The most of a page's text an answer carries.
const MOST_PAGE: usize = 60_000;
/// The largest file a download keeps.
const MOST_DOWNLOAD: u64 = 500 * 1024 * 1024;
/// Where downloads wait, inside Studio's own folder, until they are filed.
const STAGED: &str = "cache/research";

/// The most of a command's output its answer carries, from its end.
const MOST_OUTPUT: usize = 20_000;
/// The lines of a running command's output its tool row shows.
const LIVE_LINES: usize = 8;
/// What `request.py` prints once a fal request is submitted and paid for.
const SUBMITTED: &str = "fal request ";

/// The runner's tools, in the host's Project group.
pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: RUN_COMMAND.into(),
            description: "Run a command in the project, such as a Spumcake-Skills script (request.py and pipeline.py may be named by their file name alone), a builder, or a script of the agent's own, after the user approves it. Its output is answered when it ends. A command that spends is refused: send it with send_request or rerun_step.".into(),
            input: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "array", "items": { "type": "string" }, "description": "The program and its arguments, one per item, such as [\"request.py\", \"show\", \"<file>\"]." },
                    "why": { "type": "string", "description": "One line for the user: what it does and why." }
                },
                "required": ["command", "why"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
        Tool {
            name: SEND_REQUEST.into(),
            description: "Send one request to a model with request.py, from its spec: its plan, worked out offline, is shown to the user with its cost, its prompt as sent, and every reference in order, and it runs only on their yes, exactly as approved. Answers with what request.py tell says.".into(),
            input: json!({
                "type": "object",
                "properties": {
                    "spec": { "type": "string", "description": "The spec's file, relative to the project, as the skill built it." },
                    "stand_in": { "type": "boolean", "description": "Run it on request.py's stand-in, which spends nothing, for a dry run." }
                },
                "required": ["spec"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
        Tool {
            name: RERUN_STEP.into(),
            description: "Make a take of a pipeline's step with pipeline.py rerun: the first that is out of date, the first a change reaches, or the one named. Its plan is shown to the user and runs only on their yes. It stops after that one step.".into(),
            input: json!({
                "type": "object",
                "properties": {
                    "pipeline": { "type": "string", "description": "The pipeline's number, such as 002." },
                    "chain": { "type": "string", "description": "With step, the chain of the one step to make a take of." },
                    "step": { "type": "string", "description": "With chain, the one step to make a take of, out of date or not." },
                    "fact": { "type": "string", "description": "A changed fact, as \"<element>: <fact>\", to rerun what it reaches." },
                    "artifact": { "type": "string", "description": "A changed artifact, as \"<element>: <role>\", to rerun what it reaches." },
                    "stand_in": { "type": "boolean", "description": "Run it on the stand-in, which spends nothing." }
                },
                "required": ["pipeline"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
        Tool {
            name: FIX_CHAIN.into(),
            description: "Fix the dependency chain: make again every step whose artifact is out of date and not ignored, in chain order, all on one plan card the user approves before anything is spent. A reference an earlier fix will replace is marked on the card. Each result is published at once as its artifact's next version, a fix, so it is a new iteration of the same asset. A later step runs only when its plan, made again after the fixes before it, differs from the approved one in nothing but those files; anything else stops the fix there and says why, and a new fix plans the rest.".into(),
            input: json!({
                "type": "object",
                "properties": {
                    "pipeline": { "type": "string", "description": "The pipeline's number, such as 002." },
                    "stand_in": { "type": "boolean", "description": "Run it on the stand-in, which spends nothing." }
                },
                "required": ["pipeline"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
        Tool {
            name: WEB_SEARCH.into(),
            description: "Search the web, or its images, with Brave Search, for research such as a skill's references. All the searches one research request needs are asked for together: the user approves them with their cost first. Answers each search's results, with each one's title, address, and the page it is on.".into(),
            input: json!({
                "type": "object",
                "properties": {
                    "searches": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "query": { "type": "string" },
                                "images": { "type": "boolean", "description": "Search images, not pages." }
                            },
                            "required": ["query"],
                            "additionalProperties": false
                        },
                        "description": "Every search this research needs, at most 20."
                    },
                    "why": { "type": "string", "description": "One line for the user: what is being researched." }
                },
                "required": ["searches", "why"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
        Tool {
            name: FETCH_PAGE.into(),
            description: "Read a web page's text, to learn what an image found is, who made it, and the use its licence allows. Costs nothing and needs no approval.".into(),
            input: json!({
                "type": "object",
                "properties": { "url": { "type": "string", "description": "The page's address." } },
                "required": ["url"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
        Tool {
            name: DOWNLOAD_FILE.into(),
            description: "Download one file found in research, after the user approves it: the file, the page it is on, and its licence are shown. It waits in Studio's own folder until you file it into sources/ with send_request and a spec of request.py's research kind, whose outputs are the files and whose sources give each file's address, page, and the use allowed.".into(),
            input: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The file's own address." },
                    "page": { "type": "string", "description": "The page the file is on." },
                    "licence": { "type": "string", "description": "Its licence and the use it allows, as the page says, or \"unknown\"." }
                },
                "required": ["url", "page", "licence"],
                "additionalProperties": false
            }),
            implements: Vec::new(),
        },
    ]
}

/// Whether `name` is one of the runner's tools.
pub(crate) fn is_runner_tool(name: &str) -> bool {
    matches!(name, RUN_COMMAND | SEND_REQUEST | RERUN_STEP | FIX_CHAIN | WEB_SEARCH | FETCH_PAGE | DOWNLOAD_FILE)
}

/// What a script is run with: its folder, and its environment.
#[derive(Clone, Default)]
pub(crate) struct ScriptEnv {
    /// The folder holding Spumcake-Skills' `request.py` and `pipeline.py`.
    pub scripts: Option<PathBuf>,
    /// The keys and `SKILLS_SETUP`, as NAME and value.
    pub vars: Vec<(String, String)>,
    /// Brave Search's key, for the assistant's own searches. It is never
    /// given to a script.
    pub search_key: Option<String>,
}

/// Names only: a key's value is never printed.
impl std::fmt::Debug for ScriptEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptEnv")
            .field("scripts", &self.scripts)
            .field("vars", &self.vars.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>())
            .field("search_key", &self.search_key.as_ref().map(|_| "set"))
            .finish()
    }
}

/// Where Skills' scripts are: the `scripts/` of the first listed skill's
/// repository that holds `request.py`.
pub(crate) fn scripts_folder(skills: &[crate::skills_setup::Skill]) -> Option<PathBuf> {
    skills.iter().map(|skill| skill.root.join("scripts")).find(|folder| folder.join("request.py").is_file())
}

/// The environment Skills' scripts run with: each endpoint's key, by its
/// kind, and the setup file, written into the data folder with no key in
/// it.
pub(crate) fn script_env(settings: &Settings, key: &mut dyn FnMut(&str) -> Option<String>, data: Option<&Path>, scripts: Option<PathBuf>) -> ScriptEnv {
    let mut vars = Vec::new();
    let mut give = |name: &str, value: Option<String>| {
        if let Some(value) = value.filter(|value| !value.trim().is_empty())
            && !vars.iter().any(|(known, _): &(String, String)| known == name)
        {
            vars.push((name.to_string(), value));
        }
    };
    let mut search_key = None;
    for endpoint in &settings.endpoints {
        if matches!(endpoint.kind, EndpointKind::Brave) {
            search_key = search_key.or_else(|| key(&endpoint.id).filter(|value| !value.trim().is_empty()));
            continue;
        }
        let name = match endpoint.kind {
            EndpointKind::Openrouter => "OPENROUTER_API_KEY",
            EndpointKind::Fal => "FAL_KEY",
            EndpointKind::Openai if endpoint.address.contains("api.openai.com") => "OPENAI_API_KEY",
            _ => continue,
        };
        give(name, key(&endpoint.id));
    }
    if let Some(data) = data
        && let Some(setup) = write_setup(data)
    {
        vars.push((String::from("SKILLS_SETUP"), setup.display().to_string()));
    }
    ScriptEnv { scripts, vars, search_key }
}

/// The setup file, `setup-v1`, with the keys `request.py` reads: its
/// prices, each saying where it came from, and Studio's `.env` when one is
/// kept. It never holds a key.
pub(crate) fn write_setup(data: &Path) -> Option<PathBuf> {
    let path = data.join("skills-setup.json");
    let mut setup = json!({ "format": "setup-v1", "prices": crate::prices::known(data) });
    let env = data.join(".env");
    if env.is_file() {
        setup["env_file"] = json!(env.display().to_string());
    }
    let text = serde_json::to_string_pretty(&setup).ok()?;
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&path, &text).ok()?;
    }
    Some(path)
}

/// The command as it runs: `request.py` and `pipeline.py` named alone are
/// Skills' own, run with Python 3.
fn resolve(command: &[String], env: &ScriptEnv) -> Result<Vec<String>, String> {
    let first = command.first().ok_or("No command was given.")?;
    let script = |name: &str| -> Result<String, String> {
        let folder = env.scripts.as_ref().ok_or(crate::skills_checkout::MISSING)?;
        Ok(folder.join(name).display().to_string())
    };
    Ok(match first.as_str() {
        "request.py" | "pipeline.py" => [String::from("python3"), script(first)?].into_iter().chain(command[1..].iter().cloned()).collect(),
        _ => command.to_vec(),
    })
}

/// Which of Skills' scripts a command runs, and its subcommand. Only the
/// configured checkout's own script, found by its real path and run
/// directly by Python, as `resolve` makes it, counts: a shell string that
/// ends in a script's name, or another file named like one, such as one
/// the agent wrote, never does.
fn script_of(argv: &[String], scripts: Option<&Path>, cwd: &Path) -> Option<(&'static str, String)> {
    // Python itself, by its own bare names, such as python3 or python3.12,
    // found on the PATH: never a file in the project named like it.
    let program = argv.first()?;
    if program.contains(['/', '\\']) {
        return None;
    }
    let version = program.strip_prefix("python").unwrap_or("x");
    if !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let script = Path::new(argv.get(1)?);
    let real = if script.is_absolute() { script.to_path_buf() } else { cwd.join(script) }.canonicalize().ok()?;
    let scripts = scripts?;
    let name = ["request.py", "pipeline.py"].into_iter().find(|name| scripts.join(name).canonicalize().is_ok_and(|own| own == real))?;
    Some((name, argv.get(2).cloned().unwrap_or_default()))
}

/// Whether a command spends money: the contract's list.
/// A command given to a shell, such as `sh -c "…request.py run …"`, is
/// read as the words it runs, so it cannot pass as a plain command.
pub(crate) fn spends(argv: &[String]) -> bool {
    let words: Vec<String> = argv.iter().flat_map(|arg| arg.split_whitespace().map(|word| word.trim_matches(['"', '\'', ';']).to_string())).collect();
    let stand_in = words.iter().any(|word| word == "--stand-in");
    let plan_only = words.iter().any(|word| word == "--plan");
    words.windows(2).any(|pair| {
        (pair[0].ends_with("request.py") && pair[1] == "run" && !stand_in)
            || (pair[0].ends_with("pipeline.py") && pair[1] == "rerun" && !stand_in && !plan_only)
    })
}

/// Whether a command publishes into canon, which only the cells do. A
/// command given to a shell is read as the words it runs.
pub(crate) fn publishes(argv: &[String]) -> bool {
    let words: Vec<String> = argv.iter().flat_map(|arg| arg.split_whitespace().map(|word| word.trim_matches(['"', '\'', ';']).to_string())).collect();
    words.windows(2).any(|pair| pair[0].ends_with("pipeline.py") && pair[1] == "publish")
}

/// Whether a command only reads, and so runs without asking, as the owner
/// approved on 2026-11-16: the contract's exact list of Skills' commands
/// that render, download, spend, and change nothing. `pipeline.py sql`
/// counts only with `--read-only`. Commands run with no shell, so a command
/// given to one names no script of its own and never counts.
pub(crate) fn only_reads(argv: &[String], scripts: Option<&Path>, cwd: &Path) -> bool {
    match script_of(argv, scripts, cwd) {
        Some(("request.py", sub)) => matches!(sub.as_str(), "show" | "tell" | "list" | "check" | "plan" | "version" | "record"),
        Some(("pipeline.py", sub)) => match sub.as_str() {
            "touches" | "history" => true,
            "sql" => argv.iter().any(|arg| arg == "--read-only"),
            _ => false,
        },
        _ => false,
    }
}

/// Whether a command runs Skills' own scripts, the only commands the keys
/// are given to.
fn runs_skills(argv: &[String], scripts: Option<&Path>, cwd: &Path) -> bool {
    script_of(argv, scripts, cwd).is_some()
}

/// The plan a script printed, with the hash its approval binds to. A plan
/// with no hash is refused, so an approval never runs unbound. A list of
/// plans, one per step, is read as its first, the step that runs.
fn bound(plan: Value) -> Result<(Value, String), String> {
    let plan = match plan {
        Value::Array(mut plans) if !plans.is_empty() => plans.remove(0),
        plan => plan,
    };
    match plan.get("hash").and_then(Value::as_str).filter(|hash| !hash.trim().is_empty()) {
        Some(hash) => {
            let hash = hash.to_string();
            Ok((plan, hash))
        }
        None => Err(String::from("The plan has no hash, so an approval could not be bound to what runs. Nothing ran.")),
    }
}

/// Whether a Skills script can plan offline and run only what was
/// approved: an older checkout's would spend while being asked for a plan.
fn plans_offline(script: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(script).map_err(|error| format!("Could not read {}: {error}", script.display()))?;
    if text.contains("--expect") && text.contains("--plan") || text.contains("--expect") && text.contains("def plan") {
        Ok(())
    } else {
        Err(format!("{} cannot plan offline and run only an approved plan, so nothing was asked of it. Update the Spumcake-Skills checkout.", script.display()))
    }
}

/// What the user is asked to approve.
#[derive(Debug, Clone)]
pub(crate) enum Asking {
    /// A command shown in full.
    Command { call: String, tool: String, argv: Vec<String>, why: String },
    /// One or more requests, each with its plan, each run with its own
    /// `--expect`.
    Plans { call: String, tool: String, plans: Vec<Value>, runs: Vec<Vec<String>>, stand_in: bool, fix: Option<Fix> },
    /// A research request's searches, each a query and whether it searches
    /// images, asked for together with their cost.
    Searches { call: String, tool: String, searches: Vec<(String, bool)>, why: String },
    /// One file to download, with its page and licence, and where it waits.
    Download { call: String, tool: String, url: String, page: String, licence: String, to: String },
    /// A script step rebuilt by hand whose artifact other work uses: asked
    /// before it goes into use, as a Save of a take in use is, with the
    /// warning and what was made from it.
    Rebuild { call: String, tool: String, warning: String, made_from: String, rebuild: Rebuild },
}

/// A script step's take rebuilt by hand, waiting to be published as its
/// artifact's next version.
#[derive(Clone, Debug)]
pub(crate) struct Rebuild {
    scripts: PathBuf,
    cwd: PathBuf,
    vars: Vec<(String, String)>,
    pipeline: String,
    step: FixStep,
    take: String,
    outlined: bool,
    output: Value,
}

impl Asking {
    fn call(&self) -> (&str, &str) {
        match self {
            Asking::Command { call, tool, .. } | Asking::Plans { call, tool, .. } | Asking::Searches { call, tool, .. } | Asking::Download { call, tool, .. } | Asking::Rebuild { call, tool, .. } => (call, tool),
        }
    }
}

/// A fix of the dependency chain the user is asked to approve: each step
/// to make again, in chain order, with the hash of its plan as shown.
#[derive(Clone, Debug)]
pub(crate) struct Fix {
    scripts: PathBuf,
    pipeline: String,
    steps: Vec<FixStep>,
    /// What is out of date that this fix leaves, each named on the card:
    /// made by no step, such as a mix filed by hand; made by a builder; or
    /// made from either, since remaking it would leave it out of date.
    left: Left,
    /// The steps whose request is still at its endpoint: collected, never
    /// made again.
    collected: Vec<String>,
    /// The steps whose request is still at its endpoint but was sent as the
    /// step no longer is, or from what this fix replaces: made again, on
    /// the card with their cost, since collecting it would bring back a
    /// take still out of date.
    left_pending: Vec<String>,
}

impl Fix {
    /// What is out of date that this fix leaves, and why.
    pub(crate) fn left(&self) -> &Left {
        &self.left
    }

    /// The card's lines for the steps whose request is still at its
    /// endpoint.
    pub(crate) fn pending_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.collected.is_empty() {
            lines.push(format!("Still at its endpoint, so collected, not made again: {}.", self.collected.join(", ")));
        }
        if !self.left_pending.is_empty() {
            lines.push(format!("Still at its endpoint from before it went out of date, so made again: {}.", self.left_pending.join(", ")));
        }
        lines
    }
}

/// The card's line naming what is out of date but made by no step.
pub(crate) fn not_fixed_line(artifacts: &[String]) -> String {
    format!("Made by no step, so not fixed here: {}.", artifacts.join(", "))
}

/// The card's line naming what is made from those, and so left too.
pub(crate) fn waiting_line(artifacts: &[String]) -> String {
    format!("Made from what no step makes, so also left: {}.", artifacts.join(", "))
}

#[derive(Clone, Debug)]
struct FixStep {
    chain: String,
    step: String,
    artifact: String,
    hash: String,
    /// The request still at its endpoint to collect instead of making it
    /// again.
    collect: Option<String>,
    /// Its plan's place among the card's plans, when it is made again.
    plan: Option<usize>,
}

/// Each step's request still at its endpoint, by its chain and step, from
/// the pending records in `requests/`: paid for, and collected, never sent
/// again. One that failed or was cancelled is not.
fn pending_requests(cwd: &Path) -> HashMap<(String, String), (String, Value)> {
    let mut found = HashMap::new();
    for entry in std::fs::read_dir(cwd.join("requests")).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(id) = name.strip_suffix(".pending.json") else { continue };
        let Some(pending) = std::fs::read_to_string(entry.path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { continue };
        if pending.get("failed").is_some_and(|failed| !failed.is_null()) || pending.get("cancelled").is_some_and(|cancelled| !cancelled.is_null() && cancelled != false) {
            continue;
        }
        let text = |key: &str| pending.pointer(&format!("/spec/{key}")).and_then(Value::as_str).map(String::from);
        if let (Some(chain), Some(step)) = (text("chain"), text("step")) {
            found.insert((chain, step), (id.to_string(), pending.get("spec").cloned().unwrap_or(Value::Null)));
        }
    }
    found
}

/// The mark on a reference an earlier fix in the same plan replaces.
pub(crate) const FIXED_BY: &str = "fixed_by";

/// A Skills script's command, as `resolve` makes it.
fn skills_argv(scripts: &Path, script: &str, args: &[&str]) -> Vec<String> {
    [String::from("python3"), scripts.join(script).display().to_string()].into_iter().chain(args.iter().map(|arg| arg.to_string())).collect()
}

/// What a Skills script printed, run in the project with its setup; an
/// error with what it said when it failed.
fn skills_run(argv: &[String], cwd: &Path, vars: &[(String, String)]) -> Result<String, String> {
    let out = Command::new(&argv[0]).args(&argv[1..]).current_dir(cwd).envs(vars.iter().map(|(name, value)| (name.as_str(), value.as_str()))).output().map_err(|error| format!("Could not run {}: {error}", argv[1]))?;
    if !out.status.success() {
        // A script that failed saying nothing on its error output is said
        // by its last line of output, or else plainly.
        let said = [&out.stderr, &out.stdout].into_iter().map(|text| String::from_utf8_lossy(text).trim().to_string()).find(|text| !text.is_empty());
        return Err(said.map(|text| text.lines().last().unwrap_or("").to_string()).unwrap_or_else(|| String::from(STOPPED_WITHOUT_WORDS)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// What a failure that gave no reason says, so none reaches the user with
/// no words.
pub(crate) const STOPPED_WITHOUT_WORDS: &str = "It stopped without saying why.";

/// The approved take refusal for anything else, as Use this take says it.
const TAKE_NOT_PUBLISHED: &str = "The take could not be put in use.";

/// What a rebuild comes to once what uses its artifact is read: asked
/// first when other work uses it, published when nothing does, and, when
/// that could not be read, never published unwarned: it stays a take, and
/// says why.
fn rebuild_end(call: String, tool: String, warning: Result<Option<(String, String)>, String>, rebuild: Rebuild) -> TaskEnd {
    match warning {
        Ok(Some((warning, made_from))) => TaskEnd::Ask(Asking::Rebuild { call, tool, warning, made_from, rebuild }),
        Ok(None) => TaskEnd::Answer(publish_rebuilt(&call, rebuild)),
        Err(reason) => {
            let mut output = rebuild.output;
            output["error"] = json!(REBUILD_UNWARNED.replace("<artifact>", &rebuild.step.artifact));
            output["detail"] = json!(reason);
            output["take"] = json!(rebuild.take);
            TaskEnd::Answer(ToolResult { call, ok: false, output, images: Vec::new() })
        }
    }
}

/// A rebuilt script step's take published as its artifact's next version.
fn publish_rebuilt(call: &str, rebuild: Rebuild) -> ToolResult {
    let Rebuild { scripts, cwd, vars, pipeline, step, take, outlined, mut output } = rebuild;
    match publish_take(&scripts, &cwd, &vars, &pipeline, &step, &take, None, outlined) {
        Ok(()) => {
            output["published"] = json!({ "artifact": step.artifact, "file": take, "fix": outlined });
            ToolResult { call: call.to_string(), ok: true, output, images: Vec::new() }
        }
        Err(reason) => {
            output["error"] = json!(TAKE_NOT_PUBLISHED);
            output["detail"] = json!(reason);
            ToolResult { call: call.to_string(), ok: false, output, images: Vec::new() }
        }
    }
}

/// A rebuild the user kept out of use: it stays a take, and canon is as it
/// was.
fn kept_rebuild(asking: Asking) -> Option<ToolResult> {
    let Asking::Rebuild { call, rebuild, .. } = asking else { return None };
    let mut output = rebuild.output;
    output["take"] = json!(rebuild.take);
    output["kept"] = json!("Not put in use: the rebuild is kept as a take, and canon is as it was.");
    Some(ToolResult { call, ok: true, output, images: Vec::new() })
}

/// The step a `pipeline.py rerun <n> --step <chain> <step>` rebuilds.
fn rebuilt_step(argv: &[String]) -> Option<(String, String, String)> {
    let at = argv.iter().position(|word| word == "rerun")?;
    if !argv.get(at - 1)?.ends_with("pipeline.py") {
        return None;
    }
    let pipeline = argv.get(at + 1)?.clone();
    let step = argv.iter().position(|word| word == "--step")?;
    Some((pipeline, argv.get(step + 1)?.clone(), argv.get(step + 2)?.clone()))
}

// The fix of the dependency chain's refusals, in plain words in place of
// Skills' own, as the take answers' are.
const FIX_NO_PIPELINE: &str = "This project has no pipeline <pipeline>.";
const FIX_UNREAD: &str = "What is out of date could not be read, so nothing was planned.";
const FIX_NOTHING: &str = "Nothing is out of date, so there is nothing to fix.";
const FIX_NOT_PLANNED: &str = "<artifact> could not be planned, so nothing was asked.";
const FIX_STOPPED_BY_USER: &str = "You stopped the fix before <artifact>.";
const FIX_NOT_COLLECTED: &str = "<artifact>'s request is still at its endpoint and could not be collected yet, so the fix stopped there. A later fix collects it.";
const FIX_PLAN_CHANGED: &str = "<artifact>'s plan changed by more than the fixes before it, so the fix stopped there.";
const FIX_NOT_MADE: &str = "<artifact> could not be made again, so the fix stopped there.";
const FIX_NO_FILE: &str = "<artifact> was made again but gave no file, so the fix stopped there.";
/// A rebuild by hand whose artifact's users could not be read, so it was
/// not put in use unwarned.
const REBUILD_UNWARNED: &str = "What uses <artifact> could not be read, so its rebuild was kept as a take, not put in use.";
const FIX_BUILDERS: &str = "Made by a builder whose inputs aren't refilled, so not fixed here: <artifacts>.";
const FIX_AFTER_BUILDERS: &str = "Made from a builder's output, so also left: <artifacts>.";
const FIX_NOT_PUBLISHED: &str = "<artifact>'s new take could not be put in use as its fix, so the fix stopped there.";

/// The steps to fix: each step whose artifact Skills finds out of date and
/// was not ignored, as `touches --json` lists them, in the order of what
/// each is made from, so a step runs after every fix it refers to, and in
/// chain order where that leaves a choice; and what is out of date but made
/// by no step.
fn steps_to_fix(scripts: &Path, cwd: &Path, vars: &[(String, String)], pipeline: &str) -> Result<(Vec<(String, String, String, Vec<String>)>, Left), String> {
    // Skills' own words never reach the user: a pipeline the project does
    // not have, or anything else that keeps what is out of date unread.
    let unread = |said: String| if said.starts_with("no pipeline") { FIX_NO_PIPELINE.replace("<pipeline>", pipeline) } else { String::from(FIX_UNREAD) };
    let touches: Value = serde_json::from_str(&skills_run(&skills_argv(scripts, "pipeline.py", &["touches", pipeline, "--json"]), cwd, vars).map_err(unread)?).map_err(|_| String::from(FIX_UNREAD))?;
    let stale: Vec<&str> = touches.get("out_of_date").and_then(Value::as_array).into_iter().flatten().filter_map(|entry| entry.get("artifact").and_then(Value::as_str)).collect();
    let query = "SELECT json_array(c.ord, s.ord, s.chain, s.name, s.artifact, s.refs, s.script IS NOT NULL AND s.script != '') FROM step s JOIN chain c ON c.name = s.chain WHERE s.artifact IS NOT NULL AND s.artifact != ''";
    let mut steps: Vec<FixOrder> = skills_run(&skills_argv(scripts, "pipeline.py", &["sql", pipeline, query, "--read-only"]), cwd, vars).map_err(unread)?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|row| {
            let text = |index: usize| row.get(index).and_then(Value::as_str).map(String::from);
            let refs: Vec<Value> = text(5).and_then(|refs| serde_json::from_str(&refs).ok()).unwrap_or_default();
            let uses = refs.iter().filter_map(|reference| reference.get("artifact").and_then(Value::as_str).map(String::from)).collect();
            let builder = row.get(6).is_some_and(|builder| builder.as_i64() == Some(1) || builder.as_bool() == Some(true));
            Some(FixOrder { place: (row.get(0)?.as_i64().unwrap_or(99), row.get(1)?.as_i64().unwrap_or(99)), chain: text(2)?, step: text(3)?, artifact: text(4)?, uses, builder })
        })
        .collect();
    let made_by_a_step: Vec<String> = steps.iter().map(|step| step.artifact.clone()).collect();
    steps.retain(|step| stale.contains(&step.artifact.as_str()));
    let not_fixed: Vec<String> = stale.iter().filter(|artifact| !made_by_a_step.iter().any(|made| made == *artifact)).map(|artifact| artifact.to_string()).collect();
    let (steps, waiting) = leave_waiting(steps, &not_fixed);
    // A builder reads its inputs by path from its own files, so running it
    // again would make what it made before: it is listed apart and keeps
    // its outline, and what is made from it waits with it.
    let (builders, steps): (Vec<FixOrder>, Vec<FixOrder>) = steps.into_iter().partition(|step| step.builder);
    let builders: Vec<String> = builders.into_iter().map(|step| step.artifact).collect();
    let (steps, after_builders) = leave_waiting(steps, &builders);
    Ok((fix_order(steps), Left { not_fixed, waiting, builders, after_builders }))
}

/// The steps a fix can make whole, and the artifacts of those it leaves: a
/// step made from what no step makes, or from what is made from that, would
/// be paid for and still be out of date, so it waits.
fn leave_waiting(mut steps: Vec<FixOrder>, not_fixed: &[String]) -> (Vec<FixOrder>, Vec<String>) {
    let mut blocked: Vec<String> = not_fixed.to_vec();
    let mut waiting = Vec::new();
    loop {
        let Some(index) = steps.iter().position(|step| step.uses.iter().any(|used| blocked.contains(used))) else { break };
        let step = steps.remove(index);
        blocked.push(step.artifact.clone());
        waiting.push(step.artifact);
    }
    (steps, waiting)
}

/// A step to fix, with its place and the artifacts its references name.
#[derive(Clone, Debug, PartialEq)]
struct FixOrder {
    place: (i64, i64),
    chain: String,
    step: String,
    artifact: String,
    uses: Vec<String>,
    /// Its step runs a builder, a script whose inputs are not filled from
    /// canon.
    builder: bool,
}

/// What a fix leaves out of date, and why, each named on its card.
#[derive(Clone, Debug, Default)]
pub(crate) struct Left {
    /// Made by no step.
    pub not_fixed: Vec<String>,
    /// Made from what no step makes.
    pub waiting: Vec<String>,
    /// Made by a builder, whose inputs a fix does not fill again.
    pub builders: Vec<String>,
    /// Made from a builder's output.
    pub after_builders: Vec<String>,
}

impl Left {
    /// Its lines, as the card and a refusal say them.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.not_fixed.is_empty() {
            lines.push(not_fixed_line(&self.not_fixed));
        }
        if !self.waiting.is_empty() {
            lines.push(waiting_line(&self.waiting));
        }
        if !self.builders.is_empty() {
            lines.push(FIX_BUILDERS.replace("<artifacts>", &self.builders.join(", ")));
        }
        if !self.after_builders.is_empty() {
            lines.push(FIX_AFTER_BUILDERS.replace("<artifacts>", &self.after_builders.join(", ")));
        }
        lines
    }
}

/// The steps in the order of what each is made from: a step comes after
/// every other step whose artifact it refers to, and the earliest in chain
/// order goes first where that leaves a choice. A loop, which no chain
/// should hold, is broken in chain order.
fn fix_order(mut steps: Vec<FixOrder>) -> Vec<(String, String, String, Vec<String>)> {
    steps.sort_by(|a, b| a.place.cmp(&b.place));
    let mut ordered: Vec<FixOrder> = Vec::new();
    while !steps.is_empty() {
        let waits = |step: &FixOrder, left: &[FixOrder]| left.iter().any(|other| other.artifact != step.artifact && step.uses.contains(&other.artifact));
        let next = steps.iter().position(|step| !waits(step, &steps)).unwrap_or(0);
        ordered.push(steps.remove(next));
    }
    ordered.into_iter().map(|step| (step.chain, step.step, step.artifact, step.uses)).collect()
}

/// Marks each reference of a plan that an earlier fix in the same plan
/// replaces, by the artifact it names, with `FIXED_BY`.
fn mark_fixed(plan: &mut Value, fixed: &[String]) {
    for list in ["references", "inputs"] {
        for reference in plan.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(artifact) = reference.get("canon").and_then(Value::as_str).filter(|artifact| fixed.iter().any(|known| known == artifact)).map(String::from) {
                reference[FIXED_BY] = json!(artifact);
            }
        }
    }
}

/// Whether a later step's plan, made again after the fixes before it, is
/// the approved one in all but the references marked `FIXED_BY`, each of
/// which now names the file its fix published. Otherwise, what differs.
fn same_but_fixed(approved: &Value, now: &Value, published: &HashMap<String, String>) -> Result<(), String> {
    let left_out = ["hash", "estimate", "price_note", "price_hint", "references", "inputs", "canon"];
    let rest = |plan: &Value| -> Value { plan.as_object().map(|fields| Value::Object(fields.iter().filter(|(key, _)| !left_out.contains(&key.as_str())).map(|(key, value)| (key.clone(), value.clone())).collect())).unwrap_or(Value::Null) };
    if rest(approved) != rest(now) {
        let differs = approved.as_object().into_iter().flatten().filter(|(key, value)| !left_out.contains(&key.as_str()) && now.get(key.as_str()) != Some(*value)).map(|(key, _)| key.clone()).collect::<Vec<_>>();
        return Err(format!("its {} changed", if differs.is_empty() { String::from("plan") } else { differs.join(", ") }));
    }
    // The canon it read, each as `{name, value, read_at, from}`: when it was
    // read always differs, and a fixed artifact's value is its fix's file.
    let read = |plan: &Value| -> Vec<Value> { plan.get("canon").and_then(Value::as_array).cloned().unwrap_or_default() };
    let (was, is) = (read(approved), read(now));
    if was.len() != is.len() {
        return Err(String::from("the canon it reads changed"));
    }
    for (was, is) in was.iter().zip(&is) {
        let text = |entry: &Value, key: &str| entry.get(key).cloned().unwrap_or(Value::Null);
        let name = was.get("name").and_then(Value::as_str).unwrap_or("");
        if text(was, "name") != text(is, "name") || text(was, "from") != text(is, "from") {
            return Err(String::from("the canon it reads changed"));
        }
        let value_ok = match published.get(name) {
            Some(file) => is.get("value").and_then(Value::as_str) == Some(file.as_str()),
            None => text(was, "value") == text(is, "value"),
        };
        if !value_ok {
            return Err(format!("its canon {name} changed"));
        }
    }
    for list in ["references", "inputs"] {
        let (was, is) = (approved.get(list).and_then(Value::as_array).cloned().unwrap_or_default(), now.get(list).and_then(Value::as_array).cloned().unwrap_or_default());
        if was.len() != is.len() {
            return Err(format!("its {list} changed"));
        }
        for (was, is) in was.iter().zip(&is) {
            let mut kept = was.clone();
            if let Some(object) = kept.as_object_mut() {
                object.remove(FIXED_BY);
            }
            match was.get(FIXED_BY).and_then(Value::as_str) {
                Some(artifact) => {
                    let wanted = published.get(artifact).ok_or_else(|| format!("{artifact} was not fixed first"))?;
                    if is.get("file").and_then(Value::as_str) != Some(wanted.as_str()) {
                        return Err(format!("its reference to {artifact} is not the fix just published"));
                    }
                    let strip = |reference: &Value| -> Value { reference.as_object().map(|fields| Value::Object(fields.iter().filter(|(key, _)| !["file", "path", "sha256", FIXED_BY].contains(&key.as_str())).map(|(key, value)| (key.clone(), value.clone())).collect())).unwrap_or(Value::Null) };
                    if strip(was) != strip(is) {
                        return Err(format!("its reference to {artifact} changed"));
                    }
                }
                None if kept != *is => return Err(format!("its {list} changed")),
                None => {}
            }
        }
    }
    Ok(())
}

/// Whether a request still at its endpoint was sent as its step's plan is
/// now: the same prompt, the same files referred to in order, and the same
/// model and settings, so its take, once collected, is the step's own.
fn sent_as_planned(spec: &Value, plan: &Value) -> bool {
    let files = |value: &Value| -> Vec<Value> { value.get("references").and_then(Value::as_array).into_iter().flatten().map(|reference| reference.get("file").cloned().unwrap_or(Value::Null)).collect() };
    let endpoint = |value: &Value, key: &str| value.pointer(&format!("/endpoint/{key}")).cloned().unwrap_or(Value::Null);
    spec.get("prompt") == plan.get("prompt") && files(spec) == files(plan) && endpoint(spec, "model") == endpoint(plan, "model") && endpoint(spec, "settings") == endpoint(plan, "settings")
}

/// A request still at its endpoint, collected with `request.py collect`,
/// which spends nothing and waits for it: the file it made. When it is not
/// finished yet it stays pending, for a later fix to collect.
fn collect_take(scripts: &Path, cwd: &Path, vars: &[(String, String)], id: &str) -> Result<String, String> {
    skills_run(&skills_argv(scripts, "request.py", &["collect", id]), cwd, vars).map_err(|reason| format!("its request {id} is still at its endpoint and could not be collected yet, so a later fix will collect it: {reason}"))?;
    let shown: Value = serde_json::from_str(&skills_run(&skills_argv(scripts, "request.py", &["show", id]), cwd, vars)?).map_err(|error| format!("The collected request could not be read: {error}"))?;
    shown.get("outputs").and_then(Value::as_array).and_then(|outputs| outputs.first()).and_then(Value::as_str).map(String::from).ok_or_else(|| format!("its request {id} was collected but made no file"))
}

/// A fix's take published at once as its artifact's next version, with
/// `--fixes` and what its step refers to.
fn publish_fix(scripts: &Path, cwd: &Path, vars: &[(String, String)], pipeline: &str, step: &FixStep, take: &str, request: Option<&str>) -> Result<(), String> {
    publish_take(scripts, cwd, vars, pipeline, step, take, request, true)
}

/// A take of a step published as its artifact's next version, with
/// `--fixes` when it was made again because it was out of date, from the
/// artifacts its step refers to.
fn publish_take(scripts: &Path, cwd: &Path, vars: &[(String, String)], pipeline: &str, step: &FixStep, take: &str, request: Option<&str>, fixes: bool) -> Result<(), String> {
    let query = format!("SELECT refs FROM step WHERE chain='{}' AND name='{}'", step.chain.replace('\'', "''"), step.step.replace('\'', "''"));
    let refs: Vec<Value> = skills_run(&skills_argv(scripts, "pipeline.py", &["sql", pipeline, &query, "--read-only"]), cwd, vars).ok().and_then(|printed| serde_json::from_str(printed.trim()).ok()).unwrap_or_default();
    let mut args: Vec<String> = ["publish", pipeline, &step.artifact, "--file", take, "--chain", &step.chain].iter().map(|arg| arg.to_string()).collect();
    if fixes {
        args.push(String::from("--fixes"));
    }
    if let Some(request) = request {
        args.extend([String::from("--request"), request.to_string()]);
    }
    for reference in &refs {
        let text = |key: &str| reference.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        if !text("artifact").is_empty() {
            args.extend([String::from("--from"), text("artifact"), if text("role").is_empty() { String::from("input") } else { text("role") }]);
        }
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    skills_run(&skills_argv(scripts, "pipeline.py", &args), cwd, vars).map(|_| ()).map_err(|reason| format!("{}'s fix could not be published: {reason}", step.artifact))
}

/// Where a download's own record of its address, page, and licence is kept.
fn provenance_of(staged: &Path) -> PathBuf {
    let mut name = staged.as_os_str().to_os_string();
    name.push(".source.json");
    PathBuf::from(name)
}

/// Whether an address is this computer's or its local network's.
fn is_local(url: &str) -> bool {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("").to_lowercase()
    } else {
        authority.split(':').next().unwrap_or("").to_lowercase()
    };
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".internal") || !host.contains('.') && host.parse::<std::net::Ipv6Addr>().is_err() {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        Err(_) => false,
    }
}

/// Every file a research spec files that was downloaded here is named in
/// its sources, with the address it came from, its page, and the use
/// allowed; and every file it files has a source with an address and a use.
fn sources_match(folder: &Path, spec: &Path) -> Result<(), String> {
    let spec: Value = std::fs::read_to_string(spec).ok().and_then(|text| serde_json::from_str(&text).ok()).ok_or("The research spec could not be read.")?;
    let sources = spec.get("sources").and_then(Value::as_array).cloned().unwrap_or_default();
    for output in spec.get("outputs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        let name = Path::new(output).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        let source = sources
            .iter()
            .find(|source| source.get("file").and_then(Value::as_str).and_then(|file| Path::new(file).file_name()).is_some_and(|file| file.to_string_lossy() == name))
            .ok_or(format!("{output} has no entry in the spec's sources, so where it came from would be lost. Add its address, page, and the use allowed."))?;
        let text = |key: &str| source.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
        if text("address").is_empty() || text("use").is_empty() {
            return Err(format!("{output}'s source needs its address and the use allowed."));
        }
        let path = if Path::new(output).is_absolute() { PathBuf::from(output) } else { folder.join(output) };
        let staged = folder.join(protocol::PROJECT_DIR).join(STAGED);
        let found = std::fs::read_to_string(provenance_of(&path)).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
        match found {
            Some(found) => {
                let downloaded = found.get("address").and_then(Value::as_str).unwrap_or("");
                if text("address") != downloaded {
                    return Err(format!("{output} was downloaded from {downloaded}, not from {}, as its source says.", text("address")));
                }
                // The use filed is the licence the user approved, or says more
                // of it; never another.
                let licence = found.get("licence").and_then(Value::as_str).unwrap_or("unknown").trim().to_string();
                if !licence.eq_ignore_ascii_case("unknown") && !text("use").to_lowercase().contains(&licence.to_lowercase()) {
                    return Err(format!("{output}'s use, \"{}\", is not the licence approved when it was downloaded, \"{licence}\".", text("use")));
                }
            }
            // A file waiting among downloads came through download_file, so
            // it has its record; one without was not downloaded here.
            None if path.starts_with(&staged) => return Err(format!("{output} has no record of where it was downloaded from, so it cannot be filed.")),
            None => {}
        }
    }
    Ok(())
}

/// The files a research spec files into `sources/`, each with where it
/// was found and the use allowed, for the card.
fn research_files(spec: &Path) -> Value {
    let spec: Value = std::fs::read_to_string(spec).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
    let sources = spec.get("sources").and_then(Value::as_array).cloned().unwrap_or_default();
    let outputs = spec.get("outputs").and_then(Value::as_array).cloned().unwrap_or_default();
    Value::Array(
        outputs
            .iter()
            .filter_map(Value::as_str)
            .map(|file| {
                let name = Path::new(file).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
                let source = sources.iter().find(|source| source.get("file").and_then(Value::as_str).is_some_and(|named| Path::new(named).file_name().is_some_and(|named| named.to_string_lossy() == name)));
                let text = |key: &str| source.and_then(|source| source.get(key)).and_then(Value::as_str).unwrap_or("").to_string();
                json!({ "file": file, "address": text("address"), "page": text("page"), "use": text("use") })
            })
            .collect(),
    )
}

/// A plan, worked out offline by Skills' own script.
fn plan_with(argv: &[String], cwd: &Path, vars: &[(String, String)]) -> Result<Value, String> {
    let out = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(cwd)
        .envs(vars.iter().map(|(name, value)| (name.as_str(), value.as_str())))
        .output()
        .map_err(|error| format!("Could not run {}: {error}", argv[0]))?;
    if !out.status.success() {
        return Err(format!("The plan could not be made: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    serde_json::from_slice(&out.stdout).map_err(|error| format!("The plan was not JSON: {error}"))
}

/// A plan and its hash. When the price of the model it names was not read
/// today, it is read, the setup file written again with it, and the plan
/// made again, so its estimate uses it. A stand-in's plan reads no price.
fn planned(argv: &[String], cwd: &Path, vars: &[(String, String)], stand_in: bool) -> Result<(Value, String), String> {
    let mut plan = plan_with(argv, cwd, vars)?;
    if !stand_in
        && let Some(data) = crate::prices::data_of(vars)
        && crate::prices::ensure(&data, &plan, vars)
    {
        write_setup(&data);
        plan = plan_with(argv, cwd, vars)?;
    }
    let (mut plan, hash) = bound(plan)?;
    // A price still unknown is estimated from what the project's earlier
    // requests were billed; the hash binds what is sent, not the estimate.
    // A listed price's note, what it leaves out, is shown beside it.
    if !stand_in {
        if let Some(data) = crate::prices::data_of(vars) {
            crate::prices::fill_from_token_prices(&data, cwd, &mut plan);
        }
        crate::prices::fill_from_history(cwd, &mut plan);
        // A model priced by its tokens with no prices and no estimate yet:
        // the card says where to set them.
        if let Some(data) = crate::prices::data_of(vars)
            && crate::prices::needs_prices(&data, &plan)
        {
            plan["price_hint"] = json!(crate::prices::SET_PRICES);
        }
        if let Some(note) = crate::prices::data_of(vars).and_then(|data| crate::prices::note_for(&data, &plan)) {
            plan["price_note"] = json!(note);
        }
    }
    Ok((plan, hash))
}

/// Whether an environment variable holds a secret, by its name, as
/// Spumcake-Skills' own `keyless_env` judges it.
fn secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["KEY", "KEY_ID", "SECRET", "TOKEN", "PASSWORD", "CREDENTIALS"].iter().any(|end| name.ends_with(end))
}

/// Takes every secret Studio's own process holds, such as a key loaded
/// from its `.env` at start, out of what a command inherits.
pub(crate) fn strip_keys(command: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        if secret(&name.to_string_lossy()) {
            command.env_remove(&name);
        }
    }
    command
}

/// What searches cost, for the card's title.
pub(crate) fn searches_cost(count: usize) -> String {
    format!("about ${:.3}", count as f64 * SEARCH_PRICE)
}

/// Where a download waits: a name from its address, kept apart from every
/// file already waiting, relative to the project.
fn staged_name(folder: &Path, url: &str) -> String {
    let last = url.split(['?', '#']).next().unwrap_or("").rsplit('/').find(|part| !part.is_empty()).unwrap_or("download");
    let safe: String = last.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' }).collect();
    let safe = safe.trim_matches(['.', '-']).chars().take(80).collect::<String>();
    let safe = if safe.is_empty() { String::from("download") } else { safe };
    let (stem, extension) = match safe.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem.to_string(), format!(".{extension}")),
        _ => (safe.clone(), String::new()),
    };
    let dir = format!("{}/{STAGED}", protocol::PROJECT_DIR);
    let mut name = format!("{dir}/{stem}{extension}");
    let mut n = 2;
    while folder.join(&name).exists() {
        name = format!("{dir}/{stem}-{n}{extension}");
        n += 1;
    }
    name
}

/// One command running, or ended and not yet answered.
struct Job {
    call: String,
    tool: String,
    argv: Vec<String>,
    child: Child,
    output: Arc<Mutex<String>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    shown: usize,
    /// The commands still to run after this one, as one approval of
    /// several requests runs them in turn.
    then: Vec<Vec<String>>,
    /// The output of those already run, for the answer.
    before: String,
    /// It was approved to spend: Stop never kills it, since what it sent
    /// may already be paid for.
    spends: bool,
    /// A script step rebuilt by hand, by its pipeline, chain, and name: its
    /// take is published as the step's artifact's next version when it
    /// ends, on the same yes.
    publish: Option<(String, String, String)>,
}

/// Research running on a thread of its own: a page read, the approved
/// searches, or a download.
struct Task {
    call: String,
    done: std::thread::JoinHandle<TaskEnd>,
    /// Set by Stop: searches not yet sent are not sent.
    stop: Arc<std::sync::atomic::AtomicBool>,
}

/// How a task ends: with its answer, or with a question for the user first.
enum TaskEnd {
    Answer(ToolResult),
    Ask(Asking),
}

/// The runner: what waits for the user's yes, and what runs.
#[derive(Default)]
pub(crate) struct Runner {
    asking: Option<Asking>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    jobs: Vec<Job>,
    tasks: Vec<Task>,
    /// The configured checkout's scripts folder, whose scripts alone are
    /// given the keys.
    scripts: Option<PathBuf>,
    /// A plan being worked out, for its call.
    planning: Option<(String, std::thread::JoinHandle<Result<Asking, String>>)>,
    /// Brave Search's key while its searches wait for the user's yes, kept
    /// out of what is asked so it is never shown or printed.
    search_key: Option<String>,
    /// Commands left running at an endpoint after a stop, already paid
    /// for; each files its own results when it ends.
    detached: Vec<Child>,
    /// The project whose prerequisites were found, and what is missing.
    checked: Option<(PathBuf, Vec<String>)>,
    ctx: Option<eframe::egui::Context>,
    /// Every request the runner sends goes to request.py's stand-in, though
    /// its card shows the real plan and cost, while `INPAINTER_STAND_IN=1`
    /// was set when Studio started, as screenshot scenarios do. A cell that
    /// runs on its endpoint, such as the conversation's, and a web search
    /// are not the runner's requests. Never a setting, so no user turns it
    /// on by mistake.
    always_stand_in: bool,
}

/// The variable that sends every request to the stand-in, read once when
/// Studio starts.
pub(crate) const STAND_IN_VARIABLE: &str = "INPAINTER_STAND_IN";

/// What a call to a runner tool comes to at once.
pub(crate) enum Begun {
    /// It is answered now, as when it is refused.
    Answered(ToolResult),
    /// It waits for the user, then for the command.
    Waiting,
}

fn failed(call: &str, reason: impl Into<String>) -> ToolResult {
    let reason = reason.into();
    let reason = if reason.trim().is_empty() { String::from(STOPPED_WITHOUT_WORDS) } else { reason };
    ToolResult { call: call.to_string(), ok: false, output: json!({ "error": reason }), images: Vec::new() }
}

impl Runner {
    /// A runner that sends every request to the stand-in when `stand_in`.
    pub(crate) fn with_stand_in(stand_in: bool) -> Self {
        Self { always_stand_in: stand_in, ..Self::default() }
    }

    pub(crate) fn asking(&self) -> Option<&Asking> {
        self.asking.as_ref()
    }

    /// Takes the programs a project's scripts need as found, for checks on a
    /// computer that may lack one the check does not run.
    #[cfg(test)]
    pub(crate) fn assume_prerequisites(&mut self, folder: &Path) {
        self.checked = Some((folder.to_path_buf(), Vec::new()));
    }

    /// The programs a project's scripts need, with any missing.
    fn missing(&mut self, folder: &Path) -> Vec<String> {
        if let Some((known, missing)) = &self.checked
            && known == folder
        {
            return missing.clone();
        }
        let works = |program: &str, args: &[&str]| {
            Command::new(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
        };
        let mut missing = Vec::new();
        if !works("python3", &["--version"]) {
            missing.push(String::from("Python 3"));
        } else {
            for (module, name) in [("PIL", "Pillow"), ("numpy", "numpy")] {
                if !works("python3", &["-c", &format!("import {module}")]) {
                    missing.push(name.to_string());
                }
            }
        }
        for (program, flag) in [("curl", "--version"), ("ffmpeg", "-version")] {
            if !works(program, &[flag]) {
                missing.push(program.to_string());
            }
        }
        self.checked = Some((folder.to_path_buf(), missing.clone()));
        missing
    }

    /// A call to one of the runner's tools. `tool` is its full key, and
    /// `name` its name within the group.
    pub(crate) fn begin(&mut self, folder: &Path, env: ScriptEnv, call: &str, tool: &str, name: &str, input: &Value) -> Begun {
        if self.asking.is_some() || self.planning.is_some() {
            return Begun::Answered(failed(call, "Another command is waiting for the user's yes. Ask for one at a time."));
        }
        if matches!(name, WEB_SEARCH | FETCH_PAGE | DOWNLOAD_FILE) {
            return self.research(folder, env, call, tool, name, input);
        }
        let missing = self.missing(folder);
        if !missing.is_empty() {
            return Begun::Answered(failed(
                call,
                format!("Running Spumcake-Skills' scripts needs Python 3 with Pillow and numpy, curl, and ffmpeg. Missing on this computer: {}.", missing.join(", ")),
            ));
        }
        self.cwd = folder.to_path_buf();
        self.env = env.vars.clone();
        self.scripts = env.scripts.clone();
        let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
        // A stand-in run, as asked or as Studio was started; it is planned
        // as a stand-in, with no price read, only when asked.
        let asked_stand_in = input.get("stand_in").and_then(Value::as_bool).unwrap_or(false);
        let plan_stand_in = asked_stand_in && !self.always_stand_in;
        let stand_in = asked_stand_in || self.always_stand_in;
        let asking = match name {
            RUN_COMMAND => {
                let command: Vec<String> = input.get("command").and_then(Value::as_array).map(|items| items.iter().filter_map(|item| item.as_str().map(String::from)).collect()).unwrap_or_default();
                let argv = match resolve(&command, &env) {
                    Ok(argv) => argv,
                    Err(reason) => return Begun::Answered(failed(call, reason)),
                };
                if spends(&argv) {
                    return Begun::Answered(failed(call, "This command spends money, so it is never run as a plain command. Send a request with send_request and its spec, or a step with rerun_step, so the user approves its plan."));
                }
                if publishes(&argv) {
                    return Begun::Answered(failed(call, "Canon follows from the cells; nothing is published by command."));
                }
                // A command that only reads runs at once, with no question.
                if only_reads(&argv, env.scripts.as_deref(), folder) {
                    return match self.start(call, tool, argv, Vec::new(), String::new(), false) {
                        Ok(()) => Begun::Waiting,
                        Err(reason) => Begun::Answered(failed(call, reason)),
                    };
                }
                Asking::Command { call: call.to_string(), tool: tool.to_string(), argv, why: text("why") }
            }
            SEND_REQUEST => {
                let spec = text("spec");
                let argvs = resolve(&[String::from("request.py"), String::from("plan"), spec.clone(), String::from("--json")], &env)
                    .and_then(|argv| plans_offline(Path::new(&argv[1])).map(|()| argv))
                    .and_then(|planning| resolve(&[String::from("request.py"), String::from("run"), spec.clone()], &env).map(|run| (planning, run)));
                let (planning, mut run) = match argvs {
                    Ok(argvs) => argvs,
                    Err(reason) => return Begun::Answered(failed(call, reason)),
                };
                let (cwd, vars, spec_path, call_name, tool_name) = (folder.to_path_buf(), env.vars.clone(), folder.join(&spec), call.to_string(), tool.to_string());
                return self.plan_later(call, move || {
                    let (mut plan, hash) = planned(&planning, &cwd, &vars, plan_stand_in)?;
                    // A research request files what was found: the card shows
                    // each file with its address, page, and use, from the spec.
                    if plan.pointer("/endpoint/kind").and_then(Value::as_str) == Some("research") {
                        sources_match(&cwd, &spec_path)?;
                        plan["filed"] = research_files(&spec_path);
                    }
                    run.extend([String::from("--expect"), hash]);
                    if stand_in {
                        run.push(String::from("--stand-in"));
                    }
                    Ok(Asking::Plans { call: call_name, tool: tool_name, plans: vec![plan], runs: vec![run], stand_in: plan_stand_in, fix: None })
                });
            }
            RERUN_STEP => {
                let mut asked = vec![String::from("pipeline.py"), String::from("rerun"), text("pipeline")];
                for key in ["fact", "artifact"] {
                    if !text(key).is_empty() {
                        asked.push(format!("--{key}"));
                        asked.push(text(key));
                    }
                }
                // One named step, whose result ends its output as one line
                // of JSON naming the take.
                if !text("chain").is_empty() && !text("step").is_empty() {
                    asked.extend([String::from("--step"), text("chain"), text("step"), String::from("--json")]);
                }
                if plan_stand_in {
                    asked.push(String::from("--stand-in"));
                }
                let mut planning = asked.clone();
                planning.extend([String::from("--plan"), String::from("--json")]);
                let argvs = resolve(&planning, &env)
                    .and_then(|argv| plans_offline(Path::new(&argv[1])).map(|()| argv))
                    .and_then(|planning| resolve(&asked, &env).map(|run| (planning, run)));
                let (planning, mut run) = match argvs {
                    Ok(argvs) => argvs,
                    Err(reason) => return Begun::Answered(failed(call, reason)),
                };
                let (cwd, vars, call_name, tool_name) = (folder.to_path_buf(), env.vars.clone(), call.to_string(), tool.to_string());
                if stand_in && !plan_stand_in {
                    run.push(String::from("--stand-in"));
                }
                return self.plan_later(call, move || {
                    let (plan, hash) = planned(&planning, &cwd, &vars, plan_stand_in)?;
                    run.extend([String::from("--expect"), hash]);
                    Ok(Asking::Plans { call: call_name, tool: tool_name, plans: vec![plan], runs: vec![run], stand_in: plan_stand_in, fix: None })
                });
            }
            FIX_CHAIN => {
                let pipeline = text("pipeline");
                let Some(scripts) = env.scripts.clone() else { return Begun::Answered(failed(call, crate::skills_checkout::MISSING)) };
                if let Err(reason) = plans_offline(&scripts.join("pipeline.py")) {
                    return Begun::Answered(failed(call, reason));
                }
                let (cwd, vars, call_name, tool_name) = (folder.to_path_buf(), env.vars.clone(), call.to_string(), tool.to_string());
                return self.plan_later(call, move || {
                    let (found, left) = steps_to_fix(&scripts, &cwd, &vars, &pipeline)?;
                    if found.is_empty() {
                        let lines = left.lines();
                        return Err(if lines.is_empty() { String::from(FIX_NOTHING) } else { lines.join(" ") });
                    }
                    let (mut plans, mut steps, mut fixed) = (Vec::new(), Vec::new(), Vec::new());
                    let pending = pending_requests(&cwd);
                    let (mut collected, mut left_pending) = (Vec::new(), Vec::new());
                    for (chain, step, artifact, uses) in found {
                        let mut argv = skills_argv(&scripts, "pipeline.py", &["rerun", &pipeline, "--step", &chain, &step, "--plan", "--json"]);
                        if plan_stand_in {
                            argv.push(String::from("--stand-in"));
                        }
                        let (mut plan, hash) = planned(&argv, &cwd, &vars, plan_stand_in).map_err(|_| FIX_NOT_PLANNED.replace("<artifact>", &artifact))?;
                        // A request still at its endpoint is collected, never
                        // made again, when it was sent as the step is now and
                        // from nothing this fix replaces; else it would bring
                        // back a take still out of date, so the step is made
                        // again, on the card with its cost.
                        if let Some((id, spec)) = pending.get(&(chain.clone(), step.clone())) {
                            if !uses.iter().any(|used| fixed.contains(used)) && sent_as_planned(spec, &plan) {
                                collected.push(step.clone());
                                steps.push(FixStep { chain, step, artifact: artifact.clone(), hash: String::new(), collect: Some(id.clone()), plan: None });
                                fixed.push(artifact);
                                continue;
                            }
                            left_pending.push(step.clone());
                        }
                        mark_fixed(&mut plan, &fixed);
                        plans.push(plan);
                        steps.push(FixStep { chain, step, artifact: artifact.clone(), hash, collect: None, plan: Some(plans.len() - 1) });
                        fixed.push(artifact);
                    }
                    Ok(Asking::Plans { call: call_name, tool: tool_name, plans, runs: Vec::new(), stand_in: plan_stand_in, fix: Some(Fix { scripts, pipeline, steps, left, collected, left_pending }) })
                });
            }
            _ => return Begun::Answered(failed(call, "No such tool.")),
        };
        self.asking = Some(asking);
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
        Begun::Waiting
    }

    /// A research tool's call: a page is read at once; searches and a
    /// download wait for the user's yes.
    fn research(&mut self, folder: &Path, env: ScriptEnv, call: &str, tool: &str, name: &str, input: &Value) -> Begun {
        let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let web = |url: &str| -> Result<(), String> {
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err(format!("Not a web address: {url}"));
            }
            if is_local(url) {
                return Err(format!("{url} is on this computer or its local network, which research never reads."));
            }
            Ok(())
        };
        let asking = match name {
            FETCH_PAGE => {
                let url = text("url");
                if let Err(reason) = web(&url) {
                    return Begun::Answered(failed(call, reason));
                }
                let answered = call.to_string();
                self.spawn(call, move |_| match assistant::web::page_text(&url) {
                    Ok(page) => {
                        let cut = page.chars().count() > MOST_PAGE;
                        let page: String = page.chars().take(MOST_PAGE).collect();
                        ToolResult { call: answered, ok: true, output: json!({ "url": url, "text": page, "cut": cut }), images: Vec::new() }
                    }
                    Err(reason) => failed(&answered, reason),
                });
                return Begun::Waiting;
            }
            WEB_SEARCH => {
                let Some(key) = env.search_key.clone() else {
                    return Begun::Answered(failed(call, "Brave Search has no key, so nothing can be searched. The user adds it in Settings, as a Brave Search endpoint."));
                };
                let searches: Vec<(String, bool)> = input
                    .get("searches")
                    .and_then(Value::as_array)
                    .map(|searches| {
                        searches
                            .iter()
                            .filter_map(|search| {
                                let query = search.get("query").and_then(Value::as_str)?.trim().to_string();
                                (!query.is_empty()).then(|| (query, search.get("images").and_then(Value::as_bool).unwrap_or(false)))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if searches.is_empty() {
                    return Begun::Answered(failed(call, "No search was given."));
                }
                if searches.len() > MOST_SEARCHES {
                    return Begun::Answered(failed(call, format!("At most {MOST_SEARCHES} searches are asked for at once.")));
                }
                self.search_key = Some(key);
                Asking::Searches { call: call.to_string(), tool: tool.to_string(), searches, why: text("why") }
            }
            DOWNLOAD_FILE => {
                let url = text("url");
                if let Err(reason) = web(&url) {
                    return Begun::Answered(failed(call, reason));
                }
                let licence = if text("licence").is_empty() { String::from("unknown") } else { text("licence") };
                Asking::Download { call: call.to_string(), tool: tool.to_string(), to: staged_name(folder, &url), url, page: text("page"), licence }
            }
            _ => return Begun::Answered(failed(call, "No such tool.")),
        };
        self.cwd = folder.to_path_buf();
        self.asking = Some(asking);
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
        Begun::Waiting
    }

    /// Runs research on a thread of its own; its answer comes from `poll`.
    fn spawn(&mut self, call: &str, work: impl FnOnce(&std::sync::atomic::AtomicBool) -> ToolResult + Send + 'static) {
        self.spawn_ending(call, move |stop| TaskEnd::Answer(work(stop)));
    }

    /// A task that may end by asking the user first.
    fn spawn_ending(&mut self, call: &str, work: impl FnOnce(&std::sync::atomic::AtomicBool) -> TaskEnd + Send + 'static) {
        let ctx = self.ctx.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let done = std::thread::spawn(move || {
            let answer = work(&stopped);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
            answer
        });
        self.tasks.push(Task { call: call.to_string(), done, stop });
    }

    /// A script step's take, rebuilt by hand, published as its artifact's
    /// next version: with `--fixes` when Skills had it out of date, as a fix
    /// is, else as a plain new version. When other work uses the artifact,
    /// the user is asked first, as a Save of a take in use asks.
    fn publish_rebuild(&mut self, call: &str, pipeline: String, chain: String, step: String, mut output: Value, all: String) {
        let (answered, cwd, vars, tool) = (call.to_string(), self.cwd.clone(), self.env.clone(), String::new());
        let Some(scripts) = self.scripts.clone() else {
            let missing = failed(call, crate::skills_checkout::MISSING);
            return self.spawn(call, move |_| missing);
        };
        self.spawn_ending(call, move |_| {
            let made = all.lines().rev().find_map(|line| serde_json::from_str::<Value>(line.trim()).ok().filter(|made| made.get("files").is_some())).unwrap_or(Value::Null);
            let Some(take) = made.get("files").and_then(Value::as_array).and_then(|files| files.first()).and_then(Value::as_str).map(String::from) else {
                output["error"] = json!(FIX_NO_FILE.replace("<artifact>", &step));
                return TaskEnd::Answer(ToolResult { call: answered, ok: false, output, images: Vec::new() });
            };
            let query = format!("SELECT artifact FROM step WHERE chain='{}' AND name='{}'", chain.replace('\'', "''"), step.replace('\'', "''"));
            let artifact = skills_run(&skills_argv(&scripts, "pipeline.py", &["sql", &pipeline, &query, "--read-only"]), &cwd, &vars).ok().map(|printed| printed.trim().to_string()).filter(|artifact| !artifact.is_empty());
            let Some(artifact) = artifact else {
                // A step that makes no artifact has nothing to publish.
                output["take"] = json!(take);
                return TaskEnd::Answer(ToolResult { call: answered, ok: true, output, images: Vec::new() });
            };
            let outlined = skills_run(&skills_argv(&scripts, "pipeline.py", &["touches", &pipeline, "--json"]), &cwd, &vars)
                .ok()
                .and_then(|printed| serde_json::from_str::<Value>(&printed).ok())
                .is_some_and(|touches| touches["out_of_date"].as_array().into_iter().flatten().any(|entry| entry["artifact"] == artifact.as_str()));
            let warning = crate::window::rebuild_warning(&scripts, &cwd, &vars, &pipeline, &artifact);
            let rebuild = Rebuild { scripts, cwd, vars, pipeline, step: FixStep { chain, step, artifact, hash: String::new(), collect: None, plan: None }, take, outlined, output };
            rebuild_end(answered, tool, warning, rebuild)
        });
    }

    /// The approved fix of the dependency chain, run step by step: each
    /// later step planned again and run only when it is the plan approved
    /// but for the files the fixes before it made; each result published as
    /// its artifact's next version with `--fixes`. Stop ends it before the
    /// next step.
    fn fix_chain(&mut self, call: &str, fix: Fix, approved: Vec<Value>, stand_in: bool) {
        let (answered, cwd, vars) = (call.to_string(), self.cwd.clone(), self.env.clone());
        // Planned again as a stand-in only when the fix was asked as one.
        let plan_stand_in = stand_in && !self.always_stand_in;
        self.spawn(call, move |stop| {
            let Fix { scripts, pipeline, steps, left, left_pending, .. } = fix;
            let mut published: HashMap<String, String> = HashMap::new();
            let mut done: Vec<Value> = Vec::new();
            // Where it stopped: a plain sentence for the user, and what
            // Skills said, for the assistant.
            let mut stopped: Option<(String, String)> = None;
            for (index, step) in steps.iter().enumerate() {
                let at = |sentence: &str, detail: String| Some((sentence.replace("<artifact>", &step.artifact), detail));
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    stopped = at(FIX_STOPPED_BY_USER, String::new());
                    break;
                }
                // A request still at its endpoint: collected, never made again.
                if let Some(id) = &step.collect {
                    let take = match collect_take(&scripts, &cwd, &vars, id) {
                        Ok(take) => take,
                        Err(reason) => {
                            stopped = at(FIX_NOT_COLLECTED, reason);
                            break;
                        }
                    };
                    if let Err(reason) = publish_fix(&scripts, &cwd, &vars, &pipeline, step, &take, Some(id)) {
                        stopped = at(FIX_NOT_PUBLISHED, reason);
                        break;
                    }
                    published.insert(step.artifact.clone(), take.clone());
                    done.push(json!({ "artifact": step.artifact, "chain": step.chain, "step": step.step, "file": take, "collected": id }));
                    continue;
                }
                // A later step's plan as it is now, after the fixes before it.
                let plan_index = step.plan.unwrap_or(index);
                let hash = if published.is_empty() {
                    step.hash.clone()
                } else {
                    let mut argv = skills_argv(&scripts, "pipeline.py", &["rerun", &pipeline, "--step", &step.chain, &step.step, "--plan", "--json"]);
                    if plan_stand_in {
                        argv.push(String::from("--stand-in"));
                    }
                    match planned(&argv, &cwd, &vars, plan_stand_in).and_then(|(plan, hash)| same_but_fixed(&approved[plan_index], &plan, &published).map(|()| hash)) {
                        Ok(hash) => hash,
                        Err(reason) => {
                            stopped = at(FIX_PLAN_CHANGED, reason);
                            break;
                        }
                    }
                };
                let mut argv = skills_argv(&scripts, "pipeline.py", &["rerun", &pipeline, "--step", &step.chain, &step.step, "--json", "--expect", &hash]);
                if stand_in {
                    argv.push(String::from("--stand-in"));
                }
                let made = match skills_run(&argv, &cwd, &vars) {
                    Ok(printed) => printed.lines().rev().find_map(|line| serde_json::from_str::<Value>(line.trim()).ok()).unwrap_or(Value::Null),
                    Err(reason) => {
                        stopped = at(FIX_NOT_MADE, reason);
                        break;
                    }
                };
                // A request that went to its endpoint's queue is collected
                // there and then, never made again.
                let pending = made.get("pending").and_then(Value::as_str).map(String::from);
                let take = match &pending {
                    Some(id) => match collect_take(&scripts, &cwd, &vars, id) {
                        Ok(take) => take,
                        Err(reason) => {
                            stopped = at(FIX_NOT_COLLECTED, reason);
                            break;
                        }
                    },
                    None => match made.get("files").and_then(Value::as_array).and_then(|files| files.first()).and_then(Value::as_str) {
                        Some(take) => take.to_string(),
                        None => {
                            stopped = at(FIX_NO_FILE, String::new());
                            break;
                        }
                    },
                };
                let request = pending.or_else(|| made.get("report").and_then(Value::as_str).and_then(|report| Path::new(report).file_stem()).map(|stem| stem.to_string_lossy().to_string()));
                if let Err(reason) = publish_fix(&scripts, &cwd, &vars, &pipeline, step, &take, request.as_deref()) {
                    stopped = at(FIX_NOT_PUBLISHED, reason);
                    break;
                }
                published.insert(step.artifact.clone(), take.clone());
                done.push(json!({ "artifact": step.artifact, "chain": step.chain, "step": step.step, "file": take }));
            }
            let mut output = json!({ "fixed": done });
            if !left.not_fixed.is_empty() {
                output["made_by_no_step"] = json!(left.not_fixed);
            }
            if !left.waiting.is_empty() {
                output["made_from_what_no_step_makes"] = json!(left.waiting);
            }
            if !left.builders.is_empty() {
                output["made_by_a_builder_not_refilled"] = json!(left.builders);
            }
            if !left.after_builders.is_empty() {
                output["made_from_a_builders_output"] = json!(left.after_builders);
            }
            if !left_pending.is_empty() {
                output["made_again_though_still_at_its_endpoint"] = json!(left_pending);
            }
            if let Some((sentence, detail)) = &stopped {
                let left: Vec<&str> = steps.iter().skip(published.len()).map(|step| step.artifact.as_str()).collect();
                output["error"] = json!(sentence);
                output["stopped"] = json!(sentence);
                if !detail.is_empty() {
                    output["detail"] = json!(detail);
                }
                output["not_fixed"] = json!(left);
                output["next"] = json!("Tell the user where it stopped and why. A new fix_dependency_chain plans the rest on a new card.");
            }
            ToolResult { call: answered, ok: stopped.is_none(), output, images: Vec::new() }
        });
    }

    /// The approved searches, run one after another.
    fn search(&mut self, call: &str, searches: Vec<(String, bool)>, key: String) {
        let answered = call.to_string();
        self.spawn(call, move |stop| {
            let mut results = Vec::new();
            for (query, images) in &searches {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    results.push(json!({ "query": query, "images": images, "error": "Not sent: the user stopped the research." }));
                    continue;
                }
                match assistant::web::brave_search(&key, query, *images) {
                    Ok(found) => results.push(json!({ "query": query, "images": images, "results": found })),
                    Err(reason) => results.push(json!({ "query": query, "images": images, "error": reason })),
                }
            }
            let ok = results.iter().any(|result| result.get("error").is_none());
            ToolResult { call: answered, ok, output: json!({ "searches": results, "cost": searches_cost(searches.len()) }), images: Vec::new() }
        });
    }

    /// The approved download, into Studio's own folder.
    fn download(&mut self, call: &str, url: String, page: String, licence: String, to: String) {
        let answered = call.to_string();
        let at = self.cwd.join(&to);
        self.spawn(call, move |_| match assistant::web::download(&url, &at, MOST_DOWNLOAD).and_then(|bytes| {
            // Where it came from, beside it: filing is checked against this.
            let found = json!({ "address": url, "page": page, "licence": licence });
            std::fs::write(provenance_of(&at), found.to_string()).map_err(|error| format!("Could not record where it came from: {error}"))?;
            Ok(bytes)
        }) {
            Ok(bytes) => ToolResult {
                call: answered,
                ok: true,
                output: json!({
                    "file": to, "bytes": bytes, "address": url, "page": page, "licence": licence,
                    "next": "Look at it with look_at_file. To keep it, file it into sources/ with send_request and a spec of kind research, whose outputs name this file and whose sources give its address, page, and the use allowed.",
                }),
                images: Vec::new(),
            },
            Err(reason) => failed(&answered, reason),
        });
    }

    /// Works out a plan on a thread of its own, so the window never waits
    /// on a script or a price list; the card shows when it is ready.
    fn plan_later(&mut self, call: &str, work: impl FnOnce() -> Result<Asking, String> + Send + 'static) -> Begun {
        let ctx = self.ctx.clone();
        let done = std::thread::spawn(move || {
            let asking = work();
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
            asking
        });
        self.planning = Some((call.to_string(), done));
        Begun::Waiting
    }

    /// The user's answer to what was asked. On their yes the command
    /// starts; otherwise the call is answered at once.
    pub(crate) fn answer(&mut self, approved: bool) -> Option<ToolResult> {
        let asking = self.asking.take()?;
        // A rebuild already made: a yes puts it in use, a Cancel keeps it
        // as a take, with canon as it was.
        if let Asking::Rebuild { call, rebuild, .. } = asking {
            if !approved {
                return kept_rebuild(Asking::Rebuild { call, tool: String::new(), warning: String::new(), made_from: String::new(), rebuild });
            }
            let answered = call.clone();
            self.spawn(&call, move |_| publish_rebuilt(&answered, rebuild));
            return None;
        }
        let (call, tool) = asking.call();
        let (call, tool) = (call.to_string(), tool.to_string());
        if !approved {
            // Declined, not failed: nothing ran, and nothing is to be tried
            // again or reported.
            self.search_key = None;
            return Some(ToolResult { call, ok: false, output: json!({ "error": "The user did not approve it, so nothing ran.", "declined": true }), images: Vec::new() });
        }
        let (mut runs, spending) = match asking {
            Asking::Command { argv, .. } => (vec![argv], false),
            // A step that runs a script, such as a builder, sends nothing to
            // a model, so Stop ends it as it ends any command.
            // Its card's `stand_in` is what it was asked as; a runner started
            // on the stand-in runs it there all the same.
            Asking::Plans { fix: Some(fix), plans, stand_in, .. } => {
                self.fix_chain(&call, fix, plans, stand_in || self.always_stand_in);
                return None;
            }
            Asking::Plans { runs, stand_in, plans, .. } => {
                // A script step rebuilt by hand is published when it ends,
                // as each rebuild is the next iteration of its artifact.
                let script_only = plans.iter().all(|plan| plan.get("endpoint").is_none_or(Value::is_null));
                let rebuilt = runs.first().filter(|_| script_only && runs.len() == 1).and_then(|run| rebuilt_step(run));
                let spending = !stand_in && !self.always_stand_in && plans.iter().any(|plan| plan.get("endpoint").is_some_and(|endpoint| !endpoint.is_null()));
                let first = runs[0].clone();
                return match self.start(&call, &tool, first, runs[1..].to_vec(), String::new(), spending) {
                    Ok(()) => {
                        if let Some(job) = self.jobs.last_mut() {
                            job.publish = rebuilt;
                        }
                        None
                    }
                    Err(reason) => Some(failed(&call, reason)),
                };
            }
            Asking::Searches { searches, .. } => {
                let Some(key) = self.search_key.take() else { return Some(failed(&call, "Brave Search has no key.")) };
                self.search(&call, searches, key);
                return None;
            }
            Asking::Download { url, page, licence, to, .. } => {
                self.download(&call, url, page, licence, to);
                return None;
            }
            // Answered above, before anything else.
            Asking::Rebuild { .. } => return None,
        };
        let first = runs.remove(0);
        match self.start(&call, &tool, first, runs, String::new(), spending) {
            Ok(()) => None,
            Err(reason) => Some(failed(&call, reason)),
        }
    }

    fn start(&mut self, call: &str, tool: &str, argv: Vec<String>, then: Vec<Vec<String>>, before: String, spends: bool) -> Result<(), String> {
        // Keys go only to Skills' own scripts; any other command gets the
        // setup file alone.
        let skills = runs_skills(&argv, self.scripts.as_deref(), &self.cwd);
        let mut command = Command::new(&argv[0]);
        if !skills {
            strip_keys(&mut command);
        }
        let mut child = command
            .args(&argv[1..])
            .current_dir(&self.cwd)
            .envs(self.env.iter().filter(|(name, _)| skills || !name.ends_with("_KEY")).map(|(name, value)| (name.as_str(), value.as_str())))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Could not run {}: {error}", argv[0]))?;
        let output = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();
        let streams: Vec<Box<dyn Read + Send>> = [child.stdout.take().map(|out| Box::new(out) as Box<dyn Read + Send>), child.stderr.take().map(|err| Box::new(err) as Box<dyn Read + Send>)]
            .into_iter()
            .flatten()
            .collect();
        for stream in streams {
            let output = output.clone();
            let ctx = self.ctx.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if let Ok(mut output) = output.lock() {
                        output.push_str(&line);
                        output.push('\n');
                    }
                    if let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                }
            }));
        }
        self.jobs.push(Job { call: call.to_string(), tool: tool.to_string(), argv, child, output, readers, shown: 0, then, before, spends, publish: None });
        Ok(())
    }

    /// Whether a command made for `call` is running.
    pub(crate) fn is_running(&self, call: &str) -> bool {
        self.jobs.iter().any(|job| job.call == call) || self.tasks.iter().any(|task| task.call == call) || self.planning.as_ref().is_some_and(|(planning, _)| planning == call)
    }

    /// Runs a command at once, with no question: the user's own action
    /// in a workspace, such as filing a file, which spends nothing. Its
    /// answer comes back from `poll` under `call`.
    pub(crate) fn run_now(&mut self, folder: &Path, env: ScriptEnv, call: &str, command: &[String]) -> Result<(), String> {
        let argv = resolve(command, &env)?;
        if spends(&argv) {
            return Err(String::from("This command spends money, so it is asked for with its plan first."));
        }
        self.cwd = folder.to_path_buf();
        self.scripts = env.scripts.clone();
        self.env = env.vars;
        self.start(call, "", argv, Vec::new(), String::new(), false)
    }

    /// Asks the user to approve a request from its spec, for a caller
    /// that is not the assistant, such as a cell on the Prompt page.
    pub(crate) fn ask_request(&mut self, folder: &Path, env: ScriptEnv, call: &str, spec: &str) -> Begun {
        self.begin(folder, env, call, "", SEND_REQUEST, &json!({ "spec": spec }))
    }

    /// One named step made again with `pipeline.py rerun --step`, its plan
    /// shown first, as the assistant's `rerun_step` is: a script step's cell
    /// runs its script this way.
    pub(crate) fn ask_rerun_step(&mut self, folder: &Path, env: ScriptEnv, call: &str, pipeline: &str, step: &protocol::StepRef) -> Begun {
        self.begin(folder, env, call, "", RERUN_STEP, &json!({ "pipeline": pipeline, "chain": step.chain, "step": step.step }))
    }

    /// The user stopped one caller's command, such as a cell's run. An
    /// approved spend runs on, as `stop` says; anything else is killed.
    pub(crate) fn stop_call(&mut self, call: &str) -> Vec<ToolResult> {
        let mut answers = Vec::new();
        if self.planning.as_ref().is_some_and(|(planning, _)| planning == call)
            && let Some((call, _)) = self.planning.take()
        {
            answers.push(failed(&call, "Stopped before it was asked, so nothing ran."));
        }
        let (stopping, kept): (Vec<Job>, Vec<Job>) = std::mem::take(&mut self.jobs).into_iter().partition(|job| job.call == call);
        let (stopping_tasks, kept_tasks): (Vec<Task>, Vec<Task>) = std::mem::take(&mut self.tasks).into_iter().partition(|task| task.call == call);
        self.jobs = stopping;
        self.tasks = stopping_tasks;
        answers.extend(self.stop_jobs());
        self.jobs = kept;
        self.tasks = kept_tasks;
        answers
    }

    /// The window to wake when a command's output arrives.
    pub(crate) fn wake_with(&mut self, ctx: &eframe::egui::Context) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
    }

    /// Called each frame: the answers of commands that ended, and the
    /// output of those still running, as `(tool key, text)` for their rows.
    #[cfg(test)]
    pub(crate) fn poll(&mut self) -> (Vec<ToolResult>, Vec<(String, String)>) {
        let (answers, live, _) = self.poll_all();
        (answers, live)
    }

    /// As `poll`, with each command that ended well, as it ran.
    pub(crate) fn poll_all(&mut self) -> (Vec<ToolResult>, Vec<(String, String)>, Vec<Vec<String>>) {
        let mut finished = Vec::new();
        self.detached.retain_mut(|child| child.try_wait().ok().flatten().is_none());
        let mut answers = Vec::new();
        if self.planning.as_ref().is_some_and(|(_, done)| done.is_finished())
            && let Some((call, done)) = self.planning.take()
        {
            match done.join() {
                Ok(Ok(asking)) => self.asking = Some(asking),
                Ok(Err(reason)) => answers.push(failed(&call, reason)),
                Err(_) => answers.push(failed(&call, "The plan could not be made.")),
            }
        }
        for task in std::mem::take(&mut self.tasks) {
            if task.done.is_finished() {
                let call = task.call.clone();
                match task.done.join() {
                    Ok(TaskEnd::Answer(answer)) => answers.push(answer),
                    Ok(TaskEnd::Ask(asking)) if self.asking.is_none() => self.asking = Some(asking),
                    // Another card is open: the rebuild waits as a take.
                    Ok(TaskEnd::Ask(asking)) => answers.extend(kept_rebuild(asking)),
                    Err(_) => answers.push(failed(&call, "The research stopped unexpectedly.")),
                }
            } else {
                self.tasks.push(task);
            }
        }
        let mut live = Vec::new();
        let mut next = Vec::new();
        let mut kept = Vec::new();
        let mut rebuilds = Vec::new();
        for mut job in std::mem::take(&mut self.jobs) {
            let text = job.output.lock().map(|output| output.clone()).unwrap_or_default();
            match job.child.try_wait() {
                Ok(None) => {
                    if text.len() != job.shown {
                        job.shown = text.len();
                        live.push((job.tool.clone(), tail_lines(&text, LIVE_LINES)));
                    }
                    kept.push(job);
                }
                ended => {
                    for reader in job.readers.drain(..) {
                        let _ = reader.join();
                    }
                    let text = job.output.lock().map(|output| output.clone()).unwrap_or_default();
                    let code = ended.ok().flatten().and_then(|status| status.code());
                    let all = format!("{}{}", job.before, text);
                    live.push((job.tool.clone(), tail_lines(&all, LIVE_LINES)));
                    if code == Some(0) && !job.then.is_empty() {
                        let mut then = job.then;
                        next.push((job.call, job.tool, then.remove(0), then, all, job.spends));
                        continue;
                    }
                    if code == Some(0) {
                        finished.push(job.argv.clone());
                    }
                    if code == Some(0)
                        && let Some(step) = job.publish.take()
                    {
                        rebuilds.push((job.call, step, json!({ "command": job.argv.join(" "), "exit": code, "output": tail_chars(&all, MOST_OUTPUT) }), all));
                        continue;
                    }
                    answers.push(ToolResult {
                        call: job.call,
                        ok: code == Some(0),
                        output: json!({ "command": job.argv.join(" "), "exit": code, "output": tail_chars(&all, MOST_OUTPUT) }),
                        images: Vec::new(),
                    });
                }
            }
        }
        self.jobs = kept;
        for (call, (pipeline, chain, step), output, all) in rebuilds {
            self.publish_rebuild(&call, pipeline, chain, step, output, all);
        }
        for (call, tool, argv, then, before, spends) in next {
            if let Err(reason) = self.start(&call, &tool, argv, then, before, spends) {
                answers.push(failed(&call, reason));
            }
        }
        (answers, live, finished)
    }

    /// The user stopped the request. An approved spend is never killed:
    /// what it sent may already be paid for, so it runs on, its output
    /// still read, and files its results when it ends, or can be collected.
    /// Any other command is killed, since it spends nothing. A question
    /// waiting is answered as not approved.
    pub(crate) fn stop(&mut self) -> Vec<ToolResult> {
        let mut answers = Vec::new();
        if let Some(result) = self.answer(false) {
            answers.push(result);
        }
        if let Some((call, _)) = self.planning.take() {
            answers.push(failed(&call, "Stopped before it was asked, so nothing ran."));
        }
        answers.extend(self.stop_jobs());
        answers
    }

    fn stop_jobs(&mut self) -> Vec<ToolResult> {
        let mut answers = Vec::new();
        // Research on its own thread is let finish unheard: searches sent are
        // paid for, and a download only waits in Studio's own folder.
        for task in std::mem::take(&mut self.tasks) {
            task.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            answers.push(failed(&task.call, "Stopped. Searches already sent are paid for, and no more are sent; a download still arriving waits unfiled."));
        }
        for mut job in std::mem::take(&mut self.jobs) {
            let text = job.output.lock().map(|output| output.clone()).unwrap_or_default();
            let submitted = text.lines().find_map(|line| line.split(SUBMITTED).nth(1).map(|id| id.trim().to_string()));
            match (job.spends, submitted) {
                (true, submitted) => {
                    let at = submitted.map(|id| format!(" ({id})")).unwrap_or_default();
                    answers.push(failed(
                        &job.call,
                        format!("Stopped waiting. The request was approved and may already be sent and paid for{at}, so it runs on and files its results when it ends; if it does not, collect it later with request.py collect."),
                    ));
                    self.detached.push(job.child);
                }
                (false, _) => {
                    let _ = job.child.kill();
                    let _ = job.child.wait();
                    answers.push(failed(&job.call, "Stopped. It spent nothing."));
                }
            }
        }
        answers
    }
}

fn tail_lines(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn tail_chars(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let mut start = text.len() - most;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("[the first {start} characters are left out]\n{}", &text[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    /// Waits for a plan worked out on its own thread to be asked.
    fn wait_until_asked(runner: &mut Runner) {
        let start = std::time::Instant::now();
        while runner.asking().is_none() {
            if let Some(answer) = runner.poll().0.pop() {
                panic!("answered before it was asked: {:?}", answer.output);
            }
            assert!(start.elapsed().as_secs() < 30, "the plan never came");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Catches a step whose request is still at its endpoint made again and
    /// paid for twice, rather than collected; one that failed or was
    /// cancelled taken for one still waiting; and the card not saying so.
    #[test]
    fn a_request_still_at_its_endpoint_is_collected_not_made_again() {
        let folder = std::env::temp_dir().join(format!("runner-pending-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("requests")).unwrap();
        let pending = |id: &str, step: &str, extra: Value| {
            let mut record = json!({ "id": id, "spec": { "chain": "the final shot", "step": step } });
            if let (Some(record), Some(extra)) = (record.as_object_mut(), extra.as_object()) {
                record.extend(extra.clone());
            }
            std::fs::write(folder.join(format!("requests/{id}.pending.json")), record.to_string()).unwrap();
        };
        pending("shot-1", "final shot", json!({}));
        pending("retime-1", "retime", json!({ "failed": "fal: error" }));
        pending("upscale-1", "upscale", json!({ "cancelled": true }));
        let found = pending_requests(&folder);
        assert_eq!(found.get(&(String::from("the final shot"), String::from("final shot"))).map(|(id, _)| id.as_str()), Some("shot-1"));
        assert_eq!(found.len(), 1, "a failed or cancelled request was taken for one still waiting: {found:?}");
        let fix = Fix { scripts: PathBuf::new(), pipeline: String::from("002"), steps: Vec::new(), left: Left::default(), collected: vec![String::from("final shot")], left_pending: vec![String::from("retime")] };
        assert_eq!(fix.pending_lines(), ["Still at its endpoint, so collected, not made again: final shot.", "Still at its endpoint from before it went out of date, so made again: retime."]);
        // A request is collected only when it was sent as its step is now.
        let spec = json!({ "prompt": "The shot.", "references": [{ "file": "library/layout.png" }] });
        let plan = json!({ "prompt": "The shot.", "references": [{ "order": 1, "file": "library/layout.png", "sha256": "a" }] });
        assert!(sent_as_planned(&spec, &plan));
        let republished = json!({ "prompt": "The shot.", "references": [{ "order": 1, "file": "library/layout-2.png", "sha256": "b" }] });
        assert!(!sent_as_planned(&spec, &republished), "a request sent from a layout published again since was to be collected");
        let mut remodelled = plan.clone();
        remodelled["endpoint"] = json!({ "kind": "fal", "model": "another", "settings": {} });
        assert!(!sent_as_planned(&spec, &remodelled), "a request sent to another model than the step names now was to be collected");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a step fixed before a step whose artifact it refers to, as
    /// Last order's "far-end layout, door half open" refers to the door
    /// open layout a later step makes, and chain order lost where nothing
    /// else decides.
    #[test]
    fn a_fix_runs_each_step_after_what_it_is_made_from() {
        let step = |place: (i64, i64), name: &str, uses: &[&str]| FixOrder { place, chain: String::from("the animatic"), step: name.to_string(), artifact: format!("the diner: {name}"), uses: uses.iter().map(|used| format!("the diner: {used}")).collect(), builder: false };
        let order = fix_order(vec![step((1, 10), "door half open", &["door open"]), step((1, 11), "door open", &["layout"]), step((1, 12), "the bell", &["door half open"]), step((1, 2), "other", &[])]);
        let names: Vec<&str> = order.iter().map(|(_, step, _, _)| step.as_str()).collect();
        assert_eq!(names, ["other", "door open", "door half open", "the bell"]);
    }

    /// Catches a fix's later step run on a plan that changed in more than
    /// the file an earlier fix made, or one whose reference is not that
    /// fix's file, and a step marked when it uses nothing being fixed.
    #[test]
    fn a_later_step_runs_only_as_approved_but_for_the_fixes() {
        let mut approved = json!({
            "endpoint": { "kind": "fal", "model": "m" }, "prompt": "The diner.", "hash": "h1",
            "references": [{ "order": 1, "role": "image 1", "canon": "the diner: layout", "file": "library/layout.png", "sha256": "a" }, { "order": 2, "role": "image 2", "canon": "the cook: sheet", "file": "library/sheet.png", "sha256": "b" }],
        });
        mark_fixed(&mut approved, &[String::from("the diner: layout")]);
        assert_eq!(approved["references"][0][FIXED_BY], "the diner: layout");
        assert!(approved["references"][1].get(FIXED_BY).is_none(), "a reference nothing fixes was marked");
        let published = HashMap::from([(String::from("the diner: layout"), String::from("library/layout-2.png"))]);
        let mut now = json!({
            "endpoint": { "kind": "fal", "model": "m" }, "prompt": "The diner.", "hash": "h2",
            "references": [{ "order": 1, "role": "image 1", "canon": "the diner: layout", "file": "library/layout-2.png", "sha256": "c" }, { "order": 2, "role": "image 2", "canon": "the cook: sheet", "file": "library/sheet.png", "sha256": "b" }],
        });
        assert_eq!(same_but_fixed(&approved, &now, &published), Ok(()));
        now["prompt"] = json!("The diner at night.");
        assert!(same_but_fixed(&approved, &now, &published).is_err(), "a changed prompt ran");
        now["prompt"] = json!("The diner.");
        now["references"][1]["sha256"] = json!("d");
        assert!(same_but_fixed(&approved, &now, &published).is_err(), "a reference no fix made changed and ran");
        now["references"][1]["sha256"] = json!("b");
        now["references"][0]["file"] = json!("library/someone-else.png");
        assert!(same_but_fixed(&approved, &now, &published).is_err(), "a reference that is not the fix's file ran");
        now["references"][0]["file"] = json!("library/layout-2.png");
        // The canon it read: read again at another time, the fixed artifact
        // now its fix's file; anything else changed is refused.
        approved["canon"] = json!([{ "name": "the diner: layout", "value": "library/layout.png", "read_at": "t1", "from": "pipeline/001/canon.sql" }, { "name": "the cook: sheet", "value": "library/sheet.png", "read_at": "t1", "from": "pipeline/001/canon.sql" }]);
        now["canon"] = json!([{ "name": "the diner: layout", "value": "library/layout-2.png", "read_at": "t2", "from": "pipeline/001/canon.sql" }, { "name": "the cook: sheet", "value": "library/sheet.png", "read_at": "t2", "from": "pipeline/001/canon.sql" }]);
        assert_eq!(same_but_fixed(&approved, &now, &published), Ok(()), "canon read again, or read with its fix, was refused");
        now["canon"][1]["value"] = json!("library/sheet-2.png");
        assert!(same_but_fixed(&approved, &now, &published).is_err(), "canon nothing fixed changed and ran");
    }

    /// Catches a command that spends run as a plain command: the contract's
    /// list, and nothing else.
    #[test]
    fn only_run_and_rerun_spend() {
        assert!(spends(&argv(&["python3", "/s/scripts/request.py", "run", "agent/spec.json"])));
        assert!(spends(&argv(&["python3", "/s/scripts/pipeline.py", "rerun", "002"])));
        assert!(!spends(&argv(&["python3", "/s/scripts/request.py", "run", "spec.json", "--stand-in"])));
        assert!(!spends(&argv(&["python3", "/s/scripts/pipeline.py", "rerun", "002", "--plan", "--json"])));
        for read in [["request.py", "show"], ["request.py", "collect"], ["request.py", "cancel"], ["pipeline.py", "touches"]] {
            assert!(!spends(&argv(&["python3", read[0], read[1]])), "{read:?}");
        }
    }

    /// Catches a key written into the setup file, which is in the data
    /// folder and may be read by anyone with the folder.
    #[test]
    fn the_setup_file_holds_no_key() {
        let data = std::env::temp_dir().join(format!("runner-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let mut settings = Settings::default();
        settings.endpoints.push(crate::workspace::EndpointSetting { id: "fal".into(), name: "fal.ai".into(), kind: EndpointKind::Fal, address: "https://fal.ai".into(), description: String::new() });
        let env = script_env(&settings, &mut |_| Some(String::from("secret-key")), Some(&data), None);
        assert!(env.vars.contains(&(String::from("FAL_KEY"), String::from("secret-key"))));
        let setup = std::fs::read_to_string(data.join("skills-setup.json")).unwrap();
        assert!(!setup.contains("secret-key"), "{setup}");
        assert!(setup.contains("setup-v1"));
        let _ = std::fs::remove_dir_all(&data);
    }

    /// Catches a read-only command asked about, or a command that writes
    /// run without asking: the owner's exact list, and nothing else.
    #[test]
    fn only_the_listed_reads_run_without_asking() {
        let folder = std::env::temp_dir().join(format!("runner-reads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let scripts = folder.join("checkout/scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(folder.join("project/brief")).unwrap();
        for name in ["request.py", "pipeline.py"] {
            std::fs::write(scripts.join(name), "").unwrap();
        }
        let project = folder.join("project");
        let own = |name: &str| scripts.join(name).display().to_string();
        let reads = |words: &[&str]| only_reads(&argv(words), Some(&scripts), &project);
        for read in [["request.py", "show", "f.png"], ["request.py", "tell", "r1"], ["pipeline.py", "touches", "002"], ["pipeline.py", "history", "002"]] {
            assert!(reads(&["python3", &*own(read[0]), read[1], read[2]]), "{read:?}");
        }
        assert!(reads(&["python3", &*own("pipeline.py"), "sql", "002", "SELECT name FROM artifact", "--read-only"]));
        assert!(!reads(&["python3", &*own("pipeline.py"), "sql", "002", "DELETE FROM artifact"]));
        for write in [["request.py", "collect"], ["request.py", "resource"], ["pipeline.py", "publish"], ["pipeline.py", "keep"], ["pipeline.py", "fact"]] {
            assert!(!reads(&["python3", &*own(write[0]), write[1]]), "{write:?}");
        }
        assert!(!reads(&["sh", "-c", "python3 request.py show f.png"]));
        assert!(!runs_skills(&argv(&["sh", "-c", "env; python3 request.py"]), Some(&scripts), &project), "a shell string ending in a script's name got the keys");
        // A file the agent wrote, named like Skills' script, is not Skills'
        // own: it is asked about, and gets no key.
        std::fs::write(project.join("brief/request.py"), "").unwrap();
        assert!(!reads(&["python3", "brief/request.py", "show", "f.png"]), "a lookalike script ran without asking");
        assert!(!runs_skills(&argv(&["python3", "brief/request.py", "show"]), Some(&scripts), &project), "a lookalike script got the keys");
        // Nor is a program in the project named like Python.
        assert!(!runs_skills(&argv(&["agent/python3", &*own("request.py"), "show"]), Some(&scripts), &project), "a lookalike interpreter got the keys");
        assert!(secret("OPENROUTER_API_KEY") && secret("fal_key_id") && secret("GITHUB_TOKEN") && !secret("SKILLS_SETUP") && !secret("PATH"));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a script step rebuilt by hand left as a take nothing
    /// publishes, which Skills then stops later work on: its first build is
    /// published as its artifact, and a rebuild after its step changed as
    /// the artifact's fix, on the same yes. Runs when SPUMCAKE_SKILLS_SCRIPTS
    /// names the checkout's scripts.
    #[test]
    fn a_script_step_rebuilt_by_hand_is_published() {
        let Ok(scripts) = std::env::var("SPUMCAKE_SKILLS_SCRIPTS") else { return };
        let folder = std::env::temp_dir().join(format!("rebuild-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["library", "requests", "prompts/resources"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        std::fs::write(folder.join("prompts/resources/make.py"), "import sys, os, time\nos.makedirs(os.path.dirname(sys.argv[1]), exist_ok=True)\nopen(sys.argv[1], 'wb').write(b'\\x89PNG\\r\\n\\x1a\\n' + sys.argv[2].encode() + str(time.time()).encode())\n").unwrap();
        let harness = |args: &[&str]| {
            let out = Command::new("python3").arg(Path::new(&scripts).join("pipeline.py")).args(args).current_dir(&folder).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        harness(&["new", "001"]);
        harness(&["element", "001", "the diner", "--kind", "place"]);
        harness(&["chain", "001", "the diner", "--order", "01"]);
        harness(&["step", "001", "the diner", "layout", "--order", "1", "--skill", "build-previs", "--endpoint", r#"{"kind": "script", "outputs": [".build/layout.png"]}"#, "--script", "python3 prompts/resources/make.py .build/layout.png layout", "--artifact", "the diner: layout"]);
        harness(&["step", "001", "the diner", "composite", "--order", "2", "--skill", "build-animatic", "--endpoint", r#"{"kind": "script", "outputs": [".build/out.png"]}"#, "--script", "python3 prompts/resources/make.py .build/out.png composite", "--refs", r#"[{"artifact": "the diner: layout", "role": "the layout"}]"#, "--artifact", "the diner: composite"]);
        // A rebuild, answered `yes` on the warning when other work uses what
        // it rebuilds; None where no warning may come.
        let rebuild_answered = |step: &str, yes: Option<bool>| {
            let mut runner = Runner::default();
            runner.assume_prerequisites(&folder);
            let env = ScriptEnv { scripts: Some(PathBuf::from(&scripts)), ..ScriptEnv::default() };
            if let Begun::Answered(answer) = runner.begin(&folder, env, "c1", "t", RERUN_STEP, &json!({ "pipeline": "001", "chain": "the diner", "step": step })) {
                panic!("answered at once: {:?}", answer.output);
            }
            wait_until_asked(&mut runner);
            assert!(runner.answer(true).is_none());
            let start = std::time::Instant::now();
            loop {
                if let Some(answer) = runner.poll().0.pop() {
                    break answer;
                }
                if let Some(Asking::Rebuild { warning, made_from, .. }) = runner.asking() {
                    let yes = yes.unwrap_or_else(|| panic!("{step}'s rebuild asked first, though nothing uses it: {warning} {made_from}"));
                    assert!(warning.ends_with("is in use as a dependency, and new iterations would break canonical consistency."), "{warning}");
                    assert!(made_from.starts_with("1 take in "), "{made_from}");
                    if let Some(answer) = runner.answer(yes) {
                        break answer;
                    }
                }
                assert!(start.elapsed().as_secs() < 60, "the rebuild never ended");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let rebuild = |step: &str| rebuild_answered(step, None);
        let canon = || harness(&["sql", "001", "SELECT file FROM artifact WHERE id='the diner: composite'", "--read-only"]).trim().to_string();
        assert!(rebuild("layout").ok);
        let first = rebuild("composite");
        assert!(first.ok, "{:?}", first.output);
        assert_eq!(canon(), first.output["published"]["file"].as_str().unwrap(), "the first build was not published as its artifact");
        assert_eq!(first.output["published"]["fix"], false);
        // Rebuilt again with nothing changed, it is published plainly, and
        // Library shows it as the first build's next iteration, not a fix.
        let again = rebuild("composite");
        assert_eq!(again.output["published"]["fix"], false, "a rebuild of a step not out of date was marked a fix");
        let assets = crate::assets::read_assets(Path::new(&scripts), &folder, &[], "001").unwrap();
        let composite = assets.iter().find(|asset| asset.first == first.output["published"]["file"].as_str().unwrap()).expect("the first build is no asset");
        assert_eq!(composite.files().count(), 2, "the rebuild is not the first build's iteration: {composite:?}");
        assert!(!composite.iterations[0].fix);
        assert_eq!(composite.canonical(), again.output["published"]["file"].as_str().unwrap());
        // The layout, which the composite was made from, asks before its
        // rebuild goes into use; Cancel keeps the rebuild as a take, with
        // canon as it was.
        let layout = || harness(&["sql", "001", "SELECT file FROM artifact WHERE id='the diner: layout'", "--read-only"]).trim().to_string();
        let before = layout();
        let kept = rebuild_answered("layout", Some(false));
        assert!(kept.ok && kept.output.get("published").is_none(), "{:?}", kept.output);
        assert_eq!(layout(), before, "a cancelled rebuild changed canon");
        assert!(folder.join(kept.output["take"].as_str().unwrap()).is_file(), "the cancelled rebuild's take is gone");
        // On a yes it goes into use, and Skills outlines the composite made
        // from it; the composite's rebuild is the fix.
        assert!(rebuild_answered("layout", Some(true)).output.get("published").is_some());
        let second = rebuild("composite");
        assert!(second.ok, "{:?}", second.output);
        assert_eq!(second.output["published"]["fix"], true, "an outlined step's rebuild was not published as its fix: {:?}", second.output);
        assert_eq!(canon(), second.output["published"]["file"].as_str().unwrap());
        let log = std::fs::read_to_string(folder.join("pipeline/001/runs.jsonl")).unwrap();
        assert!(log.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|event| event["event"] == "publish" && event["fixes"] == again.output["published"]["file"]), "the rebuild does not fix the build before it: {log}");
        // A new iteration of the layout, made by hand, outlines the
        // composite; fixing the chain lists the builder apart and leaves its
        // outline, since running it again would make what it made before.
        let current = layout();
        std::fs::write(folder.join("prompts/resources/layout-edit.png"), b"\x89PNG\r\n\x1a\nedited").unwrap();
        let filed = String::from_utf8_lossy(&Command::new("python3").arg(Path::new(&scripts).join("request.py")).args(["resource", "prompts/resources/layout-edit.png", "--name", "layout-edit", "--iterates", &current]).current_dir(&folder).output().unwrap().stdout).lines().last().unwrap().trim().to_string();
        harness(&["publish", "001", "the diner: layout", "--file", &filed, "--from", "the diner: layout", "edited"]);
        let outlined = || -> Vec<String> {
            let touches: Value = serde_json::from_str(&harness(&["touches", "001", "--json"])).unwrap();
            touches["out_of_date"].as_array().unwrap().iter().filter_map(|entry| entry["artifact"].as_str().map(String::from)).collect()
        };
        assert!(outlined().contains(&String::from("the diner: composite")));
        let before = canon();
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let env = ScriptEnv { scripts: Some(PathBuf::from(&scripts)), ..ScriptEnv::default() };
        if let Begun::Answered(answer) = runner.begin(&folder, env, "c1", "t", FIX_CHAIN, &json!({ "pipeline": "001", "stand_in": true })) {
            panic!("answered at once: {:?}", answer.output);
        }
        let start = std::time::Instant::now();
        let answer = loop {
            if let Some(answer) = runner.poll().0.pop() {
                break answer;
            }
            assert!(runner.asking().is_none(), "the fix planned a builder");
            assert!(start.elapsed().as_secs() < 60, "the fix was never answered");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(answer.output["error"], "Made by a builder whose inputs aren't refilled, so not fixed here: the diner: composite.");
        assert_eq!(canon(), before, "a builder was published as a fix");
        assert!(outlined().contains(&String::from("the diner: composite")), "the builder's outline was cleared");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a rebuild by hand published over an asset in use when what
    /// uses it could not be read: it stays a take, says why, and nothing is
    /// published, since its scripts are never run.
    #[test]
    fn a_rebuild_whose_users_could_not_be_read_is_not_published() {
        let rebuild = Rebuild {
            scripts: PathBuf::from("/nowhere"),
            cwd: PathBuf::from("/nowhere"),
            vars: Vec::new(),
            pipeline: String::from("002"),
            step: FixStep { chain: String::from("the animatic"), step: String::from("animatic"), artifact: String::from("Last order: animatic"), hash: String::new(), collect: None, plan: None },
            take: String::from("prompts/resources/animatic-p002.mp4"),
            outlined: false,
            output: json!({ "exit": 0 }),
        };
        let TaskEnd::Answer(answer) = rebuild_end(String::from("c1"), String::new(), Err(String::from("touches failed")), rebuild) else { panic!("it asked, though what uses it was never read") };
        assert!(!answer.ok);
        assert_eq!(answer.output["error"], "What uses Last order: animatic could not be read, so its rebuild was kept as a take, not put in use.");
        assert_eq!(answer.output["take"], "prompts/resources/animatic-p002.mp4");
        assert!(answer.output.get("published").is_none());
    }

    /// Catches Skills' own command-line words reaching the user when the
    /// fix of the dependency chain is refused, in place of plain sentences.
    /// Runs when SPUMCAKE_SKILLS_SCRIPTS names the checkout's scripts.
    #[test]
    fn a_refused_fix_says_why_in_plain_words() {
        let Ok(scripts) = std::env::var("SPUMCAKE_SKILLS_SCRIPTS") else { return };
        let folder = std::env::temp_dir().join(format!("fix-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["library", "requests"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        assert!(Command::new("python3").arg(Path::new(&scripts).join("pipeline.py")).args(["new", "001"]).current_dir(&folder).status().unwrap().success());
        for (pipeline, said) in [("009", "This project has no pipeline 009."), ("001", FIX_NOTHING)] {
            let mut runner = Runner::default();
            runner.assume_prerequisites(&folder);
            let env = ScriptEnv { scripts: Some(PathBuf::from(&scripts)), ..ScriptEnv::default() };
            if let Begun::Answered(answer) = runner.begin(&folder, env, "c1", "t", FIX_CHAIN, &json!({ "pipeline": pipeline, "stand_in": true })) {
                panic!("answered at once: {:?}", answer.output);
            }
            let start = std::time::Instant::now();
            let answer = loop {
                if let Some(answer) = runner.poll().0.pop() {
                    break answer;
                }
                assert!(runner.asking().is_none(), "a fix of nothing asked a card");
                assert!(start.elapsed().as_secs() < 60, "the fix was never answered");
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            assert!(!answer.ok);
            assert_eq!(answer.output["error"], said, "pipeline {pipeline}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a tool the runner offers the assistant that the window never
    /// sends to it, as the fix of the dependency chain once was: it reached
    /// no plan card and failed with no words.
    #[test]
    fn every_tool_the_runner_offers_is_routed_to_it() {
        for tool in tools() {
            assert!(is_runner_tool(&tool.name), "{} is offered but never routed to the runner", tool.name);
        }
        assert_eq!(failed("c1", " ").output["error"], STOPPED_WITHOUT_WORDS, "a failure with no reason has no words");
    }

    /// Catches a command that spends passed as a plain one through a
    /// shell, and a plan with no hash run unbound.
    #[test]
    fn a_spend_through_a_shell_and_a_plan_with_no_hash_are_refused() {
        assert!(publishes(&argv(&["python3", "/s/scripts/pipeline.py", "publish", "002", "the diner: layout"])), "a publish ran as a command");
        assert!(publishes(&argv(&["sh", "-c", "python3 pipeline.py publish 002 x"])));
        assert!(!publishes(&argv(&["python3", "/s/scripts/pipeline.py", "touches", "002"])));
        assert!(spends(&argv(&["sh", "-c", "python3 /s/scripts/request.py run agent/spec.json"])));
        assert!(spends(&argv(&["bash", "-c", "cd x; python3 pipeline.py rerun 002"])));
        assert!(!spends(&argv(&["sh", "-c", "python3 /s/scripts/request.py run agent/spec.json --stand-in"])));
        assert!(bound(json!({ "prompt": "p" })).is_err());
        assert!(bound(json!({ "prompt": "p", "hash": "" })).is_err());
        assert_eq!(bound(json!([{ "hash": "h1" }, { "hash": "h2" }])).unwrap().1, "h1");
    }

    /// Catches what only Spumcake-Skills' own request.py shows: a request
    /// planned by its `plan`, approved, and run on its `--stand-in` with
    /// the plan's hash leaves its report and its output. Runs when
    /// SPUMCAKE_SKILLS_SCRIPTS names the checkout's scripts folder.
    #[test]
    fn the_real_request_py_runs_an_approved_plan() {
        let Ok(scripts) = std::env::var("SPUMCAKE_SKILLS_SCRIPTS") else { return };
        let folder = std::env::temp_dir().join(format!("runner-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["library", "requests", "agent"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        std::fs::write(
            folder.join("agent/spec.json"),
            r#"{"name": "check", "skill": "generate-keyframe", "endpoint": {"kind": "fal", "model": "stand-in"}, "prompt": "a check"}"#,
        )
        .unwrap();
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let env = ScriptEnv { scripts: Some(PathBuf::from(scripts)), ..ScriptEnv::default() };
        let begun = runner.begin(&folder, env, "c1", "t", SEND_REQUEST, &json!({ "spec": "agent/spec.json", "stand_in": true }));
        if let Begun::Answered(result) = &begun {
            panic!("answered at once: {:?}", result.output);
        }
        wait_until_asked(&mut runner);
        assert!(runner.answer(true).is_none());
        let start = std::time::Instant::now();
        let answer = loop {
            if let Some(answer) = runner.poll().0.pop() {
                break answer;
            }
            assert!(start.elapsed().as_secs() < 60, "request.py never ended");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(answer.ok, "{:?}", answer.output);
        let count = |sub: &str| std::fs::read_dir(folder.join(sub)).unwrap().count();
        assert_eq!((count("library"), count("requests")), (1, 1), "{:?}", answer.output);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a request paid for while Studio was started with
    /// `INPAINTER_STAND_IN=1`, its card planned as a stand-in with no real
    /// cost, and a request sent on the stand-in without it. Runs when
    /// SPUMCAKE_SKILLS_SCRIPTS names the checkout's scripts folder.
    #[test]
    fn started_on_the_stand_in_every_request_goes_to_it() {
        let Ok(scripts) = std::env::var("SPUMCAKE_SKILLS_SCRIPTS") else { return };
        let folder = std::env::temp_dir().join(format!("runner-stand-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["library", "requests", "agent"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        let harness = |script: &str, args: &[&str]| {
            let out = Command::new("python3").arg(Path::new(&scripts).join(script)).args(args).current_dir(&folder).output().unwrap();
            assert!(out.status.success(), "{script} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        harness("pipeline.py", &["new", "001"]);
        harness("pipeline.py", &["element", "001", "the diner", "--kind", "place"]);
        harness("pipeline.py", &["chain", "001", "the diner", "--order", "01"]);
        harness("pipeline.py", &["step", "001", "the diner", "keyframe", "--order", "1", "--skill", "generate-keyframe", "--endpoint", r#"{"kind": "fal", "model": "stand-in"}"#, "--template", "The diner.", "--artifact", "the diner: keyframe"]);
        std::fs::write(folder.join("agent/spec.json"), r#"{"name": "check", "skill": "generate-keyframe", "endpoint": {"kind": "fal", "model": "stand-in"}, "prompt": "a check"}"#).unwrap();
        let env = || ScriptEnv { scripts: Some(PathBuf::from(&scripts)), ..ScriptEnv::default() };
        let asks = [(SEND_REQUEST, json!({ "spec": "agent/spec.json" })), (RERUN_STEP, json!({ "pipeline": "001", "chain": "the diner", "step": "keyframe" }))];
        // Asked as plain requests: each card planned as one, each run on
        // the stand-in only when Studio was started on it.
        for always in [false, true] {
            for (tool, input) in &asks {
                let mut runner = Runner::with_stand_in(always);
                runner.assume_prerequisites(&folder);
                if let Begun::Answered(result) = runner.begin(&folder, env(), "c1", "t", tool, input) {
                    panic!("{tool} answered at once: {:?}", result.output);
                }
                wait_until_asked(&mut runner);
                let Some(Asking::Plans { plans, runs, stand_in, .. }) = runner.asking() else { panic!("{tool} asked no plan card") };
                assert!(!*stand_in, "{tool}: the card was shown as a stand-in's");
                let (title, _) = crate::plan_card::title_of(runner.asking().unwrap());
                assert!(!title.contains("a stand-in answers"), "{tool}: the card hid its cost: {title}");
                assert!(plans.iter().all(|plan| plan.get("endpoint").is_some_and(|endpoint| !endpoint.is_null())), "{tool}: the card was planned as a stand-in: {plans:?}");
                assert!(runs.iter().all(|run| run.iter().any(|word| word == "--stand-in") == always), "{tool}: --stand-in was {} the run: {runs:?}", if always { "left out of" } else { "added to" });
                if !always {
                    assert!(runner.answer(false).is_some());
                    continue;
                }
                // Approved, the step's real scripts take the real plan's hash
                // on the stand-in.
                assert!(runner.answer(true).is_none());
                let start = std::time::Instant::now();
                let answer = loop {
                    if let Some(answer) = runner.poll().0.pop() {
                        break answer;
                    }
                    assert!(start.elapsed().as_secs() < 60, "{tool} never ended");
                    std::thread::sleep(std::time::Duration::from_millis(50));
                };
                assert!(answer.ok, "{tool}: {:?}", answer.output);
            }
        }
        let log = std::fs::read_to_string(folder.join("pipeline/001/runs.jsonl")).unwrap_or_default();
        assert!(log.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|event| event["step"] == "keyframe" && event["stand_in"] == true), "the step did not run on the stand-in: {log}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a search run before the user's yes or with no key, the key
    /// left in what is asked, a cancelled card taken for a failure, and a
    /// download kept outside Studio's own folder or over a file waiting.
    #[test]
    fn research_waits_for_the_users_yes() {
        let folder = std::env::temp_dir().join(format!("runner-research-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut runner = Runner::default();
        let input = json!({ "searches": [{ "query": "1939 diner counter", "images": true }, { "query": "1939 diner menu" }], "why": "The diner's references." });
        let refused = runner.begin(&folder, ScriptEnv::default(), "c1", "t", WEB_SEARCH, &input);
        assert!(matches!(refused, Begun::Answered(result) if !result.ok), "a search ran with no key");
        let env = ScriptEnv { search_key: Some(String::from("stand-in-key")), ..ScriptEnv::default() };
        assert!(matches!(runner.begin(&folder, env, "c2", "t", WEB_SEARCH, &input), Begun::Waiting));
        let asking = runner.asking().expect("nothing was asked");
        let Asking::Searches { searches, .. } = asking else { panic!("{asking:?}") };
        assert_eq!(searches.len(), 2);
        assert!(!format!("{asking:?}").contains("stand-in-key"), "the key is in what is asked");
        assert!(runner.tasks.is_empty(), "a search ran before the yes");
        let declined = runner.answer(false).unwrap();
        assert!(!declined.ok && declined.output["declined"] == true);
        assert!(runner.search_key.is_none() && runner.tasks.is_empty());
        assert_eq!(searches_cost(2), "about $0.010");
        let staged = staged_name(&folder, "https://example.org/files/Diner%20Counter.jpg?size=large");
        assert!(staged.starts_with(&format!("{}/{STAGED}/", protocol::PROJECT_DIR)) && staged.ends_with(".jpg"), "{staged}");
        std::fs::create_dir_all(folder.join(&staged).parent().unwrap()).unwrap();
        std::fs::write(folder.join(&staged), b"x").unwrap();
        assert_ne!(staged_name(&folder, "https://example.org/files/Diner%20Counter.jpg"), staged, "a download would overwrite one waiting");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches research filed into sources/ without where it came from, or
    /// with an address other than the one it was downloaded from, and a
    /// page read on this computer or its network.
    #[test]
    fn research_is_filed_only_with_where_it_came_from() {
        let folder = std::env::temp_dir().join(format!("runner-sources-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let staged = folder.join(protocol::PROJECT_DIR).join(STAGED);
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("counter.jpg"), b"x").unwrap();
        std::fs::write(provenance_of(&staged.join("counter.jpg")), json!({ "address": "https://example.org/counter.jpg", "page": "https://example.org/page", "licence": "CC BY 4.0" }).to_string()).unwrap();
        let output = format!("{}/{STAGED}/counter.jpg", protocol::PROJECT_DIR);
        let check = |sources: Value| {
            let spec = folder.join("spec.json");
            std::fs::write(&spec, json!({ "endpoint": { "kind": "research" }, "outputs": [output], "sources": sources }).to_string()).unwrap();
            sources_match(&folder, &spec)
        };
        assert!(check(json!([])).is_err(), "a file with no source was filed");
        assert!(check(json!([{ "file": "counter.jpg", "address": "https://example.org/counter.jpg" }])).is_err(), "a source with no use was filed");
        assert!(check(json!([{ "file": "counter.jpg", "address": "https://example.org/other.jpg", "use": "CC BY 4.0" }])).is_err(), "a source with another address was filed");
        assert!(check(json!([{ "file": "counter.jpg", "address": "https://example.org/counter.jpg", "page": "https://example.org/page", "use": "Public domain" }])).is_err(), "a use other than the licence approved was filed");
        assert!(check(json!([{ "file": "counter.jpg", "address": "https://example.org/counter.jpg", "page": "https://example.org/page", "use": "CC BY 4.0" }])).is_ok());
        std::fs::write(staged.join("unrecorded.jpg"), b"x").unwrap();
        let spec = folder.join("spec.json");
        std::fs::write(&spec, json!({ "endpoint": { "kind": "research" }, "outputs": [format!("{}/{STAGED}/unrecorded.jpg", protocol::PROJECT_DIR)], "sources": [{ "file": "unrecorded.jpg", "address": "https://example.org/x.jpg", "use": "CC0" }] }).to_string()).unwrap();
        assert!(sources_match(&folder, &spec).is_err(), "a waiting file with no record of its download was filed");
        for local in ["http://localhost:8080/", "http://127.0.0.1/x", "https://192.168.1.4/", "http://[::1]/", "http://10.0.0.2", "http://router/", "http://printer.local/"] {
            assert!(is_local(local), "{local}");
        }
        for public in ["https://example.org/page", "https://en.wikipedia.org/wiki/Diner", "http://93.184.216.34/"] {
            assert!(!is_local(public), "{public}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a script step, such as a builder, left running after Stop:
    /// it sends nothing to a model, so it is ended as any command is.
    #[test]
    fn stop_ends_a_script_step() {
        let folder = std::env::temp_dir().join(format!("runner-script-step-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("scripts")).unwrap();
        std::fs::write(
            folder.join("scripts/pipeline.py"),
            "import json, sys, time\ndef plan():\n    print(json.dumps({'script': 'build.py', 'requests': 1, 'hash': 'h1'}))\nif '--plan' in sys.argv:\n    plan()\nelif '--expect' in sys.argv:\n    time.sleep(30)\n",
        )
        .unwrap();
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let env = ScriptEnv { scripts: Some(folder.join("scripts")), ..ScriptEnv::default() };
        if let Begun::Answered(result) = runner.begin(&folder, env, "c1", "t", RERUN_STEP, &json!({ "pipeline": "001" })) {
            panic!("answered at once: {:?}", result.output);
        }
        wait_until_asked(&mut runner);
        assert!(runner.answer(true).is_none());
        let stopped = runner.stop();
        assert_eq!(stopped.len(), 1);
        assert!(runner.jobs.is_empty() && runner.detached.is_empty(), "a script step was left running after Stop");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a fix of the dependency chain drifting from Skills' own
    /// scripts: a step out of date left off its one card, or one put there
    /// that was not; a reference an earlier fix replaces left unmarked;
    /// the steps run out of chain order, or a later one refused once the
    /// earlier fix changed its reference; and a fix not published as its
    /// artifact's next version, so the chain is still out of date after.
    #[test]
    fn the_dependency_chain_is_fixed_on_one_card_with_the_real_scripts() {
        let Ok(scripts) = std::env::var("SPUMCAKE_SKILLS_SCRIPTS") else { return };
        let scripts = PathBuf::from(scripts);
        let folder = std::env::temp_dir().join(format!("runner-fix-chain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["library", "requests"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        let harness = |script: &str, args: &[&str]| -> String {
            let out = Command::new("python3").arg(scripts.join(script)).args(args).current_dir(&folder).output().unwrap();
            assert!(out.status.success(), "{script} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        harness("pipeline.py", &["new", "001"]);
        harness("pipeline.py", &["element", "001", "the diner", "--kind", "place"]);
        harness("pipeline.py", &["chain", "001", "the diner", "--order", "01"]);
        let endpoint = r#"{"kind": "fal", "model": "stand-in"}"#;
        harness("pipeline.py", &["step", "001", "the diner", "sheet", "--order", "1", "--skill", "generate-model-sheet", "--endpoint", endpoint, "--template", "A sheet.", "--artifact", "the diner: sheet"]);
        harness("pipeline.py", &["step", "001", "the diner", "keyframe", "--order", "2", "--skill", "generate-keyframe", "--endpoint", endpoint, "--template", "The diner.", "--refs", r#"[{"artifact": "the diner: sheet", "role": "image 1"}]"#, "--artifact", "the diner: keyframe"]);
        harness("pipeline.py", &["step", "001", "the diner", "shot", "--order", "3", "--skill", "create-final-animation", "--endpoint", endpoint, "--template", "The shot.", "--refs", r#"[{"artifact": "the diner: keyframe", "role": "image 1"}]"#, "--artifact", "the diner: shot"]);
        // A step early in the chain made from a later one's artifact.
        harness("pipeline.py", &["step", "001", "the diner", "poster", "--order", "2", "--skill", "generate-keyframe", "--endpoint", endpoint, "--template", "The poster.", "--refs", r#"[{"artifact": "the diner: shot", "role": "image 1"}]"#, "--artifact", "the diner: poster"]);
        // And one made from what no step makes, which a fix cannot make whole.
        harness("pipeline.py", &["step", "001", "the diner", "card", "--order", "5", "--skill", "generate-keyframe", "--endpoint", endpoint, "--template", "The card.", "--refs", r#"[{"artifact": "the diner: mix", "role": "image 1"}]"#, "--artifact", "the diner: card"]);
        // Each step made and published as the method does by hand.
        let make = |step: &str, artifact: &str, from: Option<&str>| {
            let made: Value = serde_json::from_str(harness("pipeline.py", &["rerun", "001", "--step", "the diner", step, "--stand-in", "--json"]).lines().last().unwrap()).unwrap();
            let take = made["files"][0].as_str().unwrap().to_string();
            let request = Path::new(made["report"].as_str().unwrap()).file_stem().unwrap().to_string_lossy().to_string();
            let mut args = vec!["publish", "001", artifact, "--file", take.as_str(), "--chain", "the diner", "--request", request.as_str()];
            if let Some(from) = from {
                args.extend(["--from", from, "image 1"]);
            }
            harness("pipeline.py", &args);
            take
        };
        make("sheet", "the diner: sheet", None);
        make("keyframe", "the diner: keyframe", Some("the diner: sheet"));
        let shot = make("shot", "the diner: shot", Some("the diner: keyframe"));
        make("poster", "the diner: poster", Some("the diner: shot"));
        // A mix filed by hand from the shot: made by no step.
        std::fs::create_dir_all(folder.join("agent")).unwrap();
        std::fs::write(folder.join("agent/mix.png"), b"mix").unwrap();
        let mix = harness("request.py", &["resource", "agent/mix.png", "--name", "mix", "--from", &shot]).lines().last().unwrap().trim().to_string();
        harness("pipeline.py", &["publish", "001", "the diner: mix", "--file", &mix, "--chain", "the diner", "--from", "the diner: shot", "input"]);
        make("card", "the diner: card", Some("the diner: mix"));
        // The sheet made again, so what was made from it is out of date.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        make("sheet", "the diner: sheet", None);
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let env = ScriptEnv { scripts: Some(scripts.clone()), ..ScriptEnv::default() };
        if let Begun::Answered(result) = runner.begin(&folder, env, "c1", "t", FIX_CHAIN, &json!({ "pipeline": "001", "stand_in": true })) {
            panic!("answered at once: {:?}", result.output);
        }
        wait_until_asked(&mut runner);
        let Some(Asking::Plans { plans, fix: Some(fix), .. }) = runner.asking() else { panic!("the fix showed no card") };
        let steps: Vec<&str> = fix.steps.iter().map(|step| step.step.as_str()).collect();
        assert_eq!(steps, ["keyframe", "shot", "poster"], "the card did not hold exactly what is out of date, each after what it is made from");
        assert_eq!(fix.left().not_fixed, ["the diner: mix"], "what no step makes was dropped without a word");
        assert_eq!(fix.left().waiting, ["the diner: card"], "a step made from what no step makes was planned and would be paid for");
        assert_eq!(plans[1]["references"][0][FIXED_BY], "the diner: keyframe", "the shot's reference to the keyframe's fix was not marked");
        assert!(runner.answer(true).is_none());
        let start = std::time::Instant::now();
        let answer = loop {
            if let Some(answer) = runner.poll().0.pop() {
                break answer;
            }
            assert!(start.elapsed().as_secs() < 120, "the fix never ended");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(answer.ok, "the fix stopped: {:?}", answer.output);
        let touches: Value = serde_json::from_str(&harness("pipeline.py", &["touches", "001", "--json"])).unwrap();
        let left: Vec<&str> = touches["out_of_date"].as_array().unwrap().iter().filter_map(|entry| entry["artifact"].as_str()).collect();
        assert_eq!(left, ["the diner: card", "the diner: mix"], "the chain is still out of date after its fix, past what no step makes");
        let log = std::fs::read_to_string(folder.join("pipeline/001/runs.jsonl")).unwrap();
        assert_eq!(log.lines().filter(|line| line.contains("\"fixes\"")).count(), 3, "the fixes were not published as fixes");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a chain that cannot move between Studio and a plain agentic
    /// harness: Studio reruns a step, the harness changes a fact and reruns
    /// with Skills' scripts alone, and Studio, with its own folder gone,
    /// reruns again from the fact as it now stands. Every file has its
    /// report, and `request.py check` passes. Runs when
    /// SPUMCAKE_SKILLS_SCRIPTS names the checkout's scripts folder.
    #[test]
    fn a_chain_moves_between_studio_and_a_plain_harness() {
        let Ok(scripts) = std::env::var("SPUMCAKE_SKILLS_SCRIPTS") else { return };
        let scripts = PathBuf::from(scripts);
        let folder = std::env::temp_dir().join(format!("runner-round-trip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["library", "requests"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        // The harness: Skills' scripts, run as any agent runs them.
        let harness = |script: &str, args: &[&str]| -> String {
            let out = Command::new("python3").arg(scripts.join(script)).args(args).current_dir(&folder).output().unwrap();
            assert!(out.status.success(), "{script} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        harness("pipeline.py", &["new", "001"]);
        harness("pipeline.py", &["element", "001", "the diner", "--kind", "place"]);
        harness("pipeline.py", &["chain", "001", "the line", "--order", "01"]);
        harness("pipeline.py", &["step", "001", "the line", "keyframe", "--order", "1", "--skill", "generate-keyframe", "--endpoint", r#"{"kind": "fal", "model": "stand-in"}"#, "--template", "The diner at {{the diner: time}}."]);
        harness("pipeline.py", &["fact", "001", "the diner: time", "dusk", "--artifact", "the diner: brief"]);
        harness("pipeline.py", &["step", "001", "the line", "keyframe", "--artifact", "the line: keyframe"]);
        let studio = |runner: &mut Runner| -> ToolResult {
            let env = ScriptEnv { scripts: Some(scripts.clone()), ..ScriptEnv::default() };
            let input = json!({ "pipeline": "001", "fact": "the diner: time", "stand_in": true });
            if let Begun::Answered(result) = runner.begin(&folder, env, "c1", "t", RERUN_STEP, &input) {
                panic!("answered at once: {:?}", result.output);
            }
            wait_until_asked(runner);
            assert!(runner.answer(true).is_none());
            let start = std::time::Instant::now();
            loop {
                if let Some(answer) = runner.poll().0.pop() {
                    break answer;
                }
                assert!(start.elapsed().as_secs() < 60, "pipeline.py rerun never ended");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let first = studio(&mut runner);
        assert!(first.ok, "{:?}", first.output);
        std::fs::create_dir_all(folder.join(protocol::PROJECT_DIR)).unwrap();
        std::fs::write(folder.join(protocol::PROJECT_DIR).join("project.json"), "{}").unwrap();
        // The harness changes the fact and reruns, with no Studio at all.
        harness("pipeline.py", &["fact", "001", "the diner: time", "night", "--artifact", "the diner: brief"]);
        let plan: Value = serde_json::from_str(&harness("pipeline.py", &["rerun", "001", "--fact", "the diner: time", "--stand-in", "--plan", "--json"])).unwrap();
        harness("pipeline.py", &["rerun", "001", "--fact", "the diner: time", "--stand-in", "--expect", plan["hash"].as_str().unwrap()]);
        // Back in Studio, with nothing of Studio's own left: the step's cell
        // makes its spec from canon as it now stands, as Render again does,
        // and sends it through the plan card on the stand-in.
        std::fs::remove_dir_all(folder.join(protocol::PROJECT_DIR)).unwrap();
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let cell: protocol::Cell = serde_json::from_value(json!({ "id": "c1", "kind": "image", "input": [], "state": "idle", "step": { "chain": "the line", "step": "keyframe" } })).unwrap();
        let at = protocol::ItemRef { path: String::from("work/Keyframes.ipx"), item: Some(String::from("c1")) };
        let mut page = crate::prompt_page::PromptPage::default();
        let spec = page.spec(&folder, &scripts, &[], &Settings::default(), &cell, &at).unwrap();
        let filled: Value = serde_json::from_str(&harness("pipeline.py", &["fill", "001", "the line", "keyframe"])).unwrap();
        assert_eq!(spec["prompt"], filled["prompt"], "Studio's spec is not the one pipeline.py fills");
        let file = crate::prompt_page::write_spec(&folder, "c1", &spec).unwrap();
        let env = ScriptEnv { scripts: Some(scripts.clone()), ..ScriptEnv::default() };
        if let Begun::Answered(result) = runner.begin(&folder, env, "cell:c1", "", SEND_REQUEST, &json!({ "spec": file, "stand_in": true })) {
            panic!("answered at once: {:?}", result.output);
        }
        wait_until_asked(&mut runner);
        assert!(runner.answer(true).is_none());
        let start = std::time::Instant::now();
        let last = loop {
            if let Some(answer) = runner.poll().0.pop() {
                break answer;
            }
            assert!(start.elapsed().as_secs() < 60, "request.py never ended");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(last.ok, "{:?}", last.output);
        let files: Vec<String> = std::fs::read_dir(folder.join("library")).unwrap().flatten().map(|entry| format!("library/{}", entry.file_name().to_string_lossy())).collect();
        assert_eq!(files.len(), 3, "{files:?}");
        for file in &files {
            harness("request.py", &["show", file]);
        }
        harness("request.py", &["check"]);
        let prompts: Vec<String> = std::fs::read_dir(folder.join("prompts")).unwrap().flatten().map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default()).collect();
        assert_eq!(prompts.iter().filter(|prompt| prompt.contains("at night")).count(), 2, "Studio's last rerun did not read the fact the harness set: {prompts:?}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a request whose plan is not asked for, or asked for with
    /// a run that does not carry the plan's hash.
    #[test]
    fn a_request_is_asked_with_its_plan() {
        let folder = std::env::temp_dir().join(format!("runner-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("scripts")).unwrap();
        // As Skills' own does, it plans offline, and runs only with --expect.
        std::fs::write(
            folder.join("scripts/request.py"),
            "import json, sys\ndef plan():\n    print(json.dumps({'prompt': 'p', 'requests': 1, 'hash': 'h1'}))\nif sys.argv[1] == 'plan':\n    plan()\nelif '--expect' not in sys.argv:\n    sys.exit('refused')\n",
        )
        .unwrap();
        std::fs::write(folder.join("spec.json"), "{}").unwrap();
        let mut runner = Runner::default();
        runner.assume_prerequisites(&folder);
        let env = ScriptEnv { scripts: Some(folder.join("scripts")), ..ScriptEnv::default() };
        let begun = runner.begin(&folder, env, "c1", "t", SEND_REQUEST, &json!({ "spec": "spec.json" }));
        if let Begun::Answered(result) = &begun {
            panic!("answered at once: {:?}", result.output);
        }
        wait_until_asked(&mut runner);
        match runner.asking() {
            Some(Asking::Plans { plans, runs, .. }) => {
                assert_eq!(plans[0]["hash"], "h1");
                assert!(runs[0].ends_with(&[String::from("--expect"), String::from("h1")]), "{runs:?}");
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Catches a command that runs before the user's yes, or a spending
    /// command passed as a plain one; and catches output lost or a stopped
    /// command left running.
    #[test]
    fn a_command_runs_only_on_the_persons_yes() {
        let folder = std::env::temp_dir().join(format!("runner-yes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut runner = Runner::default();
        runner.checked = Some((folder.clone(), Vec::new()));
        let env = ScriptEnv::default();
        let input = json!({ "command": ["sh", "-c", "echo made > made.txt; echo done"], "why": "A check." });
        assert!(matches!(runner.begin(&folder, env.clone(), "c1", "t", RUN_COMMAND, &input), Begun::Waiting));
        assert!(!folder.join("made.txt").exists(), "it ran before the yes");
        let refused = runner.answer(false).unwrap();
        assert!(!refused.ok && !folder.join("made.txt").exists());
        assert!(matches!(runner.begin(&folder, env.clone(), "c2", "t", RUN_COMMAND, &input), Begun::Waiting));
        wait_until_asked(&mut runner);
        assert!(runner.answer(true).is_none());
        let start = std::time::Instant::now();
        let answer = loop {
            let (mut answers, _) = runner.poll();
            if let Some(answer) = answers.pop() {
                break answer;
            }
            assert!(start.elapsed().as_secs() < 10, "the command never ended");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(answer.ok && answer.output["output"].as_str().unwrap().contains("done"));
        assert!(folder.join("made.txt").exists());
        let spending = json!({ "command": ["python3", "/s/scripts/request.py", "run", "spec.json"], "why": "Spend." });
        assert!(matches!(runner.begin(&folder, env.clone(), "c3", "t", RUN_COMMAND, &spending), Begun::Answered(result) if !result.ok));
        let slow = json!({ "command": ["sleep", "30"], "why": "Wait." });
        assert!(matches!(runner.begin(&folder, env, "c4", "t", RUN_COMMAND, &slow), Begun::Waiting));
        runner.answer(true);
        let stopped = runner.stop();
        assert!(stopped.len() == 1 && !stopped[0].ok);
        assert!(runner.jobs.is_empty() && runner.detached.is_empty(), "a command not yet submitted was left running");
        let _ = std::fs::remove_dir_all(&folder);
    }
}




