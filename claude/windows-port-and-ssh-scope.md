# Windows port and SSH: scope notes

Written 2026-11-29 from a scoping conversation. Nothing here has been built yet. Nothing was run on Windows; every psmux claim comes from its 3.4.0 docs, not from a running copy.

## Progress

- 2026-11-29: steps 1 to 3 of "Order of work" are built on the Mac and described in `DESIGN.md` ("Where tmux runs" and "Running off the Mac"). The Windows parts were not compiled or run. Next is step 4, the psmux spike on the Windows machine: `node scripts/tmux-probe.mjs --bin psmux`.
- 2026-11-29: the app now asks before installing Claude Code hooks on the machine tmux runs on, and installing twice changes nothing (`src-tauri/src/hooks.rs`, described in `DESIGN.md`). It works through shell commands, so it covers this Mac and SSH hosts but not a local Windows machine; the Windows hook is still to be designed after the spike.
- Not yet tested: the picker and panel buttons by hand, a password or host-key prompt, a connection that drops rather than detaches, the hooks prompt on screen and its install over SSH, and any Windows compile.
- Found while building: without `-u` and without a UTF-8 locale, tmux replaces the tabs between format fields with underscores. The app always passes `-u`; anything else that parses tmux output over SSH must too.
- Found while building: `run-shell` output on a control client arrives as a plain line after the reply block, not inside it.

## What was asked

1. A Windows port of ravelall that runs locally.
2. A separate feature on both platforms: attach to a tmux session over SSH.

## Where the decision stands

- First choice was WSL (real tmux inside WSL, app drives it through `wsl.exe`).
- Reversed the same day: Claude Code sessions run in PowerShell today and should stay there. WSL would mean moving repos into WSL, a second Claude Code install, and building Windows-native projects through `.exe` calls.
- Current plan: **spike psmux first** on the Windows machine. WSL stays the fallback if the spike fails.

## How the app talks to tmux today

- Terminal client: `tmux attach` in a pseudo-terminal, bytes passed to xterm.js (`src-tauri/src/pty.rs`).
- Control client: `tmux -C attach -f no-output,ignore-size`, which reports changes and runs commands (`src-tauri/src/control.rs`).
- Bird state: per-pane tmux options written by the hook script (`@ravelall_state`, `@ravelall_pid`, `@ravelall_name`, `@ravelall_watch`, `@ravelall_transcript`, `@ravelall_ask`). The control client subscribes to them.

Five places assume tmux is on the same machine as the app:

| Place | Assumption |
|---|---|
| `find_pty_client`, `control.rs:148` | Finds the terminal client by matching a local process id |
| `process_exists`, `control.rs:432` | Checks the agent is alive with `libc::kill`; local-only and does not compile on Windows |
| `oneshot`, `control.rs:133` and `pty.rs:61` | Starts a new tmux process per command; over SSH that is a new connection each time |
| "Ask the cat" files, `control.rs:628` | Index, prompt and launcher are written to the local cache folder, but the session that reads them runs on the tmux host |
| `tmux_bin`, `pty.rs:30` | Searches local Homebrew paths |

Also local-only: the app quits when its tmux client ends (`pty.rs:160`), and `hooks/install.mjs` needs Node and writes the repo's absolute path.

## psmux: what its docs say

