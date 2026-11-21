# Recipe Creation — sub-application

Recipe Creation makes recipes: each recipe is a list of cells, such as a show's characters, references, skills, and results, that the assistant draws on when it generates. The host draws and runs every cell. Its names follow Studio's conventions guide: a new recipe is "Untitled Recipe", then "Untitled Recipe 2", free among the open tabs and the `.smx` files in the project's folder.

## Rules for this sub-application

- It is its own program. Its crate depends on `protocol`, `serde`, and `serde_json` only, never on the host or on another sub-application.
- Everything the host shows for it is declared through the protocol: its tabs, menu rows, tools, and the cells contents. Nothing about it is hard-coded in the host.
- It owns its recipes: the order of cells, their prompts, their finished results, which cell is selected, how a recipe is saved, and its undo. It never draws a cell and never calls a network.
- A recipe's `.smx` file keeps the keys and version 2 that 0.13 wrote, so every recipe saved before still opens.
- A chain of the project's living pipeline opens as a recipe (Open chain), kept as the tab path `pipeline/<n>/canon.sql#<chain>` and never written: its cells are the chain's steps, read from `canon.sql` and read again whenever it changes. Every edit there is recorded as a step or refused. A new cell, or a cell brought in from the conversation or another recipe, is a new step at the chain's end, asked with `edit_step`; a brought cell's files in `work/` are filed with `file_resource` first, its references and then what it made, `--from` its references' files; a reference to a published artifact's file names the artifact; the step runs where the cell ran (`runs_as`, which the host records as Skills' request), a new Image cell where a new Image cell runs, and a new written document as the agent's (`{"kind": "agent"}`); and once the chain's next read shows the cell, what it made is put in use with `use_take`. Moving, deleting, and copying a step's cell are refused there, and a cell with no step never runs.
- In a project with a living pipeline, New recipe opens a new chain's recipe, its chain recorded with `edit_chain` only once its first step is; and an ordinary recipe's first run of a draft makes the whole recipe its chain's, each cell with something in it a step in order, its chain named after the recipe, free among the chains, then writes its `.smx` once more as its steps, which opens as the chain from then on. A folder with no pipeline, and the recipe a window starts with, stay drafts.
- It runs with no host, driven only through its standard input and standard output.
- It speaks the protocol defined in `protocol/` and nothing else. When it needs something the protocol cannot say, change the protocol, the host, and the scaffolding skill together. Do not work around the protocol.
- `manifest.json` registers it with the host. Its id, folder, crate, and program names are the same.
