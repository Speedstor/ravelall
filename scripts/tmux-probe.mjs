#!/usr/bin/env node
// Checks that a tmux (or a tmux stand-in such as psmux) does everything the
// ravelall app asks of it. It starts its own server (`-L ravelall-probe-…`),
// runs the app's commands against it, prints one line per check and removes
// the server again. It never touches your own sessions.
//
//   node scripts/tmux-probe.mjs                     the tmux on PATH
//   node scripts/tmux-probe.mjs --bin psmux         another binary
//   node scripts/tmux-probe.mjs --ssh host          the tmux on another machine
//   node scripts/tmux-probe.mjs --ssh host --ssh-arg -F --ssh-arg ./config
//   node scripts/tmux-probe.mjs --verbose           also print what tmux said
//
// "need" checks are what the app relies on today (src-tauri/src/control.rs,
// hooks/ravelall-hook.sh). "alt" checks are other places the birds' state
// could live if per-pane options are not available. The exit code is 1 when a
// "need" check fails.
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = process.argv.slice(2);
const option = (name) => {
  const values = [];
  for (let i = 0; i < args.length; i++) if (args[i] === name) values.push(args[++i]);
  return values;
};
const bin = option("--bin")[0] ?? "tmux";
const sshHost = option("--ssh")[0];
const sshArgs = option("--ssh-arg");
const verbose = args.includes("--verbose");

const socket = `ravelall-probe-${process.pid}`;
const SESSION = "probe";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

// The formats the app uses, copied from src-tauri/src/control.rs.
const WINDOW_FORMAT =
  "#{session_id}\t#{session_name}\t#{window_id}\t#{window_index}\t#{window_active}\t#{window_name}";
const PANE_FORMAT =
  "#{pane_id}\t#{window_id}\t#{pane_index}\t#{pane_left}\t#{pane_top}\t#{pane_width}\t#{pane_height}\t#{@ravelall_state}\t#{@ravelall_pid}\t#{?window_active,#{?window_zoomed_flag,#{pane_active},1},0}\t#{@ravelall_name}\t#{@ravelall_ask}\t#{@ravelall_watch}\t#{@ravelall_transcript}\t#{pane_current_path}\t#{pane_title}";
const SUBSCRIPTION =
  "ravelall:%*:#{@ravelall_state} #{@ravelall_name} #{@ravelall_watch} #{pane_title}";

// ---- running tmux ----

/** Quote for a POSIX shell (and for tmux's own command parser). */
const quote = (text) => `'${String(text).replaceAll("'", "'\\''")}'`;

/** The program and arguments that run `tmux <args>` here or over SSH. */
function command(tmuxArgs) {
  // -u as the app passes it: without it, and without a UTF-8 locale (the
  // usual case for a command given to ssh), tmux replaces the tabs between
  // fields with underscores.
  const all = ["-u", "-L", socket, ...tmuxArgs];
  if (!sshHost) return [bin, all];
  // ssh joins its arguments with spaces and hands them to the remote shell.
  const script = `PATH=$PATH:/opt/homebrew/bin:/usr/local/bin exec ${bin} "$@"`;
  return ["ssh", [...sshArgs, "-o", "BatchMode=yes", sshHost, "--", "sh", "-c", quote(script), bin, ...all.map(quote)]];
}

/** Run one tmux command to the end. */
function tmux(...tmuxArgs) {
  const [program, programArgs] = command(tmuxArgs);
  const run = spawnSync(program, programArgs, { encoding: "utf8", timeout: 20_000 });
  const result = {
    ok: run.status === 0,
    out: (run.stdout ?? "").replace(/\r?\n$/, ""),
    err: (run.stderr ?? "").trim() || (run.error ? String(run.error.message) : ""),
  };
  if (verbose) console.log(`    $ ${bin} ${tmuxArgs.join(" ")}\n      -> ${result.ok ? "ok" : "failed"} ${JSON.stringify(result.out || result.err)}`);
  return result;
}

/** Run a shell command on the machine tmux runs on (SSH mode only). */
function remoteShell(script) {
  const run = spawnSync("ssh", [...sshArgs, "-o", "BatchMode=yes", sshHost, "--", "sh", "-c", quote(script)], {
    encoding: "utf8",
    timeout: 20_000,
  });
  return (run.stdout ?? "").trim();
}

