//! The assistant's "Recipes" tool group: it lists the project's chains,
//! opens one as its recipe, reads a recipe's cells with what each step makes
//! and what Skills says is out of date or unverified, adds a cell, edits a
//! Markdown block or a draft's prompt, and ignores an outlined asset. Each
//! call takes the path the same hand action takes, so a chain's recipe
//! records it as a step or refuses it, as by hand. A call that waits on the
//! host is answered when the host's answer comes.

use super::{CellPart, IMAGE_KIND, MARKDOWN_KIND, Session, slug, step_word};
use protocol::{AppMessage, HostMessage, Tool, ToolGroup, ToolResult};
use serde_json::{Value, json};

/// What a tool call waits for before it is answered.
#[derive(Debug)]
pub(super) enum Await {
    /// The chain's steps, shown as its recipe.
    Chain(String),
    /// `touches_read` for the recipe on `tab`, by the read's id.
    Touches { id: String, tab: String },
    /// A new step's `step_edited`, by the step's id.
    Step(String),
    /// A block's `iteration_saved`, by its tab and its file.
    Saved { tab: String, path: String },
    /// A new block's first words, filed with this `file_resource` id, then
    /// put in use.
    Filing(String),
    /// `take_used` for the file put in use.
    Used { tab: String, path: String },
    /// `take_ignored` for the file kept.
    Ignored { tab: String, path: String },
}

pub(super) fn tool_groups() -> Vec<ToolGroup> {
    let object = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false });
    let cell = json!({ "type": "string", "description": "The cell's id, as read_recipe gives it." });
    vec![ToolGroup {
        id: "recipe".into(),
        name: "Recipes".into(),
        description: "Open a chain of the project's pipeline as its recipe, read its cells with what each step makes and what is out of date or unverified, add a cell, edit a Markdown block, and ignore an asset that is out of date.".into(),
        instructions: "A recipe is a list of cells. In a project, each chain of the living pipeline opens as a recipe: each cell is one place in the chain, and its steps are the cell's assets in use, each making one canon artifact, \"<element>: <role>\", held in a file. A written step, such as a beat sheet or a style guide, is a Markdown block whose text is its artifact's file. Call list_chains, then open_chain, then read_recipe on the tab open_chain gives, before changing anything. In a chain's recipe every change is recorded in the pipeline or refused: a new cell is a new step at the chain's end, and an edited block is filed as its step's next version, which outlines what was made from it. Cells keep their places there: they are never moved or deleted. An outlined cell is out of date because something it was made from changed; Ignore keeps it as it is, or fix the dependency chain with the project's tools. Takes not in use are in the project's reports. The brief opens as a recipe too, each page of brief/ a block whose edit is written back to its page; pages are added only by project-brief.".into(),
        tools: vec![
            Tool {
                name: "list_chains".into(),
                description: "List the chains of the project's living pipeline, in order, each with its name and title. Each opens as a recipe.".into(),
                input: object(json!({}), &[]),
                implements: Vec::new(),
            },
            Tool {
                name: "open_chain".into(),
                description: "Open a chain as its recipe, in its own tab, or show it when it is open, as Open chain does. Returns the tab and how many cells it has.".into(),
                input: object(json!({ "chain": { "type": "string", "description": "The chain's name, as list_chains gives it." } }), &["chain"]),
                implements: Vec::new(),
            },
            Tool {
                name: "open_brief".into(),
                description: "Open the project's brief as a recipe, each page of brief/ a Markdown block, or show it when it is open, as Open brief does. Returns the tab and its pages.".into(),
                input: object(json!({}), &[]),
                implements: Vec::new(),
            },
            Tool {
                name: "read_recipe".into(),
                description: "Read the recipe's cells in order: each cell's id and kind; in a chain's recipe, each of its steps with the artifact it makes, its file, how it runs, and Skills' words for why it is out of date or unverified; in any other recipe, each cell's prompt and what it made.".into(),
                input: object(json!({}), &[]),
                implements: Vec::new(),
            },
            Tool {
                name: "add_cell".into(),
                description: "Add a cell at the recipe's end, as the + does. In a chain's recipe it is a new step at the chain's end: a markdown cell is a written step whose text is its first file, and any other kind runs its prompt where a new cell of its kind runs. Returns the cell, or the step and its place.".into(),
                input: object(
                    json!({
                        "kind": { "type": "string", "enum": [MARKDOWN_KIND, "text", IMAGE_KIND, "video", "sound"], "description": "markdown for written text; text, image, video, or sound for a prompt that runs." },
                        "text": { "type": "string", "description": "The block's Markdown, or the prompt." },
                        "name": { "type": "string", "description": "In a chain's recipe, the step's name, such as \"beat sheet\". Leave out for an untitled one." },
                    }),
                    &["kind", "text"],
                ),
                implements: Vec::new(),
            },
            Tool {
                name: "edit_cell".into(),
                description: "Replace the text of a Markdown block, or of a draft cell's prompt, as editing it by hand does. A chain's block is filed as its step's next version, quietly, and what was made from it is outlined. A step's prompt is not changed here.".into(),
                input: object(json!({ "cell": cell, "text": { "type": "string", "description": "The whole new text." } }), &["cell", "text"]),
                implements: Vec::new(),
            },
            Tool {
                name: "ignore".into(),
                description: "Ignore an asset in use that is out of date, as Ignore on its menu does: it is kept as it is, and its outline clears.".into(),
                input: object(
                    json!({
                        "cell": cell,
                        "artifact": { "type": "string", "description": "The artifact to ignore, as read_recipe gives it. Leave out when the cell has one step." },
                    }),
                    &["cell"],
                ),
                implements: Vec::new(),
            },
        ],
    }]
}

