<p align="center">
  <a href="https://tom-kwak.github.io/GitFast/">
    <picture>
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.png">
      <img src="docs/assets/hero.png" alt="gf: agentic development in parallel worktrees. Three branches leave main, each with a coding agent at work in its own worktree: one asks, one works, one is done" width="900">
    </picture>
  </a>
</p>

<h1 align="center">gf</h1>

<p align="center">
  <b>Agentic development in parallel worktrees.</b><br>
  gf (Git Fast) is a complete Git client, built for working on many branches at once:<br>
  each in its own worktree, with its own terminal and coding agent,<br>
  all in one window from the first prompt to the merge.<br>
  <a href="#let-one-agent-orchestrate-the-rest">One agent can lead the others</a>: it splits the work and gets the results back.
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

## Let one agent orchestrate the rest

Ask an agent to split a task. It starts others, each on a branch and in a
worktree of its own, and gets their results back. They need not be the same:
Claude Code can lead Codex and Copilot CLI.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/orchestration-light.png">
    <img src="docs/assets/orchestration.png" alt="Claude Code on feature/checkout leads three agents. Each works on a branch that leaves feature/checkout: Codex is done with the tests, Copilot edits the receipt, and another Claude Code asks to run npm test" width="900">
  </picture>
</p>

- **It hands out the work.** One agent has up to five others at work. Each
  can have a role, such as Tester, and a model that suits its part. gf makes
  the worktrees and opens each in a tab, without taking you away from yours.
- **It stays in charge.** It sees how long each has been at work and which
  files changed, and can stop one that is on the wrong track and tell it what
  to do instead.
- **They write to each other.** Claude can ask Codex, and the answer comes
  back by itself. After six messages without you, gf asks whether they may go
  on.
- **The results come back.** Each answer goes to the agent that asked, with
  the files that changed and whether they are committed. gf can tell it which
  branches would conflict before anyone merges them.

Connecting an agent in Settings → AGENTS allows this; gf does not ask again for
each start. A started agent has the permissions of your own settings for its
CLI, so one that you set to never ask does not ask here either.

<details>
<summary><b>How agents work together</b></summary>
<br>

- **Starting another**: an agent names a branch, an agent and a task, and a
  model and an effort if it likes. gf makes the worktree if the branch has
  none, starts the agent in a tab of its own and hands its answer back when its
  turn ends. Started agents start none themselves.
- **Interrupting one**: an agent can stop the turn of one it started and give
  it a new message in the same conversation. It cannot where you gave that
  agent a prompt, or it waits for your answer.
- **Ending one**: an agent can end the ones it started, but not one that you
  gave a prompt yourself. The worktree stays, with what is not committed.
- **Messages**: an agent can list the others in the repository's worktrees and
  write to them, whichever CLI they run in. gf types a message into the
  other's shell once that one is free, marked as written by an agent; it
  carries no permission of yours. Messages stay within one repository.
- **Checking a merge**: gf tries the branches against each other, with what is
  not committed, and tells the agent which files conflict. It merges and
  changes nothing.

</details>

## Run several agents without losing track

