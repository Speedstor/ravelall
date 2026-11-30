import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import {
  hideEnded,
  mobile,
  offerHooks,
  offerKey,
  rememberHost,
  saveConnection,
  savedConnection,
  showEnded,
  showLogin,
  targetLabel,
  type Connection,
  type Target,
} from "./connect";
import { initKeys } from "./keys";
import { initOverlay } from "./overlay";
import type { TmuxState } from "./state";
import { initTabBar } from "./tabbar";
import { followKeyboard, scrollByTouch } from "./touch";

const host = document.getElementById("terminal")!;

// The Mac's shortcuts use Cmd; elsewhere they use Ctrl.
const isMac = /Mac/i.test(navigator.userAgent);

const term = new Terminal({
  fontFamily:
    '"JetBrainsMono Nerd Font", "MesloLGS NF", "SF Mono", Menlo, Monaco, "Cascadia Mono", Consolas, monospace',
  fontSize: 13,
  cursorBlink: true,
  macOptionIsMeta: true,
  // tmux has the mouse when `mouse on` is set; Option+drag selects natively.
  macOptionClickForcesSelection: true,
  scrollback: 0, // tmux owns scrollback (copy mode)
  allowProposedApi: true,
  theme: { background: "#16161a" },
});

const fit = new FitAddon();
term.loadAddon(fit);
term.open(host);

try {
  const webgl = new WebglAddon();
  // If the GPU context is lost, fall back to the DOM renderer.
  webgl.onContextLoss(() => webgl.dispose());
  term.loadAddon(webgl);
} catch {
  // DOM renderer is fine.
}

fit.fit();

// OSC 52: tmux sends copied text this way (set-clipboard), so that a copy in
// copy mode or with the mouse lands on the system clipboard. Only writing is
// supported; a program asking to read the clipboard ("?") is ignored.
term.parser.registerOscHandler(52, (data) => {
  const payload = data.slice(data.indexOf(";") + 1);
  if (payload && payload !== "?") {
    try {
      const bytes = Uint8Array.from(atob(payload), (c) => c.charCodeAt(0));
      void writeText(new TextDecoder().decode(bytes));
    } catch {
      // Not valid base64: ignore.
    }
  }
  return true;
});

// Text size: Cmd+minus smaller, Cmd+plus larger, Cmd+0 back to default (Ctrl
// instead of Cmd off the Mac). The choice is remembered between launches.
const DEFAULT_FONT_SIZE = 13;
function setFontSize(size: number) {
  const clamped = Math.min(32, Math.max(6, size));
  term.options.fontSize = clamped;
  localStorage.setItem("fontSize", String(clamped));
  fit.fit();
}
const savedFontSize = Number(localStorage.getItem("fontSize"));
if (savedFontSize) setFontSize(savedFontSize);

term.attachCustomKeyEventHandler((e) => {
  // Off the Mac, Ctrl+Shift+V pastes: leave the key to the webview, whose
  // paste xterm.js picks up. Plain Ctrl+V still goes to the program.
  if (!isMac && e.ctrlKey && e.shiftKey && !e.altKey && e.key.toLowerCase() === "v") return false;
  const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  if (!mod || e.altKey) return true;
  const step = e.key === "-" ? -1 : e.key === "=" || e.key === "+" ? 1 : 0;
  if (step === 0 && e.key !== "0") return true;
  if (e.type === "keydown") {
    setFontSize(step === 0 ? DEFAULT_FONT_SIZE : term.options.fontSize! + step);
  }
  e.preventDefault();
  return false; // do not send the key to tmux
});

function fatal(message: unknown) {
  term.dispose();
  host.className = "fatal";
  host.textContent = `ravelall could not start tmux.\n\n${message}`;
}

let lastScreenWidth = 0;

