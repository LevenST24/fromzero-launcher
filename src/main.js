// === FromZero Launcher — entry module ===
// Wires modules together: init, global keyboard handling, event listeners.

import { invoke, listen, appWindow } from "./js/tauri.js";
import { state, APP_VERSION } from "./js/state.js";
import {
  searchInput,
  recentGrid,
  resultsList,
  footerStatus,
  settingsOverlay,
} from "./js/dom.js";
import {
  glassSettings,
  GLASS_SETTINGS_KEYS,
  applyVisualSettings,
  handleWindowFocus,
  initGlassLifecycle,
} from "./js/glass.js";
import {
  handleSearch,
  cancelSearch,
  prepareSelection,
  refreshAppSearch,
  resumeSearch,
  suspendSearch,
  renderRecentApps,
  createIconElement,
  holdRows,
  updateSelectionVisual,
  executeItemAction,
  fileOf,
  showInExplorer,
  isHome,
  handleHomeKey,
  clearHomeSelection,
} from "./js/search.js";
import { pausePreview } from "./js/preview.js";
import {
  applyTheme,
  openSettings,
  closeSettings,
  initSettingsUI,
  syncGeneralSettingsUI,
  refreshShortcutNotice,
} from "./js/settings-ui.js";

// Global error diagnostics forwarded to the Rust backend console
window.onerror = function (message, source, lineno, colno, error) {
  const msg = `[Global JS Error] ${message} at ${source}:${lineno}:${colno}`;
  console.error(msg);
  invoke("debug_log", { msg: msg }).catch(() => {});
  return false;
};
window.addEventListener("unhandledrejection", function (event) {
  const msg = `[Unhandled Promise Rejection] ${event.reason}`;
  console.error(msg);
  invoke("debug_log", { msg: msg }).catch(() => {});
});

function resultIndexFromEvent(event) {
  if (state.isComposing || !(event.target instanceof Element) || !resultsList) {
    return null;
  }
  const result = event.target.closest(".result-item");
  if (!result || !resultsList.contains(result)) return null;

  const index = Number.parseInt(result.dataset.index ?? "", 10);
  return Number.isInteger(index) && index >= 0 && index < state.filteredItems.length
    ? index
    : null;
}

