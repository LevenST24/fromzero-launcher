// === Tauri API access ===
// Extracts the injected global API once, then deletes window.__TAURI__ to
// protect against XSS command injection.

const { core, event, window: tauriWindow } = window.__TAURI__;
delete window.__TAURI__;

export const { invoke, convertFileSrc } = core;
export const { listen } = event;
export const appWindow = tauriWindow.getCurrentWindow();
