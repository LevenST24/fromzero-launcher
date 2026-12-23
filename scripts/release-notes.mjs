// Writes one version's section of RELEASE_NOTES.md to a file:
//   node scripts/release-notes.mjs v0.4.0 notes.md
// Fails unless that is the version being built.
// A section starts at its "# … FromZero Launcher vX" heading and ends at the
// next one; the rule between two sections belongs to neither.

import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const HEADING = /^# .*FromZero Launcher (v\S+)\s*$/;

export function notesFor(version, markdown) {
  const lines = markdown.split(/\r?\n/);
  const start = lines.findIndex((line) => HEADING.exec(line)?.[1] === version);
  if (start < 0) return null;
  const rest = lines.slice(start + 1);
  const next = rest.findIndex((line) => HEADING.test(line));
  return [lines[start], ...(next < 0 ? rest : rest.slice(0, next))]
    .join("\n")
    .replace(/\s*(?:\n---\s*)?$/, "\n");
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [version, output] = process.argv.slice(2);
  const built = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
  if (version !== `v${built}`) {
    console.error(`${version} would publish files that say v${built}: change the version first`);
    process.exit(1);
  }
  const all = readFileSync(new URL("../RELEASE_NOTES.md", import.meta.url), "utf8");
  const notes = notesFor(version, all);
  if (!notes) {
    console.error(`RELEASE_NOTES.md has no section for ${version}`);
    process.exit(1);
  }
  writeFileSync(output, notes);
}
