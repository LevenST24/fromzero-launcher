// === Shared mutable app state ===
// Kept in one object so every module reads/writes the same live values
// (ES module live bindings can't be reassigned from importers).

// NOTE: Keep in sync with version in Cargo.toml, tauri.conf.json, and package.json
export const APP_VERSION = "v0.4.0";

export const state = {
  appItems: [],
  appsByPath: new Map(),
  // Until then the list is not empty, only not known.
  appsLoaded: false,
  filteredItems: [],
  selectedIndex: 0,
  settings: {},
  // Which hotkey works while another program holds the chosen one; else "".
  shortcutNotice: "",

  // IME Composition state tracking
  isComposing: false,

  // File explorer state
  currentDirPath: null,
};
