<p align="center">
  <img src="docs/assets/gf-icon.png" alt="gf" width="128" height="128">
</p>

<h1 align="center">gf</h1>

<p align="center">
  <b>Git Fast.</b> A native Git GUI built on <a href="https://github.com/GitoxideLabs/gitoxide">gitoxide</a>, for working on many branches at once.<br>
  It reads your repository faster than <code>git</code> itself, writes through the <code>git</code> you already use,<br>
  and gives every branch its own worktree, tab and terminal, all of them in one panel.
</p>

<p align="center">
  <a href="https://tom-kwak.github.io/GitFast/"><b>Website</b></a> ·
  <a href="https://tom-kwak.github.io/GitFast/docs.html">Docs</a> ·
  <a href="https://tom-kwak.github.io/GitFast/download.html">Download</a>
</p>

<p align="center">
  <a href="https://github.com/tom-kwak/GitFast/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/tom-kwak/GitFast?label=release"></a>
  <img alt="macOS 11+" src="https://img.shields.io/badge/macOS-11%2B-black">
  <img alt="Windows 10+" src="https://img.shields.io/badge/Windows-10%2B%20x64-blue">
  <img alt="Written in Rust" src="https://img.shields.io/badge/Rust-iced%200.14-orange">
</p>

<p align="center">
  <img src="docs/assets/worktrees.png" alt="gf with three tabs open: the worktrees panel lists six worktrees of one repository (ready, editing, in conflict, uncommitted, merged) beside the history graph and a commit's diff" width="900">
</p>

