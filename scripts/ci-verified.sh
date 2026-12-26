#!/usr/bin/env bash
# Usage: scripts/ci-verified.sh ci <commit>
#
# Exit 0 when <commit> has the same code (everything except *.md, docs/ and
# website/, as ci.yml ignores) as a commit that already passed CI, so running it again would prove
# nothing; exit 1 otherwise. Needs full git history, `gh` and GH_TOKEN. Any
# failure to look runs up means "not verified".
#
#   ci     fmt / clippy / test: a successful ci.yml run. When none passed
#          yet but a ci.yml run on the same code is still going (develop
#          pushed together with the release), it waits for that run and
#          counts it if it passes.
set -uo pipefail

kind="${1:?ci}"
target="$(git rev-parse "${2:?commit}^{commit}")" || exit 1

# Whether <sha> has the same code as the target.
same_code() {
  git cat-file -e "$1^{commit}" 2>/dev/null &&
    git diff --quiet "$1" "$target" -- . ':(exclude)*.md' ':(exclude)docs' ':(exclude)website'
}

candidates() {
  case "$kind" in
    ci)
      gh run list --workflow ci.yml --status success --limit 100 \
        --json headSha -q '.[].headSha'
      ;;
    *) echo "unknown kind: $kind" >&2; exit 1 ;;
  esac
}

while read -r sha; do
  [ -n "$sha" ] || continue
  if same_code "$sha"; then
    echo "$kind already passed on $sha, which has the same code as $target" >&2
    exit 0
  fi
done < <(candidates 2>/dev/null)

[ "$kind" = ci ] || exit 1

# ci.yml runs not finished yet (queued, in progress, waiting).
running() {
  gh run list --workflow ci.yml --limit 30 --json databaseId,headSha,status \
    -q '.[] | select(.status != "completed") | "\(.databaseId) \(.headSha)"'
}

while read -r id sha; do
  [ -n "$id" ] || continue
  same_code "$sha" || continue
  echo "ci is running on $sha, which has the same code as $target: waiting for run $id" >&2
  if gh run watch "$id" --exit-status --interval 30 </dev/null >/dev/null 2>&1; then
    echo "ci passed on $sha (run $id)" >&2
    exit 0
  fi
  echo "ci run $id did not pass" >&2
done < <(running 2>/dev/null)
exit 1
