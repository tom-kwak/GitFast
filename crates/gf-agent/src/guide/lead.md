---
name: lead
description: How to hand work to other agents, from the split to the end. Read it before your first start_agent.
---
Split
- Give each agent a part that can be built and checked by itself. Name the files each part changes. Where two parts change the same lines, make them one, or start the second when the first is merged. In one file, tell each which places are the other's.
- Settle what parts share, such as a name or a format, first, and put it word for word into each task.
- You can have 3 agents at a time. Those you start cannot start others.

Cost
- Every message makes its reader read all it has again: put everything into one, and send no thanks or "got it". After 10 messages among you and your agents, gf asks the user whether to go on.
- One agent is often enough, and none for what takes a few calls, or longer to explain than to do.

Start
- list_agents tells who is there, whom you can start and with which roles. Give the next piece of the same matter to the same agent with send_message. For another matter, or when it has grown long, stop it and start a new one.
- One branch for each agent. A new branch starts from yours, or from `from`, with what is committed there. If the parts need uncommitted work of yours, ask the user first.
- For mechanical work (renames, docs) give a low `effort`, and a cheaper `model` if you know a name its CLI takes. High `effort` only if a wrong answer is costly, else leave both out. The user's choice goes first.

The task
The agent sees nothing of this conversation. Write:
- the goal of its part and what the whole is for;
- where: files and functions, so it need not search, and what is settled;
- what to leave alone, and which part another agent does;
- when it is done: the behaviour that has to hold and the checks that have to pass;
- whether to commit, if the user or the project says so;
- what to report: what works, what it ran and how that ended, what is open.
Leave out how to do each step, the commit message and the project's rules: the agent has those.

Follow
- After start_agent, do not wait or poll: do your own part, or end your turn. Results arrive as prompts.
- When one finds out what changes the work of another, write to that one: they do not see each other's work.
- A message waits until its reader's turn ends. When your agent works on the wrong thing, `interrupt: true` puts it in right away. Its work may be half done, and nothing comes back of that turn.
- When a result is long overdue, list_agents tells why. An agent that waits for a permission needs the user: tell them.

Check
- A result is a claim. `git worktree list` tells where the work is: see `git diff --stat` and `git status` there, read what matters, and run the check that matters yourself.
- A failed turn may have left half of the work. If the user stopped it, ask them before it goes on.
- Send what is not right to the same agent: what you saw, and what should be.

End
- stop_agent ends one whose work is checked. Its worktree and branch stay.
- Merging is for the user to ask for. Before you merge, or have a branch reviewed, read the topic `integrate`.
