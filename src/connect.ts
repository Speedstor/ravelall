// Where the app's tmux runs: this computer, or another one over SSH. The
// picker opens from the session name at the left end of the bar.
import { invoke } from "@tauri-apps/api/core";

export type Target = { kind: "local" } | { kind: "ssh"; host: string };

/** A target and, optionally, the tmux session to show there. */
export interface Connection {
  target: Target;
  session: string;
}

const KEY = "connection";

/**
 * The connection to open at launch. Only an SSH choice is remembered; without
 * one the app decides (this computer, unless RAVELALL_SSH names a host).
 */
export function savedConnection(): Connection | null {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null") as Connection | null;
    return saved?.target?.kind === "ssh" && saved.target.host ? saved : null;
  } catch {
    return null;
  }
}

export function saveConnection(connection: Connection | null) {
  if (connection?.target.kind === "ssh") localStorage.setItem(KEY, JSON.stringify(connection));
  else localStorage.removeItem(KEY);
}

let open: { el: HTMLElement; close: () => void } | null = null;

/**
 * Show the picker above `anchor`. `host` is the machine shown now (empty for
 * this computer). `pick` gets the choice; `done` runs whenever the picker
 * goes away.
 */
export async function togglePicker(
  anchor: HTMLElement,
  host: string,
  pick: (connection: Connection) => void,
  done: () => void,
) {
  if (open) {
    open.close();
    return;
  }
  const hosts = await invoke<string[]>("ssh_hosts").catch(() => [] as string[]);
  const recent = savedConnection();
  if (recent?.target.kind === "ssh" && !hosts.includes(recent.target.host)) {
    hosts.unshift(recent.target.host);
  }
  if (host && !hosts.includes(host)) hosts.unshift(host);

  const el = document.createElement("div");
  el.className = "picker";
  const heading = document.createElement("div");
  heading.className = "heading";
  heading.textContent = "Show tmux on";
  el.append(heading);

  const session = document.createElement("input");
  session.placeholder = "session (optional)";
  const typed = document.createElement("input");
  typed.placeholder = "user@host";
  for (const input of [session, typed]) {
    input.spellcheck = false;
    input.autocapitalize = "off";
  }

  const close = () => {
    el.remove();
    document.removeEventListener("mousedown", outside, true);
    open = null;
    done();
  };
  const outside = (e: MouseEvent) => {
    if (!el.contains(e.target as Node) && !anchor.contains(e.target as Node)) close();
  };
  const choose = (target: Target) => {
    const connection = { target, session: session.value.trim() };
    close();
    pick(connection);
  };
  const item = (label: string, target: Target, current: boolean) => {
    const button = document.createElement("button");
    button.textContent = label;
    button.classList.toggle("current", current);
    button.addEventListener("click", () => choose(target));
    el.append(button);
  };
  item("This computer", { kind: "local" }, !host);
  for (const name of hosts) item(name, { kind: "ssh", host: name }, name === host);
  el.append(typed, session);

  typed.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && typed.value.trim()) choose({ kind: "ssh", host: typed.value.trim() });
  });
  el.addEventListener("keydown", (e) => {
    if (e.key === "Escape") close();
    e.stopPropagation();
  });

  document.body.append(el);
  const at = anchor.getBoundingClientRect();
  el.style.left = `${Math.max(4, at.left)}px`;
  el.style.bottom = `${window.innerHeight - at.top + 4}px`;
  document.addEventListener("mousedown", outside, true);
  open = { el, close };
}

/** What the app says about Claude Code's hooks on the machine shown. */
interface HooksStatus {
  installed: boolean;
  host: string;
  settings: string;
  script: string;
  events: number;
  replaces: number;
  backup: boolean;
}

const declinedKey = (host: string) => `hooks-declined:${host}`;
const asked = new Set<string>(); // machines asked about since launch

/**
 * Birds need Claude Code's hooks on the machine tmux runs on. If they are
 * missing there, say what installing would change and ask. Nothing is
 * written without a yes. Where the hooks are already in place this does
 * nothing, and it asks at most once per machine per launch; "Don't ask
 * again" is remembered for that machine.
 */
export async function offerHooks(host: string) {
  if (asked.has(host) || localStorage.getItem(declinedKey(host))) return;
  asked.add(host);
  let status: HooksStatus;
  try {
    status = await invoke<HooksStatus>("hooks_status");
  } catch {
    return; // cannot tell (no settings access, unsupported system): do not ask
  }
  if (status.installed || status.host !== host) return;
  const place = host || "this computer";
  const lines = [
    `Birds need Claude Code hooks on ${place}. Install them?`,
    `Adds a hook for ${status.events} events to ${status.settings}` +
      (status.replaces ? `, replacing ${status.replaces} earlier ravelall entries` : "") +
      "; every other setting stays.",
    `Puts the hook script at ${status.script}.`,
  ];
  if (status.backup) lines.push(`Keeps the current settings as ${status.settings}.ravelall-backup.`);
  showEnded(lines.join("\n"), [
    [
      "Install",
      () =>
        void invoke<HooksStatus>("hooks_install").then(
          () => showEnded(`Hooks installed on ${place}. Claude Code sessions started from now on show as birds.`, [["OK", () => {}]]),
          (e) => showEnded(`Could not install the hooks: ${e}`, [["OK", () => {}]]),
        ),
    ],
    ["Not now", () => {}],
    ["Don't ask again", () => localStorage.setItem(declinedKey(host), "1")],
  ]);
}

let ended: HTMLElement | null = null;

export function hideEnded() {
  ended?.remove();
  ended = null;
}

/**
 * Tell the user a remote connection is over and offer what to do next. It
 * sits at the foot of the terminal, so what ssh printed stays readable.
 */
export function showEnded(message: string, actions: [label: string, run: () => void][]) {
  hideEnded();
  const el = document.createElement("div");
  el.className = "ended";
  const text = document.createElement("span");
  text.textContent = message;
  const buttons = document.createElement("div");
  el.append(text, buttons);
  for (const [label, run] of actions) {
    const button = document.createElement("button");
    button.textContent = label;
    button.addEventListener("click", () => {
      hideEnded();
      run();
    });
    buttons.append(button);
  }
  document.body.append(el);
  ended = el;
}
