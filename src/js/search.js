// === Search, results list, recent apps & item actions ===

import { invoke, appWindow, convertFileSrc } from "./tauri.js";
import {
  searchInput,
  searchIndicator,
  welcomeScreen,
  recentGrid,
  resultsList,
  footerStatus,
  clearChildren,
} from "./dom.js";
import { state, APP_VERSION } from "./state.js";
import { getFileIcon, triggerPreview, hidePreview } from "./preview.js";

// System commands helper list
const SYSTEM_COMMANDS = [
  {
    key: "lock",
    name: "锁定屏幕 (Lock Screen)",
    desc: "锁定当前的 Windows 会话",
    badge: "系统",
  },
  {
    key: "sleep",
    name: "休眠系统 (Sleep)",
    desc: "使计算机进入低功耗睡眠状态",
    badge: "系统",
  },
  {
    key: "shutdown",
    name: "关闭计算机 (Shutdown)",
    desc: "关闭电源并退出所有应用",
    badge: "警告",
  },
  {
    key: "restart",
    name: "重启计算机 (Restart)",
    desc: "重新启动操作系统",
    badge: "系统",
  },
];

// Helper: generate engine display name from prefix
function getEngineName(prefix) {
  const knownNames = { g: "Google", b: "百度", bi: "Bing", gh: "GitHub" };
  if (knownNames[prefix]) return knownNames[prefix];
  return prefix.charAt(0).toUpperCase() + prefix.slice(1);
}

export function renderRecentApps() {
  if (!recentGrid) return;
  clearChildren(recentGrid);

  // Dynamic row slicing based on left column client height
  const leftCol = document.getElementById("results-left-col");
  let maxApps = 8;
  if (leftCol) {
    const colHeight = leftCol.clientHeight;
    // Threshold is 200px. If clientHeight is less than 200px, limit icons to 1 row (4 apps).
    // Otherwise show 2 rows (8 apps). Always show at least 1 row (4 apps) as the minimum limit.
    if (colHeight > 0 && colHeight < 200) {
      maxApps = 4;
    }
  }

  const recentApps = (state.settings.recent_apps || [])
    .map((path) => state.appsByPath.get(path))
    .filter(Boolean)
    .slice(0, maxApps);
  const displayApps =
    recentApps.length > 0 ? recentApps : state.appItems.slice(0, maxApps);
  if (displayApps.length === 0) {
    const emptyDiv = document.createElement("div");
    emptyDiv.className = "recent-empty";
    emptyDiv.textContent = "无可用应用";
    recentGrid.appendChild(emptyDiv);
    return;
  }
  displayApps.forEach((app) => {
    const card = document.createElement("button");
    card.type = "button";
    card.className = "recent-card";
    card.title = app.target;
    card.setAttribute("aria-label", `打开 ${app.name}`);
    card.setAttribute("data-app-path", app.path);
    const iconEl = createIconElement(app.icon_path, "recent-icon");
    const name = document.createElement("div");
    name.className = "recent-name";
    name.textContent = app.name;
    card.appendChild(iconEl);
    card.appendChild(name);
    card.addEventListener("click", () =>
      executeItemAction({ type: "app", data: app }),
    );
    recentGrid.appendChild(card);
  });
}

const EMOJI_ICON_REGEX =
  /^[\u{2190}-\u{21FF}\u{1F300}-\u{1FAF8}\u{2600}-\u{27BF}\u{FE00}-\u{FEFF}⚡📂🌐📁🖼️📝💻📦📄🎵🎬]/u;

export function createIconElement(iconPath, cssClass) {
  if (!iconPath || EMOJI_ICON_REGEX.test(iconPath)) {
    const span = document.createElement("span");
    span.className = (cssClass || "") + " emoji";
    span.textContent = iconPath || "📱";
    span.style.fontSize = cssClass === "recent-icon" ? "26px" : "20px";
    if (cssClass === "recent-icon") span.style.marginBottom = "8px";
    return span;
  }
  const img = document.createElement("img");
  img.className = cssClass || "";
  img.loading = "lazy";
  const replaceWithFallbackEmoji = (element, className) => {
    const fallback = document.createElement("span");
    fallback.className = (className || "") + " emoji";
    fallback.textContent = "📦";
    fallback.style.fontSize = className === "recent-icon" ? "26px" : "20px";
    if (className === "recent-icon") fallback.style.marginBottom = "8px";
    if (element.hasAttribute("data-app-path"))
      fallback.setAttribute(
        "data-app-path",
        element.getAttribute("data-app-path"),
      );
    if (element.hasAttribute("data-icon-path"))
      fallback.setAttribute(
        "data-icon-path",
        element.getAttribute("data-icon-path"),
      );
    if (element.parentElement)
      element.parentElement.replaceChild(fallback, element);
  };
  img.onerror = () => {
    replaceWithFallbackEmoji(img, cssClass);
  };
  try {
    img.src = convertFileSrc(iconPath);
  } catch (e) {
    console.warn("[FromZero] Icon URL error:", e);
    setTimeout(() => replaceWithFallbackEmoji(img, cssClass), 0);
  }
  return img;
}

