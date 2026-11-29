import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import { hideEnded, offerHooks, saveConnection, savedConnection, showEnded, type Connection } from "./connect";
import { initOverlay } from "./overlay";
import type { TmuxState } from "./state";
import { initTabBar } from "./tabbar";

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
  const refocus = () => term.focus();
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
  async function connect(connection: Connection | null) {
    current = connection;
    const mine = ++attempt;
    hideEnded();
    term.reset();
    tabBar.notice("");
    // Nothing from the machine shown before may stay on screen.
    clear(connection?.target.kind === "ssh" ? connection.target.host : "");

    // A client that was replaced may still send its last bytes: drop them.
    const output = new Channel<ArrayBuffer>();
    output.onmessage = (bytes) => {
      if (mine === attempt) term.write(new Uint8Array(bytes));
    };
    await invoke("pty_start", {
      cols: term.cols,
      rows: term.rows,
      onOutput: output,
      target: connection?.target ?? null,
      session: connection?.session || null,
    });
    term.focus();
  }

  function ended(message: string) {
    const local = () => {
      saveConnection(null);
      connect(null).catch(fatal);
    };
    showEnded(message, [
      ["Reconnect", () => connect(current).catch((e) => ended(String(e)))],
      ["This computer", local],
      ["Quit", () => void invoke("app_quit")],
    ]);
  }
  // A remote terminal client ended: detached, login failed, connection lost.
  await listen<{ host: string }>("pty-exit", (event) => {
    clear(event.payload.host);
    ended(`The connection to ${event.payload.host} ended.`);
  });

  const saved = savedConnection();
  if (saved) await connect(saved).catch((e) => ended(String(e)));
  else await connect(null);

  term.onData((data) => void invoke("pty_write", { data }));
  // Mouse reports and other non-UTF-8 input arrive as a binary string.
  term.onBinary((data) => void invoke("pty_write", { data }));
  term.onResize(({ cols, rows }) => void invoke("pty_resize", { cols, rows }));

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
