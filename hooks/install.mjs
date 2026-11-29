#!/usr/bin/env node
// Adds the ravelall hooks to Claude Code's user settings (~/.claude/settings.json).
// Safe to run again: earlier ravelall entries are replaced, other hooks are kept.
// Pass --remove to take the ravelall entries out again.
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "ravelall-hook.sh");
const settingsPath = join(homedir(), ".claude", "settings.json");
const remove = process.argv.includes("--remove");

const example = JSON.parse(readFileSync(join(here, "claude-settings.example.json"), "utf8"));
const settings = existsSync(settingsPath) ? JSON.parse(readFileSync(settingsPath, "utf8")) : {};
if (existsSync(settingsPath)) copyFileSync(settingsPath, `${settingsPath}.ravelall-backup`);

// The project was called stariie until 2026-11-28; entries from then are
// ours too, so that installing again replaces them.
const isOurs = (group) =>
  (group.hooks ?? []).some((h) => /(ravelall|stariie)-hook\.sh/.test(h.command ?? ""));
const hooks = settings.hooks ?? {};
for (const event of Object.keys(hooks)) {
  hooks[event] = hooks[event].filter((group) => !isOurs(group));
  if (hooks[event].length === 0) delete hooks[event];
}
if (!remove) {
  for (const [event, groups] of Object.entries(example.hooks)) {
    const ours = JSON.parse(
      JSON.stringify(groups).replaceAll("/ABSOLUTE/PATH/TO/ravelall/hooks/ravelall-hook.sh", script),
    );
    hooks[event] = [...(hooks[event] ?? []), ...ours];
  }
}
if (Object.keys(hooks).length) settings.hooks = hooks;
else delete settings.hooks;

mkdirSync(dirname(settingsPath), { recursive: true });
writeFileSync(settingsPath, `${JSON.stringify(settings, null, 2)}\n`);
console.log(`${remove ? "Removed ravelall hooks from" : "Installed ravelall hooks in"} ${settingsPath}`);
