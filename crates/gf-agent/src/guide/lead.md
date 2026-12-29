---
name: lead
description: How to hand work to other agents, from the split to the end. Read it before your first start_agent.
---
Split
- Give each agent a part that can be built and checked by itself. Look at the code first and name the files each part changes. Where two parts change the same lines, make them one part, or start the second when the first is merged. The same file in other places will do, if each task says which places belong to the other.
- Settle what several parts share, such as a name, a type or a format, before they start, and put it word for word into each task.
- Do yourself what takes longer to explain than to do.
- You can have 5 agents at a time. Those you start cannot start others.

Start
- list_agents tells who is there, whom you can start and with which roles. An agent you started that knows the matter gets the next piece with send_message: a new one has to read everything again.
- One branch for each agent. A new branch starts from yours, or from `from`, with what is committed there and nothing else. If the parts need work of yours that is not committed, ask the user first.
- Leave `model` and `effort` out, unless the user named one or the part is clearly simpler or harder than usual.

The task
The agent sees nothing of this conversation. Write:
- the goal of its part and what the whole is for;
- where: the files and functions you know of, and what is settled already;
- what to leave alone, and which part another agent does;
- when it is done: the behaviour that has to hold and the checks that have to pass;
- whether to commit, if the user or the project says so;
- what to report: what works, what it ran and how that ended, what is open.
Leave out how to do each step, how to write the commit message, and the project's rules: the agent has those.

Follow
- start_agent and send_message return at once. Do not sleep, wait or call list_agents in a loop: do your own part, or tell the user what is under way and end your turn. Each result arrives as a new prompt.
- When one finds out what changes the work of another, write to the other: they do not see each other's work.
- A message waits until the turn of its reader ends. When an agent you started works on the wrong thing, `interrupt: true` stops that turn and puts the message in right after. Its work may be half done, and nothing comes back of that turn.
- When a result is long overdue, list_agents tells what the agent is doing. One that waits for a permission needs the user: tell them.

Check
- A result is a claim. `git worktree list` tells where the work is: read the diff there, with `git status` for what is not committed, and run the check that matters yourself.
- A turn that failed may have left half of the work. If the user stopped it, ask them before you have it go on.
- Send what is not right to the same agent: what you saw, and what should be.

End
- stop_agent ends one whose work is checked and for whom you have no more. Its worktree and branch stay.
- Merging is for the user to ask for. Before you merge, or have a branch reviewed, read the topic `integrate`.