/** A control-mode client, as the app's control client talks to tmux. */
class Control {
  constructor(extra) {
    const [program, programArgs] = command(["-C", "attach-session", "-t", SESSION, ...extra]);
    this.child = spawn(program, programArgs, { stdio: ["pipe", "pipe", "ignore"] });
    this.pid = this.child.pid;
    this.notes = []; // every "%…" line outside a reply block
    this.plain = []; // any other line outside a reply block
    this.waiting = []; // replies still to come, in the order the commands went
    this.block = null;
    this.exited = false;
    this.child.on("exit", () => {
      this.exited = true;
      for (const waiter of this.waiting.splice(0)) waiter({ ok: false, lines: ["control client exited"] });
    });
    this.child.on("error", () => (this.exited = true));
    let rest = "";
    this.child.stdout.setEncoding("utf8");
    this.child.stdout.on("data", (text) => {
      const lines = (rest + text).split("\n");
      rest = lines.pop();
      for (const line of lines) this.line(line.replace(/\r$/, ""));
    });
  }

  line(line) {
    if (verbose) console.log(`    < ${line}`);
    if (this.block) {
      const ended = line.startsWith("%end ");
      if (!ended && !line.startsWith("%error ")) {
        this.block.lines.push(line);
        return;
      }
      const { mine, lines } = this.block;
      this.block = null;
      if (mine) this.waiting.shift()?.({ ok: ended, lines });
      return;
    }
    if (line.startsWith("%begin ")) {
      // "%begin <time> <number> <flags>": flags is 1 for a reply to a command
      // this client sent.
      this.block = { mine: line.split(" ")[3] === "1", lines: [] };
      this.sawBegin = true;
      return;
    }
    if (line.startsWith("%")) this.notes.push(line);
    else this.plain.push(line);
  }

  /** Send a command and wait for its reply block. */
  send(text) {
    if (verbose) console.log(`    > ${text}`);
    return new Promise((done) => {
      if (this.exited) return done({ ok: false, lines: ["control client is not running"] });
      const timer = setTimeout(() => {
        const at = this.waiting.indexOf(finish);
        if (at >= 0) this.waiting.splice(at, 1);
        done({ ok: false, lines: ["no reply within 5 s"] });
      }, 5000);
      const finish = (reply) => {
        clearTimeout(timer);
        done(reply);
      };
      this.waiting.push(finish);
      this.child.stdin.write(`${text}\n`);
    });
  }

  /** Wait for a notification that starts with `prefix`, sent after `from`. */
  async note(prefix, from, ms = 3000) {
    const until = Date.now() + ms;
    for (;;) {
      const found = this.notes.slice(from).find((n) => n.startsWith(prefix));
      if (found) return found;
      if (Date.now() > until) return null;
      await sleep(50);
    }
  }

  stop() {
    this.child.stdin.end();
    this.child.kill();
  }
}

// ---- reporting ----

const results = [];
function report(kind, name, ok, detail = "") {
  results.push({ kind, ok });
  const mark = ok ? "pass" : kind === "need" ? "FAIL" : "no  ";
  console.log(`${mark}  ${kind}  ${name}${detail ? `  (${detail})` : ""}`);
}
/** Run one check; a thrown error counts as a failure. */
async function check(kind, name, run) {
  try {
    const outcome = await run();
    if (outcome === undefined) return;
    const [ok, detail] = Array.isArray(outcome) ? outcome : [outcome, ""];
    report(kind, name, Boolean(ok), detail);
  } catch (error) {
    report(kind, name, false, String(error.message ?? error));
  }
}
const short = (text, max = 70) => (text.length > max ? `${text.slice(0, max)}…` : text);

// ---- the checks ----

