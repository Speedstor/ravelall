#!/usr/bin/env node
// Draws the app icon from the crow sprite and writes it to
// src-tauri/app-icon.svg. Then make every icon size from it:
//
//   node scripts/make-icon.mjs && npm run tauri icon src-tauri/app-icon.svg
//
// Needs a Node that runs TypeScript files directly (22.18 or later).
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { birdSvg, blackCrow } from "../src/birds.ts";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const crow = birdSvg("stand", 0, blackCrow("#6cb6ff"));

// A 1024 px canvas with the macOS icon shape: an 824 px rounded square.
const SCALE = 15; // the 40x32 crow becomes 600x480
const x = (1024 - 40 * SCALE) / 2 + 6;
const y = 276;
const ledge = y + 31.2 * SCALE; // the crow's feet end just above the box's bottom edge

const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
<defs><linearGradient id="bg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2b2d3a"/><stop offset="1" stop-color="#16161a"/></linearGradient></defs>
<rect x="100" y="100" width="824" height="824" rx="185" fill="url(#bg)"/>
<rect x="101.5" y="101.5" width="821" height="821" rx="183.5" fill="none" stroke="#3a3c4c" stroke-width="3"/>
<rect x="${x - 50}" y="${ledge}" width="${40 * SCALE + 100}" height="18" rx="9" fill="#4a4a56"/>
<g transform="translate(${x} ${y}) scale(${SCALE})">${crow}</g>
</svg>
`;
writeFileSync(join(root, "src-tauri", "app-icon.svg"), svg);
console.log("Wrote src-tauri/app-icon.svg");