- **Fast**: status, history and branches are read in-process with
  [gitoxide](https://github.com/GitoxideLabs/gitoxide), 3× to 590× faster than
  the `git` CLI. Writes still go through your own `git`, so hooks,
  credentials, LFS and signing behave as they do in your terminal.
- **Parallel worktrees**: every branch you work on can have its own
  worktree, tab and terminal. One panel shows which are being edited, which
  share files, and which are ready to merge, and `m` merges one and cleans it
  up. [More](#parallel-worktrees)
- **Light**: an 80,000-commit history takes about 117 MB, and redrawing the
  screen stays under a millisecond however far you scroll.
- **A complete Git client**: stage hunks or single lines, commit, rebase,
  cherry-pick, bisect and resolve conflicts. No account, no cloud, no AI
  required.
- **Keyboard and mouse alike**: every action has a key, every git command gf
  runs is logged, and anything else can be typed on the `gf ❯` line.
- **Safe**: `⌘Z` undoes commits, resets, checkouts, pulls and discarded
  changes, even after a restart.
- **Agents, if you use them**: run Claude Code, Codex or Copilot CLI in a
  worktree's terminal and its state shows on that worktree's card.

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
2.43.1+. From 0.6.0 on, gf shows a newer release as `↑ gf x.y.z` in the
status line and updates itself when you press it: the download is checked
against the release's SHA-256 checksum. Running the install command again
also updates.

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

## Features

### Everyday Git

<p align="center">
  <img src="docs/assets/working-tree.png" alt="The working tree: README.md staged, cart.ts selected with its diff, and a commit summary in the commit box" width="900">
</p>

- **History graph** drawn in text with branch and tag labels. Long parent
  lines fold into arrows (`↓`, `↑N`) so the graph stays narrow. `⌘F` finds a
  file's history or a commit by message or hash.
- **Working tree**: stage files, hunks or single lines. `⌘↩` commits; the
  commit box's `▸ details` holds the message body and Amend. `commit` typed on the `gf ❯` line opens the
  commit box too. If git has no name and email yet, gf asks for them before
  the first commit.
- **Diffs** with syntax highlighting, and **blame** for any file. In file
  view, copy unified diffs with their `+` and `-` markers, or copy source
  text from either side of a side-by-side comparison. `⌥⌘B` shows blame
  beside the lines of the file you are reading. The path above a diff can be
  selected and copied.
- **Files** (`+` → `files`) opens a tab with the working tree's files as
  folders and the picked file beside them, to read or edit (`e`). Edits you
  have not saved wait while you look at other files.
- **Find in Files** (`⌘⇧F`, or `find` in the Files tab) searches the text of
  every file in the working tree as you type, with files whose name matches
  listed first. Pick a match to read the file at that line in the Files
  tab; `⌘⇧F` again goes back to the results.
- **Branches, tags and stashes** in the refs panel (`⌘B`): checkout, compare
  with current (`c`), new worktree (`w`), copy name (`y`), delete.
- **Branch work history**: a branch's or worktree's menu lists only the
  commits the branch made on its own line since it left its base, merges
  left out.
- **Pull and merge requests** (`⌘⇧P`) of a GitHub or GitLab remote, in a tab
  beside the working tree: read the description, conversation, files and
  checks, comment on lines, review, check one out (`o`), and rerun a CI job.
  Creating, editing and merging one open its web page. gf uses an account
  saved in it or the login in Git's credential helper, and asks the server
  nothing until you open the tab.
- **Fetch, pull and push** from the toolbar. A pull that needs a merge or
  rebase asks first, and so does a push that would force.
- **Shells in every tab**: `F12` (`⌘T` on macOS) or `Terminal` in the
  status line shows and hides the tab's shells. Open as many as you like
  (`⌘⇧T`) and move between them with `⌘⇧↑` / `⌘⇧↓`; the list beside them
  shows what each one runs, such as `claude` or `codex`, and closing one
  that still runs a program asks first. `⌘\` (`Ctrl+Shift+5` on Windows)
  splits a shell side by side, `⌘⌥←` / `⌘⌥→` (`Alt+←` / `Alt+→` on
  Windows) moves between the split's shells, and `›` narrows the list to
  its marks. The panel title shows the shell's
  folder and warns when it is outside the tab's repository (macOS).
  They open as a tab beside the working tree; `⇧F12` moves them to a
  bottom panel and back.
  Programs can copy to the clipboard (OSC 52), and a busy shell out of
  sight costs little: a redrawing program in a hidden shell takes 2.9% gf
  CPU, down from 18% (M5, 120 Hz, 3 runs).
- **Open in your editor**: `⌘⇧A` opens the repository, and a file's menu
  opens the file, in VS Code, Cursor, Zed, a JetBrains IDE or another editor
  gf finds installed. Pick one, give it another location, or use a command
  of your own in Settings → TOOLS.
- **Right-click menus** on every row, repository tab, sidebar section
  header, remote folder and shell. Each entry shows its shortcut, and
  destructive entries always come last.
- **Jira links**: give a repository its Jira site and project keys in
  Settings → INTEGRATIONS, and branches and commits that mention an issue
  key (`PROJ-17`) open it from their context menu.

### Rewriting history

<p align="center">
  <img src="docs/assets/history.png" alt="The history graph of a repository with several branches and tags, a commit's diff, and its actions menu: cherry-pick, revert, squash, interactive rebase, bisect and reset" width="900">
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

- **Tabs**, one per repository or worktree, restored at launch, each
  showing its branch. `⌘1`–`⌘9`, `⌃⇥` and `⌘P` switch between them.
- **Worktrees panel** (`⌘⇧B`): see
  [Parallel worktrees](#parallel-worktrees). Drag a card, or press
  `⇧↑` / `⇧↓`, to put the worktrees in your own order; gf keeps it.
- **Welcome screen**: open or drag in a local repository, clone by URL, or
  reopen a recent repository. Remove missing folders from the recent list
  directly. Press `⌘L` to reveal the command prompt.
- **Clone by URL** from the welcome screen or `⌘O`, or type a name to search
  the repositories of your saved accounts. Clones run in the
  background, into `~/gf-workspace` by default.
- **HTTPS accounts**: several logins per host. For GitHub and GitLab gf
  links to the token page and asks the service whose token it is before
  saving it. Tokens go to Git's credential helper, so terminal `git` uses
  them too.

### Safe by default

- Deleting anything asks first and needs a click; Enter does not confirm it.
- Quitting asks first while a shell runs a program or a git operation is
  still running, and closing a tab while its shell runs one.
- **Undo** (`⌘Z` / `⌘⇧Z`) also covers stashes, branch and tag deletes and
  conflict resolutions, and survives `git gc`. Push and fetch are not
  recorded, and undoing pushed commits asks first.
- The **command log** (`⌘J`) shows every git command gf ran, with its
  output, exit status and duration.

Settings → Appearance (`⌘,`) shows a miniature repository view for each
theme. Hover over a card to preview it across the app and click to keep it.
Studio is the default: proportional text outside code, gray controls and
line icons. Mono uses monospace text, indigo accents and rounded controls;
Classic is a terminal look with warm colors and square controls. Each
follows the OS appearance, or stays fixed as its Dark or Light version.

<p align="center">
  <img src="docs/assets/themes.png" alt="Settings, Appearance: miniature previews of the Studio, Mono and Classic themes" width="900">
</p>

`:theme studio`, `:theme mono` and `:theme classic` switch from the command
line; add `-dark` or `-light` for a fixed one.

## Parallel worktrees

Git worktrees let several branches be checked out at once, each in its own
folder. gf takes them from start to merge:

1. **Branch out**: `n` in the worktrees panel, or `w` or the `⌂` button on a
   branch in the refs panel, checks a new or existing branch out in its own folder, in
   `<repository>-worktrees/` beside the main tree unless you pick another.
2. **Work side by side**: each worktree opens in its own tab, restored at
   launch; a click on its card opens it. `t` opens its terminal in the
   right folder, `e` your editor.
3. **See them all**: the worktrees panel (`⌘⇧B`, the left side of the
   screenshot at the top) shows every worktree's state, what it has to
   merge, and which files it shares with another.
4. **Bring it back**: `c` compares it with its base, `u` takes the base's
   new commits, `m` merges it and removes the worktree and its branch.

In the panel:

- **State at a glance**: `EDITING` (changed in the last 2 minutes),
  `UNCOMMITTED`, `READY`, `MERGED`, `BEHIND`, `CLEAN`, `CONFLICT` or
  `MISSING`. `MERGED` also catches squash merges, rebase merges and
  cherry-picks.
- **Overlap warnings**: `⚠ 2 files also changed in feature/search` when
  another worktree changed the same files since the two split and they still
  differ, so merging may conflict. A worktree is also warned when its base branch, checked
  out in another worktree, changed the files it edits.
- **Branch status**: commits not yet in the base (`to merge`), commits the
  base got since (`new`), and the upstream distance (`↑2 ↓1`, `⊘` when never
  pushed).
- **Stays on its branch**: gf asks before a linked worktree switches to
  another branch, and can create a new branch without switching.
- **Ready to run**: a new worktree gets the git-ignored files (`.env` …)
  listed in `.worktreeinclude`. `clean N` removes the merged ones.

### An agent in each worktree, if you like

Running several coding agents on one repository works best when each has its
own worktree. Press `t` on a worktree to open it in a tab with its shell, run
`claude`, `codex` or `copilot` there, and watch its card while it works:

<p align="center">
  <img src="docs/assets/agents.png" alt="Three Claude Code sessions, one per worktree: the feature/checkout tab, marked ?, shows Claude asking to run a command in its full-height terminal, while the worktrees panel shows Claude done in feature/dark-mode and working in feature/search" width="900">
</p>

- **Agent status on the card**: the card of the tree an agent works in shows
  whether it is working (a blinking `◐`), asking for permission (`?`), done (`✓`) or
  waiting (`○`), with the tool it runs or the first line of its answer.
  `a` opens its shell. Hovering its shell shows how many steps its turn
  took and the latest ones.
- **What its last turn changed**: `v` on the card opens a diff of the
  files the agent changed between your prompt and its answer, untracked
  files included, apart from the changes that were there before.
- **Shell list**: a shell running an agent is named after it (`claude`),
  with the agent's product mark before the name and the number of its
  running sub-agents after it (`claude ·3`), and marked as on its card. A tab whose agent asks for permission gets a `?` before its
  name.
- **Called back**: when gf is in the background, an agent asking for
  permission bounces gf's Dock icon (flashes its taskbar button on
  Windows) until you come back, and a finished turn does so once.
- **Start from the card**: each worktree card has a button for the
  connected agents (`claude`, or `agent ▾` for several; `s` from the
  keyboard) that starts one in a new shell of that tree's tab, opening the
  tab first if none shows the tree. A card with an agent at work gets a
  `+` to start another.
- **Continue a past session**: the menu that starts an agent also lists the
  sessions gf saw in that worktree, by title. Picking one resumes it in a
  new shell, or shows the shell it still runs in. Sessions run outside gf,
  in another terminal or the agent's own app, are listed too, marked
  `external`; gf finds them in the agent's conversation files, which it
  only reads.
- **Status line**: its agent button shows the most pressing state of the
  agents in all tabs, and a click goes to that agent's shell.
- **Set up once**: connect Claude Code, Codex or Copilot CLI in Settings →
  AGENTS (when one is installed but not connected, the status line offers
  `connect agent`, which opens that page). Enable an agent and gf adds its
  hook to the agent's settings file and asks before changing it (Copilot
  gets a hook file of gf's own); Disable takes it out. Outside gf's shells
  the hook does nothing. gf keeps the agent's events, prompts included, in
  memory only; for the session list it saves session ids, titles and
  folders.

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
| `⌘N` | Open an agent, the requests or a terminal |
| `⌘⇧P` | Pull / merge requests |
| `⌘B` / `⌘⇧B` | Refs panel / refs ⇄ worktrees |
| `⌘J` | Command log |
| `F12` (`⌘T` on macOS) | Show / hide the tab's shells |
| `⇧F12` | Move the shells to a tab and back |
| `⌘⇧T`, `⌘⇧↑` / `⌘⇧↓` | New shell, previous / next shell |
| `⌘\` (`Ctrl+Shift+5`), `⌘⌥←` / `⌘⌥→` (`Alt+←` / `Alt+→`) | Split the shell, move between split shells |
| `⌘L` | The `gf ❯` command line |
| `⌘F`, `⌘G` / `⌘⇧G` | Find, next / previous match |
| `⌘⇧F` | Find in Files |
| `⌥⌘B` | Blame in the file viewer |
| `⌘,` | Settings |

`?` in any panel or on the `gf ❯` line lists every key, including the ones for each panel.
In Settings → KEYS you can move open, the tab list, close, refresh, open in
your editor, the panel toggles, the command line, find, Find in Files, blame in
the file viewer and settings to other keys.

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
