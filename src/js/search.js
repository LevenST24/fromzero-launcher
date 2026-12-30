// === Search, results list, recent apps & item actions ===

import { invoke, appWindow, convertFileSrc } from "./tauri.js";
import {
  searchInput,
  searchIndicator,
  welcomeScreen,
  recentGrid,
  resultsList,
  footerStatus,
  footerHints,
  clearChildren,
} from "./dom.js";
import { state, APP_VERSION } from "./state.js";
import {
  iconRef,
  isIconRef,
  createIconTile,
  createLineIcon,
} from "./icons.js";
import { getFileIcon, triggerPreview, holdPreview, hidePreview, makeRoom } from "./preview.js";

// System commands. `words` are what people call them; the exact word also finds
// the command without the ">".
const SYSTEM_COMMANDS = [
  { key: "lock", name: "锁定屏幕", words: ["锁屏", "锁定", "lock screen", "suoping"], desc: "锁定当前的 Windows 会话" },
  { key: "sleep", name: "睡眠", words: ["睡眠", "休眠", "待机", "sleep", "shuimian", "xiumian"], desc: "使计算机进入低功耗睡眠状态" },
  { key: "shutdown", name: "关闭计算机", words: ["关机", "关闭电脑", "shutdown", "guanji"], desc: "关闭电源并退出所有应用" },
  { key: "restart", name: "重启计算机", words: ["重启", "重新启动", "重启电脑", "restart", "reboot", "chongqi"], desc: "重新启动操作系统" },
];

function commandResults(matches) {
  return SYSTEM_COMMANDS.filter((cmd) => [cmd.name, ...cmd.words].some(matches))
    .map((cmd) => ({
      type: "sys",
      title: cmd.name,
      subtitle: cmd.desc,
      icon: iconRef(cmd.key),
      badge: "系统",
      data: cmd.key,
    }));
}

// Helper: generate engine display name from prefix
export function getEngineName(prefix) {
  const knownNames = { g: "Google", b: "必应", bi: "必应", gpt: "ChatGPT", gh: "GitHub" };
  if (knownNames[prefix]) return knownNames[prefix];
  return prefix.charAt(0).toUpperCase() + prefix.slice(1);
}

const homeView = document.getElementById("results-left-col");
let shownHomeRows = 0;

/** As many rows of cards as fit: the title and the edges take 34px, a row 85px
 *  and a gap. */
function homeRows() {
  const height = homeView?.clientHeight;
  const rows = height ? Math.floor((height - 34 + 8) / (85 + 8)) : 3;
  return Math.min(Math.max(rows, 1), 3);
}

// The search bar takes a moment to reach a new height or place, and the home
// page has its final height only then.
if (homeView) {
  new ResizeObserver(() => {
    if (shownHomeRows && homeRows() !== shownHomeRows) renderRecentApps();
  }).observe(homeView);
}

