## What changed

<!-- A short summary. Link the issue if there is one. -->

## Why

<!-- The symptom or goal, and how you know this is the cause/fix. -->

## Layers touched

<!-- Tick the layers this PR edits (see the module docs and the crate graph). -->
- [ ] L0 app entry (`apps/larp/src/main.rs`, `run.rs`, `build.rs`)
- [ ] L1 title-code hooks (`apps/larp/src/hooks.rs`, `mips.rs`, `pieces.rs`, …)
- [ ] L2 loader / HLE core (`larp-loader`, `larp-hle` root)
- [ ] L3 HLE modules (`larp-hle/src/modules/`)
- [ ] L4–L5 GPU (`larp-gpu`)
- [ ] L6 shader translator (`larp-shader`) or `shaders/replace/`
- [ ] L7 title data (`larp-game`)
- [ ] L8 foundations (`larp-core`, `larp-pe`, `larp-formats`, `larp-pipeline`, `larp-tracy`)
- [ ] CI / docs only

## Checks

CI runs these on every push and PR (see `.github/workflows/ci.yml`); run them
locally first with `.\.github\scripts\check.ps1` (add `-Diag` for PRs into `main`).

- [ ] Repo hygiene, rustfmt ratchet, release build, tests, clippy ratchet: CI green
- [ ] Diagnostics build (PRs into `main`, or when gated code changed)

Checks CI cannot run (need the game files); say which you ran and the result:

- [ ] Offline shader check: `larp translate <paths> --validate --pipelines --list` (counts vs the last run)
- [ ] Live run: `larp run <exe> --execute` (command, env vars, how long, what you saw)
- [ ] Not needed for this change

Results / notes:

```
<!-- counts, fps, log lines (short, no game data) -->
```

## Rules

- [ ] No game data, dumps, caches, captures or logs with game data in this PR (rule #1)
- [ ] Ported code keeps a header naming its source and version; nothing pasted from XCL
- [ ] Reverse-engineered offsets/fields name their evidence (RVA, signature, build hash)
- [ ] New `LARP_*` env vars are documented in the module's `//!` doc
