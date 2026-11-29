# Start here

Notes written by Claude Code for rereading later. They record scoping, research and plans that are not yet built. Once something is built and agreed, the record of it belongs in `DESIGN.md` at the repo root, which stays the source for how the app works.

## Notes

| File | What it covers | Written |
|---|---|---|
| [windows-port-and-ssh-scope.md](windows-port-and-ssh-scope.md) | Windows port and SSH-to-tmux feature: psmux findings, the spike, Mac groundwork, order of work | 2026-11-29 |

## Current state (2026-11-29)

- The macOS app is built through all four steps in `DESIGN.md`.
- Next: a Windows port and an SSH feature. Nothing built yet.
- Open decision: psmux or WSL as the Windows backend. A psmux spike on the Windows machine decides it.
- First piece of work: the probe script described in the scope note.
