// === Settings modal: tabs, sliders, theme, shortcut recording ===

import { invoke, listen, appWindow } from "./tauri.js";
import {
  searchInput,
  footerStatus,
  settingsToggle,
  settingsOverlay,
  settingsClose,
  settingsCancel,
  settingsSave,
  settingsReset,
  shortcutDisplay,
  recordBtn,
  themeSelect,
  autostartToggle,
  tabBtnGeneral,
  tabBtnGlass,
  tabBtnLayout,
  panelGeneral,
  panelGlass,
  panelLayout,
} from "./dom.js";
import { state, APP_VERSION } from "./state.js";
import { getEngineName, cancelSearch } from "./search.js";
import {
  glassSettings,
  DEFAULT_GLASS_SETTINGS,
  GLASS_SETTINGS_KEYS,
  applyVisualSettings,
  setGlassFps,
  debouncedSetCaptureFps,
  requestGlassRedraw,
} from "./glass.js";

let backupGlassSettings = null;
let currentShortcut = "Ctrl+Alt+Space";
let peekTimer = null;

// Tauri's name for the Windows key is not the one on the keyboard.
const shownKeys = (shortcut) => shortcut?.replace("Super+", "Win+");

let isRecording = false;

// Single source of truth for all glass/layout sliders
// (drives listeners, state reads, and UI sync below).
const SLIDER_DEFS = [
  { id: "slider-glass-blur", valId: "val-glass-blur", key: "glassBlur", isFloat: false },
  { id: "slider-glass-fps", valId: "val-glass-fps", key: "glassFps", isFloat: false },
  { id: "slider-strength", valId: "val-strength", key: "strength", isFloat: false },
  { id: "slider-edge-hl", valId: "val-edge-hl", key: "edgeHl", isFloat: true, precision: 2 },
  { id: "slider-specular", valId: "val-specular", key: "specular", isFloat: true, precision: 2 },
  { id: "slider-fresnel", valId: "val-fresnel", key: "fresnel", isFloat: true, precision: 1 },
  { id: "slider-corner-radius", valId: "val-corner-radius", key: "cornerRadius", isFloat: false },
  { id: "slider-z-radius", valId: "val-z-radius", key: "zRadius", isFloat: false },
  { id: "slider-opacity", valId: "val-opacity", key: "opacity", isFloat: true, precision: 2 },
  { id: "slider-squircle-n", valId: "val-squircle-n", key: "squircleN", isFloat: true, precision: 1 },
  { id: "slider-search-height", valId: "val-search-height", key: "searchHeight", isFloat: false },
  { id: "slider-search-offset", valId: "val-search-offset", key: "searchOffset", isFloat: false },
  { id: "slider-results-height", valId: "val-results-height", key: "resultsHeight", isFloat: false },
  { id: "slider-chroma", valId: "val-chroma", key: "chroma", isFloat: true, precision: 2 },
  { id: "slider-distort", valId: "val-distort", key: "distortion", isFloat: true, precision: 3 },
  { id: "slider-sat", valId: "val-sat", key: "saturation", isFloat: true, precision: 2 },
  { id: "slider-brightness", valId: "val-brightness", key: "brightness", isFloat: true, precision: 2 },
  { id: "slider-tint-strength", valId: "val-tint-strength", key: "tintStrength", isFloat: true, precision: 2 },
];

function formatSliderValue(def, val) {
  return def.precision !== undefined ? val.toFixed(def.precision) : String(val);
}

// Paints the part of the track left of the thumb.
function updateSliderFill(el) {
  const range = el.max - el.min;
  el.style.setProperty("--fill", `${range ? ((el.value - el.min) / range) * 100 : 0}%`);
}

// While a slider moves, everything but its own row clears away, so the change
// shows on the launcher behind it and the slider can still be read.
function peekSettingsOverlay(control) {
  if (!settingsOverlay) return;
  const row = control.closest(".settings-group");
  settingsOverlay.querySelector(".settings-group.peeking")?.classList.remove("peeking");
  row?.classList.add("peeking");
  settingsOverlay.classList.add("peek");
  clearTimeout(peekTimer);
  peekTimer = setTimeout(() => {
    settingsOverlay.classList.remove("peek");
  }, 900);
}

