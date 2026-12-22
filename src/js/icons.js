// === Line icons ===
// One stroke-drawn set for the whole UI (24x24 grid, colour from CSS), so
// toolbar buttons, file types and system commands share one look.

const FILE = "M6 3h8l5 5v13H6zM14 3v5h5";

const PATHS = {
  search: "M18 11a7 7 0 1 1-14 0 7 7 0 0 1 14 0M20.5 20.5 16 16",
  app: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9",
  folder:
    "M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  up: "M12 19V5M6 11l6-6 6 6",
  file: FILE,
  text: `${FILE}M9 13h6M9 17h6`,
  doc: `${FILE}M9 13h6M9 17h6`,
  pdf: `${FILE}M9 13h6M9 17h6`,
  image:
    "M4 5h16v14H4zM4 16l4.5-4.5 4 4 3-3L20 17M10 9a1 1 0 1 1-2 0 1 1 0 0 1 2 0",
  slides: "M4 4h16v11H4zM12 15v5M8 20h8",
  sheet: "M4 4h16v16H4zM4 10h16M4 15h16M10 4v16",
  code: "M9 7l-5 5 5 5M15 7l5 5-5 5",
  archive: "M4 4h16v5H4zM5 9v11h14V9M10 13h4",
  audio:
    "M9 18V5l11-2v13M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0M20 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0",
  video: "M4 5h16v14H4zM10 9l5 3-5 3z",
  web: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M3 12h18M12 3c3 3 3.5 6 3.5 9s-.5 6-3.5 9c-3-3-3.5-6-3.5-9S9 6 12 3",
  command: "M13 3 5 14h6l-1 7 8-11h-6z",
  lock: "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
  sleep: "M20 14.5A8.5 8.5 0 1 1 9.5 4 7 7 0 0 0 20 14.5z",
  shutdown: "M12 3v9M7 6.5a8 8 0 1 0 10 0",
  restart: "M20 12a8 8 0 1 1-2.5-5.8M20 3v5h-5",
  warning: "M12 4 2.5 20h19zM12 10v4.5M12 17.2v.1",
};

const SVG_NS = "http://www.w3.org/2000/svg";
const PREFIX = "icon:";

/** Icon name -> value for an item's `icon` field (next to real icon paths). */
export const iconRef = (name) => PREFIX + name;

export const isIconRef = (value) =>
  typeof value === "string" && value.startsWith(PREFIX);

export function createLineIcon(name) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "line-icon");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", PATHS[name] ?? PATHS.file);
  svg.appendChild(path);
  return svg;
}

/** A line icon on a coloured tile, the size of an app icon. */
export function createIconTile(ref, cssClass) {
  const name = ref.slice(PREFIX.length);
  const tile = document.createElement("span");
  tile.className = `${cssClass} icon-tile`;
  tile.dataset.kind = name;
  tile.appendChild(createLineIcon(name));
  return tile;
}