fn answer(call: String, outcome: Result<Value, String>) -> AppMessage {
    let (ok, output) = match outcome {
        Ok(output) => (true, output),
        Err(error) => (false, json!({ "error": error })),
    };
    AppMessage::ToolResult(ToolResult { call, ok, output, images: Vec::new() })
}

impl Session {
    /// One tool on the recipe on `tab`: answered now, or once the host
    /// answers what it asked.
    pub(super) fn invoke(&mut self, call: String, tab: &str, tool: &str, input: &Value) -> Vec<AppMessage> {
        let mut out = Vec::new();
        let name = protocol::split_tool_key(tool).map_or(tool, |(_, _, name)| name);
        let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_string);
        let outcome = match name {
            "list_chains" => Some(Ok(json!({ "chains": self.chains.iter().map(|chain| json!({ "name": chain.name, "title": chain.title })).collect::<Vec<_>>() }))),
            "open_chain" => match text("chain") {
                Some(chain) if self.chains.iter().any(|known| known.name == chain) => {
                    self.read_canon(protocol::canon::chain_steps(&chain), super::Asked::Steps(chain.clone(), false), &mut out);
                    self.waiting.push((call.clone(), Await::Chain(chain)));
                    None
                }
                Some(chain) => Some(Err(format!("{chain} is not a chain of the project's pipeline; list_chains gives them."))),
                None => Some(Err(String::from("Name the chain."))),
            },
            "open_brief" => Some(match self.open_brief(&mut out) {
                Some(index) => {
                    let recipe = &self.recipes[index];
                    Ok(json!({ "tab": recipe.id, "pages": recipe.cells.iter().map(|cell| cell.id.clone()).collect::<Vec<_>>() }))
                }
                None => Err(String::from("No project is open.")),
            }),
            "read_recipe" => self.read_recipe(&call, tab, &mut out),
            "add_cell" => self.add_by_call(&call, tab, input, &mut out),
            "edit_cell" => match (text("cell"), text("text")) {
                (Some(cell), Some(words)) => self.edit_by_call(&call, tab, &cell, words, &mut out),
                _ => Some(Err(String::from("Name the cell and give its text."))),
            },
            "ignore" => match text("cell") {
                Some(cell) => self.ignore_by_call(&call, tab, &cell, text("artifact"), &mut out),
                None => Some(Err(String::from("Name the cell."))),
            },
            _ => Some(Err(format!("Recipe Creation has no tool {name}."))),
        };
        if let Some(outcome) = outcome {
            out.push(answer(call, outcome));
        }
        out
    }

    /// The recipe's cells as the model reads them; a chain's wait for
    /// Skills' `touches`.
    fn read_recipe(&mut self, call: &str, tab: &str, out: &mut Vec<AppMessage>) -> Option<Result<Value, String>> {
        let Some(recipe) = self.recipes.iter().find(|recipe| recipe.id == tab) else {
            return Some(Err(format!("There is no recipe in tab {tab}.")));
        };
        if recipe.chain.is_none() {
            let cells: Vec<Value> = recipe
                .cells
                .iter()
                .map(|cell| {
                    let made: Vec<&str> = cell.output.iter().filter_map(|part| match part {
                        CellPart::Path { path, .. } => Some(path.as_str()),
                        _ => None,
                    }).collect();
                    json!({ "cell": cell.id, "kind": cell.kind, "prompt": cell.prompt(), "made": made })
                })
                .collect();
            return Some(Ok(json!({ "recipe": recipe.label, "cells": cells })));
        }
        let id = format!("touches-{}", self.next_read);
        self.next_read += 1;
        out.push(AppMessage::ReadTouches { id: id.clone(), artifact: None });
        self.waiting.push((call.to_string(), Await::Touches { id, tab: tab.to_string() }));
        None
    }

    /// A chain's recipe read with what Skills' `touches --json` says.
    fn chain_cells(&self, tab: &str, touches: &protocol::canon::Touches) -> Result<Value, String> {
        let recipe = self.recipes.iter().find(|recipe| recipe.id == tab).ok_or_else(|| format!("There is no recipe in tab {tab}."))?;
        let cells: Vec<Value> = recipe
            .cells
            .iter()
            .map(|cell| {
                let place = cell.step.as_ref().and_then(|step| recipe.steps.iter().find(|known| known.name == step.step)).map(|step| step.order);
                let steps: Vec<Value> = recipe
                    .steps
                    .iter()
                    .filter(|step| Some(step.order) == place)
                    .map(|step| {
                        let mut found = json!({ "step": step.name, "artifact": step.artifact, "file": step.file, "runs": step.endpoint, "skill": step.skill });
                        if let Some(why) = touches.out_of_date.get(&step.artifact) {
                            found["out_of_date"] = json!(why);
                        }
                        if let Some(why) = touches.unverified.get(&step.artifact) {
                            found["unverified"] = json!(why);
                        }
                        found
                    })
                    .collect();
                json!({ "cell": cell.id, "kind": cell.kind, "steps": steps })
            })
            .collect();
        Ok(json!({ "recipe": recipe.label, "chain": recipe.chain, "cells": cells }))
    }

    /// A cell added at the end, as the + does; in a chain, brought as a new
    /// step, a block's words as its first file.
    fn add_by_call(&mut self, call: &str, tab: &str, input: &Value, out: &mut Vec<AppMessage>) -> Option<Result<Value, String>> {
        let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_string);
        let (Some(kind), Some(words)) = (text("kind"), text("text")) else {
            return Some(Err(String::from("Give the cell's kind and its text.")));
        };
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) else {
            return Some(Err(format!("There is no recipe in tab {tab}.")));
        };
        let mut cell = self.empty_cell();
        cell.kind = kind.clone();
        if !self.in_chain(index) {
            cell.input = vec![CellPart::Text { text: words }];
            let recipe = &mut self.recipes[index];
            recipe.snapshot();
            recipe.selected = Some(cell.id.clone());
            recipe.cells.push(cell.clone());
            recipe.touched();
            self.emit_tab(tab, out);
            return Some(Ok(json!({ "cell": cell.id, "place": self.recipes[index].cells.len() })));
        }
        let word = text("name").filter(|name| !name.trim().is_empty()).unwrap_or_else(|| format!("Untitled {}", step_word(&kind)));
        let Some(step) = self.new_step(index, &word) else {
            return Some(Err(String::from("The project's film could not be read, so the step can't be named.")));
        };
        if kind == MARKDOWN_KIND {
            // The block's words are what the cell made, filed and put in use
            // once its step is recorded, as a brought cell's take is.
            let Some(folder) = self.project.clone() else { return Some(Err(String::from("No project is open."))) };
            let file = format!("work/{}.md", slug(&step.name));
            if let Err(error) = std::fs::create_dir_all(folder.join("work")).and_then(|()| std::fs::write(folder.join(&file), &words)) {
                return Some(Err(format!("The block could not be written: {error}")));
            }
            cell.output = vec![CellPart::Path { path: file, media_type: String::from("text/markdown"), role: None, field: None }];
        } else {
            cell.input = vec![CellPart::Text { text: words }];
        }
        let id = self.bring_step(step, cell, out);
        self.waiting.push((call.to_string(), Await::Step(id)));
        None
    }

    /// A block's or a draft's text replaced, as by hand.
    fn edit_by_call(&mut self, call: &str, tab: &str, cell: &str, words: String, out: &mut Vec<AppMessage>) -> Option<Result<Value, String>> {
        let Some(index) = self.recipes.iter().position(|recipe| recipe.id == tab) else {
            return Some(Err(format!("There is no recipe in tab {tab}.")));
        };
        let Some(found) = self.recipes[index].cells.iter().find(|known| known.id == cell) else {
            return Some(Err(format!("There is no cell {cell}; read_recipe gives them.")));
        };
        if found.step.is_some() && !self.is_block(index, cell) {
            return Some(Err(String::from("A step's prompt is not changed here: change it with pipeline.py step, or ask the user to edit its cell.")));
        }
        if found.prompt() == words {
            return Some(Ok(json!({ "cell": cell, "changed": false })));
        }
        let before = out.len();
        self.edit(tab, cell, vec![CellPart::Text { text: words }], out);
        // What the edit asked of the host, if anything, is waited for.
        for message in &out[before..] {
            match message {
                AppMessage::SaveIteration { tab, path, .. } => {
                    self.waiting.push((call.to_string(), Await::Saved { tab: tab.clone(), path: path.clone() }));
                    return None;
                }
                AppMessage::FileResource { id: Some(filing), .. } if self.block_filings.contains_key(filing) => {
                    self.waiting.push((call.to_string(), Await::Filing(filing.clone())));
                    return None;
                }
                _ => {}
            }
        }
        Some(Ok(json!({ "cell": cell, "changed": true })))
    }

    /// An asset of a chain's cell ignored, as its menu's Ignore does.
    fn ignore_by_call(&mut self, call: &str, tab: &str, cell: &str, artifact: Option<String>, out: &mut Vec<AppMessage>) -> Option<Result<Value, String>> {
        let Some(recipe) = self.recipes.iter().find(|recipe| recipe.id == tab) else {
            return Some(Err(format!("There is no recipe in tab {tab}.")));
        };
        let Some(found) = recipe.cells.iter().find(|known| known.id == cell) else {
            return Some(Err(format!("There is no cell {cell}; read_recipe gives them.")));
        };
        let Some(place) = found.step.as_ref().and_then(|step| recipe.steps.iter().find(|known| known.name == step.step)).map(|step| step.order) else {
            return Some(Err(String::from("Only a step's cell has assets to ignore.")));
        };
        let steps: Vec<&protocol::canon::Step> = recipe.steps.iter().filter(|step| step.order == place).collect();
        let step = match &artifact {
            Some(artifact) => steps.iter().find(|step| &step.artifact == artifact),
            None if steps.len() == 1 => steps.first(),
            None => return Some(Err(String::from("The cell has more than one step: name the artifact."))),
        };
        let Some(file) = step.map(|step| step.file.clone()).filter(|file| !file.is_empty()) else {
            return Some(Err(String::from("That artifact holds no file yet, so there is nothing to ignore.")));
        };
        let at = recipe.path.as_ref().map(|path| self.relative(&path.display().to_string())).unwrap_or_default();
        out.push(AppMessage::IgnoreTake { tab: tab.to_string(), cell: protocol::ItemRef { path: at, item: Some(cell.to_string()) }, path: file.clone() });
        self.waiting.push((call.to_string(), Await::Ignored { tab: tab.to_string(), path: file }));
        None
    }

    /// Answers every call waiting on what `done` matches, with what
    /// `outcome` makes of it.
    fn answer_waiting(&mut self, done: impl Fn(&Await) -> bool, outcome: impl Fn(&Self) -> Result<Value, String>, out: &mut Vec<AppMessage>) {
        let (answered, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|(_, awaited)| done(awaited));
        self.waiting = waiting;
        for (call, _) in answered {
            out.push(answer(call, outcome(self)));
        }
    }

    /// A chain shown, or found to be none.
    pub(super) fn chain_shown(&mut self, chain: &str, error: Option<String>, out: &mut Vec<AppMessage>) {
        self.answer_waiting(
            |awaited| matches!(awaited, Await::Chain(known) if known == chain),
            |session| match &error {
                Some(error) => Err(error.clone()),
                None => {
                    let recipe = session.recipes.iter().find(|recipe| recipe.chain.as_deref() == Some(chain)).ok_or_else(|| format!("{chain} did not open."))?;
                    Ok(json!({ "tab": recipe.id, "recipe": recipe.label, "cells": recipe.cells.len() }))
                }
            },
            out,
        );
    }

    /// The host's answers a waiting call may be waiting for.
    pub(super) fn answered(&mut self, message: &HostMessage, out: &mut Vec<AppMessage>) {
        let failed = |error: &Option<String>| error.clone().filter(|error| !error.is_empty());
        match message {
            HostMessage::TouchesRead { id, touches, error } => {
                let touches = protocol::canon::Touches::from_value(touches);
                let tab = self.waiting.iter().find_map(|(_, awaited)| match awaited {
                    Await::Touches { id: known, tab } if known == id => Some(tab.clone()),
                    _ => None,
                });
                let Some(tab) = tab else { return };
                self.answer_waiting(
                    |awaited| matches!(awaited, Await::Touches { id: known, .. } if known == id),
                    |session| match failed(error) {
                        Some(error) => Err(error),
                        None => session.chain_cells(&tab, &touches),
                    },
                    out,
                );
            }
            HostMessage::IterationSaved { tab, path, file, error } => self.answer_waiting(
                |awaited| matches!(awaited, Await::Saved { tab: known, path: at } if known == tab && at == path),
                |_| failed(error).map_or_else(|| Ok(json!({ "filed": file })), Err),
                out,
            ),
            HostMessage::TakeUsed { tab, path, error, .. } => self.answer_waiting(
                |awaited| matches!(awaited, Await::Used { tab: known, path: at } if known == tab && at == path),
                |_| failed(error).map_or_else(|| Ok(json!({ "filed": path })), Err),
                out,
            ),
            HostMessage::TakeIgnored { tab, path, error } => self.answer_waiting(
                |awaited| matches!(awaited, Await::Ignored { tab: known, path: at } if known == tab && at == path),
                |_| failed(error).map_or_else(|| Ok(json!({ "ignored": path })), Err),
                out,
            ),
            _ => {}
        }
    }

    /// A new block's first words filed: on to `take_used`, or failed.
    pub(super) fn block_filed(&mut self, filing: &str, tab: &str, file: &str, error: Option<&str>, out: &mut Vec<AppMessage>) {
        let Some(at) = self.waiting.iter().position(|(_, awaited)| matches!(awaited, Await::Filing(known) if known == filing)) else { return };
        let (call, _) = self.waiting.remove(at);
        match error {
            Some(error) => out.push(answer(call, Err(error.to_string()))),
            None => self.waiting.push((call, Await::Used { tab: tab.to_string(), path: file.to_string() })),
        }
    }

    /// A new step recorded, or refused, by its id.
    pub(super) fn step_answered(&mut self, id: &str, named: Option<(String, u32)>, error: Option<&str>, out: &mut Vec<AppMessage>) {
        self.answer_waiting(
            |awaited| matches!(awaited, Await::Step(known) if known == id),
            |_| match (error, &named) {
                (Some(error), _) => Err(error.to_string()),
                (None, Some((step, order))) => Ok(json!({ "step": step, "place": order })),
                (None, None) => Ok(json!({ "recorded": true })),
            },
            out,
        );
    }
}
