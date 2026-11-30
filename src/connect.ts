// Where the app's tmux runs: this computer, or another one over SSH. The
// picker opens from the session name at the left end of the bar.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

/**
 * `ssh` goes through the system's ssh, `direct` through the app's own SSH.
 * A phone or tablet has only the second.
 */
export type Target =
  | { kind: "local" }
  | { kind: "ssh"; host: string }
  | { kind: "direct"; user: string; host: string; port: number };

/** The machine as the bar names it: empty for this computer. */
export function targetLabel(target: Target | undefined): string {
  if (!target || target.kind === "local") return "";
  if (target.kind === "ssh") return target.host;
  return `${target.user}@${target.host}` + (target.port === 22 ? "" : `:${target.port}`);
}

/** `user@host` or `user@host:port`, for the app's own SSH. */
export function parseDirect(text: string): Target | null {
  const found = /^([A-Za-z0-9._-]+)@([A-Za-z0-9._-]+)(?::(\d{1,5}))?$/.exec(text.trim());
  if (!found) return null;
  const port = found[3] ? Number(found[3]) : 22;
  if (port < 1 || port > 65535) return null;
  return { kind: "direct", user: found[1], host: found[2], port };
}

/** True on a phone or tablet, which cannot run tmux or ssh itself. */
export const mobile: Promise<boolean> = invoke<{ mobile: boolean }>("app_info").then(
  (info) => info.mobile,
  () => false,
);

const HOSTS = "hosts";

/** Machines the app's own SSH has logged in to, most recent first. */
function recentHosts(): Target[] {
  try {
    const list = JSON.parse(localStorage.getItem(HOSTS) ?? "[]") as Target[];
    return list.filter((t) => t?.kind === "direct" && t.user && t.host);
  } catch {
    return [];
  }
}

/** Called after a login through the app's own SSH. */
export function rememberHost(target: Target) {
  if (target.kind !== "direct") return;
  const label = targetLabel(target);
  const rest = recentHosts().filter((t) => targetLabel(t) !== label);
  localStorage.setItem(HOSTS, JSON.stringify([target, ...rest].slice(0, 8)));
}

/** A target and, optionally, the tmux session to show there. */
export interface Connection {
  target: Target;
  session: string;
}

const KEY = "connection";

/**
 * The connection to open at launch. Only another machine is remembered;
 * without one the app decides (this computer, unless RAVELALL_SSH or
 * RAVELALL_DIRECT names a host).
 */
export function savedConnection(): Connection | null {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null") as Connection | null;
    const kind = saved?.target?.kind;
    return (kind === "ssh" || kind === "direct") && saved!.target.host ? saved : null;
  } catch {
    return null;
  }
}

export function saveConnection(connection: Connection | null) {
  if (connection && connection.target.kind !== "local") {
    localStorage.setItem(KEY, JSON.stringify(connection));
  } else localStorage.removeItem(KEY);
}

let open: { el: HTMLElement; close: () => void } | null = null;

export function pickerOpen(): boolean {
  return open !== null;
}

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
  // A phone or tablet has no ssh of its own and no `~/.ssh/config`: every
  // machine there is reached by the app's own SSH.
  const onMobile = await mobile;
  const hosts = onMobile ? [] : await invoke<string[]>("ssh_hosts").catch(() => [] as string[]);
  const direct = recentHosts();
  const recent = savedConnection();
  if (recent?.target.kind === "ssh" && !onMobile && !hosts.includes(recent.target.host)) {
    hosts.unshift(recent.target.host);
  }
  const isDirect = direct.some((t) => targetLabel(t) === host);
  if (host && !onMobile && !isDirect && !hosts.includes(host)) hosts.unshift(host);
  if (open) return; // opened meanwhile by a second call

  const el = document.createElement("div");
  el.className = onMobile ? "picker wide" : "picker";
  const heading = document.createElement("div");
  heading.className = "heading";
  heading.textContent = "Show tmux on";
  el.append(heading);

  const session = document.createElement("input");
  session.placeholder = "session (optional)";
  const typed = document.createElement("input");
  typed.placeholder = onMobile ? "user@host or user@host:port" : "user@host";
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
  if (!onMobile) item("This computer", { kind: "local" }, !host);
  for (const name of hosts) item(name, { kind: "ssh", host: name }, name === host);
  for (const target of direct) item(targetLabel(target), target, targetLabel(target) === host);
  el.append(typed, session);

  // What is typed goes to the system's ssh where there is one, which knows
  // the user's config and keys; elsewhere to the app's own.
  const submit = () => {
    const text = typed.value.trim();
    if (!text) return;
    const target: Target | null = onMobile ? parseDirect(text) : { kind: "ssh", host: text };
    typed.classList.toggle("invalid", !target);
    if (target) choose(target);
  };
  for (const input of [typed, session]) {
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") submit();
    });
  }
  if (onMobile) {
    // A touch keyboard's return key is easy to miss.
    const go = document.createElement("button");
    go.className = "go";
    go.textContent = "Connect";
    go.addEventListener("click", submit);
    el.append(go);
  }
  el.addEventListener("keydown", (e) => {
    if (e.key === "Escape") close();
    e.stopPropagation();
  });

  document.body.append(el);
  const at = anchor.getBoundingClientRect();
  el.style.left = `${Math.max(4, at.left)}px`;
  // Measured from the foot of the page, which on a touch screen rises with
  // the on-screen keyboard and takes the picker along.
  el.style.bottom = `${document.body.getBoundingClientRect().bottom - at.top + 4}px`;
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
  showEnded(
    lines.join("\n"),
    [
      [
        "Install",
        () =>
          void invoke<HooksStatus>("hooks_install").then(
            () =>
              showEnded(
                `Hooks installed on ${place}. Claude Code sessions started from now on show as birds.`,
                [["OK", () => {}]],
                true,
              ),
            (e) => showEnded(`Could not install the hooks: ${e}`, [["OK", () => {}]], true),
          ),
      ],
      ["Not now", () => {}],
      ["Don't ask again", () => localStorage.setItem(declinedKey(host), "1")],
    ],
    true,
  );
}

