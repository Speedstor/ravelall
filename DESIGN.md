# Cat and birds over tmux: design decisions

The project is called ravelall. It was called stariie until 2026-11-28, when everything in the repo was renamed: the app, its identifier (`dev.ravelall.app`), the hook script, the tmux pane options (`@ravelall_…`) and the environment variables (`RAVELALL_…`). The repo folder was renamed to `~/storage/github/ravelall` the same day; the hooks in `~/.claude/settings.json` hold its absolute path, so run `npm run install-hooks` again after moving it.

Status: design agreed in conversation on 2026-11-28. All four build steps exist as of 2026-11-28: terminal showing tmux, control client and own tab bar, hooks and agent states, and the birds and cat (`src/overlay.ts`; sprites in `src/birds.ts` and `src/cat.ts`, preview at `/sprites.html` on the dev server). Sketch: https://claude.ai/artifact/Rpzuf4uMSbj9Y7sevDqumL

## Idea

A terminal window running tmux, with small characters drawn over it that show what the coding agents in each pane are doing. Inspired by https://github.com/ryannli/tiny-roommate (a Tauri desktop pet), but the pet gets its information from tmux and agent hooks instead of screenshots and model calls.

## Birds: one per agent

- One bird per running agent instance.
- Colour identifies the instance. It does not carry state. Amber is reserved for "needs you" and is never a bird colour.
- Each bird has a name tag above it, in its own colour.
- The name is the tmux pane title. Claude Code is allowed to set that title itself, so names follow whatever it writes. The user can also rename the pane title by hand.
- Three states only, shown by pose and icon:
  - working: standing still (changed 2026-11-28 from pecking; the peck sprite stays in `src/birds.ts`, unused)
  - waiting on the user: hopping, with `!`
  - idle: asleep, with `zz`
- Size about 40x32 px, drawn as vector shapes in code so they export at any pixel density.
- The birds are crows (added 2026-11-28), drawn from the reference photos credited below. Sprites exist for standing, pecking, hopping, sleeping and flying, the last for moving between a tab and a pane.
- The crow is all black and carries its instance colour on its beak and feet (decided 2026-11-28, over a hooded crow with the colour on its vest).

## Where birds sit

- The user looks at one tmux window at a time. Birds cover every window.
- Hidden window: its birds perch above that window's tab in the bottom bar, in pane order. The tab widens to fit them. A window can hold several birds.
- Visible window: its birds move to their own panes, sitting on a small ledge in the pane's top-right corner. The tab shrinks back.
- A window with a waiting bird gets an amber tab. A visible waiting pane gets an amber border.
- Windows with no agent have no bird.
- The bar shows a count as fallback, for example "5 birds · 1 waiting".

## Nothing may cover the Claude Code input box

- A perch strip 48 px tall sits between the terminal and the tab bar. Tab birds and the cat live there. Changed 2026-11-28 from 80 px, which left too much empty space.
- Pane birds sit inside their own pane's top corner, not on the border, so they never cover the pane above.

## Cat

- The cat is 48x36 px, so it fits the 48 px strip, and is drawn as vector shapes in the same flat style as the crows (decided 2026-11-28; replaces the earlier 96x72 pixel cat). It is cream, never amber. Sprites exist in `src/cat.ts` for sitting, walking, sleeping, playing and being dragged. Not the tiny-roommate sprite sheets.
- Free-form the rest of the time: wanders, sleeps, plays, can be dragged.
- When a bird starts waiting, the cat breaks off, walks over and sits: beside the bird if its window is hidden, on that window's tab if the window is open.
- The cat always stays on the bottom bar. It never goes up to a pane.
- The cat never talks. No speech bubble, no text.
- Dragging the cat dismisses the current waiting alerts. Assumed, not confirmed: the bird keeps its `!`, the cat does not re-announce dismissed birds, and a bird that starts waiting later brings the cat back.
- Several waiting at once: oldest first (assumed, not confirmed).

## Step 4 as built (2026-11-28)

Choices made while building, not yet confirmed by the user:

- Colours: six (blue, green, pink, purple, teal, grey). A new agent takes the colour the fewest current birds wear. The colour belongs to the tmux pane and is remembered across app restarts for as long as the pane exists.
- Name tags: the pane title without Claude Code's leading status glyph, cut with an ellipsis at 60 px above a tab and at 24 characters in a pane. Each bird above a tab gets a 64 px slot.
- Renaming a bird (asked for by the user 2026-11-28): double-click its name tag, type, Enter. The name is kept as the tmux pane option `@ravelall_name` and wins over the pane title, so Claude Code's title updates no longer change the tag. An empty name goes back to the pane title. The name belongs to the pane: it survives an app restart, and a new agent started in the same pane inherits it.
- Bird options (asked for by the user 2026-11-28): a click on a bird brings up a small menu beside it: set to waiting, working or idle (the current state is left out), and rename. Another click on the bird, a click elsewhere or Escape puts it away. A state set here is written to `@ravelall_state` like a hook's, so the agent's next hook replaces it; in a pane with no agent it stays.
- "I'm waiting on it" (asked for by the user 2026-11-28): a menu item on a bird whose agent has not finished. When the agent then finishes, the bird goes to waiting (hop, `!`, amber border, cat) instead of idle, and stays there until the agent is given a new prompt. The tag shows an hourglass until then; the menu item becomes "Stop waiting on it". Kept as the pane option `@ravelall_watch`: `1` while armed, `done` once the agent has finished (so that the `idle_prompt` notification a minute later does not put the bird to sleep), removed by the next working hook, by a new conversation, or by setting a state by hand. The hook script does the switch, so it also happens while the app is closed.
- Asking about the other sessions (asked for by the user 2026-11-28): a click on the cat makes it alert for 8 seconds and brings out a "+" button beside it; a second click or a drag puts it away. The button opens a tmux window `ask` running an interactive Claude Code session, which the hooks turn into a bird like any other.
  - The app keeps an index file of the sessions (name, state, tmux window, folder, transcript path) in its cache folder, `~/Library/Caches/dev.ravelall.app/sessions-<app pid>.md`. The new session is told, through an appended system prompt, where the index is and that it may open a transcript when a question needs it.
  - The session is started with `--tools Read,Grep,Glob`, so it can read and search but not change or run anything, and with `--add-dir` for the cache folder and for `~/.claude/projects`, where the transcripts are. It runs in `~/storage/claude` (the user's choice; `RAVELALL_ASK_DIR` names another folder, and the cache folder stands in if the folder is missing).
  - The hook script now also records the transcript path (`@ravelall_transcript`) and marks the cat's session (`@ravelall_ask`, from the `RAVELALL_ASK` environment variable) so that it is left out of its own index. A session's transcript path is unknown until its next hook event after this change.
  - This reverses two earlier lines for this one feature: the app now starts a model session, but only when the user asks; and the cat still never talks, the answer comes from the new bird's terminal.
- A zoomed pane hides the other panes of its window, so their birds perch above the tab until the zoom ends.
- Birds fly only when they change between a tab and a pane. Asked for by the user 2026-11-28: after a window switch each bird waits a moment (0.35 to 0.8 s, different per bird), then speeds up, flaps along a shallow arc with a bob on every wing beat, and slows down to land. A flight takes 1.1 to 2.6 s depending on distance (slowed to half speed at the user's request).
- The amber border of a waiting pane is a 1 px line just inside the pane's cells.
- The cat wanders only in the right seventh of the strip, and a small fence marks the left end of that yard (decided by the user 2026-11-28). Not confirmed: an alert still brings the cat out past the fence to a tab; when the alert ends, or after being dropped outside, it walks back.
- Cat free time: strolls to a random spot in the yard, then sits (4 to 12 s), sleeps (20 to 60 s) or plays (3 to 6 s). It hurries to an alert. Beside a perched bird it sits on the side with no other bird, facing it.
- The cat can be lifted anywhere in the window while dragged and drops back to the strip when released. Asked for by the user 2026-11-28: a release with a flick throws it. It keeps half the pointer's speed, capped so it rises at most about 265 px (lowered at the user's request, the first version went too high), rises hanging as it was held, spreads all four legs near the top (`spread` pose in `src/cat.ts`), glides down slowly and lands in a short crouch. It bounces weakly off the window's sides and stops at the top. A press without movement is not a drag and dismisses nothing.

Known gaps:

- Pane positions assume tmux's status line is at the bottom. With `status-position top`, pane birds and amber borders sit one row too high.
- tmux popups and menus are not known to the app, so a pane bird draws over them.

## Architecture (proposed 2026-11-28; built as described, with the changes noted)

Decided by the user: own window using xterm.js; the bottom bar is drawn by the app. Changed 2026-11-28: tmux's own status line stays on as well, so both bars show. Changed back later the same day: the app turns tmux's status line off for the session it shows (`status off` on that session, removed again when the app quits) and its own bar shows the time and date at the right end. The session looks the same from any other terminal attached to it while the app runs, and a crash leaves the line off; `tmux set -u status` brings it back.

Proposed shape, a Tauri app:

- Rust backend
  - PTY client: runs `tmux attach` in a pseudo-terminal and passes bytes both ways to xterm.js.
  - Control client: a second tmux client in control mode (`tmux -C attach`), with client flags so it neither affects window size nor receives pane output. It reports window and layout changes, answers queries (window list, pane positions, pane titles) and runs commands (select a window when a tab is clicked, rename a pane).
  - Agent state (changed 2026-11-28, replaces the proposed hook listener socket): Claude Code hooks run `hooks/ravelall-hook.sh`, which stores the state as the tmux pane option `@ravelall_state` on the pane named by `TMUX_PANE`. The control client subscribes to that option and the pane title. Reasons: the state lives in tmux, so it survives an app restart, and there is no socket to find or keep alive. Cost: tmux checks subscriptions about once a second, so a change can take up to a second to show.
  - State store: the control client re-reads the window and pane lists on every change (window, position, size, title, agent state per pane) and pushes them to the window.
- App window (webview)
  - One xterm.js instance showing tmux as usual. It gets the window height minus the strip and bar.
  - An overlay above xterm.js for pane-corner birds, placed from pane cell coordinates times cell size.
  - The perch strip and tab bar as ordinary page elements below the terminal, outside the terminal grid.

Rejected: full control mode with one xterm.js per pane (the iTerm2 approach). It means re-implementing pane layout and borders, and tmux does not send its own output, such as copy mode, to control clients.

Build order: terminal showing tmux; control client and own tab bar; hooks and bird states; overlay birds and cat.

## Where tmux runs: this computer or SSH (built 2026-11-29)

Not yet confirmed by the user; built in one pass with the choices below.

- A target is this computer or an SSH host (`src-tauri/src/target.rs`). Everything that starts tmux asks the target how: locally it runs `tmux`, over SSH it runs the system `ssh` with tmux as the remote command. The system `ssh` is used so that `~/.ssh/config`, agents and jump hosts work as in a terminal.
- Picking: the session name at the left end of the bar is a button. It lists this computer, the hosts named in `~/.ssh/config` and a field for `user@host`, with an optional session name. An SSH choice is remembered and opened again at the next launch; choosing this computer forgets it. `RAVELALL_SSH=<host>` picks a host when nothing is remembered. `RAVELALL_SSH_ARGS` adds arguments to every ssh (used for testing with `-F`). `RAVELALL_TMUX_SOCKET` and `RAVELALL_SESSION` apply on whichever machine tmux runs.
- Only the terminal's connection logs in, so a password or host-key question shows in the window. The control client and one-off commands go through that connection (OpenSSH connection sharing, socket in `/tmp/ravelall-<uid>/`) and never log in by themselves. Windows' OpenSSH has no connection sharing; that case is not built.
- Finding the terminal client: locally by the child's process id, as before. Over SSH the remote command prints its process id in a private escape sequence (OSC 7770) just before it becomes tmux, and the app reads it from the terminal output.
- Agents that died: locally the app checks the process itself. Over SSH it has tmux run `kill -0` on its own machine (`run-shell`), and tmux prints `ravelall-gone <pane>` on the control client when the process is gone.
- When a remote terminal client ends (detached, login failed, connection lost) the window stays open and offers Reconnect, This computer and Quit. A local client ending still quits the app. Over SSH the control client watches for the terminal client detaching, because the shared connection otherwise stays open and the app would not notice.
- tmux on the other machine must be 3.2 or newer. An older one still shows in the terminal; the bar says it is too old for birds.
- Not over SSH yet: the session started from the cat (its files would have to be on the other machine), so the "+" beside the cat is hidden.
- Hooks on the other machine: `npm run install-hooks -- --ssh <host>` copies the hook script to `~/.local/share/ravelall/` there and edits that machine's `~/.claude/settings.json`.
- Changing Claude Code's hooks always asks first (decided by the user 2026-11-29): the installer prints the file, what it adds and removes and where the backup goes, and writes only after a yes (`--yes` skips the question for scripts). The app never edits hooks unasked.
- The app's own prompt (asked for by the user 2026-11-29, `src-tauri/src/hooks.rs`): once the control client is up, the app checks the machine tmux runs on. If a hook the birds need is missing there, a panel says which settings file changes, how many events get a hook, where the script goes and where the backup is kept, with Install, Not now and Don't ask again. Where the hooks are in place nothing shows; hooks installed from the terminal, with the script in the repo, count as in place. Installing again changes nothing. It asks at most once per machine per launch; Don't ask again is remembered per machine. The app puts the script at `~/.local/share/ravelall/ravelall-hook.sh` on that machine. Not available for a local Windows machine yet.

Known gaps:

- Bird colours are remembered per pane id, and pane ids repeat between machines.
- Two app windows on the same host share one connection.

### SSH from inside the app (built 2026-11-29, for the iPad)

Not yet confirmed by the user. iPadOS cannot start programs, so the system `ssh` is not available there. A third kind of target, `direct`, logs in with an SSH library inside the app (`russh`, in `src-tauri/src/direct.rs`). The Mac keeps the system `ssh` as well.

- One connection carries the terminal, the control client and one-off commands, each on a channel of its own. It is made when the terminal starts and dropped when the terminal ends.
- The rest of the backend no longer starts processes itself. It asks the target for a terminal, a pipe or a command's output (`src-tauri/src/target.rs`), and the target uses a process or a channel.
- The commands sent to the other machine are the same as with the system `ssh`, so the process-id marker, the liveness check and the hooks prompt work unchanged.
- Host keys (changed 2026-11-29 with the login screen): a new host is not trusted unasked. A panel shows the key's fingerprint, and the key is recorded in `known-hosts.json` in the app's config folder only after "Trust this key". A host whose key differs from the recorded one gets a stronger warning and "Trust the new key".
- The app's key: each copy of the app makes one ed25519 key the first time it logs in. It is kept in the Keychain on an iPad or iPhone, and as a file only the user can read (`ssh-key` in the app's config folder) elsewhere. The private half never leaves the device; there is no import of other keys.
- Login order: the app's key; if the host refuses it, a panel asks for a password where the host takes one (as `password`, or as its keyboard-interactive question) and shows the app's public key with a Copy button. Passwords are not stored.
- The app does not put its key on a machine itself (decided by the user 2026-11-29; an "Add key" offer after a password login was built and taken out the same day). The user copies the public key from the login panel and adds it to `~/.ssh/authorized_keys` there.
- Picking: on a phone or tablet the picker lists the machines logged in to before and takes `user@host` or `user@host:port`. With no machine chosen the app says so and opens the picker. On the Mac what is typed still goes to the system `ssh`; `RAVELALL_DIRECT=user@host[:port]` picks the app's own SSH at launch and wins over a remembered choice. `RAVELALL_SSH_KEY` names a key file to try first (for tests).
- Not there: `~/.ssh/config`, agents, jump hosts, keys with a passphrase, forgetting a machine from the list.
- Phone and tablet builds accept only this kind of target. The iPad simulator runs on the Mac and could otherwise start the Mac's own tmux.
- A debug build for a phone or tablet takes its `RAVELALL_…` settings from `src-tauri/dev-settings.env` (not in git) at compile time, because such an app has no environment to read. The socket and session named there apply only to the machine `RAVELALL_DIRECT` names there; a machine picked in the app shows its own tmux (changed 2026-11-29: before, every machine showed the test server's `demo` session).
- Runs on the iPad simulator (2026-11-29): `npm run tauri ios dev "iPad Pro 11-inch (M5)"`; the Xcode project is in `src-tauri/gen/apple`.
- Checked on the Mac against a private sshd on a throwaway tmux server: terminal, typing, tab bar, a waiting bird, removal of a dead agent, detaching (status line comes back, the panel offers Reconnect).
- The login questions are covered by a test against an SSH server inside the test (`cargo test`), and the panels by driving the page with a stand-in backend. Not yet done by hand: the whole flow with taps on the simulator, and a password login to a real OpenSSH.

### Touch screens (built 2026-11-29, for the iPad)

Tried by the user on the iPad simulator against their real session on 2026-11-29 and found good (I cannot tap in the simulator myself). On a phone or tablet the page gets the class `touch` (`src/touch.ts`, `src/keys.ts`).

- Key row: Esc, Tab, Shift+Tab, Ctrl, Alt, the four arrows, paste and hide, in a row below the tab bar. It shows only while the on-screen keyboard is up. Ctrl and Alt are pressed first and apply to the next single key, from the row or the keyboard (Ctrl then `b` is tmux's prefix). Arrows repeat while held.
- The page follows the keyboard: it is pinned to the part of the screen the keyboard leaves visible, so the foot of the terminal, the perch strip, the tab bar and the key row sit just above it and tmux is resized to fit. Panels and the picker rise with it.
- Scrolling: one finger dragged up or down over the terminal turns the mouse wheel for the program there, one notch per three rows. tmux needs `mouse on` for that, and then scrolls the pane under the finger. A tap arrives as a click, so it selects a pane and brings the keyboard up.
- A tap on a tab, a bird or the bar does not bring the keyboard up; only a tap on the terminal does.
- The bar on a touch screen (asked for by the user 2026-11-29, when four tabs no longer fitted): the connection shows as the session's name alone, the machine is named in the picker, and the clock is left out because the device's status bar has one.
- The row of tabs scrolls sideways when there are more than fit, on the Mac as well (it used to cut them off). The tab of the window shown is brought into view when it changes, and birds of a tab that is out of view wait at the end of the row it went out by.
- Sizes: the tab bar is 36 px high with 13 px text; panels, the picker and the bird menu have larger text and buttons. The page keeps clear of the screen's rounded corners and bars, and cannot be zoomed.
- Not there: selecting text with a finger, changing the text size with a pinch, a key row for a hardware keyboard (it has the keys). Renaming a bird by double tap is not relied on; the bird's menu has Rename.
- Known gap: the keyboard is taken to be up when the visible height drops by more than 120 px at the same width, so shrinking the app's window that much in Stage Manager shows the key row too.

### Leaving and coming back (built 2026-11-29, for the iPad)

Decided by the user: the app lets go of tmux when it leaves the screen, and no push server, so birds are silent while the app is in the background.

- A phone or tablet freezes an app soon after it leaves the screen, and its connection dies unseen. When the page is hidden there, the app stops the control client, detaches the terminal client and closes the connection (`pty_stop`). When it is shown again it connects to the same machine and session.
- A connection that is lost while the app is in use is got back the same way, on the Mac too: three more attempts after 1, 2 and 4 seconds, then the "connection ended" panel. A client the user detached, or whose session closed, is not got back: the panel shows as before. A connection that ends before tmux has reported its windows is not retried either, because the login did not work.
- While the app gets a connection back the bar says "reconnecting to …" and the last screen stays, dimmed, until the new one arrives.
- A machine that takes the app's key is rejoined without a question. One that needs a password asks for it each time; passwords are not stored.
- tmux's status line with several copies of the app, or a copy that vanishes (`status` in `src-tauri/src/control.rs`): the session keeps a list of the app clients that want the line off, in the option `@ravelall_hiders`, and a `client-detached` hook (index 4242) that tmux runs itself. The hook takes a client off the list when it detaches or is lost; when the list is empty the line comes back and the hook and the list are removed. This replaces the earlier known gap (line stays off after a dropped connection) and stops one copy of the app from bringing the line back under another. A copy of the app built before this change does not keep the list, so the line comes back under it when a newer copy leaves.
- Checked on the iPad simulator against the test server (2026-11-29): to the background and back (detached, line restored, reattached in about 2 seconds), the server side of the connection killed (new login within half a second), a deliberate detach (panel, no retry), and the app killed while attached to a session the Mac app also showed (tmux restored the line by itself).
- Not checked: how soon a real iPad freezes the app and whether the stop always finishes first; the Mac after a lost system-ssh connection; tmux older than 3.8 (the hook relies on `#{hook_client}` and on formats inside `s|…|…|`).

`scripts/tmux-probe.mjs` checks that a tmux does everything the app asks of it, on its own throwaway server: `node scripts/tmux-probe.mjs`, `--ssh <host>` for another machine, `--bin psmux` for a stand-in. On tmux 3.8 all 29 checks pass (2026-11-29).

## Running off the Mac (prepared 2026-11-29, not compiled or run on Windows)

- The process check and the home folder have Windows versions; the session started from the cat is refused there (its launcher is a shell script).
- Text size uses Ctrl instead of Cmd, Ctrl+Shift+V pastes, and the font lists name Cascadia Mono and Consolas.
- Which tmux stand-in the Windows build drives is open; see `claude/windows-port-and-ssh-scope.md`.

## Open questions

- How colours are assigned and kept stable per instance, and how many distinct colours are needed.
- Name tags with Claude Code's titles: they can be long and they change during a session, so tags need a length cap and the tab width will shift as they change. A name the user sets by hand may be overwritten by Claude Code's next title update.

## Verified 2026-11-28 (tmux 3.8, throwaway server)

- Control client flags: `tmux -C attach -f no-output,ignore-size` attaches without receiving `%output` and without affecting window size.
- Pane-title changes arrive without client-side polling. After
  `refresh-client -B 'titles:%*:#{pane_title}'` the control client gets
  `%subscription-changed titles $<session> @<window> <index> %<pane> : <title>`
  for every pane in the session, including panes in hidden windows, whether the title was set by `select-pane -T` or by an OSC 2 escape from the program in the pane. tmux checks subscriptions about once a second, so expect up to about a second of lag.
- Window events (`%window-add`, `%window-renamed`, `%session-window-changed`) arrive on the same client. `list-panes -a -F` returns `pane_left`, `pane_top`, `pane_width`, `pane_height` per pane for the overlay.
- `TMUX_PANE` is set in each pane's shell, and a command run by Claude Code's Bash tool inside tmux sees it (`%20` in the session that checked). Hooks are child processes of the same Claude Code process, so they should see it too; not yet checked from an actual hook.

## Hook-to-state mapping (verified 2026-11-28, Claude Code 2.1.332)

Settings example: `hooks/claude-settings.example.json`.

- idle: SessionStart, Stop, StopFailure, Notification `idle_prompt`.
- working: UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure, PermissionDenied, ElicitationResult.
- waiting: PermissionRequest, Elicitation, Notification `permission_prompt` and the elicitation dialogs, and PreToolUse when the tool is AskUserQuestion or ExitPlanMode.
- removed: SessionEnd.

Checked with real sessions in a tmux pane: `TMUX_PANE` is available inside hooks, and a session went unset, idle, working, waiting (AskUserQuestion), working, idle, unset.

Killed or crashed agents: the hook also records Claude Code's process id as `@ravelall_pid`. The app checks every 3 seconds and removes the state once that process is gone.

Install with `npm run install-hooks` (writes `~/.claude/settings.json`, keeps a backup beside it); `npm run remove-hooks` takes them out.

Known gaps:

- Stop does not fire when the user interrupts, so the pane stays "working" until the next prompt or the `idle_prompt` notification about a minute later.
- Nothing fires when the user approves a permission prompt, so the pane stays "waiting" until the tool finishes.
- A real permission prompt (PermissionRequest) was not exercised; the test machine runs in auto mode.

## Not yet verified

- The sketch was never opened to check its rendering.

## Reference photos for the crow sprites

The sprites are drawn by hand in code; no photo is included in the app.

- https://www.pexels.com/photo/black-bird-in-close-up-shot-14619207/
- https://www.pexels.com/photo/hooded-crow-posing-in-autumn-forest-40458564/
- https://www.pexels.com/photo/flying-crow-with-food-in-urban-park-30510408/

## From the tiny-roommate code review

- The app is local, but every "thought" is a call to Claude Code or Gemini CLI, with a screenshot every two minutes. This design needs neither.
- Its model calls run with `--dangerously-skip-permissions`. Do not carry that over.
- macOS only. README says MIT, but the repo has no LICENSE file.
