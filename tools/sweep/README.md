# UI sweep selector

`run.sh` runs the UI sweeps (`cargo test -p gf-app -- --ignored sweep_`) that
the changed files can affect, instead of all 13.

```bash
tools/sweep/run.sh              # changes against develop, committed or not
tools/sweep/run.sh <ref>        # changes against <ref>
tools/sweep/run.sh --list       # print the choice, run nothing
tools/sweep/run.sh --all        # every sweep: run before a release
```

A file the rules in `sweeps_for` do not name (app core, widgets, theme, other
crates) selects every sweep, so a new shared file is never skipped. Docs,
`*.md`, `tools/`, `.github/` and manifests select none.

CI does not run the sweeps. Run `--all` on the machine that makes the release
(docs/RELEASING.md).

`SWEEP_FILES` (one path per line) replaces git's list, to try the rules:

```bash
SWEEP_FILES=crates/gf-app/src/features/welcome/mod.rs tools/sweep/run.sh --list
```