psmux is a Windows-native tmux clone in Rust (MIT, https://github.com/psmux/psmux). It runs one server process per session.

| What the app relies on | psmux 3.4.0 docs |
|---|---|
| Control mode, `%begin`/`%end` framing, window and layout notifications | Supported |
| `refresh-client -B` subscriptions, checked about once a second | Supported |
| `TMUX` and `TMUX_PANE` set inside panes | Supported |
| `-L` for a separate server | Supported |
| `select-pane -T`, and titles set by programs | Supported; program-set titles need `allow-set-title`, off by default |
| Per-pane user options (`set-option -p @ravelall_state`) | **Refused.** Only `remain-on-exit` and `@mouse-force` exist at pane scope; user options are session-wide |
| `attach -f no-output,ignore-size` | Not documented; `refresh-client -f` honours only `pause-after` and `no-pause` |
| `pane_left`, `pane_top`, `window_active` | Not listed (docs say "140+ format variables" without a full list) |
| `status off`, `switch-client` in control mode | Not listed |
| `send-keys -K -c`, clipboard copy through OSC 52 | Not mentioned |

Other points from the docs:

- Control mode accepts only a subset of commands; others return `%error unknown command`.
- A control client that reads too slowly is disconnected after a 5 second write timeout unless it sets `pause-after`.
- The docs name PowerShell 7 as required for the Claude Code integration.

The per-pane option gap is the big one: every bird's state lives there. On psmux the state needs a new home, for example session options keyed by pane id, or state files the app watches. The hook script also needs a Windows version, since it uses `ps` to find the agent's process.

## The spike: what it has to answer

1. Which of the commands in the table above actually work on a running psmux.
2. Where bird state can live. If a fallback store also works on real tmux, both backends can share it.
3. How Claude Code looks inside psmux: rendering, mouse, resize, clipboard copy. Running psmux in VS Code's terminal on Windows is a fair proxy, since it uses xterm.js over the same Windows pseudo-terminal layer.
4. Whether a real Claude Code hook in PowerShell sees `TMUX_PANE`, and which shell runs it.

## Groundwork to do on the Mac first

Useful whatever the spike finds:

1. **Probe script.** A Node script that runs every tmux command the app depends on against a chosen binary and prints pass or fail per item. Build and validate it here against real tmux 3.8 on a throwaway server; run it on Windows against psmux. It should cover:
   - control client attach with `-f no-output,ignore-size`, whether pane output still arrives, reply framing
   - the exact window and pane formats from `control.rs`, including `pane_left`, `pane_top` and the nested zoom condition
   - the `%*` subscription on state and pane title
   - per-pane user options (set, unset, read) and the fallback stores
   - `status off` and its undo, `select-window`, `new-window` with a command, `select-pane -T`, `list-clients` with `client_pid`, `-L`
   - `TMUX_PANE` inside a pane

   The same script can later check a remote host's tmux for the SSH feature.
2. **Windows compile hygiene.** Replace the `libc::kill` check with a cross-platform one; stop assuming `HOME` and `$SHELL`; bind text size and paste to Ctrl on Windows (`src/main.ts:72` uses Cmd); add Windows fonts to the font lists. A `cargo check` for the Windows target may work from the Mac; not tried.
3. **SSH-side refactor.** Make the tmux command a prefix (local, or `ssh host --`), and stop finding the terminal client by local process id. Keep one-off commands switchable per backend, because psmux's control mode accepts only a subset.

Wait for the spike before touching:

- the state store
- the hook script

## SSH feature

- Use the system `ssh` binary, so `~/.ssh/config`, agents and jump hosts keep working.
- The terminal connection can prompt for a password in the window. The control connection has no terminal: on the Mac it can reuse the first connection (ControlMaster); Windows OpenSSH lacks that as far as I know, so it needs key or agent login there.
- A small picker for local or host plus session, replacing `RAVELALL_TMUX_SOCKET` and `RAVELALL_SESSION`.
- Offer to reconnect when the connection drops, instead of quitting.
- The hook script must be installed on the remote host. It is plain `sh`, so it runs as is on Linux or macOS.
- Remote tmux must be 3.2 or newer for the client flags and subscriptions. Ubuntu 20.04 ships 3.0a.
- The agent liveness check has to run on the remote host; tmux's `run-shell` can do it.
- "Ask the cat" stays local-only in the first version.

## If the fallback is needed: WSL

- The app adds a `wsl.exe --` prefix; tmux, the hook script and the control client stay as they are.
- Windows programs are reachable from WSL by default (`powershell.exe`, `/mnt/c`).
- Drawbacks:
  - Files under `/mnt/c` are slow from WSL and file watching there is unreliable, so repos have to move into WSL.
  - WSL has its own `~/.claude` (settings, hooks, login), and session history does not carry over.
  - It needs a second toolchain.
  - Windows-native builds go through `.exe` calls with path translation.
  - WSL reaching Windows `localhost` needs mirrored networking.
- The Windows build of ravelall is itself Windows-native, so its repo and `tauri dev` stay on the Windows side under either backend.

## Order of work

1. Probe script, on the Mac.
2. Windows compile hygiene and the SSH-side refactor, on the Mac.
3. SSH on the Mac.
4. Run the spike on the Windows machine. This is where development has to move; the Windows app cannot be built or tested from the Mac.
5. Windows backend: psmux if the spike passes, WSL otherwise.
6. SSH on Windows.

Windows machine needs: psmux, PowerShell 7, Node, Rust with the MSVC toolchain and Visual Studio Build Tools, and this repo.

## Sources

- https://github.com/psmux/psmux
- https://docs.rs/crate/psmux/latest/source/docs/compatibility.md
- https://docs.rs/crate/psmux/latest/source/docs/control-mode.md
- https://docs.rs/crate/psmux/latest/source/docs/claude-code.md
- https://docs.rs/crate/psmux/latest/source/docs/mouse-ssh.md
