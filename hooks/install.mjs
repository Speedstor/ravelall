#!/usr/bin/env node
// Adds the ravelall hooks to Claude Code's user settings (~/.claude/settings.json),
// on this computer or on another one over SSH. It first shows what it would
// change and asks; nothing is written without a yes.
//
//   node hooks/install.mjs                  this computer
//   node hooks/install.mjs --ssh host       another machine (the hook script is copied there)
//   node hooks/install.mjs --remove         take the ravelall entries out again
//   node hooks/install.mjs --yes            do not ask (for scripts)
//   --ssh-arg <arg>                         an extra argument for ssh, may be repeated
//   --settings <path>                       another settings file than ~/.claude/settings.json
//
// Safe to run again: earlier ravelall entries are replaced, other hooks are kept.
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline/promises";
import { fileURLToPath } from "node:url";

const args = process.argv.slice(2);
const option = (name) => {
  const values = [];
  for (let i = 0; i < args.length; i++) if (args[i] === name) values.push(args[++i]);
  return values;
};
const remove = args.includes("--remove");
const yes = args.includes("--yes");
const host = option("--ssh")[0];
const sshArgs = option("--ssh-arg");

const here = dirname(fileURLToPath(import.meta.url));
const localScript = join(here, "ravelall-hook.sh");
const example = JSON.parse(readFileSync(join(here, "claude-settings.example.json"), "utf8"));

const quote = (text) => `'${String(text).replaceAll("'", "'\\''")}'`;
/** Run a shell command on the other machine; `input` goes to its stdin. */
function remote(script, input) {
  const run = spawnSync("ssh", [...sshArgs, host, "--", "sh", "-c", quote(script)], {
    encoding: "utf8",
    input: input ?? "",
  });
  if (run.status !== 0) {
    throw new Error(`ssh ${host} failed: ${(run.stderr || run.error?.message || "").trim()}`);
  }
  return run.stdout;
}

// Where things are on the machine the hooks are for.
const home = host ? remote('printf %s "$HOME"') : homedir();
const settingsPath = option("--settings")[0] ?? `${home}/.claude/settings.json`;
const script = host ? `${home}/.local/share/ravelall/ravelall-hook.sh` : localScript;
const where = host ? `${host}:` : "";

const before = host
  ? remote(`cat ${quote(settingsPath)} 2>/dev/null || true`)
  : existsSync(settingsPath)
    ? readFileSync(settingsPath, "utf8")
    : "";
const settings = before.trim() ? JSON.parse(before) : {};

// The project was called stariie until 2026-11-28; entries from then are
// ours too, so that installing again replaces them.
const isOurs = (group) =>
  (group.hooks ?? []).some((h) => /(ravelall|stariie)-hook\.sh/.test(h.command ?? ""));
const hooks = settings.hooks ?? {};
let removed = 0;
for (const event of Object.keys(hooks)) {
  const kept = hooks[event].filter((group) => !isOurs(group));
  removed += hooks[event].length - kept.length;
  hooks[event] = kept;
  if (kept.length === 0) delete hooks[event];
}
const added = [];
if (!remove) {
  for (const [event, groups] of Object.entries(example.hooks)) {
    const ours = JSON.parse(
      JSON.stringify(groups).replaceAll("/ABSOLUTE/PATH/TO/ravelall/hooks/ravelall-hook.sh", script),
    );
    hooks[event] = [...(hooks[event] ?? []), ...ours];
    added.push(event);
  }
}
if (Object.keys(hooks).length) settings.hooks = hooks;
else delete settings.hooks;
const after = `${JSON.stringify(settings, null, 2)}\n`;

if (after === before) {
  console.log(`Nothing to change in ${where}${settingsPath}.`);
  process.exit(0);
}

// Say what would happen, then ask.
console.log(`This changes Claude Code's settings: ${where}${settingsPath}`);
if (removed) console.log(`  - removes ${removed} earlier ravelall ${removed === 1 ? "entry" : "entries"}`);
if (added.length) {
  console.log(`  - adds a hook that runs ${script}`);
  console.log(`    for ${added.length} events: ${added.join(", ")}`);
}
console.log("  - leaves every other setting and hook as it is");
if (before) console.log(`  - keeps the current file as ${settingsPath}.ravelall-backup`);
if (host && !remove) console.log(`It also copies the hook script to ${where}${script}`);

if (!yes) {
  if (!process.stdin.isTTY) {
    console.log("\nNot asked from a terminal, so nothing was changed. Pass --yes to go ahead.");
    process.exit(1);
  }
  const ask = createInterface({ input: process.stdin, output: process.stdout });
  const answer = (await ask.question("\nGo ahead? [y/N] ")).trim().toLowerCase();
  ask.close();
  if (answer !== "y" && answer !== "yes") {
    console.log("Nothing was changed.");
    process.exit(1);
  }
}

if (host) {
  if (!remove) {
    remote(
      `mkdir -p ${quote(dirname(script))} && cat > ${quote(script)} && chmod +x ${quote(script)}`,
      readFileSync(localScript, "utf8"),
    );
  }
  const backup = before ? `cp ${quote(settingsPath)} ${quote(`${settingsPath}.ravelall-backup`)} && ` : "";
  remote(`mkdir -p ${quote(dirname(settingsPath))} && ${backup}cat > ${quote(settingsPath)}`, after);
} else {
  if (before) copyFileSync(settingsPath, `${settingsPath}.ravelall-backup`);
  mkdirSync(dirname(settingsPath), { recursive: true });
  writeFileSync(settingsPath, after);
}
console.log(`${remove ? "Removed ravelall hooks from" : "Installed ravelall hooks in"} ${where}${settingsPath}`);