async function start() {
  const onMobile = await mobile;
  if (onMobile) {
    document.body.classList.add("touch");
    followKeyboard();
    scrollByTouch(host, term);
  }
  // After a click on the bar or a bird the keys go to the terminal again. On
  // a touch screen focusing the terminal brings the keyboard up, so there
  // only a tap on the terminal itself does that.
  const refocus = () => {
    if (!onMobile) term.focus();
  };
  const tabBar = initTabBar(document.getElementById("tabbar")!, refocus, (connection) => {
    saveConnection(connection);
    void connect(connection);
  });
  const renderTabs = tabBar.render;
  const overlay = initOverlay(
    document.getElementById("overlay")!,
    host,
    document.getElementById("perch")!,
    term,
    refocus,
  );
  // Birds perch above their tabs: when the row of tabs scrolls, they follow.
  document.querySelector("#tabbar .tabs")?.addEventListener("scroll", () => overlay.layout());
  // Listen for window lists before tmux starts, so the first one is not missed.
  await listen<TmuxState>("tmux-state", (event) => {
    // Tabs first: the overlay places perched birds from the tabs' positions.
    renderTabs(event.payload);
    overlay.update(event.payload);
    // The control client is up, so the machine can be asked about its hooks.
    void offerHooks(event.payload.host);
  });

  await listen<string>("tmux-notice", (event) => tabBar.notice(event.payload));

  // Start the terminal client: at launch, and again when the user picks
  // another machine or session. Null lets the app decide where.
  let current: Connection | null = null;
  let attempt = 0;
  /** Take the tabs and birds off the screen; `host` stays in the bar. */
  function clear(host: string) {
    const empty: TmuxState = { host, session_id: "", session_name: "", windows: [], panes: [] };
    renderTabs(empty);
    overlay.update(empty);
  }
  /** What the user answered to an earlier refusal. */
  interface Answers {
    password?: string;
    /** The fingerprint of the host key they said to trust. */
    trust?: string;
  }
  /** Why the terminal did not start (see `Refusal` in src-tauri/src/target.rs). */
  type Refusal =
    | { kind: "message"; text: string }
    | { kind: "no-host" }
    | { kind: "host-key"; host: string; fingerprint: string; changed: boolean }
    | { kind: "login"; host: string; password: boolean; wrong: boolean; public_key: string };
  interface Started {
    target: Target;
    by_password: boolean;
  }
  async function connect(connection: Connection | null, answers: Answers = {}) {
    current = connection;
    const mine = ++attempt;
    hideEnded();
    term.reset();
    const label = targetLabel(connection?.target);
    // Logging in over the network can take a few seconds.
    tabBar.notice(label ? `connecting to ${label}…` : "");
    // Nothing from the machine shown before may stay on screen.
    clear(label);

    // A client that was replaced may still send its last bytes: drop them.
    const output = new Channel<ArrayBuffer>();
    output.onmessage = (bytes) => {
      if (mine === attempt) term.write(new Uint8Array(bytes));
    };
    let started: Started;
    try {
      started = await invoke<Started>("pty_start", {
        cols: term.cols,
        rows: term.rows,
        onOutput: output,
        target: connection?.target ?? null,
        session: connection?.session || null,
        password: answers.password ?? null,
        trust: answers.trust ?? null,
      });
    } catch (e) {
      if (mine !== attempt) return;
      tabBar.notice("");
      const refusal: Refusal =
        e && typeof e === "object" && "kind" in e ? (e as Refusal) : { kind: "message", text: String(e) };
      refused(connection, answers, refusal);
      return;
    }
    if (mine !== attempt) return;
    tabBar.notice("");
    // The app may have picked the machine itself (RAVELALL_DIRECT): keep
    // what it picked, so that Reconnect goes to the same place.
    if (started.target.kind !== "local") {
      current = { target: started.target, session: connection?.session ?? "" };
    }
    rememberHost(started.target);
    if (started.by_password) offerKey(targetLabel(started.target));
    term.focus();
  }

  /** The terminal did not start: put the question, or the reason, to the user. */
  function refused(connection: Connection | null, answers: Answers, refusal: Refusal) {
    const again = (more: Answers) => void connect(connection, { ...answers, ...more });
    const cancel = () => ended("Not connected.");
    switch (refusal.kind) {
      case "no-host":
        showEnded("This device cannot run tmux itself. Choose a machine to show.", [
          ["Choose a machine", () => tabBar.pick()],
        ]);
        tabBar.pick();
        break;
      case "host-key":
        showEnded(
          refusal.changed
            ? `The key of ${refusal.host} is NOT the one recorded for it.\n` +
                `New fingerprint: ${refusal.fingerprint}\n` +
                "This happens when the machine was reinstalled, and also when something sits " +
                "between you and it. Trust the new key only if you know why it changed."
            : `First connection to ${refusal.host}.\n` +
                `Its key has the fingerprint ${refusal.fingerprint}\n` +
                "Trust it only if that is the machine you expect.",
          [
            [refusal.changed ? "Trust the new key" : "Trust this key", () => again({ trust: refusal.fingerprint })],
            ["Cancel", cancel],
          ],
        );
        break;
      case "login":
        showLogin(
          (refusal.wrong
            ? `${refusal.host} did not accept that password.`
            : `${refusal.host} did not accept this device's key.`) +
            (refusal.password ? "" : " It does not take passwords."),
          { password: refusal.password, publicKey: refusal.public_key },
          (password) => again({ password }),
          () => again({ password: undefined }),
          cancel,
        );
        break;
      case "message": {
        const local = !connection || connection.target.kind === "local";
        if (local && !onMobile) fatal(refusal.text);
        else ended(refusal.text);
      }
    }
  }

  /** Not connected, with the reason: offer what to do next. */
  function ended(message: string) {
    const local = () => {
      saveConnection(null);
      void connect(null);
    };
    const actions: [string, () => void][] = [];
    if (current) actions.push(["Reconnect", () => void connect(current)]);
    if (!onMobile) actions.push(["This computer", local]);
    actions.push(["Other machine", () => tabBar.pick()]);
    // An app on a phone or tablet is not quit from inside.
    if (!onMobile) actions.push(["Quit", () => void invoke("app_quit")]);
    showEnded(message, actions);
  }
  // A remote terminal client ended: detached, login failed, connection lost.
  await listen<{ host: string }>("pty-exit", (event) => {
    clear(event.payload.host);
    ended(`The connection to ${event.payload.host} ended.`);
  });

  await connect(savedConnection());

  // While no terminal client runs (a login question is up, say) there is
  // nowhere for keys and sizes to go; that is not an error.
  const quiet = () => {};
  const send = (data: string) => void invoke("pty_write", { data }).catch(quiet);
  const keys = initKeys(document.getElementById("keys")!, term, send);
  // An armed Ctrl or Alt from the key row applies to the next key typed.
  term.onData((data) => send(keys.apply(data)));
  // Mouse reports and other non-UTF-8 input arrive as a binary string.
  term.onBinary(send);
  term.onResize(({ cols, rows }) => void invoke("pty_resize", { cols, rows }).catch(quiet));

  // Refit whenever the terminal area changes size (window resize or text
  // size), then move the birds to match.
  let pending = 0;
  new ResizeObserver(() => {
    cancelAnimationFrame(pending);
    pending = requestAnimationFrame(() => {
      fit.fit();
      overlay.layout();
    });
  }).observe(host);
  term.onRender(() => {
    // Cell size changes with the text size without the terminal area resizing.
    const cell = host.querySelector(".xterm-screen")?.clientWidth ?? 0;
    if (cell !== lastScreenWidth) {
      lastScreenWidth = cell;
      overlay.layout();
    }
  });

  term.focus();
}

start().catch(fatal);