const APP_LIMIT = 7;
const FILE_DELAY_MS = 180;
let activeSearch = null;
let pendingCancellation = null;

// Invalidate immediately on input, including the debounce window. The object
// identity guards pending keyboard actions as well as late IPC responses.
export function cancelSearch() {
  const previous = activeSearch;
  activeSearch = null;
  if (!previous) return;
  clearTimeout(previous.timer);
  state.filteredItems = [];
  state.currentDirPath = null;
  searchInput?.removeAttribute("aria-activedescendant");
  if (previous.scanning) {
    pendingCancellation = invoke("cancel_file_search")
      .catch((err) => console.warn("[FromZero] Could not stop file search:", err))
      .finally(() => { pendingCancellation = null; });
  }
  resultsList?.removeAttribute("aria-busy");
  hidePreview();
}

// Hiding keeps a finished list exactly as it is, so summoning the launcher
// again repaints nothing and asks the backend for nothing. Unfinished work
// stops (no disk scan while hidden) and focus reruns it. System commands are
// never marked done: a half-confirmed shutdown must not survive hiding.
export function suspendSearch() {
  if (!activeSearch?.done) cancelSearch();
}

export function resumeSearch() {
  if (!activeSearch && !state.isComposing && searchInput?.value.trim()) {
    handleSearch();
  }
}

export function refreshAppSearch() {
  if (!activeSearch?.includeApps || activeSearch.userSelected || state.isComposing) {
    return;
  }
  // While hidden, drop the outdated list instead; focus reruns the query.
  if (document.hasFocus()) handleSearch();
  else cancelSearch();
}

function fileResult(file) {
  const parent = file.name === "..";
  return {
    type: file.is_dir ? "dir" : "file",
    title: parent ? ".. (返回上级目录)" : file.name,
    subtitle: file.path,
    icon: getFileIcon(file),
    badge: file.is_dir
      ? parent ? "返回" : "文件夹"
      : file.extension?.toUpperCase() || "文件",
    data: file,
  };
}

function appendFallback(query) {
  if (state.filteredItems.length >= APP_LIMIT) return;
  const url = "https://baidu.com/s?wd=" + encodeURIComponent(query);
  state.filteredItems.push({
    type: "web",
    title: `在 百度 搜索: "${query}"`,
    subtitle: url,
    icon: "🌐",
    badge: "搜索",
    data: url,
  });
}

async function loadFiles(search) {
  const { command, args, includeApps, query } = search;
  // A late cancellation must not invalidate the next scan on the Rust side.
  if (pendingCancellation) await pendingCancellation;
  if (activeSearch !== search) return;
  search.scanning = true;
  let files = [];
  try {
    files = await invoke(command, args);
    if (activeSearch !== search) return;
    if (command === "list_directory") state.currentDirPath = args.path;
  } catch (error) {
    if (activeSearch !== search) return;
    console.warn("[FromZero] File search failed:", error);
    if (command === "list_directory") {
      state.filteredItems = [{
        type: "folder",
        title: `打开文件夹: "${query}"`,
        subtitle: String(error),
        icon: "📂",
        badge: "错误",
        data: query,
      }];
      search.done = true;
      renderResults({ reveal: true });
      return;
    }
  } finally {
    search.scanning = false;
    if (activeSearch === search) resultsList?.removeAttribute("aria-busy");
  }

  // The app rows (and the user's selection) stay as they are; only the file
  // rows are new. Without app rows this is the query's first render.
  const appCount = state.filteredItems.length;
  const limit = includeApps ? 15 : command === "search_files" ? 20 : 50;
  state.filteredItems.push(...files.slice(0, limit).map(fileResult));
  if (includeApps) appendFallback(query);
  search.done = true;
  renderResults({ reveal: !appCount });
  if (!appCount && files.length) triggerPreview(state.filteredItems[0]);
}

