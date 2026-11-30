# Start here

Notes written by Claude Code for rereading later. They record scoping, research and plans that are not yet built. Once something is built and agreed, the record of it belongs in `DESIGN.md` at the repo root, which stays the source for how the app works.

## Notes

| File | What it covers | Written |
|---|---|---|
| [windows-port-and-ssh-scope.md](windows-port-and-ssh-scope.md) | Windows port and SSH-to-tmux feature: psmux findings, the spike, Mac groundwork, order of work | 2026-11-29 |
| [ipad-port-scope.md](ipad-port-scope.md) | iPad app: what changes, order of work, what is built | 2026-11-29 |

## Current state (2026-11-29)

- The macOS app is built through all four steps in `DESIGN.md`.
- SSH targets, the probe script, the Windows preparations and the in-app hooks prompt are built on the Mac and pushed (`6bda0a0`).
- Open decision: psmux or WSL as the Windows backend. A psmux spike on the Windows machine decides it: run `node scripts/tmux-probe.mjs --bin psmux` there.
- iPad: the user chose a native app (2026-11-29). Steps 1 and 2 are committed (`9969ce0`): SSH from inside the app, and the app running on the iPad simulator. Step 3, the login screen, is committed (`c50d898`). Step 4, touch and the key row, is committed and pushed (`9e43ffa`); the user tried it and found it good. Step 5, leaving and coming back, is committed and pushed (`9e962b3`). Step 6: the app is installed on the user's real iPad (free account, 7 days) and waits for them to try it; the preparations for that are uncommitted. See `ipad-port-scope.md`.
