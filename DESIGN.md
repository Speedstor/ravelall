# Cat and birds over tmux: design decisions

Status: design agreed in conversation on 2026-11-28. Build steps 1 (terminal showing tmux), 2 (control client and own tab bar) and 3 (hooks and agent states) exist as of 2026-11-28; step 4 (birds and cat) is not built, but the bird and cat sprites are drawn (`src/birds.ts`, `src/cat.ts`, preview at `/sprites.html` on the dev server). Sketch: https://claude.ai/artifact/Rpzuf4uMSbj9Y7sevDqumL

## Idea

A terminal window running tmux, with small characters drawn over it that show what the coding agents in each pane are doing. Inspired by https://github.com/ryannli/tiny-roommate (a Tauri desktop pet), but the pet gets its information from tmux and agent hooks instead of screenshots and model calls.

## Birds: one per agent

- One bird per running agent instance.
- Colour identifies the instance. It does not carry state. Amber is reserved for "needs you" and is never a bird colour.
- Each bird has a name tag above it, in its own colour.
- The name is the tmux pane title. Claude Code is allowed to set that title itself, so names follow whatever it writes. The user can also rename the pane title by hand.
- Three states only, shown by pose and icon:
  - working: pecking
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

## Architecture (proposed 2026-11-28, not built)

Decided by the user: own window using xterm.js; the bottom bar is drawn by the app. Changed 2026-11-28: tmux's own status line stays on as well, so both bars show.

Proposed shape, a Tauri app:

- Rust backend
  - PTY client: runs `tmux attach` in a pseudo-terminal and passes bytes both ways to xterm.js.
  - Control client: a second tmux client in control mode (`tmux -C attach`), with client flags so it neither affects window size nor receives pane output. It reports window and layout changes, answers queries (window list, pane positions, pane titles) and runs commands (select a window when a tab is clicked, rename a pane).
  - Agent state (changed 2026-11-28, replaces the proposed hook listener socket): Claude Code hooks run `hooks/stariie-hook.sh`, which stores the state as the tmux pane option `@stariie_state` on the pane named by `TMUX_PANE`. The control client subscribes to that option and the pane title. Reasons: the state lives in tmux, so it survives an app restart, and there is no socket to find or keep alive. Cost: tmux checks subscriptions about once a second, so a change can take up to a second to show.
  - State store: the control client re-reads the window and pane lists on every change (window, position, size, title, agent state per pane) and pushes them to the window.
- App window (webview)
  - One xterm.js instance showing tmux as usual. It gets the window height minus the strip and bar.
  - An overlay above xterm.js for pane-corner birds, placed from pane cell coordinates times cell size.
  - The perch strip and tab bar as ordinary page elements below the terminal, outside the terminal grid.

Rejected: full control mode with one xterm.js per pane (the iTerm2 approach). It means re-implementing pane layout and borders, and tmux does not send its own output, such as copy mode, to control clients.

Build order: terminal showing tmux; control client and own tab bar; hooks and bird states; overlay birds and cat.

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

Killed or crashed agents: the hook also records Claude Code's process id as `@stariie_pid`. The app checks every 3 seconds and removes the state once that process is gone.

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
