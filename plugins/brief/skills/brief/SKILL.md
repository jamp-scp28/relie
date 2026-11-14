# Skill: Brief
**Description:** Reads Relie's state for a project mid-turn: its goals and groups, their status and last events, gates (commit / push / promote), file claims, lessons from reopened goals, declined steps.

Relie keeps the state of the work in its database, not in .md files. You get the default brief when your session
starts; call the tool when you need more than that (an older event, a closed goal, the declined list).

## Tool
- `brief.ps1 -Project <name>`: the default brief (about 40 lines).
- `-Goal 12`: one goal only, with its claims and gates.
- `-Only goals,gates,events,claims,lessons,declined,recent,loose`: just those sections. `-Only declined` lists the
  steps the user dismissed (30 days); don't propose them again.
- `-Since 30d`: events from further back (default 7 days). `-All`: also goals closed in the last 30 days.
- `-Tldr`: only the goal lines.

## Reading it
- `goal #N [status]`: open, working (a session runs), waiting (a Decision is open), blocked, done, reopened, dropped.
  Rust sets most of these. You may only declare `<goal-status>blocked: reason</goal-status>` or
  `<goal-status>reopen: reason</goal-status>`; done is proposed with `[Done] <evidence>` in your next steps.
- `gates:` need the user's tap. Don't commit, push or release on your own because a gate is listed.
- `group ... Loose`: deadlines, stray steps and parked ideas with no goal.
- There's no handoff file to rewrite: Relie records what happens.