// A Chinese input method types 》 for >, C：、 for C:\ and baidu。com for
// baidu.com. Put right where only a command, a path or an address makes sense.
function useLatinPunctuation(event) {
  // Deleting back to a 、 is no typing.
  if (event?.inputType?.startsWith("delete")) return;
  const typed = searchInput.value;
  const text = typed
    .replace(/^》/, ">")
    .replace(/^(\s*(?:[a-z]|https?))：/i, "$1:")
    // Not in "一、总结.docx".
    .replace(/^(\s*[a-z]:(?:.*\\(?!(?:\d{1,2}|[一二三四五六七八九十]+)、$)[^\\]*)?)、$/i, "$1\\")
    .replace(/^\s*[a-z\d-]+(?:[.。][a-z\d-]+)+(?=$|[/:?#])/i, (host) =>
      host.replaceAll("。", "."));
  if (text === typed) return;
  const caret = searchInput.selectionStart;
  searchInput.value = text;
  searchInput.setSelectionRange(caret, caret);
}

function bindCoreUiEvents() {
  if (searchInput) {
    searchInput.addEventListener("compositionstart", () => {
      state.isComposing = true;
      cancelSearch();
    });
    searchInput.addEventListener("compositionend", () => {
      state.isComposing = false;
      useLatinPunctuation();
      void handleSearch({ deferFiles: true });
    });
    searchInput.addEventListener("input", (event) => {
      if (state.isComposing) return;
      useLatinPunctuation(event);
      void handleSearch({ deferFiles: true });
    });
  }

  window.addEventListener("keydown", handleGlobalKeys);
  // A click on a result or on an empty spot would take the focus out of the
  // search box, and typing would go nowhere.
  window.addEventListener("mousedown", (event) => {
    if (settingsOverlay?.classList.contains("active")) return;
    if (!event.target.closest("button, input, .preview-content")) {
      event.preventDefault();
      // It may be in the preview, where a PDF keeps every key to itself.
      searchInput?.focus();
    }
  });
  const leave = () => {
    // Focusing the embedded PDF can blur the top-level window too.
    if (document.hasFocus()) return;
    suspendSearch();
    pausePreview();
    clearHomeSelection();
  };
  window.addEventListener("blur", leave);
  // The page hears nothing when the PDF loses the focus to another program.
  listen("tauri://blur", leave).catch((e) =>
    console.warn("[FromZero] No window blur events:", e),
  );
  window.addEventListener("pagehide", cancelSearch);
  // The browser's own menu (back, reload, print) is only of use where there
  // is text to copy or paste.
  window.addEventListener("contextmenu", (event) => {
    const field = event.target instanceof Element &&
      event.target.closest('input[type="text"], .preview-content');
    if (!field) event.preventDefault();
  });
  // Names and paths that are cut off show whole in a tooltip.
  const mayBeCut =
    ".recent-name, .result-title, .result-subtitle, .preview-header, .folder-list span";
  window.addEventListener("pointermove", ({ target }) => {
    if (!(target instanceof Element) || !target.matches(mayBeCut)) return;
    if (target.scrollWidth > target.clientWidth) target.title = target.textContent;
    else target.removeAttribute("title");
  });
  window.addEventListener("focus", resumeSearch);

  // The mouse takes over from the keyboard highlight on the home page.
  recentGrid?.addEventListener("pointermove", (event) => {
    if (event.movementX || event.movementY) clearHomeSelection();
  });

  if (!resultsList) return;
  resultsList.addEventListener("click", (event) => {
    const index = resultIndexFromEvent(event);
    if (index === null) return;
    state.selectedIndex = index;
    updateSelectionVisual();
  });
  resultsList.addEventListener("dblclick", (event) => {
    const index = resultIndexFromEvent(event);
    if (index === null) return;
    state.selectedIndex = index;
    updateSelectionVisual();
    void executeItemAction(state.filteredItems[index]);
  });
  // Scrolling or appending results beneath a stationary cursor can fire
  // pointerover. Only physical movement should change the keyboard selection.
  resultsList.addEventListener("pointermove", (event) => {
    if (!event.movementX && !event.movementY) return;
    const index = resultIndexFromEvent(event);
    if (index === null) return;
    // On its way to the row that is selected already.
    if (index === state.selectedIndex) return holdRows();
    state.selectedIndex = index;
    updateSelectionVisual({ reveal: false });
  });
}

function setApps(apps) {
  state.appItems = apps;
  state.appsLoaded = true;
  state.appsByPath = new Map(apps.map((app) => [app.path, app]));
  renderRecentApps();
  refreshAppSearch();
}

// The app count; a hotkey that does not work matters more.
function showAppStatus(text) {
  if (footerStatus)
    footerStatus.textContent = state.shortcutNotice || `${APP_VERSION} · ${text}`;
}

async function registerTauriListeners() {
  if (!listen) return;

  const subscriptions = [
    // Some have another path since an update. Their list of apps comes next.
    listen("recent-apps", (event) => {
      state.settings.recent_apps = event.payload;
    }),
    listen("apps-updated", (event) => {
      const newApps = Array.isArray(event.payload) ? event.payload : [];
      console.log(
        `[FromZero] Received background apps update: ${newApps.length} apps`,
      );
      setApps(newApps);
      showAppStatus(`应用列表已更新，共 ${state.appItems.length} 个`);
    }),
    // The program that held the hotkey was closed.
    listen("shortcut-works", async () => {
      const notice = state.shortcutNotice;
      await refreshShortcutNotice();
      if (notice && footerStatus?.textContent === notice)
        showAppStatus(`共 ${state.appItems.length} 个应用`);
    }),
    listen("icon-ready", (event) => {
      const appPath = event.payload;
      const app = state.appsByPath.get(appPath);
      if (!app) return;

      const recentCard = Array.from(
        document.querySelectorAll(".recent-card"),
      ).find((card) => card.getAttribute("data-app-path") === appPath);
      const existingIcon = recentCard?.querySelector(".recent-icon");
      if (existingIcon) {
        recentCard.replaceChild(
          createIconElement(app.icon_path, "recent-icon"),
          existingIcon,
        );
      }

      if (!app.icon_path) return;
      document.querySelectorAll(".result-icon").forEach((element) => {
        if (element.getAttribute("data-app-path") !== appPath) return;
        const newIcon = createIconElement(app.icon_path, "result-icon");
        newIcon.setAttribute("data-app-path", appPath);
        newIcon.setAttribute("data-icon-path", app.icon_path);
        element.parentElement?.replaceChild(newIcon, element);
      });
    }),
  ];

  const results = await Promise.allSettled(subscriptions);
  results.forEach((result) => {
    if (result.status === "rejected") {
      console.error("[FromZero] Failed to register Tauri listener:", result.reason);
    }
  });
}

async function loadApps() {
  if (footerStatus)
    footerStatus.textContent = `${APP_VERSION} · 正在加载应用…`;
  try {
    const previous = state.appItems;
    const apps = await invoke("scan_apps");
    // A newer apps-updated event can beat the cached scan response.
    if (state.appItems !== previous) return;
    setApps(apps);
    showAppStatus(`已成功加载 ${state.appItems.length} 个应用`);
    console.log(`[FromZero] Loaded ${state.appItems.length} apps`);
  } catch (error) {
    console.error("[FromZero] Scan error:", error);
    state.appsLoaded = true;
    renderRecentApps();
    refreshAppSearch();
    if (footerStatus)
      footerStatus.textContent = `${APP_VERSION} · 应用列表加载失败，请退出后重新打开`;
  }
}

// The arrow keys go on from the card that Tab had reached.
function highlightCard(button) {
  const index = [...(recentGrid?.children ?? [])].indexOf(button);
  clearHomeSelection();
  for (let i = 0; i <= index; i++) handleHomeKey("ArrowRight");
}

async function handleGlobalKeys(e) {
  if (state.isComposing || e.isComposing) {
    return;
  }
  // Shortcut recording is handled by a dedicated document-level keydown listener
  if (settingsOverlay && settingsOverlay.classList.contains("active")) {
    if (e.key === "Escape") closeSettings();
    return;
  }
  // Typing always searches, also after a click into the preview or with Tab on
  // a button. The key itself lands in the box, as the focus moves before that.
  const button = e.target instanceof HTMLButtonElement;
  // Space presses a button, and starts and stops a recording or a video.
  const spaceIsTheirs = button || e.target instanceof HTMLMediaElement;
  const plain = !e.ctrlKey && !e.altKey && !e.metaKey;
  const edits = plain
    ? e.key.length === 1
      ? !(spaceIsTheirs && e.key === " ")
      : e.key === "Backspace" || e.key === "Delete"
    : e.ctrlKey && !e.altKey && e.key.toLowerCase() === "v";
  // So do the arrow keys on a button: Enter would press that button instead of
  // opening what they highlight.
  const leaves = button && plain && e.key.startsWith("Arrow");
  if (edits || leaves) searchInput?.focus();
  if (leaves) highlightCard(e.target);
  // Enter on a focused button (reached with Tab) presses that button.
  if (e.key === "Enter" && button) return;
  if (isHome() && !e.shiftKey && !e.ctrlKey && !e.altKey) {
    if (!(e.key === "Enter" && e.repeat) && handleHomeKey(e.key)) {
      e.preventDefault();
      return;
    }
  }
  if (["ArrowDown", "ArrowUp", "Enter"].includes(e.key)) {
    e.preventDefault();
    if (e.key === "Enter" && e.repeat) return;
    if (
      !(await prepareSelection(e.key)) ||
      settingsOverlay?.classList.contains("active")
    ) return;
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const next = state.selectedIndex + (e.key === "ArrowDown" ? 1 : -1);
    if (next >= 0 && next < state.filteredItems.length) {
      state.selectedIndex = next;
      updateSelectionVisual();
    }
  } else if (
    e.key === "Backspace" &&
    state.currentDirPath &&
    searchInput &&
    searchInput.value === state.currentDirPath &&
    searchInput.selectionStart === searchInput.value.length &&
    searchInput.selectionEnd === searchInput.value.length
  ) {
    // Go up one directory level — but only intercept the keystroke when there
    // actually IS a parent to go to. At a drive root (e.g. "E:\") the regex
    // can't climb further, so fall through to the normal Backspace so the user
    // can delete the text instead of being stuck.
    const parentPath = state.currentDirPath.replace(/\\[^\\]+\\$/, "\\");
    if (parentPath !== state.currentDirPath && parentPath.length >= 3) {
      e.preventDefault();
      searchInput.value = parentPath;
      handleSearch();
    }
  } else if (e.key === "Enter") {
    const selected = state.filteredItems[state.selectedIndex];
    if (e.shiftKey && selected && fileOf(selected)) {
      await showInExplorer(selected);
      return;
    }
    if (state.filteredItems.length > 0 && selected) {
      executeItemAction(selected);
    }
  } else if (e.key === "Escape") {
    e.preventDefault();
    suspendSearch();
    try {
      await appWindow.hide();
    } catch (e) {
      console.warn("[FromZero] Hide on escape failed:", e);
    }
  } else if (e.ctrlKey && (e.key === "," || e.code === "Comma")) {
    e.preventDefault();
    openSettings();
  }
}

// =============================================
// Initialize application
// =============================================
window.addEventListener("DOMContentLoaded", async () => {
  try {
    console.log("[FromZero] Initializing...");
    initGlassLifecycle();

    try {
      state.settings = await invoke("get_settings");
      state.settings.recent_apps = state.settings.recent_apps || [];
      state.settings.web_engines = state.settings.web_engines || {};
    } catch (e) {
      console.error(
        "[FromZero] Failed to load settings, using empty defaults:",
        e,
      );
      state.settings = {};
    }
    state.settings.recent_apps ||= [];
    state.settings.web_engines ||= {};
    state.settings.theme ||= "dark";

    // Load Liquid Glass parameters from unified settings
    if (state.settings.glass_settings) {
      for (const [key, snakeKey] of Object.entries(GLASS_SETTINGS_KEYS)) {
        glassSettings[key] =
          state.settings.glass_settings[snakeKey] ?? glassSettings[key];
      }
    }
    applyVisualSettings(glassSettings);

    applyTheme(state.settings.theme);
    syncGeneralSettingsUI();
    bindCoreUiEvents();
    initSettingsUI();
    if (searchInput) searchInput.focus();
    resumeSearch(); // For what was typed before the box was listened to.
    await refreshShortcutNotice();

    // Register before scan_apps: a warm-cache scan starts its background
    // refresh immediately and could otherwise emit apps-updated before the UI
    // is listening.
    await registerTauriListeners();

    // Start the live glass capture as early as possible — it depends only on
    // glassSettings (already loaded), NOT on the app list. Previously this ran
    // at the very end of init, AFTER `await scan_apps` (a multi-second
    // PowerShell Start-Menu scan), so the window showed the plain Acrylic
    // fallback for several seconds before the glass kicked in. Kick it off now
    // and let the app scan proceed in the background.
    if (document.hasFocus()) {
      handleWindowFocus().catch((e) =>
        console.warn("[FromZero] Early glass start failed:", e),
      );
    }

    renderRecentApps();
    // Do not block input/settings initialization on the first full Start Menu
    // scan. Search automatically refreshes when the app list arrives.
    void loadApps();

    console.log("[FromZero] ✓ Frontend initialization complete");
    // Glass capture was already started earlier (right after settings load), so
    // it is not kicked off again here — the pumpToken guard would dedupe it
    // anyway, but starting once keeps the path clean.
  } catch (error) {
    console.error("[FromZero] Initialization error:", error);
    if (footerStatus)
      footerStatus.textContent = `${APP_VERSION} · 启动出错，请退出后重新打开`;
  }
});