Give each task a worktree of its own, and no agent overwrites another's files.
gf follows each one from the first prompt to the merge, and lets
[one of them lead the others](#let-one-agent-orchestrate-the-rest). It works
with Claude Code, Codex, Copilot CLI and Antigravity CLI.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/agents-light.png">
    <img src="docs/assets/agents.png" alt="Claude Code in the terminal of the feature/checkout worktree asks to run npm test, while the worktree cards show the agents of the other worktrees and an open list lets you pick one of the three" width="900">
  </picture>
</p>

- **Start one** on any worktree, with a role such as Reviewer if you like.
  Agents that were open when you quit gf go on with their conversations at the
  next start.
- **Watch them all.** Every card lists its agents, with what each works on and
  how it stands: working, asking, done or waiting.
- **Answer the one that asks.** Its tab is marked, and a notification on
  macOS or the taskbar button on Windows calls you back.
- **Review its turn**: a diff of the files it changed between your prompt and
  its answer.
- **Compare with the base**, and see which files another worktree changed too.
- **Merge and clean up**: merge it into its base, and remove the worktree and
  its branch in the same step if you like.

<details>
<summary><b>How agents work in gf</b></summary>
<br>

- **Agents on the card**: the card of a worktree lists the agents at work in
  it. Each shows whether it is working (a spinner), asking for permission
  (`?`), done (`✓`) or waiting (`○`), with the tool it runs or the first line
  of its answer. A click goes to its shell. With more than three, the rest
  fold into `+N more`.
- **What it works on**: the first line of an agent names the task, by the name
  the agent gave its session or by your first prompt until then. A card with
  no agent shows its last session's name, dimmed.
- **Catch up by hovering**: rest the pointer on an agent's lines to see its
  task, what you last asked, its answer or its latest steps, its sub-agents
  and how many files the turn changed.
- **What its last turn changed**: a diff of the files the agent
  changed between your prompt and its answer, untracked
  files included, apart from the changes that were there before.
- **Shell list**: a shell running an agent is named after it (`claude`),
  with the agent's product mark before the name and the number of its
  running sub-agents after it (`claude ·3`), and marked as on
  its card. A tab whose agent asks for permission gets a `?` before its name.
- **Called back**: when gf is in the background, a macOS notification names
  the agent that needs an answer, or that finished a turn of 30 seconds or
  more, and a click opens its shell. Without notifications the Dock icon
  bounces; on Windows the taskbar button flashes.
- **Start from the card**: the `+` on a worktree's card starts one of the
  connected agents in a new shell of that tree's tab, opening the tab first if
  none shows the tree.
- **Roles**: a role is a name and instructions that an agent gets when it
  starts. gf comes with six samples (Reviewer, Tester, Debugger, Planner,
  Implementer and Leader); change them or write your own in Settings → AGENTS.
  A role does not limit what an agent may do.
- **Subagents**: each has a line under its agent, with the tool it runs. Past
  three, the rest are counted.
- **Continue after a restart**: agents that were open when gf ended continue
  their conversations in the same tabs. A turn that was cut off is not started
  again.
- **Continue a past session**: the `+` on a worktree's card also lists the
  sessions gf saw in that worktree, by title. Picking one resumes it in a
  new shell, or shows the shell it still runs in. Sessions run outside gf,
  in another terminal or the agent's own app, are listed too, marked
  `external`; gf finds them in the agent's conversation files, which it
  only reads.
- **Status line**: its agent button shows the most pressing state of the
  agents in all tabs. A click goes to that agent's shell, or lists the
  agents when there are several.
- **Set up once**: connect Claude Code, Codex, Copilot CLI or Antigravity CLI
  in Settings → AGENTS, or together from the banner that shows while none is
  connected. gf then adds its hook, and the MCP server the agents write to
  each other with, to the agent's settings, and asks before changing them;
  Disconnect takes both out. Outside gf's shells they do nothing. gf keeps the
  agent's events, prompts included, in memory only; to continue sessions it
  saves their ids, titles, folders and roles.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/agent-recap-light.png">
    <img src="docs/assets/agent-recap.png" alt="Hovering an agent on a worktree card: its task, its answer, and how many steps its last turn took and files it changed" width="900">
  </picture>
</p>

</details>

## One worktree per branch, from start to merge

Git worktrees let several branches be checked out at once, each in its own
folder. No stashing, no switching. gf makes them, keeps them in view and
brings them back, with or without an agent:

1. **Branch out**: check a new or existing branch out in its own folder, in
   `<repository>-worktrees/` beside the main tree unless you pick another.
2. **Work side by side**: each worktree opens in its own tab, restored at
   launch, with terminals and your editor in the right folder.
3. **See them all**: one panel shows every worktree's state, its unmerged
   commits, and which files it shares with another.
4. **Bring it back**: compare it with its base, take the base's new commits,
   then merge it, and remove the worktree and its branch if you like.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/worktrees-light.png">
    <img src="docs/assets/worktrees.png" alt="gf with three tabs open: the worktrees panel lists six worktrees of one repository (unmerged, editing, in conflict, uncommitted, merged) beside the history graph and a commit's diff" width="900">
  </picture>
</p>

<details>
<summary><b>What the panel shows</b></summary>
<br>

- **State at a glance**: `EDITING` (changed in the last 2 minutes),
  `UNCOMMITTED`, `UNMERGED`, `MERGED`, `BEHIND`, `CLEAN`, `CONFLICT` or
  `MISSING`. `MERGED` also catches squash merges, rebase merges and
  cherry-picks.
- **Overlap warnings**: `⚠ 2 files also changed in feature/search` when
  another worktree changed the same files since the two split and they still
  differ, so merging may conflict. A worktree is also warned when its base branch, checked
  out in another worktree, changed the files it edits.
- **Branch status**: commits not yet in the base (`unmerged`), commits the
  base got since (`new`), and the upstream distance (`↑2 ↓1`) of
  the selected one.
- **Stays on its branch**: gf asks before a linked worktree switches to
  another branch, and can create a new branch without switching.
- **Ready to run**: a new worktree gets the git-ignored files (`.env` …)
  listed in `.worktreeinclude`. The merged ones can be removed together.
- **Your order**: drag the cards to arrange them; gf keeps the order.

</details>

## A complete Git client

gf does the everyday Git work too: stage hunks or single lines, commit,
rebase, cherry-pick, bisect and resolve conflicts, by keyboard or mouse. No
account, no cloud, and no agent required.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/history-light.png">
    <img src="docs/assets/history.png" alt="The history graph of a repository with several branches and tags, a commit's diff, and its actions menu: cherry-pick, revert, squash, interactive rebase, bisect and reset" width="900">
  </picture>
</p>

- From a commit's menu: cherry-pick, revert, reset to it, squash it into its
  parent, check it out, **interactive rebase** (reorder, squash, reword,
  drop) and **bisect**.
- **Drag and drop**: drop a branch on the checked-out branch to merge it or
  rebase onto it, or a commit to cherry-pick it.
- **Conflict resolver** for merges, rebases and cherry-picks. Both sides of
  the whole file stand beside the result, with every change joined across
  them. Take a side, type in the result, or put simple conflicts together at
  once, and undo any step. Saving stages the file and opens the next one.
- **Submodules** and **Git LFS** (track, untrack, pull).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/conflict-light.png">
    <img src="docs/assets/conflict.png" alt="The conflict resolver: the two sides of a file on the left and right, the editable result between them, with each change joined across the three" width="900">
  </picture>
</p>

<details>
<summary><b>Working tree, files, search, shells and pull requests</b></summary>
<br>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/working-tree-light.png">
    <img src="docs/assets/working-tree.png" alt="The working tree: README.md staged, cart.ts selected with its diff, and a commit summary in the commit box" width="900">
  </picture>
</p>

- **History graph** drawn in text with branch and tag labels. Long parent
  lines are cut into links (`↓a1b2c3d`) so the graph stays narrow. One
  search finds commits by message or hash and the histories of files.
- **Working tree**: stage files, hunks or single lines, commit and amend. If
  git has no name and email yet, gf asks for them before the first commit.
- **Diffs** with syntax highlighting, and **blame** for any file. In file
  view, copy unified diffs with their `+` and `-` markers, or copy source
  text from either side of a side-by-side comparison.
- **Files** opens a tab with the working tree's files as folders and the
  picked file beside them, ready to edit. Images are previewed. gf asks
  before you leave edits you have not saved.
- **Find in Files** searches the text of every file in the working tree as
  you type, with files whose name matches listed first.
- **Branches, tags and stashes** in the refs panel: checkout, compare with
  current, new worktree, copy name, delete. A new branch starts at HEAD or at
  any branch you pick from the list.
- **Branch work history**: a branch's or worktree's menu lists only the
  commits the branch made on its own line since it left its base, merges
  left out.
- **Pull and merge requests** of a GitHub or GitLab remote, in a tab
  beside the working tree: read the description, conversation, files and
  checks, comment on lines, review, check one out, and rerun a CI job.
  Creating, editing and merging one open its web page. gf uses an account
  saved in it or the login in Git's credential helper, and asks the server
  nothing until you open the tab.
- **Fetch, pull and push** from the toolbar. A pull that needs a merge or
  rebase asks first, and so does a push that would force.
- **Shells in every tab**: open as many as you like, split them side by side
  and find text in their output. The list beside them shows what each one
  runs, such as `claude` or `codex`, and closing one that still runs a
  program asks first. They stand in a tab beside the working tree or in a
  bottom panel. Programs can copy to the clipboard (OSC 52), and a busy shell
  out of sight costs little: a redrawing program in a hidden shell takes 2.9%
  gf CPU, down from 18% (M5, 120 Hz, 3 runs).
- **Open in your editor**: open the repository or a file in VS Code, Cursor,
  Zed, a JetBrains IDE or another editor gf finds installed, or use a command
  of your own.
- **Right-click menus** on every row, repository tab, sidebar section
  header, remote folder and shell. Destructive entries always come last.
- **Jira links**: give a repository its Jira site and project keys in
  Settings → INTEGRATIONS, and branches and commits that mention an issue
  key (`PROJ-17`) open it from their context menu.

</details>

<details>
<summary><b>Tabs, cloning and accounts</b></summary>
<br>

- **Tabs**, one per repository or worktree, restored at launch, each
  showing its branch. Requests, Files and terminals open as tabs of the main
  area, in an order you can change by dragging.
- **Welcome screen**: open or drag in a local repository, clone by URL, or
  reopen a recent repository.
- **Clone by URL**, or type a name to search the repositories of your saved
  accounts. Clones run in the background, into `~/gf-workspace` by default.
- **HTTPS accounts**: several logins per host. For GitHub and GitLab gf
  links to the token page and asks the service whose token it is before
  saving it. Tokens go to Git's credential helper, so terminal `git` uses
  them too.

</details>

## Reads without starting a process

The `git` CLI starts a new process for each read. gf reads in its own process
with gitoxide, 3 to 590 times faster, and uses it only where contract tests
show the result is the same as `git`'s. Writes go through your own `git`, so
hooks, credentials, LFS and signing behave as they do in your terminal.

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

<details>
<summary><b>Big histories: 80,000 commits in 117 MB</b></summary>
<br>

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

</details>

## Safe by default

- Deleting anything asks first.
- Quitting asks first while a shell runs a program or a git operation is
  still running, and closing a tab while its shell runs one.
- **Undo** also covers stashes, branch and tag deletes and conflict
  resolutions, and survives `git gc`. Push and fetch are not recorded, and
  undoing pushed commits asks first.
- The **command log** shows every git command gf ran, with its output, exit
  status and duration.

## Themes

Studio is the default: proportional text outside code, gray controls and line
icons. Mono uses monospace text, indigo accents and rounded controls; Classic
is a terminal look with warm colors and square controls. Each follows the OS
appearance, or stays fixed as its Dark or Light version. Hover over a theme in
Settings to preview it across the app.

<p align="center">
  <img src="docs/assets/themes.png" alt="Settings, Appearance: miniature previews of the Studio, Mono and Classic themes" width="900">
</p>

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
