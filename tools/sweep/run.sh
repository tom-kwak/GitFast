#!/usr/bin/env bash
# Runs the UI sweeps that the changed files can affect (all of them when
# unsure). See README.md.
#
#   tools/sweep/run.sh                 changes against develop (committed or not)
#   tools/sweep/run.sh <ref>           changes against <ref>
#   tools/sweep/run.sh --all           every sweep (what the release does)
#   tools/sweep/run.sh --list [<ref>]  print the choice, run nothing
set -euo pipefail

ALL="welcome history working_tree merge_conflict rebase_stopped bisect two_tabs_and_undo \
file_diff selected_lines rebase_editor left_changes conflict_resolver rebase_resolved \
find_in_files"

# The sweeps a changed file can affect. The first matching rule wins; a file
# no rule knows runs everything, so a new shared file is never skipped.
sweeps_for() {
  case "$1" in
    # Not part of the running app.
    docs/*|*.md|tools/*|.github/*|LICENSE*|*.toml|*.lock) echo "" ;;
    # The sweeps themselves.
    crates/gf-app/src/app/ui_sweep*) echo "$ALL" ;;
    crates/gf-app/src/features/welcome/*|crates/gf-app/src/features/repo_picker/*)
      echo "welcome" ;;
    crates/gf-app/src/features/find_in_files/*|crates/gf-app/src/app/find_in_files.rs)
      echo "find_in_files" ;;
    crates/gf-app/src/features/rebase_editor/*)
      echo "rebase_editor rebase_stopped rebase_resolved" ;;
    crates/gf-app/src/features/conflict_view/*)
      echo "conflict_resolver merge_conflict rebase_resolved" ;;
    crates/gf-app/src/features/op_banner/*)
      echo "merge_conflict rebase_stopped rebase_resolved bisect left_changes" ;;
    crates/gf-app/src/features/diff_view/*|crates/gf-app/src/features/code_view/*|crates/gf-app/src/features/blame_view/*)
      echo "file_diff selected_lines working_tree find_in_files" ;;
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
  chosen=$(printf '%s\n' $chosen | sort -u | tr '\n' ' ')
fi

chosen=$(echo $chosen)
if [ -z "$chosen" ]; then
  echo "No changed file reaches a screen: no sweep to run."
  exit 0
fi
count=$(echo $chosen | wc -w | tr -d ' ')
echo "Sweeps ($count of $(echo $ALL | wc -w | tr -d " ")): $chosen"
[ "$mode" = list ] && exit 0

filters=()
for name in $chosen; do filters+=("sweep_$name"); done
exec cargo test -p gf-app -- --ignored "${filters[@]}"
