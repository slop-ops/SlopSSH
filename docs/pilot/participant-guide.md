# Participant guide

**Status: not yet run.**

We are testing SlopSSH, not you. Read and agree to the [consent text](consent.md)
first. Use only the test computer profile and test servers you are given. Do not
use real hosts, passwords or files. You may stop at any time.

Think aloud. The observer will not help unless you ask to give up on a task.

## Facilitator set-up

- Two disposable SSH hosts, "Alpha" and "Beta", saved in the sidebar with
  different prompts, so that input sent to the wrong one is visible.
- On Beta, a file `report-2026.log` in a folder two levels below home.
- A fresh configuration directory for each participant.
- Record the commit, package, OS, window size and keyboard layout.

## Tasks (read one at a time)

1. **Start a shell.** "Open a shell on Alpha and run `hostname`."
2. **Split and switch host.** "Keep Alpha visible. Open Beta beside it, run
   `hostname` on Beta, then run `uptime` on Alpha."
3. **Find a remote file and return.** "Find `report-2026.log` on Beta, tell us
   its size, then go back to the Beta shell you were using."

## Recording sheet

One sheet per participant. Use a code, never a name.

Participant code: ______  Date: ______  Commit/package: ______
OS: ______  Window: ______  Keyboard layout: ______
Experience with SSH clients (none / some / daily): ______

| Task | Completed unaided (yes/no) | Time (s) | Input sent to the wrong host (count, what) | Hesitations and wrong turns | Participant's words |
|---|---|---|---|---|---|
| 1. Start a shell | | | | | |
| 2. Split and switch | | | | | |
| 3. Find a file and return | | | | | |

Time runs from the end of the instruction until the participant says they are
done.

## Pass condition (S6)

With five representative users: at least four of the five complete **each** task
unaided, and **no** input reaches the wrong host.

| Task | Unaided (of 5) | Wrong-host inputs | Met? |
|---|---|---|---|
| 1 | | | |
| 2 | | | |
| 3 | | | |
