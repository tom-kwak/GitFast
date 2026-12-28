---
name: integrate
description: How to bring the branches of several agents together and have them reviewed. Read it when their results are in.
---
Merge, commit and push only as far as the user asked for it. If they did not, report the branches and what check_merge says of them.

Before you merge
- check_merge with all the branches tells which conflict, with `into` and with each other. It counts what is not committed, except inside submodules, and changes nothing.
- git merges commits only. Have each agent commit its own work first: it knows what belongs to it. Do not copy its changes over by hand, or its branch stays behind and conflicts later.
- A branch is checked out in one worktree at a time. Merge by name in the worktree that has the target branch, and do not switch branches in the worktree of an agent.

Conflicts
- Resolve yourself what is plain from both sides, such as lines that both added in one place. For the rest, let the agent that built one side do it in its own worktree: have it merge the other branch into its own, and tell it what the other change is for and that both have to hold.
- One after the other: the next has to see how the last was resolved.

Merge
- One branch at a time, first the one that others build on. Run the tests after each, so that you know which one broke them.
- No conflict does not mean that the parts work together. Look for what git cannot see: a function that one renamed and another calls, a format that one writes and another reads, the same thing built twice.
- Then try the whole as the user will use it.

Review
- Have it done by an agent that did not build it, on a new branch with `from` set to the one to review. That has only what is committed; for the rest, put the path of the worktree into the task.
- Tell it what the change is meant to do, which branch to compare with, and to report without editing. Do not tell it what you think of the change.
- Check a finding before you pass it on. The agent that built the part mends it, and the reviewer, who knows the change by now, looks again.

At the end
- Leave worktrees and branches where they are, unless the user wants them removed.