function initSliderListeners() {
  SLIDER_DEFS.forEach((def) => {
    const el = document.getElementById(def.id);
    if (!el) return;
    const valEl = document.getElementById(def.valId);
    const isFps = def.key === "glassFps";
    el.addEventListener("input", () => {
      const val = def.isFloat ? parseFloat(el.value) : parseInt(el.value);
      if (valEl) valEl.textContent = formatSliderValue(def, val);
      if (isFps) {
        setGlassFps(val);
        debouncedSetCaptureFps(val);
      } else {
        applyVisualSettings(readSlidersState());
      }
      updateSliderFill(el);
      peekSettingsOverlay(el);
    });
  });

  // Handle Bevel mode checkbox listener
  const bevelEl = document.getElementById("slider-bevel-mode");
  if (bevelEl) {
    bevelEl.addEventListener("change", () => {
      applyVisualSettings(readSlidersState());
      peekSettingsOverlay(bevelEl);
    });
  }
}

// Helper: Read sliders values
function readSlidersState() {
  const values = {};
  SLIDER_DEFS.forEach((def) => {
    const el = document.getElementById(def.id);
    if (!el) return;
    values[def.key] = def.isFloat ? parseFloat(el.value) : parseInt(el.value);
  });
  const bevelEl = document.getElementById("slider-bevel-mode");
  values.bevelMode = bevelEl ? bevelEl.checked : false;
  return values;
}

// Helper: Sync sliders elements to configurations
function syncSlidersToConfig(config) {
  SLIDER_DEFS.forEach((def) => {
    const el = document.getElementById(def.id);
    if (!el) return;
    const val = config[def.key] ?? DEFAULT_GLASS_SETTINGS[def.key];
    el.value = val;
    updateSliderFill(el);
    const valEl = document.getElementById(def.valId);
    if (valEl) valEl.textContent = formatSliderValue(def, val);
  });
  const bevelEl = document.getElementById("slider-bevel-mode");
  if (bevelEl) {
    bevelEl.checked = !!config.bevelMode;
  }
}

// The app colour chosen in Windows' settings.
const systemLight = window.matchMedia("(prefers-color-scheme: light)");
let currentTheme = "dark";

// What lay behind the launcher when it was last summoned. The next summon
// starts from it: the screen can only be read once the launcher is on it.
const BACKDROP_KEY = "backdrop-theme";
const backdropTheme = () =>
  localStorage.getItem(BACKDROP_KEY) === "light" ? "light" : "dark";

export function applyTheme(theme) {
  currentTheme = theme;
  if (theme === "system") theme = systemLight.matches ? "light" : "dark";
  if (theme === "backdrop") theme = backdropTheme();
  document.documentElement.setAttribute("data-theme", theme);
  requestGlassRedraw();
}

/** Remembers whether the desktop behind is dark, and fades to the theme that
    suits it if the user lets the theme follow. */
function followBackdrop(dark) {
  const before = backdropTheme();
  localStorage.setItem(BACKDROP_KEY, dark ? "dark" : "light");
  if (currentTheme !== "backdrop" || backdropTheme() === before) return;
  const root = document.documentElement;
  root.classList.add("theme-fade");
  setTimeout(() => root.classList.remove("theme-fade"), 200);
  applyTheme(currentTheme);
}

systemLight.addEventListener("change", () => {
  if (currentTheme === "system") applyTheme(currentTheme);
});

const chosenTheme = () => themeSelect?.querySelector(":checked")?.value;

function showTheme(theme) {
  const choice = themeSelect?.querySelector(`[value="${theme || "dark"}"]`);
  if (choice) choice.checked = true;
}

function switchTab(tab) {
  const tabs = [
    { name: "general", btn: tabBtnGeneral, panel: panelGeneral },
    { name: "glass", btn: tabBtnGlass, panel: panelGlass },
    { name: "layout", btn: tabBtnLayout, panel: panelLayout },
  ];

  tabs.forEach((t) => {
    const isActive = t.name === tab;
    if (t.btn) {
      t.btn.classList.toggle("active", isActive);
      t.btn.setAttribute("aria-selected", String(isActive));
      t.btn.tabIndex = isActive ? 0 : -1;
    }
    if (t.panel) {
      t.panel.classList.toggle("active", isActive);
      t.panel.hidden = !isActive;
    }
  });
}

const webFallback = document.getElementById("web-fallback");
const appAliases = document.getElementById("app-aliases");

function readAliases() {
  const aliases = Object.create(null);
  for (const pair of appAliases.value.split(/[;；]/)) {
    if (!pair.trim()) continue;
    const match = pair.trim().match(/^([^\s=＝]+)\s*[=＝]\s*(.+)$/);
    if (!match) throw new Error("请按“关键词=完整应用名”填写，多个用分号分隔");
    const keyword = match[1].normalize("NFKC").toLowerCase();
    if (aliases[keyword]) throw new Error("应用关键词重复：" + keyword);
    aliases[keyword] = match[2];
  }
  return aliases;
}