export function renderRecentApps() {
  if (!recentGrid) return;
  clearChildren(recentGrid);
  homeIndex = -1;
  if (isHome()) searchInput?.removeAttribute("aria-activedescendant");
  updateHints();

  shownHomeRows = homeRows();
  const maxApps = HOME_COLUMNS * shownHomeRows;

  const recentApps = (state.settings.recent_apps || [])
    .map((path) => state.appsByPath.get(path))
    .filter(Boolean)
    .slice(0, maxApps);
  const displayApps =
    recentApps.length > 0 ? recentApps : state.appItems.slice(0, maxApps);
  if (displayApps.length === 0) {
    const emptyDiv = document.createElement("div");
    emptyDiv.className = "recent-empty";
    emptyDiv.textContent = state.appsLoaded ? "无可用应用" : "正在加载应用…";
    recentGrid.appendChild(emptyDiv);
    return;
  }
  displayApps.forEach((app, index) => {
    const card = document.createElement("button");
    card.type = "button";
    card.className = "recent-card";
    card.id = `recent-card-${index}`;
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

// === Home page keyboard selection ===
// Focus stays in the search box, so typing always works; the arrow keys only
// move a highlight over the cards. Nothing is highlighted until the first
// arrow key, so Enter on an untouched home page does nothing.
const HOME_COLUMNS = 4;
let homeIndex = -1;

export function isHome() {
  return !searchInput?.value.trim();
}

function selectHomeCard(index) {
  const cards = recentGrid?.querySelectorAll(".recent-card") ?? [];
  cards[homeIndex]?.classList.remove("selected");
  homeIndex = index;
  const card = cards[index];
  if (!card) {
    if (isHome()) searchInput?.removeAttribute("aria-activedescendant");
    return;
  }
  card.classList.add("selected");
  card.scrollIntoView({ block: "nearest" });
  searchInput?.setAttribute("aria-activedescendant", card.id);
}

export function clearHomeSelection() {
  if (homeIndex >= 0) selectHomeCard(-1);
}

/** Handles an arrow key or Enter on the home page; false if it has no use for it. */
export function handleHomeKey(key) {
  const cards = recentGrid?.querySelectorAll(".recent-card") ?? [];
  if (!cards.length) return false;
  if (key === "Enter") {
    if (homeIndex < 0) return false;
    cards[homeIndex].click();
    return true;
  }
  const step = {
    ArrowRight: 1,
    ArrowLeft: -1,
    ArrowDown: HOME_COLUMNS,
    ArrowUp: -HOME_COLUMNS,
  }[key];
  if (!step) return false;
  if (homeIndex < 0) {
    if (step > 0) selectHomeCard(0);
    return step > 0;
  }
  const next = homeIndex + step;
  if (next >= 0 && next < cards.length) selectHomeCard(next);
  // Up from the first row goes back to the search box.
  else if (key === "ArrowUp") selectHomeCard(-1);
  return true;
}

// === Footer key hints ===
const HINTS = {
  home: [["f", "搜文件"], ["C:\\", "浏览目录"], [">", "系统命令"], ["Esc", "隐藏"]],
  app: [["Enter", "打开"], ["Shift+Enter", "所在文件夹"], ["Ctrl+Enter", "ChatGPT"]],
  store: [["↑↓", "选择"], ["Enter", "打开"], ["Ctrl+Enter", "ChatGPT"]],
  file: [["Enter", "打开"], ["Shift+Enter", "所在文件夹"], ["Ctrl+Enter", "ChatGPT"]],
  dir: [["↑↓", "选择"], ["Enter", "进入"], ["Shift+Enter", "所在文件夹"]],
  up: [["↑↓", "选择"], ["Enter", "返回"], ["Shift+Enter", "打开此文件夹"]],
  folder: [["Enter", "打开"], ["Esc", "隐藏"]],
  web: [["Enter", "搜索"], ["Alt+Enter", "必应"], ["Ctrl+Enter", "ChatGPT"]],
  address: [["↑↓", "选择"], ["Enter", "打开"], ["Esc", "隐藏"]],
  sys: [["↑↓", "选择"], ["Enter", "执行"], ["Esc", "隐藏"]],
  empty: [["Esc", "隐藏"]],
};
let shownHints = null;

/** Show the keys that work for what is selected right now. */
export function updateHints() {
  const selected = state.filteredItems[state.selectedIndex];
  const kind = isHome()
    ? "home"
    : selected?.data?.name === ".." ? "up"
    : selected?.type === "app" && !fileOf(selected) ? "store"
    : selected?.address ? "address"
    : selected?.type ?? "empty";
  if (kind === shownHints || !footerHints) return;
  shownHints = kind;
  footerHints.replaceChildren(
    ...HINTS[kind].map(([key, label]) => {
      const hint = document.createElement("span");
      const badge = document.createElement("kbd");
      badge.className = "key-badge";
      badge.textContent = key;
      hint.append(badge, label);
      return hint;
    }),
  );
}

let indicatorName = "search";
function setIndicator(name) {
  if (name === indicatorName || !searchIndicator) return;
  indicatorName = name;
  searchIndicator.replaceChildren(createLineIcon(name));
}

// `iconPath` is an icon file or an iconRef() name. A file that is missing or
// not extracted yet shows the generic app tile until icon-ready replaces it.
export function createIconElement(iconPath, cssClass) {
  if (!iconPath) return createIconTile(iconRef("app"), cssClass);
  if (isIconRef(iconPath)) return createIconTile(iconPath, cssClass);
  const img = document.createElement("img");
  img.className = cssClass;
  img.alt = "";
  img.loading = "lazy";
  const showFallback = () => {
    const fallback = createIconTile(iconRef("app"), cssClass);
    for (const name of ["data-app-path", "data-icon-path"]) {
      if (img.hasAttribute(name)) fallback.setAttribute(name, img.getAttribute(name));
    }
    img.replaceWith(fallback);
  };
  img.onerror = showFallback;
  try {
    img.src = convertFileSrc(iconPath);
  } catch (e) {
    console.warn("[FromZero] Icon URL error:", e);
    setTimeout(showFallback, 0);
  }
  return img;
}

const APP_LIMIT = 7;
const SLIDING_ROWS = 20; // More than fit in the window.
const FILE_DELAY_MS = 180;
const SLOW_SCAN_MS = 600;
const searchStatus = document.getElementById("search-status");

function showSearchStatus(text = "") {
  searchStatus.hidden = !text;
  searchStatus.textContent = text;
  searchStatus.title = text;
}

let activeSearch = null;
let pendingCancellation = null;

// Invalidate immediately on input, including the debounce window. The object
// identity guards pending keyboard actions as well as late IPC responses.
function stopScan() {
  pendingCancellation = invoke("cancel_file_search")
    .catch((err) => console.warn("[FromZero] Could not stop file search:", err))
    .finally(() => { pendingCancellation = null; });
}

export function cancelSearch() {
  const previous = activeSearch;
  activeSearch = null;
  if (!previous) return;
  showSearchStatus();
  clearTimeout(previous.timer);
  state.filteredItems = [];
  state.currentDirPath = null;
  searchInput?.removeAttribute("aria-activedescendant");
  if (previous.scanning) stopScan();
  resultsList?.removeAttribute("aria-busy");
  holdPreview();
}

// Hiding keeps a finished list exactly as it is, so summoning the launcher
// again repaints nothing; its files are then looked up again. Unfinished work
// stops (no disk scan while hidden) and focus reruns it. System commands are
// never marked done: a half-confirmed shutdown must not survive hiding.
export function suspendSearch() {
  if (activeSearch) activeSearch.keys = {}; // An Enter still waiting is off.
  const asked = state.filteredItems.some((item) => item.confirmed);
  if (!activeSearch?.done || asked) return cancelSearch();
  // The rows stay, only the reading of folders stops until then.
  if (activeSearch.scanning) {
    activeSearch.scanning = null;
    stopScan();
  }
  activeSearch.left = true;
}

export function resumeSearch() {
  executing = null;
  clearProblem();
  if (!activeSearch && !state.isComposing && searchInput?.value.trim()) {
    handleSearch();
  } else if (activeSearch?.left) {
    activeSearch.left = false;
    if (activeSearch.showFiles) activeSearch.remaining = refreshFiles(activeSearch);
  }
}

let appsArrived;
const appsKnown = new Promise((resolve) => { appsArrived = resolve; });

export function refreshAppSearch() {
  appsArrived();
  if (!activeSearch?.includeApps || activeSearch.userSelected || state.isComposing) {
    return;
  }
  // While hidden, drop the outdated list instead; focus reruns the query.
  if (document.hasFocus()) handleSearch({ keys: activeSearch.keys });
  else cancelSearch();
}

function fileResult(file) {
  const parent = file.name === "..";
  return {
    type: file.is_dir ? "dir" : "file",
    title: parent ? "返回上级目录" : file.name,
    subtitle: file.path,
    icon: getFileIcon(file),
    badge: file.is_dir
      ? parent ? "返回" : "文件夹"
      : file.extension?.toUpperCase() || "文件",
    data: file,
  };
}

function webPage(url) {
  return {
    type: "web",
    title: `打开 ${url}`,
    subtitle: "在浏览器中打开",
    icon: iconRef("web"),
    badge: "网址",
    address: true, // Opened, not searched for.
    data: /^https?:/i.test(url) ? url : `${LOCAL.test(url) ? "http" : "https"}://${url}`,
  };
}

// An address without http://. Only common endings: "notes.md" is a file.
const DOMAIN =
  /^[\p{L}\d-]+(?:\.[\p{L}\d-]+)*\.(?:com|cn|net|org|io|dev|ai|app|top|cc|tv|me|edu|gov|xyz|info|site|jp|kr|tw|hk|uk|be|gg|moe)(?::\d+)?(?:[/?#]\S*)?$/iu;

// A router, or a server on this computer: these have no certificate for https.
const LOCAL =
  /^(?:localhost|(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.|(?![.\d]))){4}(?<!\.))(?::\d+)?(?:[/?#]\S*)?$/i;

// An address inside a text, as video sites and net disks have it copied:
// "【标题】 https://b23.tv/abc", "https://pan.baidu.com/s/1a 提取码: abcd".
const LINK = /https?:\/\/[^\s<>"“”‘’，。；：、！？（）【】《》]*[^\s<>"“”‘’，。；：、！？（）【】《》.,;!?']/i;

// ChatGPT answers this address right away, also without an account.
const FALLBACK_ENGINES = [
  ["必应", "https://www.bing.com/search?q=", "Alt+Enter"],
  [" ChatGPT ", "https://chatgpt.com/?hints=search&q=", "Ctrl+Enter"],
];

/** Ctrl+Enter asks ChatGPT and Alt+Enter Bing, whatever the list shows. A
 *  prefix in front ("b 天气", "f 报告") is not part of the question. */
export function searchWeb(key) {
  const text = searchInput?.value.trim();
  if (!text) return;
  const prefixed = text.match(/^([a-zA-Z]+)\s+(.+)$/);
  const prefix = prefixed?.[1].toLowerCase();
  const known = ["f", "find"].includes(prefix) || (prefix && state.settings.web_engines?.[prefix]);
  if (activeSearch) activeSearch.keys = {}; // Cancel a plain Enter still waiting on disk.
  const address = FALLBACK_ENGINES.find((engine) => engine[2] === key)[1];
  return executeItemAction({
    type: "web",
    data: address + encodeURIComponent(known ? prefixed[2] : text),
  });
}

function appendFallback(query) {
  if (state.filteredItems.length >= APP_LIMIT) return;
  const address = query.trim();
  if (DOMAIN.test(address) || LOCAL.test(address)) state.filteredItems.push(webPage(address));
  if (state.settings.web_fallback === false) return;
  for (const [name, address, key] of FALLBACK_ENGINES) {
    const url = address + encodeURIComponent(query);
    state.filteredItems.push({
      type: "web",
      title: `在${name}搜索“${query}”`,
      subtitle: url,
      icon: iconRef("web"),
      badge: key,
      data: url,
    });
  }
}

async function loadFiles(search) {
  const { command, args, includeApps, query } = search;
  // A late cancellation must not invalidate the next scan on the Rust side.
  if (pendingCancellation) await pendingCancellation;
  if (activeSearch !== search) return;
  search.scanning = true;
  let files = [];
  let complete = true;
  let more = 0;
  let stage;
  try {
    ({ files, complete = true, more = 0, stage } = await invoke(command, args));
    if (activeSearch !== search) return;
    if (command === "list_directory") state.currentDirPath = args.path;
  } catch (error) {
    if (activeSearch !== search) return;
    console.warn("[FromZero] File search failed:", error);
    stage = "failed";
    if (command === "list_directory") {
      // Not the query: that can be in quotes or start with a variable.
      const path = args.path + args.searchTerm;
      state.filteredItems = [{
        type: "folder",
        title: `打开文件夹“${path}”`,
        subtitle: String(error),
        icon: iconRef("folder"),
        badge: "错误",
        data: path,
      }];
      // Never done, so that the next summon looks again: the drive may have
      // been plugged in or unlocked meanwhile.
      renderResults({ reveal: true });
      return;
    }
  } finally {
    search.scanning = false;
    if (activeSearch === search) resultsList?.removeAttribute("aria-busy");
  }

  // The app rows (and the user's selection) stay as they are; only the file
  // rows are new. Without app rows this is the query's first render.
  const apps = state.filteredItems.slice();
  const limit = includeApps ? 15 : command === "search_files" ? 20 : Infinity;
  const showFiles = ({ files, more = 0, stage, complete = true }) => {
    search.remaining = null;
    // The shortcut of an app that is listed already is the same thing again.
    const listed = new Set(apps.map((app) => app.data.path?.toLowerCase()));
    const others = files.filter((file) => !listed.has(file.path.toLowerCase()));
    state.filteredItems = [...apps, ...others.slice(0, limit).map(fileResult)];
    if (includeApps) appendFallback(query);
    search.warning = stage === "limited" ? "部分目录未搜完" :
      stage === "failed" ? "文件搜索失败" : "";
    const capped = others.length > limit ? "仅显示前 " + limit + " 项" : "";
    search.waitingForFile = !complete && !apps.length && !others.length;
    showSearchStatus(search.waitingForFile ? "正在搜索…" :
      [search.warning, capped].filter(Boolean).join(" · "));
    // With many files every search is cut short: Enter must still reach the web.
    search.defaultIndex = stage === "failed" && !apps.length && !others.length ? -1 : 0;
    if (more) {
      state.filteredItems.push({
        type: "folder",
        title: `还有 ${more} 项没有列出`,
        subtitle: args.path,
        icon: iconRef("folder"),
        badge: "更多",
        data: args.path,
      });
    }
  };
  showFiles({ files, more, stage, complete });
  if (!apps.length) state.selectedIndex = search.defaultIndex;
  search.done = true;
  renderResults({ reveal: !apps.length, empty: complete ? search.warning || undefined : "正在搜索…" });
  if (!apps.length && files.length) triggerPreview(state.filteredItems[0]);
  search.showFiles = showFiles;
  if (!complete) search.remaining = loadRemainingFiles(search, stage);
}

// Null if it failed, or was stopped because the user left or typed on.
async function scanAgain(search, args) {
  const scan = (search.scanning = {});
  try {
    if (pendingCancellation) await pendingCancellation;
    if (search.scanning !== scan) return null;
    const found = await invoke(search.command, args);
    return search.scanning === scan && activeSearch === search ? found : null;
  } catch (error) {
    console.warn("[FromZero] File search failed:", error);
    if (activeSearch === search && search.scanning === scan) {
      search.remaining = null;
      showSearchStatus("文件搜索失败");
      if (!search.userSelected && !state.filteredItems.some((item) => item.type !== "web")) {
        state.selectedIndex = -1;
        renderResults({ empty: "文件搜索失败" });
      }
    }
    return null;
  } finally {
    if (search.scanning === scan) search.scanning = null;
  }
}

// Folders were still being read. Their files join the list, unless the user has
// begun to choose from it: at the end, and on a slow disk also in between, once
// the first file is found and once the folders further up have all been read.
async function loadRemainingFiles(search, stage) {
  const next = ["nothing", "early"].includes(stage) ? { after: stage } : { wait: true };
  const found = await scanAgain(search, { ...search.args, ...next });
  if (!found) return;
  if (search.userSelected) {
    if (search.waitingForFile) showSearchStatus();
    return;
  }
  const before = state.filteredItems[state.selectedIndex];
  if (before?.confirmed) return;
  search.showFiles(found);
  // No deliberate selection above. A provisional web row must yield to
  // the first file, even if the same web address still appears further down.
  state.selectedIndex = search.defaultIndex;
  renderResults({ empty: search.warning || undefined });
  const selected = state.filteredItems[state.selectedIndex];
  if (["file", "dir"].includes(selected?.type)) triggerPreview(selected);
  if (found.complete === false) search.remaining = loadRemainingFiles(search, found.stage);
}

const pathOf = (item) => item?.data?.path ?? item?.data;

// Files may have come, gone or changed while the launcher was hidden. The old
// list stays, also in use, until the new one is complete.
async function refreshFiles(search) {
  const { command, args } = search;
  const start = state.selectedIndex;
  const chosen = search.userSelected;
  const found = await scanAgain(search, command === "search_files" ? { ...args, wait: true } : args);
  // Once the user has begun to choose, no row may move under the mouse.
  if (!found || search.userSelected !== chosen) return;
  const before = state.filteredItems;
  const selected = before[start];
  if (selected?.confirmed) return;
  search.showFiles(found);
  const now = state.filteredItems;
  const same = now.length === before.length &&
    now.every((item, i) => pathOf(item) === pathOf(before[i]));
  const kept = !chosen && selected?.type === "web" ? -1 :
    now.findIndex((item) => pathOf(item) === pathOf(selected));
  state.selectedIndex = kept < 0 ? search.defaultIndex : kept;
  // An empty list may still say that the search goes on.
  if (!same || !now.length || start !== state.selectedIndex) {
    renderResults({ empty: search.warning || undefined });
  }
  const next = now[state.selectedIndex];
  if (kept >= 0 && next?.data?.modified === selected?.data?.modified) return;
  hidePreview();
  if (["file", "dir"].includes(next?.type)) triggerPreview(next);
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
  // seconds; then it says so instead of showing another query's files.
  const slowScan = command === "search_files" && !args.isInline;
  const waiting = () => {
    if (activeSearch !== search || search.done || state.filteredItems.length) return;
    renderResults({ empty: "正在搜索…" });
  };
  if (!hasRows()) waiting();
  else if (slowScan) setTimeout(waiting, SLOW_SCAN_MS);
  if (defer) {
    search.timer = setTimeout(search.runFiles, FILE_DELAY_MS);
  } else {
    void search.runFiles();
  }
}

// Enter on an app never waits for disk. With no visible target, flush the
// debounce or join the existing request. Never act on a replacement query:
// `keys` is the same object only while the user has neither typed nor left.
export async function prepareSelection(key) {
  const search = activeSearch;
  if (!search) return false;
  const { keys } = search;
  const blind = key === "Enter" && !state.filteredItems.length;
  await search.ready;
  if (search === activeSearch) {
    const beyondApps = key === "ArrowDown" &&
      state.selectedIndex === state.filteredItems.length - 1;
    if (search.runFiles && (!state.filteredItems.length || beyondApps)) {
      // A following Enter must respect the preceding arrow key, even if the
      // destination row is still loading.
      search.navigation = search.runFiles();
    }
    if (search.navigation) await search.navigation;
    const selected = state.filteredItems[state.selectedIndex];
    if (key === "Enter" && search.remaining && !search.userSelected &&
        (!selected || selected.type === "web" && !selected.address)) {
      // Wait for the first local hit. A later explicit choice or a different
      // query must not inherit this key, even if it also happens to be a file.
      await search.remaining;
      if (search.userSelected || activeSearch !== search || keys !== search.keys) return false;
      if (state.filteredItems[state.selectedIndex]?.type === "web") return false;
    }
    // Right after the first start the apps are not known yet. An Enter pressed
    // before there was a row to see means the app, not a search on the web.
    if (blind && search.includeApps && !state.appsLoaded && state.filteredItems[0]?.type !== "app") {
      await appsKnown;
      if (search.userSelected) return false;
    }
  }
  if (activeSearch?.keys !== keys) return false;
  // A new app list came meanwhile, and the same query was asked again.
  if (search !== activeSearch) return prepareSelection(key);
  return search.query === searchInput.value;
}

export function handleSearch({ deferFiles = false, keys = {} } = {}) {
  if (!searchInput) return;
  const query = searchInput.value;
  // Some IMEs emit both compositionend and a final input for the same text.
  if (deferFiles && activeSearch?.query === query) return activeSearch.ready;
  clearProblem();
  cancelSearch();
  state.selectedIndex = 0;
  state.filteredItems = [];
  state.currentDirPath = null;
  searchInput.removeAttribute("aria-activedescendant");
  const empty = !query.trim();
  if (welcomeScreen) welcomeScreen.style.display = empty ? "block" : "none";
  if (resultsList) resultsList.style.display = empty ? "none" : "flex";
  searchInput.setAttribute("aria-expanded", String(!empty));
  clearHomeSelection();
  setIndicator("search");
  if (empty) {
    hidePreview();
    makeRoom(false);
    if (resultsList) clearChildren(resultsList);
    lastRenderedSelectedIndex = -1;
    placeLens();
    updateHints();
    return;
  }
  // The old rows stay until the new results patch them in place, so typing
  // neither blanks the list nor replays its entrance animation. They are
  // inert meanwhile: filteredItems is empty.
  const search = { query, keys }; // `keys`: see prepareSelection
  activeSearch = search;
  search.ready = startSearch(search, deferFiles);
  return search.ready;
}

function appResult(app) {
  return {
    type: "app",
    title: app.name,
    subtitle: app.target,
    icon: app.icon_path,
    badge: "应用",
    data: app,
  };
}

// A query like "g hub" starts with a search prefix and is also an app's name.
// Apps with the whole query in their name, from the start of a word, come
// first; pinyin and other loose matches do not, or "b 天气" could open an app.
async function appsNamed(query) {
  const text = query.trim().toLowerCase().replace(/\s+/g, " ");
  try {
    const apps = await invoke("search_apps", { query: text, limit: APP_LIMIT });
    return apps
      .filter((app) => (" " + app.name.toLowerCase()).includes(" " + text))
      .map(appResult);
  } catch (error) {
    console.error("[FromZero] App search failed:", error);
    return [];
  }
}

// file:///C:/a%20b.pdf, as browsers show a file of this computer.
function filePath(link) {
  const path = link.replace(/^file:\/{2,3}([^?#]*).*$/i, "$1");
  try {
    return path === link ? link : decodeURIComponent(path);
  } catch {
    return path; // A % that stands for itself.
  }
}

// The path in the query, if it is one: also in quotes, as Explorer copies it,
// or starting with a variable, as in %appdata%. Copied from a file's security
// properties it begins with an invisible U+202A; no name ends with a blank.
async function typedPath(query) {
  const text = query.replace(/^[\s\u200e\u202a]+|[\s\u202c]+$/g, "");
  let path = filePath(text.replace(/^"([^"]*)"?$/, "$1").trimEnd());
  if (/^%[^%]+%/.test(path)) {
    try {
      const folder = await invoke("expand_variables", { text: path });
      path = /%$/.test(path) ? folder + "\\" : folder;
    } catch (error) {
      console.warn("[FromZero] Could not expand variables:", error);
    }
  }
  return /^(?:[\\/]{2}|[a-z]:([\\/]|$))/i.test(path) ? path : null;
}

async function startSearch(search, deferFiles) {
  const { query } = search;
  if (query.startsWith(">")) {
    setIndicator("command");
    const subQuery = query.slice(1).trim().toLowerCase();
    // First those with a word that starts so: "re" is restart, not lock screen.
    const found = commandResults((word) => word.includes(subQuery));
    const starting = commandResults((word) => word.startsWith(subQuery)).map((item) => item.data);
    state.filteredItems = [
      ...found.filter((item) => starting.includes(item.data)),
      ...found.filter((item) => !starting.includes(item.data)),
    ];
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
    const apps = await appsNamed(query);
    if (activeSearch !== search) return;
    state.filteredItems = apps;
    if (apps.length) renderResults({ reveal: true });
    scheduleFiles(search, "search_files", { query: term, isInline: false }, deferFiles);
    return;
  }

  if (/^\s*(?:https?:\/\/|www\.)[^\s/]\S*\s*$/i.test(query)) {
    setIndicator("web");
    state.filteredItems = [webPage(query.trim())];
    search.done = true;
    renderResults({ reveal: true });
    return;
  }

  const folder = await typedPath(query);
  if (activeSearch !== search) return;
  if (folder) {
    setIndicator("folder");
    let path = folder.replace(/\//g, "\\");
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
    setIndicator("web");
    const url = engine.replace("{}", encodeURIComponent(match[2]));
    const apps = await appsNamed(query);
    if (activeSearch !== search) return;
    state.filteredItems = [...apps, {
      type: "web",
      title: `在 ${getEngineName(prefix)} 搜索“${match[2]}”`,
      subtitle: url,
      icon: iconRef("web"),
      badge: "网页",
      data: url,
    }];
    search.done = true;
    renderResults({ reveal: true });
    return;
  }

  // No file or app has a name like that. The text can still be searched for.
  const link = query.match(LINK);
  if (link) {
    setIndicator("web");
    state.filteredItems = [webPage(link[0])];
    appendFallback(query);
    search.done = true;
    renderResults({ reveal: true });
    return;
  }

  search.includeApps = true;
  try {
    const apps = await invoke("search_apps", { query, limit: APP_LIMIT });
    if (activeSearch !== search) return;
    // Only promote an indexed app. A binding cannot launch an arbitrary path.
    const key = query.trim().normalize("NFKC").toLowerCase();
    const aliases = state.settings.app_aliases;
    const name = aliases && Object.hasOwn(aliases, key) && aliases[key].toLowerCase();
    const pinned = name && state.appItems.find((app) => app.name.toLowerCase() === name);
    const ordered = pinned ? [pinned, ...apps.filter((app) => app.path !== pinned.path)] : apps;
    state.filteredItems = ordered.slice(0, APP_LIMIT).map(appResult);
  } catch (error) {
    if (activeSearch !== search) return;
    console.error("[FromZero] App search failed:", error);
  }
  // Only the Chinese words: a file may well be called "sleep".
  const word = query.trim();
  if (/^\p{Script=Han}+$/u.test(word)) {
    state.filteredItems.push(...commandResults((w) => w === word));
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

const lens = document.getElementById("selection-lens");

/** Moves the glass under the selected row. It does not glide when it was hidden. */
function placeLens() {
  if (!lens) return;
  const index = lastRenderedSelectedIndex;
  lens.hidden = index < 0;
  if (index < 0) return;
  lens.style.setProperty("--row", index);
  lens.classList.toggle("danger", !!state.filteredItems[index]?.confirmed);
}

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
  // Shown on the selected row only, and the footer says it too.
  action.setAttribute("aria-hidden", "true");
  // The badge and the action share one cell: the selected row swaps its type
  // for what Enter does, and no row keeps an empty column for it.
  const trail = document.createElement("div");
  trail.className = "result-trail";
  trail.append(badge, action);
  row.append(iconWrapper, info, trail);
  return row;
}

function setText(element, text) {
  const value = String(text ?? "");
  if (element.textContent !== value) element.textContent = value;
}

const ACTIONS = { dir: "进入", web: "搜索", sys: "执行" };

function actionOf(item) {
  if (item.confirmed) return "确认";
  if (item.address) return "打开";
  if (item.data?.name === "..") return "返回";
  return ACTIONS[item.type] ?? "打开";
}

function fillRow(row, item, index) {
  const selected = index === state.selectedIndex;
  row.classList.toggle("selected", selected);
  if (row.getAttribute("aria-selected") !== String(selected)) {
    row.setAttribute("aria-selected", String(selected));
  }
  row.classList.toggle("danger", !!item.confirmed);
  const [iconWrapper, info, trail] = row.children;
  const key = iconKey(item);
  if (iconWrapper.dataset.icon !== key) {
    iconWrapper.dataset.icon = key;
    iconWrapper.replaceChildren(createRowIcon(item));
  }
  setText(info.children[0], item.title);
  setText(info.children[1], item.subtitle);
  setText(trail.children[0], item.badge);
  setText(trail.children[1], `↵ ${actionOf(item)}`);
}

// Rows are reused by position. A kept row only has its changed text or icon
// patched, so it neither replays the entrance animation nor reloads its
// icon; only rows past the old end are created. `reveal` scrolls the
// selection into view for the first render of a query.
function renderResults({ reveal = false, empty = "无搜索匹配项" } = {}) {
  if (!resultsList) return;
  updateHints();
  const items = state.filteredItems;
  if (!["file", "dir"].includes(items[state.selectedIndex]?.type)) hidePreview();
  const first = resultsList.firstElementChild;
  if (!items.length) {
    lastRenderedSelectedIndex = -1;
    placeLens();
    searchInput?.removeAttribute("aria-activedescendant");
    if (first?.classList.contains("results-empty") && !first.nextElementSibling) {
      setText(first.lastElementChild, empty);
      return;
    }
    clearChildren(resultsList);
    const placeholder = document.createElement("div");
    placeholder.className = "results-empty";
    const message = document.createElement("div");
    message.textContent = empty;
    placeholder.append(createLineIcon("search"), message);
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
      row = createRow(index, !hadRows && index < SLIDING_ROWS);
      fragment.appendChild(row);
    }
    fillRow(row, item, index);
  });
  resultsList.appendChild(fragment);
  lastRenderedSelectedIndex = state.selectedIndex;
  placeLens();
  const selectedEl = rows[state.selectedIndex];
  if (!selectedEl) {
    searchInput?.removeAttribute("aria-activedescendant");
    return;
  }
  if (reveal) selectedEl.scrollIntoView({ block: "nearest" });
  searchInput?.setAttribute("aria-activedescendant", selectedEl.id);
}

// The user has begun to choose: from now on no row may move. An object, not
// true, so that refreshFiles can tell whether it happened while it waited.
export function holdRows() {
  if (activeSearch) activeSearch.userSelected = {};
}

// Not for the mouse: a row that is only half in view would jump away under it.
export function updateSelectionVisual({ reveal = true } = {}) {
  if (!resultsList) return;
  holdRows();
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
    if (reveal) items[next].scrollIntoView({ block: "nearest" });
    if (searchInput)
      searchInput.setAttribute("aria-activedescendant", items[next].id);
  }
  lastRenderedSelectedIndex = next;
  placeLens();
  updateHints();

  const selected = state.filteredItems[state.selectedIndex];
  if (selected && (selected.type === "file" || selected.type === "dir")) {
    triggerPreview(selected);
  } else {
    hidePreview();
  }
}

// Turn a row into a question. It must not survive hiding (see suspendSearch).
function askInRow(item, title, subtitle) {
  item.confirmed = true;
  item.title = title;
  item.subtitle = subtitle;
  item.icon = iconRef("warning");
  renderResults();
}

// A failed action takes the footer until the next input or until the launcher
// is hidden; then what it covered comes back.
let problem = null;

function showProblem(text) {
  if (!footerStatus) return;
  clearProblem();
  showSearchStatus();
  problem = { text, covered: footerStatus.textContent };
  footerStatus.textContent = text;
  footerStatus.title = text;
}

function clearProblem() {
  if (!problem) return;
  // News since then, such as a finished app scan, stays.
  if (footerStatus.textContent === problem.text) {
    footerStatus.textContent = problem.covered;
  }
  footerStatus.removeAttribute("title");
  problem = null;
}

// The action under way, so that pressing Enter twice opens one thing. It lasts
// as long as a question of Windows stays open, about an unknown installer for
// example; summoned again meanwhile, the launcher works as always.
let executing = null;

export async function executeItemAction(item) {
  if (executing || state.isComposing) return;
  const action = (executing = {});
  const search = activeSearch;
  let launched = null;
  try {
    if (item.type === "app") {
      const app = item.data;
      await invoke("launch_app", { path: app.path });
      launched = app.path;
    } else if (item.type === "sys") {
      if (item.data === "shutdown" || item.data === "restart") {
        if (!item.confirmed) {
          askInRow(
            item,
            `确认${item.data === "shutdown" ? "关闭" : "重启"}计算机？`,
            "再按一次回车或再双击一次确认；未保存的内容会丢失",
          );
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
      const opened = await invoke("open_file", {
        path: item.data.path,
        confirmed: !!item.confirmed,
      });
      if (opened === false) {
        if (activeSearch === search) {
          askInRow(item, `运行“${item.data.name}”？`, item.data.path);
        }
        return;
      }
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
    showProblem(`${APP_VERSION} · 没能打开：${error}`);
  } finally {
    if (executing === action) executing = null;
    if (launched) void bumpRecentApp(launched);
  }
}

/** What Shift+Enter shows; for an app its program. Store apps have no file. */
export function fileOf(item) {
  if (item.type === "file" || item.type === "dir") return item.data.path;
  if (item.type !== "app") return null;
  return [item.data.target, item.data.path].find((path) => /^[a-z]:\\/i.test(path));
}

/** Shift+Enter: the file or folder in Explorer; on ".." the folder shown here. */
export async function showInExplorer(item) {
  try {
    if (item.data.name === "..") {
      await invoke("open_folder", { path: state.currentDirPath });
    } else {
      await invoke("show_in_folder", { path: fileOf(item) });
    }
  } catch (error) {
    showProblem(`${APP_VERSION} · 没能打开：${error}`);
  }
}

// Writes the settings file, so the launcher does not wait for it to hide.
async function bumpRecentApp(path) {
  try {
    const updatedSettings = await invoke("bump_recent_app", { path });
    state.settings = { ...state.settings, ...updatedSettings };
    renderRecentApps();
  } catch (error) {
    console.error("[FromZero] Failed thread-safe recent app bump:", error);
  }
}