function scheduleFiles(search, command, args, defer) {
  search.command = command;
  search.args = args;
  search.runFiles = () => {
    if (activeSearch !== search) return;
    clearTimeout(search.timer);
    return (search.files ??= loadFiles(search));
  };
  resultsList?.setAttribute("aria-busy", "true");
  // Rows on screen stay until the results replace them (inert meanwhile), so
  // refining a query does not blank the list. An explicit `f` search can take
  // seconds, so it says so instead of showing another query's files.
  const slowScan = command === "search_files" && !args.isInline;
  if (!state.filteredItems.length && (slowScan || !hasRows())) {
    renderResults({ empty: "正在搜索…" });
  }
  if (defer) {
    search.timer = setTimeout(search.runFiles, FILE_DELAY_MS);
  } else {
    void search.runFiles();
  }
}

// Enter on an app never waits for disk. With no visible target, flush the
// debounce or join the existing request. Never act on a replacement query.
export async function prepareSelection(key) {
  const search = activeSearch;
  if (!search) return false;
  await search.ready;
  if (search !== activeSearch) return false;
  const beyondApps = key === "ArrowDown" &&
    state.selectedIndex === state.filteredItems.length - 1;
  if (search.runFiles && (!state.filteredItems.length || beyondApps)) {
    // A following Enter must respect the preceding arrow key, even if the
    // destination row is still loading.
    search.navigation = search.runFiles();
  }
  if (search.navigation) await search.navigation;
  return search === activeSearch && search.query === searchInput.value;
}

export function handleSearch({ deferFiles = false } = {}) {
  if (!searchInput) return;
  const query = searchInput.value;
  // Some IMEs emit both compositionend and a final input for the same text.
  if (deferFiles && activeSearch?.query === query) return activeSearch.ready;
  cancelSearch();
  state.selectedIndex = 0;
  state.filteredItems = [];
  state.currentDirPath = null;
  searchInput.removeAttribute("aria-activedescendant");
  const empty = !query.trim();
  if (welcomeScreen) welcomeScreen.style.display = empty ? "block" : "none";
  if (resultsList) resultsList.style.display = empty ? "none" : "flex";
  searchInput.setAttribute("aria-expanded", String(!empty));
  if (searchIndicator) searchIndicator.textContent = "🔍";
  if (empty) {
    if (resultsList) clearChildren(resultsList);
    lastRenderedSelectedIndex = -1;
    return;
  }
  // The old rows stay until the new results patch them in place, so typing
  // neither blanks the list nor replays its entrance animation. They are
  // inert meanwhile: filteredItems is empty.
  const search = { query };
  activeSearch = search;
  search.ready = startSearch(search, deferFiles);
  return search.ready;
}