function customDirsInput() {
  return document.getElementById("custom-dirs-input");
}

function fillCustomDirsInput() {
  const el = customDirsInput();
  if (el) el.value = (state.settings.custom_app_dirs || []).join("; ");
}

function parseCustomDirsInput() {
  const el = customDirsInput();
  if (!el) return state.settings.custom_app_dirs || [];
  // Explorer copies a path in quotes, which no name can hold. A Chinese input
  // method types ； for ;, which a name can.
  return el.value
    .split(/[;"]|；(?=\s*"?[a-z]:)/i)
    .map((s) => s.trim())
    .filter(Boolean);
}

function fillEngineList() {
  const list = document.getElementById("engine-list");
  if (!list) return;
  const engines = Object.keys(state.settings.web_engines || {}).sort();
  list.replaceChildren(
    ...engines.map((prefix) => {
      const item = document.createElement("span");
      const key = document.createElement("kbd");
      key.className = "key-badge";
      key.textContent = prefix;
      item.append(key, getEngineName(prefix));
      return item;
    }),
  );
}

function showSettingsError(message) {
  const el = document.getElementById("settings-error");
  if (!el) return;
  el.textContent = message;
  el.title = message;
}

export function openSettings() {
  switchTab("general");
  if (settingsOverlay) {
    settingsOverlay.classList.add("active");
    settingsOverlay.setAttribute("aria-hidden", "false");
    settingsOverlay.inert = false;
  }
  showTheme(state.settings.theme);
  currentShortcut = state.settings.shortcut || "Ctrl+Alt+Space";
  if (shortcutDisplay) shortcutDisplay.textContent = shownKeys(currentShortcut);
  if (autostartToggle)
    autostartToggle.checked = state.settings.autostart || false;
  webFallback.checked = state.settings.web_fallback !== false;
  appAliases.value = Object.entries(state.settings.app_aliases || {})
    .map(([key, name]) => key + "=" + name).join("; ");
  fillCustomDirsInput();
  fillEngineList();
  showSettingsError("");

  // Back up settings in case of user cancel
  backupGlassSettings = { ...glassSettings };

  // Set sliders value to current config
  syncSlidersToConfig(glassSettings);
  requestAnimationFrame(() => settingsClose?.focus());
}

export function closeSettings() {
  clearTimeout(peekTimer);
  if (settingsOverlay) {
    settingsOverlay.classList.remove("active", "peek");
    settingsOverlay.setAttribute("aria-hidden", "true");
    settingsOverlay.inert = true;
  }
  if (isRecording) toggleRecordingShortcut();

  // Restore backed up visual parameters if canceled
  if (backupGlassSettings) {
    applyVisualSettings(backupGlassSettings);
    applyTheme(state.settings.theme || "dark");
    backupGlassSettings = null;
  }

  // Not the button that opened the settings: typing would go nowhere.
  searchInput?.focus();
}

/** Say so, next to the setting too, when the chosen hotkey does not work. */
export async function refreshShortcutNotice() {
  let status = {};
  try {
    status = await invoke("shortcut_status");
  } catch (e) {
    console.warn("[FromZero] Could not read the shortcut status:", e);
  }
  const [wanted, active] = [status.wanted, status.active].map(shownKeys);
  if (!wanted || wanted === active) state.shortcutNotice = "";
  else if (active) state.shortcutNotice = `${wanted} 被占用，请用 ${active}`;
  else state.shortcutNotice = `${wanted} 被占用，请换一个`;
  const el = document.getElementById("shortcut-notice");
  if (!el) return;
  el.textContent = state.shortcutNotice;
  el.hidden = !state.shortcutNotice;
}

// Only what is on the open page: who undoes a slider keeps the hotkey.
function resetPage() {
  if (panelGeneral?.classList.contains("active")) {
    currentShortcut = "Ctrl+Alt+Space";
    if (shortcutDisplay) shortcutDisplay.textContent = shownKeys(currentShortcut);
    showTheme("dark");
    applyTheme("dark");
    if (autostartToggle) autostartToggle.checked = false;
    webFallback.checked = true;
    appAliases.value = "";
    return;
  }
  const config = readSlidersState();
  const onPage = (id) => document.querySelector(`.tab-panel.active #${id}`);
  for (const { id, key } of [...SLIDER_DEFS, { id: "slider-bevel-mode", key: "bevelMode" }]) {
    if (onPage(id)) config[key] = DEFAULT_GLASS_SETTINGS[key];
  }
  syncSlidersToConfig(config);
  applyVisualSettings(config);
}

