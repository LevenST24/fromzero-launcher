import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { notesFor } from "../scripts/release-notes.mjs";

const all = readFileSync(new URL("../RELEASE_NOTES.md", import.meta.url), "utf8");

test("a release gets its own notes and nothing from other versions", () => {
  const notes = notesFor("v0.3.2", all);
  assert.match(notes, /^# .*v0\.3\.2\n/);
  assert.match(notes, /fromzero-launcher-v0\.3\.2-portable\.exe/);
  assert.doesNotMatch(notes, /^# .*v0\.(?:4\.0|3\.1)/m);
  assert.doesNotMatch(notes, /---\s*$/);
});

test("rules inside a section stay; the oldest section runs to the end", () => {
  const notes = notesFor("v0.3.0", all);
  assert.match(notes, /\n---\n[\s\S]*已知情况/);
  assert.ok(all.replaceAll("\r\n", "\n").trimEnd().endsWith(notes.trimEnd()));
});

test("the version in package.json has notes, an unknown one has none", () => {
  const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  assert.ok(notesFor("v" + version, all));
  assert.equal(notesFor("v0.3", all), null);
});

test("every place that spells out the version says the same", () => {
  const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
  const { version } = JSON.parse(read("package.json"));
  assert.deepEqual(
    {
      "Cargo.toml": /^version = "(.+)"$/m.exec(read("src-tauri/Cargo.toml"))?.[1],
      "tauri.conf.json": JSON.parse(read("src-tauri/tauri.conf.json")).version,
      "state.js": /APP_VERSION = "v(.+)"/.exec(read("src/js/state.js"))?.[1],
      "index.html": /v(\d+\.\d+\.\d+) · 正在加载/.exec(read("src/index.html"))?.[1],
    },
    {
      "Cargo.toml": version,
      "tauri.conf.json": version,
      "state.js": version,
      "index.html": version,
    },
  );
});

test("only the version being built can be released", () => {
  const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  const script = fileURLToPath(new URL("../scripts/release-notes.mjs", import.meta.url));
  const folder = mkdtempSync(join(tmpdir(), "release-notes-"));
  try {
    const run = (tag) => spawnSync(process.execPath, [script, tag, join(folder, "notes.md")]);
    assert.equal(run("v0.3.0").status, 1); // has notes, but the files would say another version
    assert.equal(run("v" + version).status, 0);
    assert.equal(readFileSync(join(folder, "notes.md"), "utf8"), notesFor("v" + version, all));
  } finally {
    rmSync(folder, { recursive: true });
  }
});