async function startSearch(search, deferFiles) {
  const { query } = search;
  if (query.startsWith(">")) {
    if (searchIndicator) searchIndicator.textContent = "⚡";
    const subQuery = query.slice(1).trim().toLowerCase();
    state.filteredItems = SYSTEM_COMMANDS.filter(
      (cmd) =>
        cmd.key.includes(subQuery) || cmd.name.toLowerCase().includes(subQuery),
    ).map((cmd) => ({
      type: "sys",
      title: cmd.name,
      subtitle: cmd.desc,
      icon: "⚡",
      badge: cmd.badge,
      data: cmd.key,
    }));
    renderResults({ reveal: true });
    return; // never done: see suspendSearch
  }

  const fileMatch = query.match(/^(?:f|find)\s+(.*)$/i);
  if (fileMatch) {
    const term = fileMatch[1].trim();
    if (!term) {
      search.done = true;
      renderResults({ empty: "请输入文件名" });
      return;
    }
    scheduleFiles(search, "search_files", { query: term, isInline: false }, deferFiles);
    return;
  }

  if (/^(?:[\\/]{2}|[a-z]:([\\/]|$))/i.test(query)) {
    if (searchIndicator) searchIndicator.textContent = "📂";
    let path = query.replace(/\//g, "\\");
    if (/^[a-z]:$/i.test(path)) path += "\\";
    const split = path.lastIndexOf("\\") + 1;
    scheduleFiles(search, "list_directory", {
      path: path.slice(0, split),
      searchTerm: path.slice(split),
    }, deferFiles);
    return;
  }

  const match = query.match(/^([a-zA-Z]+)\s+(.+)$/);
  const prefix = match?.[1].toLowerCase();
  const engine = prefix && state.settings.web_engines?.[prefix];
  if (typeof engine === "string" && engine) {
    if (searchIndicator) searchIndicator.textContent = "🌐";
    const url = engine.replace("{}", encodeURIComponent(match[2]));
    state.filteredItems = [{
      type: "web",
      title: `在 ${getEngineName(prefix)} 搜索: "${match[2]}"`,
      subtitle: url,
      icon: "🌐",
      badge: "网页",
      data: url,
    }];
    search.done = true;
    renderResults({ reveal: true });
    return;
  }

  search.includeApps = true;
  try {
    const apps = await invoke("search_apps", { query, limit: APP_LIMIT });
    if (activeSearch !== search) return;
    state.filteredItems = apps.map((app) => ({
      type: "app",
      title: app.name,
      subtitle: app.target,
      icon: app.icon_path,
      badge: "应用",
      data: app,
    }));
  } catch (error) {
    if (activeSearch !== search) return;
    console.error("[FromZero] App search failed:", error);
  }
  if (Array.from(query.trim()).length < 2) {
    appendFallback(query);
    search.done = true;
    renderResults({ reveal: true });
    return;
  }
  if (state.filteredItems.length) renderResults({ reveal: true });
  // The web fallback comes last. Never briefly select it while a matching
  // file could still arrive and become the first result.
  scheduleFiles(search, "search_files", { query, isInline: true }, true);
}

/** Tracks last selected DOM index to avoid O(n) classList thrash on hover */
let lastRenderedSelectedIndex = -1;

const PLAIN_EMOJI_ICONS = new Set(["⚡", "📂", "🌐"]);

function hasRows() {
  return !!resultsList?.firstElementChild?.classList.contains("result-item");
}

// An app icon also carries the app path that the icon-ready listener matches.
function iconKey(item) {
  return item.type === "app" && item.data
    ? `${item.data.path}|${item.icon ?? ""}`
    : String(item.icon ?? "");
}

function createRowIcon(item) {
  if (PLAIN_EMOJI_ICONS.has(item.icon)) {
    const span = document.createElement("span");
    span.className = "result-icon emoji";
    span.textContent = item.icon;
    return span;
  }
  const icon = createIconElement(item.icon, "result-icon");
  if (item.type === "app" && item.data) {
    icon.setAttribute("data-app-path", item.data.path);
    icon.setAttribute("data-icon-path", item.data.icon_path);
  }
  return icon;
}

// Only a list that appears from nothing slides in. Rows added to a list that
// is already on screen appear at once, so a late file result or a longer
// match list costs one paint instead of an animation.
function createRow(index, slideIn) {
  const row = document.createElement("div");
  row.className = "result-item";
  row.id = `result-option-${index}`;
  row.setAttribute("role", "option");
  row.setAttribute("data-index", index);
  if (slideIn) row.style.animationDelay = `${Math.min(index * 15, 150)}ms`;
  else row.style.animation = "none";
  const iconWrapper = document.createElement("div");
  iconWrapper.className = "result-icon-wrapper";
  const info = document.createElement("div");
  info.className = "result-info";
  const title = document.createElement("div");
  title.className = "result-title";
  const subtitle = document.createElement("div");
  subtitle.className = "result-subtitle";
  info.append(title, subtitle);
  const badge = document.createElement("span");
  badge.className = "result-badge";
  const action = document.createElement("span");
  action.className = "result-action";
  action.textContent = "↵ 打开";
  row.append(iconWrapper, info, badge, action);
  return row;
}

function setText(element, text) {
  const value = String(text ?? "");
  if (element.textContent !== value) element.textContent = value;
}

function fillRow(row, item, index) {
  const selected = index === state.selectedIndex;
  row.classList.toggle("selected", selected);
  if (row.getAttribute("aria-selected") !== String(selected)) {
    row.setAttribute("aria-selected", String(selected));
  }
  const [iconWrapper, info, badge] = row.children;
  const key = iconKey(item);
  if (iconWrapper.dataset.icon !== key) {
    iconWrapper.dataset.icon = key;
    iconWrapper.replaceChildren(createRowIcon(item));
  }
  setText(info.children[0], item.title);
  setText(info.children[1], item.subtitle);
  setText(badge, item.badge);
}

// Rows are reused by position. A kept row only has its changed text or icon
// patched, so it neither replays the entrance animation nor reloads its
// icon; only rows past the old end are created. `reveal` scrolls the
// selection into view for the first render of a query.
function renderResults({ reveal = false, empty = "无搜索匹配项" } = {}) {
  if (!resultsList) return;
  const items = state.filteredItems;
  const first = resultsList.firstElementChild;
  if (!items.length) {
    lastRenderedSelectedIndex = -1;
    searchInput?.removeAttribute("aria-activedescendant");
    if (first?.classList.contains("results-empty") && !first.nextElementSibling) {
      setText(first, empty);
      return;
    }
    clearChildren(resultsList);
    const placeholder = document.createElement("div");
    placeholder.className = "results-empty";
    placeholder.textContent = empty;
    resultsList.appendChild(placeholder);
    return;
  }
  const hadRows = hasRows();
  if (first && !hadRows) clearChildren(resultsList);
  const rows = resultsList.children;
  while (rows.length > items.length) resultsList.lastElementChild.remove();
  const kept = rows.length;
  // Batch DOM inserts to avoid repeated reflows while building the list
  const fragment = document.createDocumentFragment();
  items.forEach((item, index) => {
    let row = rows[index];
    if (index >= kept) {
      row = createRow(index, !hadRows);
      fragment.appendChild(row);
    }
    fillRow(row, item, index);
  });
  resultsList.appendChild(fragment);
  lastRenderedSelectedIndex = state.selectedIndex;
  const selectedEl = rows[state.selectedIndex];
  if (!selectedEl) return;
  if (reveal) selectedEl.scrollIntoView({ block: "nearest" });
  searchInput?.setAttribute("aria-activedescendant", selectedEl.id);
}

export function updateSelectionVisual() {
  if (!resultsList) return;
  if (activeSearch) activeSearch.userSelected = true;
  const items = resultsList.children;
  const prev = lastRenderedSelectedIndex;
  const next = state.selectedIndex;

  if (
    prev !== next &&
    prev >= 0 &&
    prev < items.length &&
    items[prev].classList &&
    items[prev].classList.contains("result-item")
  ) {
    items[prev].classList.remove("selected");
    items[prev].setAttribute("aria-selected", "false");
  }

  if (
    next >= 0 &&
    next < items.length &&
    items[next].classList &&
    items[next].classList.contains("result-item")
  ) {
    items[next].classList.add("selected");
    items[next].setAttribute("aria-selected", "true");
    items[next].scrollIntoView({ block: "nearest" });
    if (searchInput)
      searchInput.setAttribute("aria-activedescendant", items[next].id);
  }
  lastRenderedSelectedIndex = next;

  const selected = state.filteredItems[state.selectedIndex];
  if (selected && (selected.type === "file" || selected.type === "dir")) {
    triggerPreview(selected);
  } else {
    hidePreview();
  }
}

let executing = false;

export async function executeItemAction(item) {
  if (executing || state.isComposing) return;
  executing = true;
  const search = activeSearch;
  try {
    if (item.type === "app") {
      const app = item.data;
      await invoke("launch_app", { path: app.path });
      try {
        const updatedSettings = await invoke("bump_recent_app", {
          path: app.path,
        });
        state.settings = { ...state.settings, ...updatedSettings };
        renderRecentApps();
      } catch (bumpError) {
        console.error(
          "[FromZero] Failed thread-safe recent app bump:",
          bumpError,
        );
      }
    } else if (item.type === "sys") {
      if (item.data === "shutdown" || item.data === "restart") {
        if (!item.confirmed) {
          item.confirmed = true;
          item.title = `⚠️ 确认${item.data === "shutdown" ? "关闭计算机" : "重新启动"}？(再次按回车/点击以确认)`;
          renderResults();
          return;
        }
      }
      await invoke("execute_sys_command", { command: item.data });
    } else if (item.type === "dir") {
      // Always drill down into directories
      const newPath = item.data.path.endsWith("\\")
        ? item.data.path
        : item.data.path + "\\";
      if (searchInput) {
        searchInput.value = newPath;
        handleSearch();
      }
      return; // Don't hide the window
    } else if (item.type === "file") {
      await invoke("open_file", { path: item.data.path });
    } else if (item.type === "folder") {
      await invoke("open_folder", { path: item.data });
    } else if (item.type === "web") {
      await invoke("open_search", { url: item.data });
    }
    if (activeSearch && search !== activeSearch) return;
    try {
      await appWindow.hide();
    } catch (e) {
      console.warn("[FromZero] Hide after action failed:", e);
    }
    if (activeSearch && search !== activeSearch) return;
    if (searchInput) searchInput.value = "";
    handleSearch();
  } catch (error) {
    console.error("[FromZero] Action error:", error);
    if (footerStatus)
      footerStatus.textContent = `${APP_VERSION} · 执行失败: ${error}`;
  } finally {
    executing = false;
  }
}