const keyDeclined = (host: string) => `key-declined:${host}`;

/**
 * After a login with a password: offer to put the app's key on the machine,
 * so that the next login needs none. Nothing is written without a yes.
 */
export function offerKey(host: string) {
  if (localStorage.getItem(keyDeclined(host))) return;
  showEnded(
    `Logged in to ${host} with a password.\n` +
      "Add this device's key to ~/.ssh/authorized_keys there, so that the next login needs none?",
    [
      [
        "Add key",
        () =>
          void invoke("ssh_key_install").then(
            () => showEnded(`Key added on ${host}.`, [["OK", () => {}]], true),
            (e) => showEnded(`Could not add the key: ${e}`, [["OK", () => {}]], true),
          ),
      ],
      ["Not now", () => {}],
      ["Don't ask again", () => localStorage.setItem(keyDeclined(host), "1")],
    ],
    true,
  );
}

// One panel shows at a time. A panel that can wait (an offer) queues behind
// the one on screen; any other replaces it and empties the queue.
let ended: HTMLElement | null = null;
const waiting: (() => void)[] = [];

export function hideEnded() {
  ended?.remove();
  ended = null;
  waiting.length = 0;
}

/** Put a panel on screen. Its buttons call `leave` before they act. */
function place(el: HTMLElement) {
  // Keys typed into a panel are not for the terminal.
  el.addEventListener("keydown", (e) => e.stopPropagation());
  document.body.append(el);
  ended = el;
}

/** Take the panel away, act, then show the next waiting panel if any. */
function leave(run: () => void) {
  ended?.remove();
  ended = null;
  run();
  if (!ended) waiting.shift()?.();
}

/**
 * Tell the user something about the connection and offer what to do next.
 * It sits at the foot of the terminal, so what ssh printed stays readable.
 * With `later`, it waits its turn behind a panel already showing.
 */
export function showEnded(
  message: string,
  actions: [label: string, run: () => void][],
  later = false,
) {
  if (later && ended) {
    waiting.push(() => showEnded(message, actions));
    return;
  }
  if (!later) hideEnded();
  const el = document.createElement("div");
  el.className = "ended";
  const text = document.createElement("span");
  text.textContent = message;
  const buttons = document.createElement("div");
  el.append(text, buttons);
  for (const [label, run] of actions) {
    const button = document.createElement("button");
    button.textContent = label;
    button.addEventListener("click", () => leave(run));
    buttons.append(button);
  }
  place(el);
}

/**
 * The machine did not take the app's key. Ask for a password where it takes
 * one, and show the key's public half so the user can put it there.
 */
export function showLogin(
  message: string,
  options: { password: boolean; publicKey: string },
  submit: (password: string) => void,
  retry: () => void,
  cancel: () => void,
) {
  hideEnded();
  const el = document.createElement("div");
  el.className = "ended login";
  const text = document.createElement("span");
  text.textContent = message;
  el.append(text);

  const button = (label: string, run: () => void) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.addEventListener("click", run);
    return b;
  };

  let field: HTMLInputElement | null = null;
  if (options.password) {
    const row = document.createElement("div");
    const input = document.createElement("input");
    input.type = "password";
    input.placeholder = "password";
    input.autocapitalize = "off";
    input.spellcheck = false;
    const send = () => {
      if (input.value) leave(() => submit(input.value));
    };
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") send();
    });
    row.append(input, button("Log in", send));
    el.append(row);
    field = input;
  }

  const hint = document.createElement("span");
  hint.textContent =
    "To log in without a password, add this line to ~/.ssh/authorized_keys on that machine:";
  const key = document.createElement("code");
  key.textContent = options.publicKey;
  el.append(hint, key);

  const buttons = document.createElement("div");
  const copy = button("Copy key", () => {
    void writeText(options.publicKey).then(
      () => (copy.textContent = "Copied"),
      () => (copy.textContent = "Could not copy"),
    );
  });
  buttons.append(
    copy,
    button("Try again", () => leave(retry)),
    button("Cancel", () => leave(cancel)),
  );
  el.append(buttons);
  place(el);
  field?.focus();
}
