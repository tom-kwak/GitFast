#!/usr/bin/env bash
# Runs the UI sweeps that the changed files can affect (all of them when
# unsure). See README.md.
#
#   tools/sweep/run.sh                 changes against develop (committed or not)
#   tools/sweep/run.sh <ref>           changes against <ref>
#   tools/sweep/run.sh --all           every sweep, every click (before a release)
#   tools/sweep/run.sh --list [<ref>]  print the choice, run nothing
set -euo pipefail

# The slowest first, so none is left running alone at the end.
ALL="two_tabs_and_undo working_tree history merge_conflict file_diff rebase_stopped \
selected_lines bisect find_in_files left_changes rebase_resolved rebase_editor \
conflict_resolver file_editor files_tab welcome"

# The sweep that clicks what this one leaves to it (`sweep_beyond` in
# ui_sweep/sweeps.rs): it has to run too.
beyond() {
  case "$1" in
    selected_lines) echo "file_diff working_tree history" ;;
    file_diff|merge_conflict|rebase_stopped|rebase_resolved) echo "working_tree history" ;;
    working_tree|bisect|left_changes|two_tabs_and_undo|files_tab) echo "history" ;;
  esac
}

# The sweeps a changed file can affect. The first matching rule wins; a file
# no rule knows runs everything, so a new shared file is never skipped.
sweeps_for() {
  case "$1" in
    # Not part of the running app.
    docs/*|*.md|tools/*|.github/*|LICENSE*|*.toml|*.lock) echo "" ;;
    # UI tests, which `cargo test` runs; the sweeps and what drives them
    # are the other files of ui_sweep/.
    crates/gf-app/src/app/ui_sweep.rs|crates/gf-app/src/app/ui_sweep/gitlab_e2e.rs|crates/gf-app/src/app/ui_sweep/worktree_overlap.rs|crates/gf-app/src/app/*_tests.rs|crates/*/tests/*)
      echo "" ;;
    crates/gf-app/src/app/ui_sweep/*) echo "$ALL" ;;
    crates/gf-app/src/features/welcome/*|crates/gf-app/src/features/repo_picker/*)
      echo "welcome" ;;
    crates/gf-app/src/features/find_in_files/*|crates/gf-app/src/app/find_in_files.rs)
      echo "find_in_files files_tab" ;;
    crates/gf-app/src/features/rebase_editor/*)
      echo "rebase_editor rebase_stopped rebase_resolved" ;;
    crates/gf-app/src/features/conflict_view/*)
      echo "conflict_resolver merge_conflict rebase_resolved" ;;
    crates/gf-app/src/features/op_banner/*)
      echo "merge_conflict rebase_stopped rebase_resolved bisect left_changes" ;;
    crates/gf-app/src/features/diff_view/*|crates/gf-app/src/features/code_view/*|crates/gf-app/src/features/blame_view/*)
      echo "file_diff selected_lines working_tree find_in_files file_editor files_tab" ;;
    crates/gf-app/src/app/edit_file.rs) echo "file_editor find_in_files files_tab" ;;
    crates/gf-app/src/features/files/*|crates/gf-app/src/app/files.rs) echo "files_tab" ;;
    crates/gf-app/src/features/changes/*|crates/gf-app/src/features/commit_box/*)
      echo "working_tree file_diff selected_lines merge_conflict" ;;
    crates/gf-app/src/features/history/*|crates/gf-app/src/features/sidebar/*)
      echo "history working_tree" ;;
    crates/gf-app/src/features/tabs/*|crates/gf-app/src/features/tab_list/*|crates/gf-app/src/features/tab_switcher/*|crates/gf-app/src/features/undo_list/*)
      echo "two_tabs_and_undo history" ;;
    crates/gf-app/src/features/worktrees/*|crates/gf-app/src/features/terminal/*|crates/gf-app/src/features/status_line/*|crates/gf-app/src/features/command_log/*|crates/gf-app/src/features/toolbar/*)
      echo "history working_tree two_tabs_and_undo" ;;
    # Settings and dialogs are reached from every base screen: the two
    # plain ones cover them.
    crates/gf-app/src/features/settings_view/*|crates/gf-app/src/features/dialog/*|crates/gf-app/src/features/context_menu/*|crates/gf-app/src/features/prompt/*)
      echo "history working_tree welcome" ;;
    # Everything else (app core, widgets, theme, nav, the other crates).
    *) echo "$ALL" ;;
  esac
}

mode=run
base=""
for arg in "$@"; do
  case "$arg" in
    --all) mode=all ;;
    --list) mode=list ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
    *) base="$arg" ;;
  esac
done

cd "$(git rev-parse --show-toplevel)"
if [ -z "$base" ]; then
  base=develop
  git rev-parse --verify -q "$base" >/dev/null || base=main
fi

if [ "$mode" = all ]; then
  chosen="$ALL"
else
  # SWEEP_FILES (one path per line) stands in for git's list, to try the rules.
  if [ -n "${SWEEP_FILES:-}" ]; then
    files=$SWEEP_FILES
  else
    files=$( { git diff --name-only "$base"...HEAD; git diff --name-only HEAD; git ls-files --others --exclude-standard; } | sort -u )
  fi
  chosen=""
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    chosen="$chosen $(sweeps_for "$file")"
  done <<< "$files"
  for name in $chosen; do chosen="$chosen $(beyond "$name")"; done
  picked=" $(echo $chosen) "
  chosen=""
  for name in $ALL; do
    case "$picked" in *" $name "*) chosen="$chosen $name" ;; esac
  done
fi

chosen=$(echo $chosen)
if [ -z "$chosen" ]; then
  echo "No changed file reaches a screen: no sweep to run."
  exit 0
fi
count=$(echo $chosen | wc -w | tr -d ' ')
echo "Sweeps ($count of $(echo $ALL | wc -w | tr -d " ")): $chosen"
[ "$mode" = list ] && exit 0

# With the environment cleared, as tests run it, macOS' /usr/bin/git looks
# Xcode up each time (over 200 ms a command where the real git takes 6).
if [ "$(command -v git)" = /usr/bin/git ] && command -v xcrun >/dev/null; then
  real=$(xcrun -f git 2>/dev/null || true)
  [ -x "$real" ] && export PATH="$(dirname "$real"):$PATH"
fi

[ "$mode" = all ] || export GF_SWEEP_QUICK=1

# Built once; then each sweep is a process of its own, some at a time.
cargo test -q -p gf-app --no-run
cores=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo "${NUMBER_OF_PROCESSORS:-4}")
jobs=${GF_SWEEP_JOBS:-$((cores * 7 / 10))}
[ "$jobs" -ge 1 ] || jobs=1
logs=$(mktemp -d)
export logs
started=$(date +%s)
one='
  start=$(date +%s)
  test=app::ui_sweep::sweeps::sweep_$1
  if cargo test -q -p gf-app -- --ignored --nocapture --exact "$test" >"$logs/$1" 2>&1 \
    && grep -q "1 passed" "$logs/$1"; then
    echo "ok      $1 ($(($(date +%s) - start))s)"
  else
    touch "$logs/$1.failed"
    echo "FAILED  $1 ($(($(date +%s) - start))s)"
  fi'
printf '%s\n' $chosen | xargs -P "$jobs" -n 1 bash -c "$one" sweep
echo "$count sweeps in $(($(date +%s) - started))s"

failed=0
for mark in "$logs"/*.failed; do
  [ -e "$mark" ] || continue
  failed=1
  echo
  echo "== $(basename "$mark" .failed): last lines of ${mark%.failed}"
  tail -n 40 "${mark%.failed}"
done
[ "$failed" = 0 ] && rm -rf "$logs"
exit "$failed"