async function saveSettingsConfig() {
  const nextSettings = JSON.parse(JSON.stringify(state.settings));
  nextSettings.theme = chosenTheme() ?? nextSettings.theme;
  nextSettings.shortcut = currentShortcut;
  if (autostartToggle) nextSettings.autostart = autostartToggle.checked;
  nextSettings.custom_app_dirs = parseCustomDirsInput();
  nextSettings.web_fallback = webFallback.checked;
  try {
    nextSettings.app_aliases = readAliases();
  } catch (error) {
    switchTab("general");
    showSettingsError(error.message);
    appAliases.focus();
    return;
  }

  const nextGlassSettings = readSlidersState();
  nextSettings.glass_settings = Object.fromEntries(
    Object.entries(GLASS_SETTINGS_KEYS).map(([key, snakeKey]) => [
      snakeKey,
      nextGlassSettings[key],
    ]),
  );

  try {
    const saved = await invoke("update_settings", {
      settings: nextSettings,
      oldSettings: state.settings,
    });
    // Rebuild an open query on the next focus with the new preferences.
    if ((state.settings.web_fallback !== false) !== nextSettings.web_fallback ||
        JSON.stringify(state.settings.app_aliases || {}) !== JSON.stringify(nextSettings.app_aliases)) {
      cancelSearch();
    }
    // Success: commit to global state
    state.settings = { ...nextSettings, ...saved };
    Object.assign(glassSettings, nextGlassSettings);
    applyTheme(state.settings.theme);
    backupGlassSettings = null;
    closeSettings();
    await refreshShortcutNotice();
    if (footerStatus)
      footerStatus.textContent =
        state.shortcutNotice || `${APP_VERSION} · 设置已保存`;
    try {
      await appWindow.hide();
    } catch (e) {
      console.warn("[FromZero] Hide after save failed:", e);
    }
  } catch (error) {
    console.error("[FromZero] Save settings error:", error);
    showSettingsError(`保存失败：${shownKeys(String(error))}`);
  }
}

function toggleRecordingShortcut() {
  isRecording = !isRecording;
  invoke("record_shortcut", { on: isRecording }).catch((e) =>
    console.warn("[FromZero] The present hotkey cannot be recorded:", e),
  );
  if (isRecording) {
    if (recordBtn) {
      recordBtn.textContent = "请按键…";
      recordBtn.classList.add("recording");
    }
    // Blur any focused element so keyboard events reach window/document reliably
    if (document.activeElement && document.activeElement !== document.body) {
      document.activeElement.blur();
    }
  } else {
    if (recordBtn) {
      recordBtn.textContent = "录制";
      recordBtn.classList.remove("recording");
    }
    // Takes away the message about a key that cannot be used.
    if (shortcutDisplay) shortcutDisplay.textContent = shownKeys(currentShortcut);
  }
}

const KEY_NAMES = {
  Backquote: "`", Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]",
  Backslash: "\\", Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/",
  ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
};
const OTHER_KEYS = new Set([
  "Space", "Tab", "Enter", "Backspace", "Insert", "Delete", "Home", "End",
  "PageUp", "PageDown", "Pause", "PrintScreen", "ScrollLock",
]);

// The name Windows registers the key by. Not `event.key`: with Shift that is
// "@" instead of 2, and with an input method it can be "Process". Letters are
// the exception, because their places differ between keyboards.
function keyName({ key, code }) {
  if (/^[a-z]$/i.test(key)) return key.toUpperCase();
  if (KEY_NAMES[code]) return KEY_NAMES[code];
  if (OTHER_KEYS.has(code) || /^F\d+$/.test(code)) return code;
  const [, kind, name] = /^(Key|Digit|Numpad)(\w+)$/.exec(code) ?? [];
  if (!kind) return null;
  return kind === "Numpad" ? `Num${name}` : name;
}

