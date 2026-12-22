# Automation and as-code

Anything you can click, you can write. The GUI is one client of a typed command API; workflow files are the other. This is a design brainstorm to settle into a spec during Phase 0.

## Six layers of as-code

1. Commands: every action in every app is a named, typed command, in a command set with a version. The history panel records commands, so any session can be saved as a recipe or workflow.
2. Recipes: each app's edit stack is plain text (RAW develop settings, adjustment layer stacks, audio effect chains, material graphs). Diffable, lives in git.
3. Workflows: one language chains steps inside one app (multistep RAW processing) or across apps (RAW to raster edit to generative fill to export).
4. Policy as code: rules checked before an export is written, in the spirit of Sentinel or OPA: colour space, resolution, embedded fonts, stripped location data, loudness targets.
5. Security as code: each engine adapter declares what it may touch (folders, network, GPU) in a manifest the shell enforces. The generative service has network off unless the manifest allows a model download.
6. Config as code: design tokens, keymaps, panel layouts, export presets and workspace setups are text files.

## Language

- HCL syntax with the suite's own schema, parsed in Rust with hcl-rs.
- The parser maps HCL into the suite's own workflow model; nothing past the parser sees HCL types. A future suite-owned grammar only needs a new parser.
- hcl-rs's parser aims for parity with the Go HCL library, but its expression evaluation is basic. The workflow engine evaluates step references itself; fixes go upstream.
- The orchestrator is written in Rust and drives each app's headless runner over local IPC.

## Structure, borrowed from Packer

- `source` blocks name where inputs come from and are reusable across builds: folder, watch folder, asset browser query, camera import, another build's outputs.
- `build` blocks list sources and run steps in order, like Packer provisioners. Each step runs once per input file by default, so most files need no loops.
- `post-processor` blocks run on the build's outputs as a chain: export, policy check, checksum, upload.
- CLI verbs follow Packer and Terraform: `init`, `validate`, `plan`, `build`. The engine's working name is Tide: `tide plan`, `tide build`; workflow files are tide files.

Illustrative syntax only, not a spec:

```hcl
variable "shoot" { default = "~/Pictures/2026-12-13" }

source "folder" "card" {
  path = var.shoot
  glob = "*.CR3"
}

build "portrait_batch" {
  sources = ["source.folder.card"]

  step "raw" "develop" {
    recipe = file("recipes/portrait-warm.raw.hcl")
  }

  step "raster" "retouch" {
    recipe = file("recipes/skin-cleanup.raster.hcl")
    on_failure {
      restart { attempts = 2 }
    }
  }

  pause "review" {
    message  = "Approve the retouched set in the asset browser"
    approval = "shared"   # default; "per_file" asks for one approval per file
  }

  step "generative" "background" {
    prompt = "soft studio backdrop, warm grey"
    seed   = 4417
  }

  post-processor "export" {
    preset = "jpeg-2048-srgb"
    policy = ["web_safe"]
  }

  post-processor "checksum" {}
}

policy "web_safe" {
  rule "srgb"   { condition = output.color_space == "sRGB" }
  rule "no_gps" { condition = !output.exif.has_gps }
}
```

## Workflow states

| Source | What to borrow | Mapping |
| --- | --- | --- |
| Nomad | Job/group/task nesting; lifecycle hooks; restart policies | Build, step, per-file task. Prestart tasks finish before main tasks (setup steps like loading colour profiles). Poststop tasks run after main tasks stop or exhaust retries (cleanup, notify). Nomad is a scheduler, not a step-to-step workflow engine; it doesn't pass outputs between tasks |
| Terraform | Plan and apply; state file; dependency graph from references; modules | `plan` shows what will run and what is cached. State holds content hashes of inputs, recipes and outputs, so reruns only process changed files. Recipes become modules |
| Temporal | Durable execution; resume after crash; signals for human steps | A pause step waits for a GUI signal ("approved"). A crashed run resumes from the last finished task |

Step states: pending, planned, running, waiting (paused for a person), complete, cached (inputs unchanged, skipped), failed. Each has a status colour token (`design-system.md`).

## Command versions

A workflow pins the version of each command set its `command` blocks use, once, at the top (ADR-007), as command files and recipes do:

```hcl
hadal {
  required_commands {
    stub = 1
  }
}
```

