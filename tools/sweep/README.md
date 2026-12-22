# UI sweep selector

`run.sh` runs the UI sweeps (`crates/gf-app/src/app/ui_sweep/sweeps.rs`) that
the changed files can affect, instead of all 14. Run it once, right before
merging a branch into `develop`.

```bash
tools/sweep/run.sh              # changes against develop, committed or not
tools/sweep/run.sh <ref>        # changes against <ref>
tools/sweep/run.sh --list       # print the choice, run nothing
tools/sweep/run.sh --all        # every sweep, every click: before a release
```

A file the rules in `sweeps_for` do not name (app core, widgets, theme, other
crates) selects every sweep, so a new shared file is never skipped. Docs,
`*.md`, `tools/`, `.github/`, manifests and test files select none.

Each sweep runs in a process of its own, 70% of the cores at a time
(`GF_SWEEP_JOBS` sets another number). A failed one prints its last lines and
where its whole log is.

Except with `--all`, a sweep clicks everything on its own screen, but in the
dialogs and menus that opens it leaves to another sweep what that one clicks
there too (`GF_SWEEP_QUICK=1`, `sweep_beyond` in `sweeps.rs`). `beyond` in
`run.sh` names those other sweeps, which are run along.

On macOS the script puts the real git before `/usr/bin/git`: with the cleared
environment of the tests that one looks Xcode up for every command.

CI does not run the sweeps. Run `--all` on the machine that makes the release
(docs/RELEASING.md).

`SWEEP_FILES` (one path per line) replaces git's list, to try the rules:

```bash
SWEEP_FILES=crates/gf-app/src/features/welcome/mod.rs tools/sweep/run.sh --list
```