function recordShortcut(e) {
  const parts = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");

  const ignoreKeys = ["Control", "Alt", "Shift", "Meta", "CapsLock", "NumLock"];
  const hasModifier = e.ctrlKey || e.altKey || e.shiftKey || e.metaKey;
  const hasNonShiftModifier = e.ctrlKey || e.altKey || e.metaKey;
  const isFunctionKey = /^F([1-9]|1[0-9]|2[0-4])$/.test(e.key);

  // Prefer global hotkeys that cannot be triggered by normal uppercase typing.
  // Allow: Ctrl/Alt/Super combinations, Shift with another modifier, or function keys.
  if (
    (!hasModifier || (e.shiftKey && !hasNonShiftModifier)) &&
    !isFunctionKey
  ) {
    if (shortcutDisplay)
      shortcutDisplay.textContent = "需含 Ctrl/Alt/Win";
    return;
  }

  if (ignoreKeys.includes(e.key)) return;
  const name = keyName(e);
  if (!name) {
    if (shortcutDisplay) shortcutDisplay.textContent = "这个键不能用";
    return;
  }
  currentShortcut = [...parts, name].join("+");
  toggleRecordingShortcut();
}

export function initSettingsUI() {
  if (settingsToggle) settingsToggle.addEventListener("click", openSettings);
  // The notes that show under the mouse, for a screen reader.
  document.querySelectorAll(".settings-group[title]").forEach((row) =>
    row.querySelector("input")?.setAttribute("aria-description", row.title));
  if (settingsClose) settingsClose.addEventListener("click", closeSettings);
  if (settingsCancel) settingsCancel.addEventListener("click", closeSettings);
  if (settingsSave) settingsSave.addEventListener("click", saveSettingsConfig);
  if (settingsReset) settingsReset.addEventListener("click", resetPage);

  if (tabBtnGeneral)
    tabBtnGeneral.addEventListener("click", () => switchTab("general"));
  if (tabBtnGlass)
    tabBtnGlass.addEventListener("click", () => switchTab("glass"));
  if (tabBtnLayout)
    tabBtnLayout.addEventListener("click", () => switchTab("layout"));

  const tabs = [tabBtnGeneral, tabBtnGlass, tabBtnLayout].filter(Boolean);
  tabs.forEach((tab, index) => {
    tab.addEventListener("keydown", (event) => {
      if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key))
        return;
      event.preventDefault();
      let nextIndex = index;
      if (event.key === "Home") nextIndex = 0;
      else if (event.key === "End") nextIndex = tabs.length - 1;
      else if (event.key === "ArrowDown") nextIndex = (index + 1) % tabs.length;
      else nextIndex = (index - 1 + tabs.length) % tabs.length;

      const nextTab = tabs[nextIndex];
      const panelId = nextTab.getAttribute("aria-controls");
      switchTab(panelId?.replace("panel-", "") ?? "general");
      nextTab.focus();
    });
  });

  // The theme previews at once; closing without saving puts the old one back.
  themeSelect?.addEventListener("change", () => applyTheme(chosenTheme()));

  if (recordBtn) recordBtn.addEventListener("click", toggleRecordingShortcut);
  listen("glass-backdrop", ({ payload }) => followBackdrop(payload.dark)).catch(
    (e) => console.error("[FromZero] No backdrop events:", e),
  );
  // The hotkey in use, which never arrives as a key event.
  listen("shortcut-pressed", ({ payload }) => {
    if (!isRecording) return;
    currentShortcut = payload;
    toggleRecordingShortcut();
  }).catch((e) => console.warn("[FromZero] No hotkey events:", e));

  // Register visual sliders change events
  initSliderListeners();

  // Dedicated keydown listener for shortcut recording at document level
  // (separate from handleGlobalKeys which is on window and may miss events
  //  when focus is inside the modal overlay)
  document.addEventListener("keydown", (e) => {
    if (
      e.key === "Tab" &&
      settingsOverlay?.classList.contains("active")
    ) {
      const focusable = Array.from(
        settingsOverlay.querySelectorAll(
          'button:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter(
        // Not the tabs that only the arrow keys reach: Shift+Tab would pass by
        // the first element and go on to the launcher behind the settings.
        (element) => element.tabIndex >= 0 && element.getClientRects().length > 0,
      );
      if (focusable.length > 0) {
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
      }
    }
    if (!isRecording) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") {
      currentShortcut = state.settings.shortcut || "Ctrl+Alt+Space";
      if (shortcutDisplay) shortcutDisplay.textContent = shownKeys(currentShortcut);
      toggleRecordingShortcut();
      return;
    }
    recordShortcut(e);
  });

  document.addEventListener("mousedown", (e) => {
    if (isRecording && recordBtn && e.target !== recordBtn) {
      toggleRecordingShortcut();
    }
  });
}
