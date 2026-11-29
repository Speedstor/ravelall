import { Channel, invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import { initTabBar } from "./tabbar";

const host = document.getElementById("terminal")!;

const term = new Terminal({
  fontFamily:
    '"JetBrainsMono Nerd Font", "MesloLGS NF", "SF Mono", Menlo, Monaco, monospace',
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

// Text size: Cmd+minus smaller, Cmd+plus larger, Cmd+0 back to default.
// The choice is remembered between launches.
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
  if (!e.metaKey || e.ctrlKey || e.altKey) return true;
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
  host.textContent = `stariie could not start tmux.\n\n${message}`;
}

async function start() {
  // Listen for window lists before tmux starts, so the first one is not missed.
  await initTabBar(document.getElementById("tabbar")!, () => term.focus());

  const output = new Channel<ArrayBuffer>();
  output.onmessage = (bytes) => term.write(new Uint8Array(bytes));

  await invoke("pty_start", {
    cols: term.cols,
    rows: term.rows,
    onOutput: output,
  });

  term.onData((data) => void invoke("pty_write", { data }));
  // Mouse reports and other non-UTF-8 input arrive as a binary string.
  term.onBinary((data) => void invoke("pty_write", { data }));
  term.onResize(({ cols, rows }) => void invoke("pty_resize", { cols, rows }));

  // Refit whenever the terminal area changes size (window resize, and later
  // the strip or bar changing height).
  let pending = 0;
  new ResizeObserver(() => {
    cancelAnimationFrame(pending);
    pending = requestAnimationFrame(() => fit.fit());
  }).observe(host);

  term.focus();
}

start().catch(fatal);
