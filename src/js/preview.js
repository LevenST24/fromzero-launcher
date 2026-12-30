// === File Explorer: file icons & preview panel ===

import { invoke, convertFileSrc } from "./tauri.js";
import { clearChildren } from "./dom.js";
import { state } from "./state.js";
import { iconRef, createLineIcon } from "./icons.js";

/** Invalidate in-flight preview IPC when selection races */
let previewRequestId = 0;
/** Small LRU-ish cache: path -> FilePreview (metadata + text only, no media bytes) */
const previewCache = new Map();
const PREVIEW_CACHE_MAX = 48;
/** Skip re-fetch if same path is already showing */
let activePreviewPath = null;
let activePreviewModified = 0;
let previewDebounceTimeout = null;
let pdfFetch = null;

function cancelPdfFetch() {
  pdfFetch?.abort();
  pdfFetch = null;
}

function formatFileSize(bytes) {
  if (bytes === 0) return "—";
  const units = ["B", "KB", "MB", "GB"];
  let i = 0;
  let size = bytes;
  while (size >= 1024 && i < units.length - 1) {
    size /= 1024;
    i++;
  }
  return `${size.toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
}

// 12月3日 14:20, or 2024年12月3日 for one of another year.
function formatDate(unixSec) {
  const date = new Date(unixSec * 1000);
  const thisYear = date.getFullYear() === new Date().getFullYear();
  return date.toLocaleString("zh-CN", {
    month: "long",
    day: "numeric",
    ...(thisYear
      ? { hour: "2-digit", minute: "2-digit" }
      : { year: "numeric" }),
  });
}

const IMAGE_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "jfif",
  "gif",
  "webp",
  "avif",
  "bmp",
  "ico",
  "svg",
]);
const CODE_EXTS = new Set([
  "js",
  "jsx",
  "ts",
  "tsx",
  "rs",
  "py",
  "c",
  "cpp",
  "h",
  "java",
  "go",
  "rb",
  "php",
  "html",
  "css",
  "vue",
  "json",
  "toml",
  "yaml",
  "yml",
]);
const ARCHIVE_EXTS = new Set(["zip", "rar", "7z", "tar", "gz", "bz2", "xz"]);
const AUDIO_EXTS = new Set([
  "mp3",
  "wav",
  "flac",
  "ogg",
  "aac",
  "m4a",
  "wma",
  "opus",
]);
const VIDEO_EXTS = new Set(["mp4", "avi", "mkv", "webm", "mov", "ogv"]);

export function getFileIcon(item) {
  return iconRef(fileKind(item));
}

function fileKind(item) {
  if (item.name === "..") return "up";
  if (item.is_dir) return "folder";
  const ext = (item.extension || "").toLowerCase();
  if (IMAGE_EXTS.has(ext)) return "image";
  if (ext === "pdf") return "pdf";
  if (["pptx", "pptm", "ppt"].includes(ext)) return "slides";
  if (["docx", "docm", "doc"].includes(ext)) return "doc";
  if (["xlsx", "xlsm", "xls", "csv"].includes(ext)) return "sheet";
  if (CODE_EXTS.has(ext)) return "code";
  if (ARCHIVE_EXTS.has(ext)) return "archive";
  if (["txt", "md", "log"].includes(ext)) return "text";
  if (AUDIO_EXTS.has(ext)) return "audio";
  if (VIDEO_EXTS.has(ext)) return "video";
  return "file";
}

const TYPE_LABELS = {
  image: "图片",
  pdf: "PDF",
  audio: "音频",
  video: "视频",
  text: "文本",
  office: "文档",
  archive: "压缩包",
  folder: "文件夹",
};

function cachePreview(path, preview) {
  if (previewCache.has(path)) previewCache.delete(path);
  previewCache.set(path, preview);
  while (previewCache.size > PREVIEW_CACHE_MAX) {
    const oldest = previewCache.keys().next().value;
    previewCache.delete(oldest);
  }
}

function appendPreviewEmpty(parent, message) {
  const empty = document.createElement("div");
  empty.className = "preview-empty";
  empty.textContent = message;
  parent.appendChild(empty);
}

function assetSrcForPath(filePath) {
  try {
    return convertFileSrc(filePath);
  } catch (e) {
    console.warn("[FromZero] convertFileSrc failed:", e);
    return null;
  }
}

// Not every format that has a player can be decoded by the webview, such as
// WMA and AVI. The player itself then only stays grey.
function showPlayer(el, player) {
  player.onerror = () => {
    if (!el.contains(player)) return;
    clearChildren(el);
    appendPreviewEmpty(el, "无法在这里播放，双击可用默认程序打开");
  };
  el.appendChild(player);
}

/** A hidden launcher must not go on playing. */
export function pausePreview() {
  document
    .querySelectorAll("#preview-content :is(audio, video)")
    .forEach((player) => player.pause());
}

/** A sheet comes as lines of cells between tabs. */
function sheetTable(text) {
  const table = document.createElement("table");
  table.className = "preview-sheet";
  for (const line of text.split("\n")) {
    const row = table.insertRow();
    for (const value of line.split("\t")) {
      const cell = row.insertCell();
      cell.textContent = value;
      cell.classList.toggle("number", /^-?[\d.,]+%?$/.test(value));
    }
  }
  return table;
}

let flight = null;

/** The picture flies from the icon of its row to its place in the preview. */
function flyIn(img) {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const list = document.getElementById("results-left-col");
  const icon = list?.querySelector(".result-item.selected .result-icon");
  const layer = document.getElementById("results-area");
  if (!icon || !layer) return;
  img.style.animation = "none"; // This is its way in, instead of the fade.
  const from = icon.getBoundingClientRect();
  const to = img.getBoundingClientRect();
  const view = list.getBoundingClientRect();
  if (!to.width || !to.height) return;
  if (from.top < view.top || from.bottom > view.bottom) return;

  // A copy, since the preview cuts off what leaves it.
  const copy = img.cloneNode();
  copy.className = "flying-picture";
  copy.alt = "";
  copy.decoding = "sync";
  const origin = layer.getBoundingClientRect();
  copy.style.left = `${to.left - origin.left}px`;
  copy.style.top = `${to.top - origin.top}px`;
  copy.style.width = `${to.width}px`;
  copy.style.height = `${to.height}px`;
  // It starts as the square in the middle of the picture, as large as the icon.
  const side = Math.min(to.width, to.height);
  const scale = from.width / side;
  const x = from.left + from.width / 2 - (to.left + to.width / 2);
  const y = from.top + from.height / 2 - (to.top + to.height / 2);
  const cut = `${(to.height - side) / 2}px ${(to.width - side) / 2}px`;
  layer.appendChild(copy);
  img.style.visibility = "hidden";
  const animation = copy.animate(
    [
      {
        transform: `translate(${x}px, ${y}px) scale(${scale})`,
        clipPath: `inset(${cut} round ${6 / scale}px)`,
        opacity: 0.4,
      },
      { opacity: 1, offset: 0.3 },
      { transform: "none", clipPath: "inset(0px 0px round 10px)" },
    ],
    { duration: 260, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" },
  );
  const land = () => {
    animation.onfinish = null;
    copy.remove();
    img.style.visibility = "";
    if (flight === land) flight = null;
  };
  flight = land;
  animation.onfinish = land;
}

// Its place has moved: see makeRoom.
window.addEventListener("resize", () => flight?.());

/** The backend marks each entry with a folder or file emoji, and ends a file in
 *  an archive with its size. Other lines, such as how many more there are, have
 *  no mark. */
function entryList(text) {
  const list = document.createElement("ul");
  list.className = "folder-list";
  for (const line of text.split("\n")) {
    if (!line.trim()) continue;
    const [, mark, name, size] = line.match(/^(📁|📄|📦)?\s*(.*?)(?: {2}\(([\d.]+ [KMGT]?B|—)\))?$/su);
    const entry = document.createElement("li");
    if (mark === "📁") entry.append(createLineIcon("folder"));
    if (mark === "📄") entry.append(createLineIcon("file"));
    const label = document.createElement("span");
    label.textContent = name;
    entry.append(label);
    if (size) {
      const end = document.createElement("span");
      end.className = "entry-size";
      end.textContent = size;
      entry.append(end);
    }
    list.appendChild(entry);
  }
  return list;
}

/**
 * Frontend preview renderers keyed by backend `file_type`.
 * Asset media: content === "asset" → convertFileSrc(path).
 * Structured text: content is UTF-8 body (office / archive / text / folder lines).
 */
const PREVIEW_RENDERERS = {
  image(el, item, preview) {
    if (preview.content !== "asset") {
      appendPreviewEmpty(el, "图片过大，无法预览");
      return;
    }
    const src = assetSrcForPath(item.data.path);
    if (!src) return appendPreviewEmpty(el, "图片路径无效");
    const img = document.createElement("img");
    img.src = src;
    img.alt = item.data.name || "";
    img.loading = "lazy";
    img.decoding = "async";
    img.onload = () => {
      if (!el.contains(img)) return;
      // One that took long may come when another row is selected already.
      const selected = state.filteredItems[state.selectedIndex];
      if (selected?.data?.path === item.data.path) flyIn(img);
      const meta = document.getElementById("preview-meta");
      if (!meta) return;
      // The size takes the place of "图片", which anyone can see. A drawing
      // (SVG) has none of its own.
      if (item.data.extension?.toLowerCase() === "svg") return;
      const others = meta.textContent.split(" · ").filter((part) => part !== TYPE_LABELS.image);
      meta.textContent = [`${img.naturalWidth} × ${img.naturalHeight}`, ...others].join(" · ");
    };
    img.onerror = () => {
      if (!el.contains(img)) return;
      clearChildren(el);
      appendPreviewEmpty(el, "图片加载失败");
    };
    el.appendChild(img);
  },
  // WebView2/Edge blocks navigating iframe to asset.localhost PDFs
  // ("此页面已被 Microsoft Edge 阻止"). Serve a blob: URL instead — no sandbox.
  async pdf(el, item, preview) {
    if (preview.content !== "blob" && preview.content !== "asset") {
      appendPreviewEmpty(el, "PDF 过大，无法预览，双击可用默认程序打开");
      return;
    }
    const loading = document.createElement("div");
    loading.className = "preview-empty";
    loading.textContent = "正在加载 PDF…";
    el.appendChild(loading);

    // The panel itself is reused. Only this request's placeholder proves
    // that the response still belongs to the selected file.
    const controller = new AbortController();
    pdfFetch = controller;
    const isCurrent = () => !controller.signal.aborted && el.contains(loading);
    const toBlobUrl = async () => {
      // 1) Prefer fetch via asset protocol (binary, no JSON IPC bloat)
      const assetUrl = assetSrcForPath(item.data.path);
      if (assetUrl) {
        try {
          const res = await fetch(assetUrl, {
            cache: "no-store",
            signal: controller.signal,
          });
          if (res.ok) {
            const buf = await res.arrayBuffer();
            return URL.createObjectURL(
              new Blob([buf], { type: "application/pdf" }),
            );
          }
        } catch (e) {
          if (!isCurrent()) return;
          console.warn("[FromZero] PDF asset fetch failed, trying IPC:", e);
        }
      }
      // 2) Fallback: Rust reads bytes (works even if fetch/CSP fails)
      if (!isCurrent()) return;
      const bytes = await invoke("read_preview_bytes", {
        path: item.data.path,
      });
      if (!isCurrent()) return;
      const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
      return URL.createObjectURL(new Blob([u8], { type: "application/pdf" }));
    };

    try {
      const blobUrl = await toBlobUrl();
      if (!blobUrl) return;
      if (!isCurrent()) {
        try {
          URL.revokeObjectURL(blobUrl);
        } catch (_) {}
        return;
      }
      clearChildren(el);
      const iframe = document.createElement("iframe");
      // Compact chrome inside the side panel
      iframe.src = `${blobUrl}#toolbar=0&navpanes=0&scrollbar=1`;
      iframe.title = item.data.name || "PDF";
      iframe.className = "preview-pdf";
      iframe.dataset.blobUrl = blobUrl;
      // Do NOT set sandbox — Edge PDF viewer needs full frame privileges
      el.appendChild(iframe);
    } catch (err) {
      if (!isCurrent()) return;
      console.error("[FromZero] PDF preview error:", err);
      clearChildren(el);
      appendPreviewEmpty(el, "PDF 加载失败，双击可用默认程序打开");
    } finally {
      if (pdfFetch === controller) pdfFetch = null;
    }
  },
  audio(el, item) {
    const src = assetSrcForPath(item.data.path);
    if (!src) return appendPreviewEmpty(el, "音频路径无效");
    const audio = document.createElement("audio");
    audio.src = src;
    audio.controls = true;
    audio.preload = "metadata";
    audio.setAttribute("controlsList", "nodownload");
    audio.className = "preview-audio";
    showPlayer(el, audio);
  },
  video(el, item) {
    const src = assetSrcForPath(item.data.path);
    if (!src) return appendPreviewEmpty(el, "视频路径无效");
    const video = document.createElement("video");
    video.src = src;
    video.controls = true;
    video.preload = "metadata";
    video.className = "preview-video";
    showPlayer(el, video);
  },
  text(el, _item, preview) {
    if (!preview.content) return appendPreviewEmpty(el, "无文本内容");
    const pre = document.createElement("pre");
    pre.className = "preview-text";
    pre.textContent = preview.content;
    el.appendChild(pre);
  },
  office(el, _item, preview) {
    if (!preview.content) return appendPreviewEmpty(el, "无法提取文档内容");
    const [, sheet] = preview.content.match(/^📊[^\n]*\n\n(.*)$/su) || [];
    if (sheet && sheet !== "（没有内容）") return void el.appendChild(sheetTable(sheet));
    const pre = document.createElement("pre");
    pre.className = "preview-office";
    // Without the title line of the backend: the icon and the name say it.
    pre.textContent = preview.content.replace(/^📝[^\n]*\n\n|^📑 /u, "");
    el.appendChild(pre);
  },
  archive(el, _item, preview) {
    if (!preview.content) return appendPreviewEmpty(el, "无法读取压缩包");
    // Without its mark it is no list, but says why there is none.
    if (!preview.content.startsWith("📦")) return appendPreviewEmpty(el, preview.content);
    // Its size already stands under the name.
    el.appendChild(entryList(preview.content.replace(/^(📦[^\n]*) · 大小 [^\n]*/u, "$1")));
  },
  folder(el, _item, preview) {
    const list = entryList(preview.content ?? "");
    if (!list.childElementCount) return appendPreviewEmpty(el, "空文件夹");
    el.appendChild(list);
  },
  binary(el, _item, preview) {
    appendPreviewEmpty(el, preview.content || "不可直接预览");
  },
};

