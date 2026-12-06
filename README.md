<p align="center">
  <img src="docs/assets/gf-icon.png" alt="gf" width="128" height="128">
</p>

<h1 align="center">gf</h1>

<p align="center">
  <b>Git Fast.</b> A native Git GUI that reads your repository faster than <code>git</code> itself,<br>
  with parallel worktree management for developers who run several AI agents at once.
</p>

<p align="center">
  <a href="https://github.com/tom-kwak/GitFast/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/tom-kwak/GitFast?label=release"></a>
  <img alt="macOS 11+" src="https://img.shields.io/badge/macOS-11%2B-black">
  <img alt="Windows 10+" src="https://img.shields.io/badge/Windows-10%2B%20x64-blue">
  <img alt="Written in Rust" src="https://img.shields.io/badge/Rust-iced%200.14-orange">
</p>

<p align="center">
  <img src="docs/assets/worktrees.png" alt="The worktrees panel: one worktree ready to merge, two being edited that share files, and one already merged, beside the history graph and a commit's diff" width="900">
</p>

- **Parallel worktrees for AI agents**: give each agent its own worktree and
  watch them all in one panel: which one is editing, which files two agents
  both touch, what is ready to merge, and what already landed. Merge it and
  clean it up with one key each.
- **Fast**: status, history and branches are read in-process with
  [gitoxide](https://github.com/GitoxideLabs/gitoxide), 3× to 590× faster than
  the `git` CLI. Writes still go through your own `git`.
- **Light**: an 80,000-commit history takes about 117 MB, and redrawing the
  screen stays under a millisecond however far you scroll.
- **Keyboard and mouse alike**: every action has a key, every git command gf
  runs is logged, and anything else can be typed on the `gf ❯` line.
- **Safe**: `⌘Z` undoes commits, resets, checkouts, pulls and discarded
  changes, even after a restart.

## Install

macOS (Terminal) or Windows (Git Bash):

```bash
curl -fsSL https://github.com/tom-kwak/GitFast/releases/latest/download/install.sh | bash
```

Windows (PowerShell):

```powershell
irm https://github.com/tom-kwak/GitFast/releases/latest/download/install.ps1 | iex
```

Requires macOS 11+ (Apple silicon or Intel) or Windows 10+ x64, and Git
2.43.1+. Run the same command again to update.

## Features

### Everyday Git

- **History graph** drawn in text with branch and tag labels. Long parent
  lines fold into arrows (`↓`, `↑N`) so the graph stays narrow. `⌘F` finds a
  file's history or a commit by message or hash.
- **Working tree**: stage files, hunks or single lines. `⌘↩` commits, and
  the commit box can amend. `commit` typed on the `gf ❯` line opens the
  commit box too. If git has no name and email yet, gf asks for them before
  the first commit.
- **Diffs** with syntax highlighting, and **blame** for any file. In file
  view, copy unified diffs with their `+` and `-` markers, or copy source
  text from either side of a side-by-side comparison.
- **Branches, tags and stashes** in the refs panel (`⌘B`): checkout, compare
  with current (`c`), new worktree (`w`), delete.
- **Fetch, pull and push** from the toolbar. A pull that needs a merge or
  rebase asks first, and so does a push that would force.
- **Shells in every tab**: `F12` (`⌘T` on macOS) or `Terminal` in the
  status line shows and hides the tab's shells. Open as many as you like
  (`⌘⇧T`) and move between them with `⌘⇧↑` / `⌘⇧↓`; the list beside them
  shows what each one runs, such as `claude` or `codex`, and closing one
  that still runs a program asks first. The panel title shows the shell's
  folder and warns when it is outside the tab's repository (macOS).
  `⇧F12` moves the shells into a tab of the main area and back.
- **Open in your editor**: `⌘⇧A` opens the repository, and a file's menu
  opens the file, in VS Code, Cursor, Zed, a JetBrains IDE or another editor
  gf finds installed. Pick one, give it another location, or use a command
  of your own in Settings → TOOLS.
- **Jira links**: give a repository its Jira site and project keys in
  Settings → INTEGRATIONS, and branches and commits that mention an issue
  key (`PROJ-17`) open it from their context menu.

### Rewriting history

<p align="center">
  <img src="docs/assets/history.png" alt="The history graph with branches in the refs panel, a merge commit's diff, and its actions menu: cherry-pick, revert, squash, interactive rebase, bisect and reset" width="900">
</p>

- From a commit's menu: cherry-pick, revert, reset to it, squash it into its
  parent, check it out, **interactive rebase** (reorder, squash, reword,
  drop) and **bisect**.
- **Drag and drop**: drop a branch on the checked-out branch to merge it or
  rebase onto it, or a commit to cherry-pick it.
- **Conflict resolver** for merges, rebases and cherry-picks. Both sides of
  the whole file scroll together with the result between them. Take a side
  with `1` / `2`, edit a block (`e`) or the whole result (`f`), and step
  through your choices with `⌘Z` / `⌘⇧Z`. Saving stages the file and opens
  the next one; after the last, `⏎` continues the operation.
- **Submodules** and **Git LFS** (track, untrack, pull).

### Many repositories and trees

- **Tabs**, one per repository or worktree, restored at launch. `⌘1`–`⌘9`,
  `⌃⇥` and `⌘P` switch between them.
- **Worktrees panel** (`⌘⇧B`): see
  [Parallel worktrees for AI agents](#parallel-worktrees-for-ai-agents).
- **Welcome screen**: open or drag in a local repository, clone by URL, or
  reopen a recent repository. Remove missing folders from the recent list
  directly. Press `⌘L` to reveal the command prompt.
- **Clone by URL** from the welcome screen or `⌘O`. Clones run in the
  background, into `~/gf-workspace` by default.
- **HTTPS accounts**: several logins per host. For GitHub and GitLab gf
  links to the token page and asks the service whose token it is before
  saving it. Tokens go to Git's credential helper, so terminal `git` uses
  them too.

### Safe by default

- Deleting anything asks first and needs a click; Enter does not confirm it.
- **Undo** (`⌘Z` / `⌘⇧Z`) also covers stashes, branch and tag deletes and
  conflict resolutions, and survives `git gc`. Push and fetch are not
  recorded, and undoing pushed commits asks first.
- The **command log** (`⌘J`) shows every git command gf ran, with its
  output, exit status and duration.

Settings → Appearance (`⌘,`) shows a miniature repository view for each
theme. Hover over a card to preview it across the app and click to keep it.
Modern is the default and follows the OS appearance. Dark and Light
use fixed colors with indigo accents and rounded controls. Classic System,
Classic Dark, and Classic Light use warm colors and square controls.
Dracula is also available. All themes use monospace text.

Use `:theme modern`, `:theme dark`, `:theme light`, `:theme classic-system`,
`:theme classic-dark`, `:theme classic-light`, or `:theme dracula` to switch.

## Performance

### Reading a repository: `git` CLI vs. gf

The `git` CLI starts a new process for each read. gf reads in its own process
with gitoxide, and uses it only where contract tests show the result is the
same as `git`'s.

| Read | `git` CLI | gf | Speedup |
|---|---:|---:|---:|
| status | 44.4 ms | 13.5 ms | **3.3×** |
| changed lines (`numstat`, unstaged) | 28.9 ms | 5.5 ms | **5.3×** |
| history, 1,000 commits (`log --topo-order`) | 16.7 ms | 5.6 ms | **3.0×** |
| branches | 8.0 ms | 1.1 ms | **7.3×** |
| commits not yet pushed | 13.1 ms | 0.5 ms | **26×** |
| stashes | 5.9 ms | 0.01 ms | **590×** |

Release build, best of 5 runs, on a repository with 40k commits and
submodules; both ways returned the same results.
Source: `crates/gf-git/tests/gix_bench.rs`, recorded in
[docs/GIX_MIGRATION.md §5](docs/GIX_MIGRATION.md#5-검증). This compares gf with
the `git` CLI, not with other Git GUIs.

### Big histories

Scrolling the whole history of git.git (80k commits):

| | First measured | Now |
|---|---:|---:|
| History memory | 1,090 MB | **117 MB** |
| Peak memory while scrolling | 2.2 GB | **238 MB** |
| Time to scroll to the end | 92 s | **18 s** |

Redrawing the screen takes under a millisecond (0.08 ms, 0.6 ms right after
a page of history loads).

Linux, 4 cores, dev profile (dependencies optimized), `GF_BENCH_DEEP=all`.
Source: [tools/mem-bench](tools/mem-bench/README.md). History loads one page
at a time and the graph keeps only what it draws.

Diffs over 20,000 lines or 1 MiB wait until you ask for them, and diffs over
32 MiB are refused, so one huge file never stalls the window.

## Parallel worktrees for AI agents

Running several coding agents on one repository works best when each has its
own worktree and branch. gf keeps all of them in one panel (`⌘⇧B`), so you can
see at a glance which agent is still working, where two of them collide, and
what is ready to merge. Press `t` on a worktree to open it in a tab with its
shell, start your agent there, and watch its card change beside it:

<p align="center">
  <img src="docs/assets/worktrees-agent.png" alt="Claude Code running in the feature/dark-mode worktree's shell inside gf, beside the worktrees panel: feature/checkout is ready to merge, feature/dark-mode and feature/search have uncommitted changes that share 2 files, and fix/cart-total is merged" width="900">
</p>

- **State at a glance**: `EDITING` (changed in the last 2 minutes),
  `UNCOMMITTED`, `READY`, `MERGED`, `BEHIND`, `CLEAN`, `CONFLICT` or
  `MISSING`. `MERGED` also catches squash merges, rebase merges and
  cherry-picks.
- **Overlap warnings**: `⚠ 2 files also changed in feature/search` when
  another worktree changed the same files since the two split, so merging
  may conflict. A worktree is also warned when its base branch, checked
  out in another worktree, changed the files it edits.
- **Branch status**: commits not yet in the base (`to merge`), commits the
  base got since (`new`), and the upstream distance (`↑2 ↓1`, `⊘` when never
  pushed).
- **One key per action**: open it in your editor (`e`) or its shell (`t`),
  compare it with its base (`c`), bring in the base's new commits (`u`), or
  merge it (`m`) and remove the worktree and its branch.
- **Ready to run**: a new worktree gets the git-ignored files (`.env` …)
  listed in `.worktreeinclude`. `clean N` removes the merged ones.
- **Agent status on the card**: connect Claude Code, Codex or Gemini CLI in
  Settings → TOOLS → AGENTS, and the card of the tree an agent works in
  shows whether it is working (`◐`), asking for permission (`?`), done
  (`✓`) or waiting (`○`), with the tool it runs. `a` opens its shell, and
  the working tree marks the files changed during its turn (`◆`).

## Shortcuts

On Windows, `⌘` is `Ctrl`.

| Keys | Action |
|---|---|
| `⌘Z` / `⌘⇧Z` | Undo / redo |
| `⌘↩` | Commit |
| `⌘R` | Refresh |
| `⌘⇧A` | Open the repository in your editor |
| `⌘O` | Open or clone a repository |
| `⌘W` | Close the tab |
| `⌘1`–`⌘9`, `⌘⇧[` / `⌘⇧]` | Go to a tab |
| `⌃⇥`, `⌘P` | Recent tabs, all tabs |
| `⌘E` | History ⇄ working tree |
| `⌘B` / `⌘⇧B` | Refs panel / refs ⇄ worktrees |
| `⌘J` | Command log |
| `F12` (`⌘T` on macOS) | Show / hide the tab's shells |
| `⇧F12` | Move the shells to a tab and back |
| `⌘⇧T`, `⌘⇧↑` / `⌘⇧↓` | New shell, previous / next shell |
| `⌘L` | The `gf ❯` command line |
| `⌘F`, `⌘G` / `⌘⇧G` | Find, next / previous match |
| `⌘,` | Settings |

`?` on the `gf ❯` line lists every key, including the ones for each panel.
In Settings → KEYS you can move open, the tab list, close, refresh, open in
your editor, the panel toggles, the command line, find and settings to other keys.

## Status

gf is young and released often; see the
[release notes](https://github.com/tom-kwak/GitFast/releases). Linux support
is planned. What is coming next is in [PLAN.md](PLAN.md).

## Development

[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) covers the structure, rules and
tests; [docs/RELEASING.md](docs/RELEASING.md) the release steps.

## License

Copyright 2026 tom-kwak. Licensed under the
[Apache License, Version 2.0](LICENSE); see also [NOTICE](NOTICE).
`vendor/iced_term` keeps its own [MIT license](vendor/iced_term/LICENSE).
