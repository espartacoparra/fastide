# Feature: Search Inputs, Git Graph, and Agents (GUI & TUI)
Scope: `crates/app`, `crates/tui`, `crates/git`, `crates/workspace`
Status: done

## Specs
- S1: "en el buscar de los dentro de los archivos no deja pegar dentro del buscador, y las funciones que hacen los otros inputs" — Search-in-files / find-in-file and other single-line search inputs must support paste (Ctrl+V / Shift+Insert / bracketed paste) and full text-input editing functions (copy, cut, select all, cursor movement, word movement, word delete, Home/End, Delete, mouse/focus stability).
- S2: Target applications: "Ambas (GUI y TUI)" (`crates/app` and `crates/tui`).
- S3: "quiero que agreguemos los una seccion que sea un donde se cea un gitgraph" + "Vista en área central + diff al clic" — Git Graph view rendered in the central editor area (like Diff) showing commit graph lanes, refs/branches, commit metadata, and clicking/selecting a commit opens its diff/changed files.
- S4: "lo de los agentes quedo super mal implementado, deberian mostrarse en la terminal yaa que esos son agentes de terminal, esa seccion quiero que integremos el herdr en esa seccion ya que el ya se encarga de toda esa gestion ... y referente a lo de el herder quiero que replique los que muestra el herder en la parte de los agentes" — Integrate `herdr` (`herdr agent list`, `herdr workspace list`, `herdr agent attach <pane_id>`, `herdr`) in the Agents sidebar replicating Herdr's workspaces/agents/statuses (`idle`, `working`, `blocked`, `done`, `unknown`), and show/interact with agents inside the integrated terminal (do NOT replace open file tabs with agent chips).
- S5: "quiero que las seciones, ya sea terminal, git uno las pueda extender por completo, que la terminal se pueda ampliar hasta arriba" — Allow maximizing/fully extending the Terminal (all the way to the top, covering the editor area) and Git/sidebars in both GUI and TUI, plus wider resize bounds.
- S7: "y quiero poder ver el git graph por repocitorio" — Support viewing Git Graph per repository in multi-repo workspaces (per-repo Graph button + repo switcher inside Git Graph header in GUI and TUI).
- S6: Order of work: "Primero buscador, luego Git Graph y Agentes". Commits: never auto-commit (global user rule).

## Tasks
- [x] T1 | S1, S2 | inline | uncommitted | Fix search-in-files / find / palette / prompt input paste & full text editing parity in GUI (`crates/app`) and TUI (`crates/tui`)
- [x] T2 | S3 | worker | uncommitted | Add Git Graph log parser, lane layout, and commit diff lookup in `crates/git`
- [x] T3 | S3, S2 | worker | uncommitted | Add Git Graph central view + commit diff on click in GUI (`crates/app`) and TUI (`crates/tui`)
- [x] T4 | S4 | worker | uncommitted | Add cross-platform running-agent process detector & harness registry (`pi`, `opencode`, `agy`)
- [x] T5 | S4, S5, S2 | worker | uncommitted | Add Agents sidebar icon, quick-select list, harness launcher, and running-agents strip in open-files area in GUI (`crates/app`)
- [x] T6 | S4, S5, S2 | worker | uncommitted | Add Agents sidebar section, quick-select list, harness launcher, and running-agents strip in open-files area in TUI (`crates/tui`)
- [x] T7 | S4 | inline | uncommitted | Add `herdr` snapshot/workspace/agent integration (`herdr agent list`, `herdr workspace list`, `herdr agent attach`) in `crates/workspace/src/agents.rs`
- [x] T8 | S4, S5, S7, S2 | inline | uncommitted | Rework GUI Agents to replicate `herdr` and attach in terminal (restore file tabs), add full-expand/maximize for Terminal & Git/sidebars, and add per-repo Git Graph selector (`crates/app`)
- [x] T9 | S4, S5, S7, S2 | inline | uncommitted | Rework TUI Agents to replicate `herdr` and attach in terminal (restore file tabs), add full-expand/maximize for Terminal & Git/sidebar, and add per-repo Git Graph switcher (`crates/tui`)

## Log
- L1: "en el buscar de los dentro de los archivos no deja pegar dentro del buscador, y las funciones que hacen los otros inputs"
- L2: "quiero que agreguemos los una seccion que sea un donde se cea un gitgraph, tambien quiero que tengamos una seccion de agentes, la cual mapee cuales son los agentes que estan corriendo, y que aparesca el listado para selecionarlo rapidamente, para ello agregaremos en la barra lateral el icono de agentes y ahi podras usar tu harnes preferido pi, opencode, agy y en esa seccion ese flujo se motrara en la seccion de los donde mostramos los archivos abiertos, ahor amotraremos lo agentes que tenemos corriendo"
- L3: User clarifications: (1) Ambas (GUI y TUI), (2) Git Graph: Vista en área central + diff al clic, (3) Agentes: Detector de procesos + lanzar en terminal, (4) Orden: Primero buscador, luego Git Graph y Agentes.
- L4: "lo de los agentes quedo super mal implementado, deberian mostrarse en la terminal yaa que esos son agentes de terminal, esa seccion quiero que integremos el herdr en esa seccion ya que el ya se encarga de toda esa gestion, y quiero que las seciones, ya sea terminal, git uno las pueda extender por completo, que la terminal se pueda ampliar hasta arriba, y referente a lo de el herder quiero que replique los que muestra el herder en la parte de los agentes"
- L5: "y quiero poder ver el git graph por repocitorio"