- `hadal commands` prints this header with every set at its current version. The shell's own commands (`file.open`, `view.fit`) are in the set `hadal`.
- An older pin keeps working: the shell upgrades the commands as it reads them. A missing pin, or one this build does not read, fails `tide validate`.
- Pin only what the `command` blocks use. The commands Tide sends itself (opening, exporting, applying a step's `recipe`) need no pin (ADR-035), and a recipe file has its own header.

## Pause approvals

An approval covers each input as it is when the approval is given: its bytes and the work planned for it (ADR-022). A file that is added or changed later, or whose steps, recipe or export change, waits at the pause again.

The state file (`<workflow>.tidestate.toml`) is trusted: anyone who can write it can approve a pause or mark work as done. If a pause is a review gate, keep the state file where only the reviewer can write it.

## Policies

An `export` with a `policy` list writes its file only if the file meets every rule (ADR-033):

```hcl
policy "web_safe" {
  rule "max_width" {
    condition = output.width <= 2048
    message   = "at most 2048 wide"
  }
  rule "small" {
    condition = output.bytes < 2000000
    level     = "warn"
  }
}
```

- `level` is `"error"` (default: no file is written and the build fails) or `"warn"` (logged, the file is written). `message` is optional.
- Conditions see `output.*` only: `bytes`, `format` (`"hstb"`), `height`, `width`. Only stub files can be checked so far; colour space, metadata and font facts come with the exports that have them, so the example at the top of this page does not run yet.
- An unknown fact or policy name fails `tide validate`.
- Only `export` post-processors are checked, not a `file.export` command.

## v0 scope (fixed)

Sources, ordered steps, per-file runs, one pause type, post-processors, plan, apply, state with content hashes, restart on failure. Not in v0: conditionals, parallel branches, remote runners, schedules.

## Per-app automation ideas

| App | Recipe as code | Workflow step it offers | Policy example |
| --- | --- | --- | --- |
| Raster editor | Adjustment layer stacks, actions | Apply recipe, resize, composite | Web export must be sRGB |
| Photo library and RAW | Develop settings in sidecar text | Batch develop, rate by rule, export | Strip GPS on public export |
| PDF tool | Merge, OCR, redact steps | Assemble packet, OCR, compress | No unredacted text on marked pages |
| Vector editor | Parametric shapes, data-driven layouts | Generate badges or labels from CSV | Text outlined or fonts embedded |
| Video editor | Timeline as OpenTimelineIO | Assemble from a shot list, render | Render matches delivery spec |
| Audio editor | Effect chain | Denoise, normalise, master | Podcast loudness target with tolerance |
| Page layout | Templates with variables | Data merge into a catalogue | Images at least 300 dpi for print |
| UI design | Components and design tokens | Export tokens and assets | Contrast meets WCAG AA |
| Motion and compositing | Expressions, composition templates | Render variants from data | Safe-area margins respected |
| 2D animation | Tween and rig definitions | Lip sync from audio, render | Frame rate matches project |
| 3D texture paint | Layer stack, smart materials | Bake and export maps | Map resolution and naming |
| Material graph | Graph as text | Render material variants | Maps tile without seams |
| 3D staging | Scene as code | Render a product colour matrix | Approved camera and lighting preset |

Shell services get triggers: a watch folder or asset tag can start a workflow; the export queue is the workflow runner. The queue (ADR-020) lines up workflow runs in a plain-text store and runs them one at a time with `tide queue run`; `tide queue` and the shell's `queue.*` commands add, approve, cancel and remove entries.

A `watch` source (ADR-027) is a folder that starts runs. Register the workflow once with `tide queue watch FILE` (or `queue.watch` in the shell); while `tide queue run -watch` runs, each batch of new or changed files is queued as a run over those files only. A pause still waits for a person. Export somewhere the watch does not look:

```hcl
source "watch" "drop" {
  path = "drop"
  glob = "*.hstb"
}
```

A `harbor` source (ADR-025) picks a folder's files by the ratings and tags in their XMP sidecars. `glob`, `min_rating` and `tags` are optional; a file must match all of them:

```hcl
source "harbor" "picks" {
  path       = "shots"
  glob       = "*.hstb"
  min_rating = 4
  tags       = ["final"]
}
```

## Watch out for

- GPU engines may not be bit-identical across OSes. Cache keys use input hashes, not output hashes.
- Generative steps are reproducible only with model hash and seed pinned in state.