function renderPreviewBody(previewContent, item, preview) {
  flight?.();
  clearChildren(previewContent);
  // Filled again at once, it would stay where the last file was scrolled to.
  previewContent.scrollTop = 0;
  const renderer =
    PREVIEW_RENDERERS[preview.file_type] || PREVIEW_RENDERERS.binary;
  try {
    const maybePromise = renderer(previewContent, item, preview);
    if (maybePromise && typeof maybePromise.then === "function") {
      maybePromise.catch((err) => {
        console.error("[FromZero] Preview renderer error:", err);
        if (previewContent.isConnected && !previewContent.childElementCount) {
          appendPreviewEmpty(previewContent, "不可直接预览");
        }
      });
    }
  } catch (err) {
    console.error("[FromZero] Preview renderer threw:", err);
    appendPreviewEmpty(previewContent, "不可直接预览");
  }
}

async function showPreview(item) {
  const previewPanel = document.getElementById("preview-panel");
  const previewHeader = document.getElementById("preview-header");
  const previewMeta = document.getElementById("preview-meta");
  const previewContent = document.getElementById("preview-content");
  if (!previewPanel || !previewHeader || !previewMeta || !previewContent)
    return;

  if (!item || (item.type !== "file" && item.type !== "dir")) {
    previewPanel.classList.remove("active");
    activePreviewPath = null;
    return;
  }

  const requestedPath = item.data.path;
  // Same path already rendered — skip redundant work
  if (
    activePreviewPath === requestedPath &&
    activePreviewModified === item.data.modified &&
    previewPanel.classList.contains("active")
  ) {
    return;
  }

  cancelPdfFetch();
  activePreviewPath = null;
  const requestId = ++previewRequestId;
  makeRoom(true);
  previewPanel.classList.add("active");
  previewHeader.textContent = item.data.name || "";

  const applyPreview = (preview) => {
    if (requestId !== previewRequestId) return;
    // No selection: the user typed on, and the old rows are still there.
    const selected = state.filteredItems[state.selectedIndex];
    if (selected && selected.data?.path !== requestedPath) return;
    const metaParts = [];
    if (preview.size > 0) metaParts.push(formatFileSize(preview.size));
    if (preview.modified) metaParts.push(formatDate(preview.modified));
    if (preview.file_type && preview.file_type !== "binary") {
      metaParts.push(TYPE_LABELS[preview.file_type] ?? preview.file_type);
    }
    previewMeta.textContent = metaParts.join(" · ") || "";
    renderPreviewBody(previewContent, item, preview);
    activePreviewPath = requestedPath;
    activePreviewModified = item.data.modified;
  };

  const cached = previewCache.get(requestedPath);
  if (
    cached && item.data.modified &&
    cached.modified === item.data.modified && cached.size === item.data.size
  ) {
    // Move to end (recent)
    cachePreview(requestedPath, cached);
    applyPreview(cached);
    return;
  }

  flight?.();
  previewMeta.textContent = "加载中…";
  clearChildren(previewContent);

  try {
    const preview = await invoke("get_file_preview", { path: requestedPath });
    if (requestId !== previewRequestId) return;
    // Why there is none can change without the file: it was only in the cloud, or
    // another program was using it.
    if (preview.file_type !== "binary") cachePreview(requestedPath, preview);
    applyPreview(preview);
  } catch (e) {
    if (requestId !== previewRequestId) return;
    previewMeta.textContent = "";
    clearChildren(previewContent);
    appendPreviewEmpty(previewContent, typeof e === "string" ? e : "无法加载预览");
    activePreviewPath = null;
  }
}

/** The query changed: like the old rows, the preview stays until the new ones
 *  are there. Closing it meanwhile would make the list jump at every letter. */
export function holdPreview() {
  clearTimeout(previewDebounceTimeout);
  pausePreview();
}

let hasRoom = false;

/** The window is wider while there is a preview. It stays so until the search
 *  is over, or it would jump at every app between two files. */
export function makeRoom(wide) {
  if (wide === hasRoom) return;
  hasRoom = wide;
  invoke("set_preview_room", { wide }).catch((e) =>
    console.warn("[FromZero] The window keeps its width:", e),
  );
}

export function hidePreview() {
  clearTimeout(previewDebounceTimeout);
  cancelPdfFetch();
  flight?.();
  previewRequestId++; // cancel in-flight showPreview
  activePreviewPath = null;
  const previewPanel = document.getElementById("preview-panel");
  if (previewPanel) previewPanel.classList.remove("active");
  const previewContent = document.getElementById("preview-content");
  if (previewContent) clearChildren(previewContent);
}

export function triggerPreview(item) {
  clearTimeout(previewDebounceTimeout);
  // 80ms: enough to coalesce rapid hover without feeling laggy
  previewDebounceTimeout = setTimeout(() => {
    showPreview(item);
  }, 80);
}