async function main() {
  console.log(`Probing ${bin}${sshHost ? ` on ${sshHost}` : ""}, server -L ${socket}\n`);

  const version = tmux("-V");
  report("need", "runs and reports a version", version.ok, version.out || version.err);
  if (!version.ok) return;

  const created = tmux("new-session", "-d", "-s", SESSION, "-x", "120", "-y", "40");
  report("need", "new-session -d on its own server (-L)", created.ok, created.err);
  if (!created.ok) return;

  // A pane running a program of ours: it records TMUX_PANE, sets the pane
  // title the way Claude Code does (OSC 2) and then stays open.
  const work = sshHost ? null : mkdtempSync(join(tmpdir(), "ravelall-probe-"));
  const envFile = sshHost ? `/tmp/${socket}.env` : join(work, "env.txt");
  let helper;
  if (sshHost) {
    helper = tmux("new-window", "-d", "-n", "helper", "-P", "-F", "#{pane_id}",
      `printf '\\033]2;probe-title\\007'; echo "$TMUX_PANE" > ${envFile}; sleep 120`);
  } else {
    const script = join(work, "helper.mjs");
    writeFileSync(
      script,
      `import { writeFileSync } from "node:fs";
writeFileSync(process.argv[2], process.env.TMUX_PANE ?? "");
process.stdout.write("\\x1b]2;probe-title\\x07");
setInterval(() => {}, 1000);
`,
    );
    helper = tmux("new-window", "-d", "-n", "helper", "-P", "-F", "#{pane_id}", process.execPath, script, envFile);
  }
  const helperPane = helper.out.trim();
  report("need", "new-window with a command, -P -F prints the pane id", helper.ok && /^%\d+$/.test(helperPane), helper.out || helper.err);

  await check("need", "TMUX_PANE is set inside a pane", async () => {
    for (let i = 0; i < 50; i++) {
      const seen = sshHost ? remoteShell(`cat ${envFile} 2>/dev/null`) : existsSync(envFile) ? readFileSync(envFile, "utf8").trim() : "";
      if (seen) return [seen === helperPane, `pane says ${seen}, tmux says ${helperPane}`];
      await sleep(100);
    }
    return [false, "the program in the pane never reported"];
  });

  // The control client, with the flags the app uses. Without them the rest
  // can still be checked, so fall back to a plain control client.
  let control = new Control(["-f", "no-output,ignore-size"]);
  let attached = await control.send("display-message -p probe-ok");
  let flagsWork = attached.ok && attached.lines[0] === "probe-ok";
  report("need", "control client: attach -f no-output,ignore-size", flagsWork, flagsWork ? "" : short(attached.lines.join(" ")));
  if (!flagsWork) {
    control.stop();
    control = new Control([]);
    attached = await control.send("display-message -p probe-ok");
  }
  const framed = attached.ok && attached.lines[0] === "probe-ok";
  report("need", "control client: replies come in %begin/%end blocks, flag 1 for our own", framed, framed ? "" : short(attached.lines.join(" ")));
  if (!framed) {
    control.stop();
    return;
  }

  await check("need", "client flags show in list-clients", async () => {
    const reply = await control.send("list-clients -F '#{client_control_mode}\t#{client_flags}'");
    const mine = reply.lines.find((l) => l.startsWith("1\t")) ?? "";
    return [mine.includes("no-output") && mine.includes("ignore-size"), mine.replace("\t", " ")];
  });
  if (!flagsWork) {
    await check("alt", "refresh-client -f no-output,ignore-size instead", async () => {
      const reply = await control.send("refresh-client -f no-output,ignore-size");
      const flags = await control.send("list-clients -F '#{client_control_mode}\t#{client_flags}'");
      const mine = flags.lines.find((l) => l.startsWith("1\t")) ?? "";
      return [reply.ok && mine.includes("no-output"), mine.replace("\t", " ")];
    });
  }
  if (!sshHost) {
    await check("need", "list-clients gives client_pid, client_name, session_id", async () => {
      const reply = await control.send("list-clients -F '#{client_pid}\t#{client_name}\t#{session_id}'");
      const mine = reply.lines.map((l) => l.split("\t")).find((p) => p[0] === String(control.pid));
      return [Boolean(mine && mine[1] && /^\$\d+$/.test(mine[2])), short(reply.lines.join(" | "))];
    });
  }

  let sessionId = "";
  await check("need", "list-windows with the app's format", async () => {
    const reply = await control.send(`list-windows -F '${WINDOW_FORMAT}'`);
    const parts = (reply.lines[0] ?? "").split("\t");
    sessionId = parts[0] ?? "";
    const ok = reply.ok && parts.length === 6 && /^\$\d+$/.test(parts[0]) && /^@\d+$/.test(parts[2]) && /^[01]$/.test(parts[4]);
    return [ok, short(reply.lines[0] ?? reply.lines.join(" "))];
  });

  const panes = async () => {
    const reply = await control.send(`list-panes -s -F '${PANE_FORMAT}'`);
    return reply.lines.map((l) => l.split("\t"));
  };
  await check("need", "list-panes -s with the app's format (16 fields)", async () => {
    const rows = await panes();
    const row = rows[0] ?? [];
    const ok = row.length === 16 && /^%\d+$/.test(row[0]) && [3, 4, 5, 6].every((i) => /^\d+$/.test(row[i])) && /^[01]$/.test(row[9]);
    return [ok, `${rows.length} panes, first: ${short(row.join(" "), 50)}`];
  });

  // Layout: a second pane beside the first must report where it is.
  let before = control.notes.length;
  await control.send("split-window -h -d -t ':0'");
  await check("need", "pane_left and pane_top place a split pane", async () => {
    const rows = await panes();
    const right = rows.find((r) => Number(r[3]) > 0);
    return [Boolean(right), right ? `pane ${right[0]} at column ${right[3]}, row ${right[4]}` : "no pane reports a column above 0"];
  });
  await check("need", "notification: %layout-change", async () => Boolean(await control.note("%layout-change", before)));

  await check("need", "zoomed window: only the zoomed pane counts as on screen", async () => {
    await control.send("resize-pane -Z -t ':0'");
    const rows = (await panes()).filter((r) => r[9] === "1");
    await control.send("resize-pane -Z -t ':0'");
    return [rows.length === 1, `${rows.length} panes on screen while zoomed`];
  });

  // Window notifications.
  before = control.notes.length;
  const added = await control.send("new-window -d -n extra -P -F '#{window_id}'");
  const extra = added.lines[0] ?? "";
  await check("need", "notification: %window-add", async () => Boolean(await control.note("%window-add", before)));
  before = control.notes.length;
  await control.send(`rename-window -t '${extra}' renamed`);
  await check("need", "notification: %window-renamed", async () => Boolean(await control.note("%window-renamed", before)));
  before = control.notes.length;
  const selected = await control.send(`select-window -t '${extra}'`);
  await check("need", "select-window by id, and %session-window-changed", async () => [
    selected.ok && Boolean(await control.note("%session-window-changed", before)),
    selected.ok ? "" : short(selected.lines.join(" ")),
  ]);
  before = control.notes.length;
  await control.send(`kill-window -t '${extra}'`);
  await check("need", "notification: %window-close", async () =>
    Boolean((await control.note("%window-close", before)) ?? (await control.note("%unlinked-window-close", before, 100))));

  // The birds' state: per-pane user options, written by the hook script.
  const target = helperPane;
  const subscribed = await control.send(`refresh-client -B '${SUBSCRIPTION}'`);
  report("need", "refresh-client -B subscription over all panes (%*)", subscribed.ok, subscribed.ok ? "" : short(subscribed.lines.join(" ")));
  await sleep(1500); // let the first round of subscription values pass

  before = control.notes.length;
  const set = tmux("set-option", "-p", "-t", target, "@ravelall_pid", "4242", ";", "set-option", "-p", "-t", target, "@ravelall_state", "working");
  report("need", "set-option -p @ravelall_state (two commands joined with ;)", set.ok, set.err);
  await check("need", "show-options -pqv reads it back", async () => {
    const shown = tmux("show-options", "-pqv", "-t", target, "@ravelall_state");
    return [shown.out === "working", shown.out || shown.err];
  });
  await check("need", "#{@ravelall_state} is per pane in list-panes", async () => {
    const rows = await panes();
    const mine = rows.find((r) => r[0] === target);
    const others = rows.filter((r) => r[0] !== target && r[7] !== "");
    return [mine?.[7] === "working" && mine?.[8] === "4242" && others.length === 0, `this pane: ${mine?.[7] || "empty"}, others set: ${others.length}`];
  });
  await check("need", "the subscription reports the option change", async () => {
    const note = await control.note("%subscription-changed ravelall", before, 4000);
    return [Boolean(note), note ? short(note) : "nothing within 4 s"];
  });
  await check("need", "set-option -p -u removes it", async () => {
    tmux("set-option", "-p", "-u", "-t", target, "@ravelall_state");
    const shown = tmux("show-options", "-pqv", "-t", target, "@ravelall_state");
    return [shown.out === "", shown.out];
  });

  // Names: the pane title, set by tmux and by the program in the pane.
  await check("need", "a program sets the pane title (OSC 2)", async () => {
    const title = (await panes()).find((r) => r[0] === target)?.[15];
    return [title === "probe-title", `title is ${JSON.stringify(title)}`];
  });
  before = control.notes.length;
  await check("need", "select-pane -T sets the title, and the subscription reports it", async () => {
    const reply = await control.send(`select-pane -t '${target}' -T by-hand`);
    const title = (await panes()).find((r) => r[0] === target)?.[15];
    const note = await control.note("%subscription-changed ravelall", before, 4000);
    return [reply.ok && title === "by-hand" && Boolean(note), `title is ${JSON.stringify(title)}, ${note ? "reported" : "not reported"}`];
  });

  // Pane output must not reach the control client.
  await check("need", "no %output reaches the control client", async () => {
    before = control.notes.length;
    await control.send("send-keys -t ':0.0' 'echo ravelall-probe' Enter");
    await sleep(700);
    const output = control.notes.slice(before).filter((n) => n.startsWith("%output") || n.startsWith("%extended-output"));
    return [output.length === 0, `${output.length} output lines`];
  });

  // The app turns tmux's own status line off for the session it shows.
  await check("need", "status off for one session, and set-option -u undoes it", async () => {
    const off = await control.send(`set-option -t '${sessionId}' status off`);
    const shown = tmux("show-options", "-v", "-t", SESSION, "status");
    const undone = tmux("set-option", "-u", "-t", SESSION, "status");
    const after = tmux("show-options", "-v", "-t", SESSION, "status");
    return [off.ok && shown.out === "off" && undone.ok && after.out === "", `set: ${shown.out || "empty"}, after undo: ${after.out || "empty"}`];
  });

  await check("need", "switch-client -t <session id> on the control client", async () => {
    const reply = await control.send(`switch-client -t '${sessionId}'`);
    return [reply.ok, reply.ok ? "" : short(reply.lines.join(" "))];
  });

  // Over SSH the app asks tmux to run a shell command on its own machine, to
  // see whether an agent's process is still there. tmux prints what the
  // command printed as a plain line after the reply block.
  await check("need", "run-shell output reaches the control client (used over SSH)", async () => {
    const reply = await control.send("run-shell 'kill -0 999999 2>/dev/null || echo ravelall-gone %7'");
    for (let i = 0; i < 40 && !control.plain.includes("ravelall-gone %7"); i++) await sleep(50);
    const inBlock = reply.lines.includes("ravelall-gone %7");
    return [reply.ok && (inBlock || control.plain.includes("ravelall-gone %7")), inBlock ? "inside the reply block" : short(control.plain.join(" | "))];
  });

  // Other places the state could live.
  await check("alt", "session option named after the pane (@ravelall_state_<n>)", async () => {
    const name = `@ravelall_state_${target.slice(1)}`;
    const setOne = tmux("set-option", "-t", SESSION, name, "working");
    const shown = tmux("show-options", "-v", "-t", SESSION, name);
    const listed = tmux("show-options", "-t", SESSION);
    return [setOne.ok && shown.out === "working" && listed.out.includes(name), shown.out || setOne.err];
  });
  await check("alt", "subscription on one session option (a change counter)", async () => {
    const sub = await control.send("refresh-client -B 'ravelall-rev::#{@ravelall_rev}'");
    await sleep(1200);
    const from = control.notes.length;
    tmux("set-option", "-t", SESSION, "@ravelall_rev", String(Date.now()));
    const note = await control.note("%subscription-changed ravelall-rev", from, 4000);
    return [sub.ok && Boolean(note), note ? short(note) : "nothing within 4 s"];
  });
  await check("alt", "window option (set-option -w @name)", async () => {
    const setOne = tmux("set-option", "-w", "-t", `${SESSION}:0`, "@ravelall_probe", "1");
    const shown = tmux("show-options", "-wqv", "-t", `${SESSION}:0`, "@ravelall_probe");
    return [setOne.ok && shown.out === "1", shown.out || setOne.err];
  });

  control.stop();
  if (work) rmSync(work, { recursive: true, force: true });
  if (sshHost) remoteShell(`rm -f ${envFile}`);
}

try {
  await main();
} finally {
  const killed = tmux("kill-server");
  console.log(`\n${killed.ok ? "Removed" : "Could not remove"} the probe server (-L ${socket}).`);
}
const failed = results.filter((r) => r.kind === "need" && !r.ok).length;
const needed = results.filter((r) => r.kind === "need").length;
const alt = results.filter((r) => r.kind === "alt");
console.log(`${needed - failed} of ${needed} needed checks pass; ${alt.filter((r) => r.ok).length} of ${alt.length} alternatives work.`);
process.exit(failed ? 1 : 0);
