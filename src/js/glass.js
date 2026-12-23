// === Liquid Glass: WebGL pipeline, frame pump & capture lifecycle ===

import { invoke, listen } from "./tauri.js";
import { launcherContainer, bgCanvas, searchInput, settingsOverlay } from "./dom.js";
import { renderRecentApps } from "./search.js";

// Liquid-glass preset: nearly clear glass (light frost) with a convex
// squircle bezel that refracts and disperses at the rim, a directional rim
// light, Fresnel sheen and specular glints. Keep in sync with settings.rs.
export const DEFAULT_GLASS_SETTINGS = {
  glassBlur: 10,
  glassFps: 60,
  strength: 28,
  searchHeight: 46,
  searchOffset: 10,
  resultsHeight: 280,
  edgeHl: 0.6,
  specular: 0.6,
  fresnel: 1.0,
  cornerRadius: 30.0,
  zRadius: 36.0,
  opacity: 1.0,
  shadowOpacity: 0.0,
  shadowSpread: 0.0,
  distortion: 0.0,
  saturation: 0.15,
  brightness: -0.12,
  tintStrength: 0.15,
  bevelMode: false,
  chroma: 0.12,
  squircleN: 4.5,
};

// camelCase (frontend) -> snake_case (settings.json / Rust) key mapping
export const GLASS_SETTINGS_KEYS = {
  glassBlur: "glass_blur",
  glassFps: "glass_fps",
  strength: "strength",
  chroma: "chroma",
  squircleN: "squircle_n",
  searchHeight: "search_height",
  searchOffset: "search_offset",
  resultsHeight: "results_height",
  edgeHl: "edge_hl",
  specular: "specular",
  fresnel: "fresnel",
  cornerRadius: "corner_radius",
  zRadius: "z_radius",
  opacity: "opacity",
  shadowOpacity: "shadow_opacity",
  shadowSpread: "shadow_spread",
  distortion: "distortion",
  saturation: "saturation",
  brightness: "brightness",
  tintStrength: "tint_strength",
  bevelMode: "bevel_mode",
};

// Live glass parameters (mutated in place; never reassigned so importers stay bound)
export const glassSettings = { ...DEFAULT_GLASS_SETTINGS };

// Focus management: timestamp of last show (for debounce)
let lastShowTime = 0;

let pumping = false;
// Single-loop guard for the render loop: each fresh capture session bumps this
// token, so any older loop self-terminates on its next tick (prevents
// concurrent double-rendering when focus fires twice without a blur).
// NOTE: intentionally separate from captureGeneration, which the watchdog bumps
// while keeping the same render loop alive.
let pumpToken = 0;
let activeGlassFps = 60;

// Zero-copy frame source: a WebView2 shared buffer the capture thread writes
// into directly (see src-tauri/src/shared_frame.rs). null until the backend
// posts it; until then frames come through the bgframe:// fallback.
let sharedFrames = null;
let lastSharedCounter = -1;
let lastFallbackSeq = 0;
let fallbackInFlight = false;

// Set whenever the glass must be redrawn even without a new desktop frame
// (slider tweaks, theme change). The blur pass re-runs only when the frame or
// blur radius changed.
let needsRedraw = false;
let blurDirty = true;
let lastBlurSigma = -1;
let lastDrawTime = 0;

// WebGL state
let gl = null;
let glProgram = null;
let blurProgram = null;
let webglInitialized = false;
let quadBuffer = null;
let bgTexture = null;
let bgTexW = 0;
let bgTexH = 0;
let hasFrame = false;
const blurTargets = { a: null, b: null, w: 0, h: 0 };
const U = {}; // glass program uniform locations
const BU = {}; // blur program uniform locations

// State machine & lifecycle control
let glassState = "Acrylic"; // "Acrylic", "Starting", "LiquidGlass", "Stopping"
let captureGeneration = 0;
let watchdogTimer = null;
let lastFrameTime = 0;
let lastRecentLayoutKey = "";

// Which renderer draws the glass (asked from the backend once at startup):
// "native" — a composition layer under this page, drawn by the backend
//   straight from its own capture (src-tauri/src/native_glass.rs); the page
//   stays transparent and only sends it the glass parameters.
// "webgl"  — captured frames are shipped to the page and drawn in #bg-canvas.
let backend = null;
let backendReady = null;
let nativeParamsBusy = false;
let nativeParamsDirty = false;

// =============================================
// Window Focus/Blur Management & State Machine
// =============================================

function startWatchdog() {
  stopWatchdog();
  watchdogTimer = setInterval(async () => {
    if (
      pumping &&
      (glassState === "LiquidGlass" || glassState === "Starting")
    ) {
      const inactiveTime = Date.now() - lastFrameTime;
      if (inactiveTime > 1500) {
        console.warn(
          `[FromZero] Watchdog: No new frames for ${inactiveTime}ms. Restarting background capture session...`,
        );
        lastFrameTime = Date.now(); // Reset time to avoid multiple triggers
        try {
          const gen = ++captureGeneration;
          await invoke("stop_bg_capture", { restart: true });
          if (gen === captureGeneration && pumping) {
            await invoke("start_bg_capture");
          }
        } catch (e) {
          console.error("[FromZero] Watchdog restart failed:", e);
        }
      }
    }
  }, 1000);
}

function stopWatchdog() {
  if (watchdogTimer) {
    clearInterval(watchdogTimer);
    watchdogTimer = null;
  }
}

// The launcher is ready to type in at once. Selecting the old query replaces
// it with the first key, so this must not come later: by then the first
// letters of the new query are in the box, and they would be replaced.
function focusSearch() {
  if (!searchInput || settingsOverlay?.classList.contains("active")) return;
  searchInput.focus();
  searchInput.select();
}

export async function handleWindowFocus(event) {
  clearTimeout(hideTimer);
  // Without an event this is the start, and the box holds only what has been
  // typed since the window opened.
  if (event) focusSearch();
  if (backendReady) await backendReady;
  if (backend === "native") return startNativeGlass();
  // Guard against redundant re-entry: on startup this is called once early
  // (right after settings load) and again from the window 'focus' event. If a
  // render loop is already pumping and we're not in the dormant Acrylic state,
  // don't tear the state machine back to "Starting" — just keep the live glass
  // running (the capture command is idempotent anyway).
  if (pumping && (glassState === "Starting" || glassState === "LiquidGlass")) {
    lastShowTime = Date.now();
    return;
  }
  const gen = ++captureGeneration;
  lastShowTime = Date.now();
  glassState = "Starting";
  pumping = true;
  lastFrameTime = Date.now();

  const container = launcherContainer;
  if (container) {
    container.classList.add("blurred");
    container.classList.remove("liquid-glass-active");
  }

  try {
    await invoke("start_bg_capture");
    if (gen !== captureGeneration || !pumping) return;
    // Bump the pump token so any previously running render loop (e.g. from a
    // duplicate focus event that never saw a blur) terminates on its next tick,
    // leaving exactly one active loop.
    const myPumpToken = ++pumpToken;
    hasFrame = false;
    renderLoop(myPumpToken);
    startWatchdog();
  } catch (e) {
    console.warn(
      "[FromZero] Live glass capture unavailable, fallback to Acrylic:",
      e,
    );
    if (gen !== captureGeneration) return;
    pumping = false;
    glassState = "Acrylic";
    stopWatchdog();
    if (container) {
      container.classList.add("blurred");
      container.classList.remove("liquid-glass-active");
    }
  }
}

// Native glass: the layer is already on screen (lights only until the first
// capture frame), so showing the window needs no state dance — just make
// sure the rim's capture is running.
async function startNativeGlass() {
  lastShowTime = Date.now();
  glassState = "LiquidGlass";
  try {
    await invoke("start_bg_capture");
  } catch (e) {
    console.warn("[FromZero] Native glass capture unavailable:", e);
  }
}

let hideTimer;

// Left within a blink of being summoned, it may get the focus back at once, or
// have lost it before the page heard of it.
function hideWhenLeft() {
  clearTimeout(hideTimer);
  const timeSinceShow = Date.now() - lastShowTime;
  hideTimer = setTimeout(async () => {
    if (document.hasFocus() || settingsOverlay?.classList.contains("active")) return;
    // Left from inside a PDF, it would get the keyboard again at the next
    // summon, and typing would go nowhere.
    if (document.activeElement instanceof HTMLIFrameElement) searchInput?.focus();
    try {
      await invoke("hide_if_left");
    } catch (e) {
      console.warn("[FromZero] Failed to hide window:", e);
    }
  }, Math.max(120, 300 - timeSinceShow));
}

async function handleWindowBlur() {
  hideWhenLeft();
  if (glassState === "Stopping") return;
  ++captureGeneration;
  glassState = "Stopping";
  pumping = false;
  stopWatchdog();

  const container = launcherContainer;
  if (container && backend !== "native") {
    container.classList.add("blurred");
    container.classList.remove("liquid-glass-active");
  }

  try {
    await invoke("stop_bg_capture");
  } catch (_) {}
}

export function initGlassLifecycle() {
  backendReady = invoke("glass_backend")
    .catch(() => "webgl")
    .then((b) => {
      backend = b;
      if (b === "native") enterNativeMode();
      else initSharedFrameTransport();
    });
  window.addEventListener("focus", handleWindowFocus);
  // Clicking into the PDF preview blurs the page, but the launcher is still in
  // use. The page hears nothing when the PDF then loses the focus to another
  // program; the window does.
  window.addEventListener("blur", () => {
    if (!document.hasFocus()) handleWindowBlur();
  });
  listen("tauri://blur", handleWindowBlur).catch((e) =>
    console.warn("[FromZero] No window blur events:", e),
  );
  lastShowTime = Date.now();
}

function enterNativeMode() {
  // The page stays fully transparent: no canvas, no fallback plate.
  if (bgCanvas) bgCanvas.style.display = "none";
  if (launcherContainer) {
    launcherContainer.classList.remove("blurred");
    launcherContainer.classList.add("liquid-glass-active");
  }
  // The native renderer follows the display's refresh rate; the frame-rate
  // setting only applies to the WebGL fallback.
  const fpsGroup = document.getElementById("slider-glass-fps")?.closest(".settings-group");
  if (fpsGroup) fpsGroup.style.display = "none";
  watchSearchSlab();
  pushNativeParams();
  console.log("[FromZero] Native liquid glass active");
}

// Outside dome mode the native layer draws the search bar as a smaller slab
// of glass lying on the face: it needs the bar's place and corner radius, in
// CSS px of the page (zero width: no slab).
function searchSlab() {
  const bar = document.querySelector(".search-bar");
  if (!bar || glassSettings.bevelMode) return { lens: [0, 0, 0, 0], lensRadius: 0 };
  const r = bar.getBoundingClientRect();
  const radius = parseFloat(getComputedStyle(bar).borderTopLeftRadius) || 0;
  return { lens: [r.left, r.top, r.width, r.height], lensRadius: radius };
}

// Keep the slab on the bar: the bar follows the window size and the layout
// settings, and its margin and height animate for 0.2 s (followed at every
// frame meanwhile).
function watchSearchSlab() {
  const bar = document.querySelector(".search-bar");
  if (!bar) return;
  new ResizeObserver(() => pushNativeParams()).observe(bar);
  window.addEventListener("resize", () => pushNativeParams());
  let moving = 0;
  const follow = () => {
    pushNativeParams();
    if (moving > 0) requestAnimationFrame(follow);
  };
  const isMove = (e) => e.target === bar && /^(margin|height)/.test(e.propertyName);
  bar.addEventListener("transitionrun", (e) => {
    if (isMove(e) && moving++ === 0) requestAnimationFrame(follow);
  });
  const settled = (e) => {
    if (!isMove(e)) return;
    moving = Math.max(0, moving - 1);
    pushNativeParams();
  };
  bar.addEventListener("transitionend", settled);
  bar.addEventListener("transitioncancel", settled);
}

// Send the current look to the native renderer. At most one call in flight;
// slider drags coalesce into the latest values.
function pushNativeParams() {
  if (backend !== "native") return;
  if (nativeParamsBusy) {
    nativeParamsDirty = true;
    return;
  }
  nativeParamsBusy = true;
  const dark = document.documentElement.getAttribute("data-theme") !== "light";
  const slab = searchSlab();
  // The page's own plate under the bar gets lighter where the slab is drawn.
  launcherContainer?.classList.toggle("native-slab", slab.lens[2] > 0);
  invoke("set_native_glass_params", { params: { ...glassSettings, dark, ...slab } })
    .catch((e) => console.warn("[FromZero] Native glass params rejected:", e))
    .finally(() => {
      nativeParamsBusy = false;
      if (nativeParamsDirty) {
        nativeParamsDirty = false;
        pushNativeParams();
      }
    });
}

// Redraw the glass with the current frame (e.g. after a theme change).
export function requestGlassRedraw() {
  needsRedraw = true;
  pushNativeParams();
}

// Update FPS from the settings UI (slider input)
export function setGlassFps(val) {
  glassSettings.glassFps = val;
  activeGlassFps = val;
}

// Helper: Apply visual configurations to DOM/CSS in real time
export function applyVisualSettings(config) {
  const container = launcherContainer;
  if (!container) return;

  activeGlassFps = config.glassFps || 60;
  needsRedraw = true;
  glassSettings.glassBlur = config.glassBlur;
  glassSettings.glassFps = config.glassFps;
  for (const key of Object.keys(DEFAULT_GLASS_SETTINGS)) {
    if (key === "glassBlur" || key === "glassFps") continue;
    glassSettings[key] = config[key] ?? glassSettings[key];
  }
  pushNativeParams();

  container.style.setProperty(
    "--search-height",
    `${glassSettings.searchHeight}px`,
  );
  container.style.setProperty(
    "--search-offset",
    `${glassSettings.searchOffset}px`,
  );
  container.style.setProperty(
    "--results-height",
    `${glassSettings.resultsHeight}px`,
  );
  container.style.setProperty(
    "--corner-radius",
    `${glassSettings.cornerRadius}px`,
  );

  // Re-render the recent apps grid only when layout-affecting values change;
  // every glass slider fires this handler and a full grid rebuild per input
  // event is wasteful.
  const layoutKey = `${glassSettings.searchHeight}|${glassSettings.searchOffset}|${glassSettings.resultsHeight}`;
  if (layoutKey !== lastRecentLayoutKey) {
    lastRecentLayoutKey = layoutKey;
    renderRecentApps();
  }
}

// 300ms debounced invoke to set_capture_fps
export const debouncedSetCaptureFps = (() => {
  let timer = null;
  return (fps) => {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      if (pumping) {
        try {
          await invoke("set_capture_fps", { fps });
        } catch (e) {
          console.error("[FromZero] Failed to set capture FPS:", e);
        }
      }
    }, 300);
  };
})();


// =============================================
// Zero-copy frame transport (WebView2 shared buffer)
// =============================================
const SHARED_KIND = "fromzero-glass-frames";
const SHARED_MAGIC = 0x4c47465a;
const NO_SLOT = 0xffffffff;

function parseSharedMeta(e) {
  const raw = e.additionalData;
  if (!raw) return {};
  if (typeof raw === "string") {
    try {
      return JSON.parse(raw);
    } catch (_) {
      return {};
    }
  }
  return raw;
}

// Called once at startup. The backend posts a new buffer whenever it needs a
// bigger one (e.g. after a DPI change); the previous view is released.
export function initSharedFrameTransport() {
  const wv = window.chrome && window.chrome.webview;
  if (!wv || typeof wv.addEventListener !== "function") return;
  wv.addEventListener("sharedbufferreceived", onSharedBufferReceived);
  // A buffer posted before this listener existed is dropped by WebView2 (the
  // window is shown, and capture pre-warmed, before the page has loaded), so
  // ask for one now that the page is ready to receive it.
  invoke("request_shared_frame_buffer").catch((err) =>
    console.warn("[FromZero] Zero-copy frame transport unavailable:", err),
  );
}

function onSharedBufferReceived(e) {
  const wv = window.chrome.webview;
  const meta = parseSharedMeta(e);
  if (meta.kind !== SHARED_KIND) return;
  let buffer;
  try {
    buffer = e.getBuffer();
  } catch (err) {
    console.warn("[FromZero] Shared frame buffer unreadable:", err);
    return;
  }
  const header = new Uint32Array(buffer, 0, meta.headerBytes / 4);
  if (header[0] !== SHARED_MAGIC) {
    console.warn("[FromZero] Shared frame buffer has unexpected layout");
    return;
  }
  const previous = sharedFrames;
  sharedFrames = {
    buffer,
    header,
    bytes: new Uint8Array(buffer),
    slotBytes: meta.slotBytes,
    headerBytes: meta.headerBytes,
    slots: meta.slots,
  };
  lastSharedCounter = -1;
  if (previous && typeof wv.releaseBuffer === "function") {
    try {
      wv.releaseBuffer(previous.buffer);
    } catch (_) {}
  }
  invoke("ack_shared_frame_buffer", { id: meta.id }).catch((err) =>
    console.warn("[FromZero] Shared frame ack failed:", err),
  );
  console.log("[FromZero] Zero-copy glass frame transport active");
}

// Poll the shared header once per vsync. Returns true when a new frame was
// uploaded to the background texture.
function pollSharedFrame() {
  const h = sharedFrames.header;
  const counter = h[2];
  if (counter === lastSharedCounter) return false;
  lastSharedCounter = counter;
  const slot = h[1];
  if (slot === NO_SLOT || slot >= sharedFrames.slots) {
    // Capture stopped/restarted: the buffer was wiped. Wait for a fresh frame.
    hasFrame = false;
    return false;
  }
  const base = 4 + slot * 4;
  const w = h[base];
  const fh = h[base + 1];
  const len = w * fh * 4;
  if (!w || !fh || len > sharedFrames.slotBytes) return false;
  const offset = sharedFrames.headerBytes + slot * sharedFrames.slotBytes;
  uploadFrame(sharedFrames.bytes.subarray(offset, offset + len), w, fh);
  return true;
}

// Fallback for WebView2 runtimes without shared buffers: pull frames through
// the asynchronous bgframe:// protocol, at most one request in flight.
function pollFallbackFrame(token) {
  if (fallbackInFlight) return;
  fallbackInFlight = true;
  fetch(`http://bgframe.localhost/frame?since=${lastFallbackSeq}`, {
    cache: "no-store",
  })
    .then(async (res) => {
      lastFrameTime = Date.now();
      if (res.status !== 200 || token !== pumpToken || !pumping) return;
      const seq = +res.headers.get("X-Frame-Seq");
      const w = +res.headers.get("X-Frame-Width");
      const h = +res.headers.get("X-Frame-Height");
      const buf = await res.arrayBuffer();
      if (seq === lastFallbackSeq || buf.byteLength !== w * h * 4) return;
      lastFallbackSeq = seq;
      uploadFrame(new Uint8Array(buf), w, h);
      // Draw right away instead of waiting for the next vsync.
      drawGlass();
    })
    .catch((err) => console.error("[FromZero] Frame fetch error:", err))
    .finally(() => {
      fallbackInFlight = false;
    });
}

// =============================================
// Render loop: vsync-driven, draws only when something changed
// =============================================
function renderLoop(token) {
  if (!pumping || token !== pumpToken) return;
  if (!bgCanvas) return;
  if (!webglInitialized && !initWebGL(bgCanvas)) {
    pumping = false;
    return;
  }
  requestAnimationFrame(() => renderLoop(token));

  if (sharedFrames) {
    lastFrameTime = Date.now();
    // The backend already limits capture to glassFps, so every new frame is
    // drawn on the very next vsync.
    if (pollSharedFrame()) {
      needsRedraw = true;
    } else if (!hasFrame) {
      // WGC only delivers a frame when the screen changes. A frame captured
      // before the page acknowledged the buffer went to the fallback slot, so
      // on a still desktop it would never be shown: fetch it from there.
      pollFallbackFrame(token);
    }
  } else {
    pollFallbackFrame(token);
  }

  if (needsRedraw && hasFrame) {
    // Slider-driven redraws are capped to the configured FPS.
    const now = performance.now();
    if (blurDirty || now - lastDrawTime >= 1000 / activeGlassFps - 2) {
      drawGlass();
    }
  }
}

// =============================================
// WebGL setup
// =============================================
function compileShader(gl, source, type) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader);
    const msg =
      "[FromZero] Shader compile error (" +
      (type === gl.VERTEX_SHADER ? "VERTEX" : "FRAGMENT") +
      "):\n" +
      log;
    console.error(msg);
    invoke("debug_log", { msg: msg }).catch(() => {});
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

function linkProgram(vsSource, fsSource) {
  const vs = compileShader(gl, vsSource, gl.VERTEX_SHADER);
  const fs = compileShader(gl, fsSource, gl.FRAGMENT_SHADER);
  if (!vs || !fs) return null;
  const program = gl.createProgram();
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.bindAttribLocation(program, 0, "a_position");
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const msg =
      "[FromZero] WebGL program link error:\n" + gl.getProgramInfoLog(program);
    console.error(msg);
    invoke("debug_log", { msg: msg }).catch(() => {});
    return null;
  }
  return program;
}

const VS_SOURCE = `#version 300 es
  layout(location = 0) in vec2 a_position;
  out vec2 v_uv;
  void main() {
    // v_uv: (0,0) = top-left, matching the row order of captured frames.
    v_uv = vec2(a_position.x * 0.5 + 0.5, 0.5 - a_position.y * 0.5);
    gl_Position = vec4(a_position, 0.0, 1.0);
  }`;

// Separable Gaussian. The loop only runs over the needed taps, and two taps
// are merged into one bilinear fetch, so a sigma of ~4px costs ~6 fetches.
const BLUR_FS = `#version 300 es
  precision highp float;
  in vec2 v_uv;
  out vec4 fragColor;
  uniform sampler2D u_src;
  uniform vec2 u_dir;     // one texel along the blur axis
  uniform float u_sigma;
  uniform int u_radius;
  void main() {
    float k = -0.5 / (u_sigma * u_sigma);
    vec3 acc = texture(u_src, v_uv).rgb;
    float wsum = 1.0;
    for (int i = 1; i <= u_radius; i += 2) {
      float w0 = exp(k * float(i * i));
      float w1 = exp(k * float((i + 1) * (i + 1)));
      float w = w0 + w1;
      float o = float(i) + w1 / w;
      acc += (texture(u_src, v_uv + u_dir * o).rgb +
              texture(u_src, v_uv - u_dir * o).rgb) * w;
      wsum += 2.0 * w;
    }
    fragColor = vec4(acc / wsum, 1.0);
  }`;

// Liquid glass. All geometry is in physical canvas pixels, y pointing down.
//
// Shape:   rounded rectangle with superellipse (squircle) corners.
// Bezel:   a band of width u_bezel along the rim whose surface follows a
//          convex quarter-circle profile; the centre is
//          flat, so content behind the middle stays undistorted like real
//          glass and only the rim bends light.
// Optics:  Snell refraction through that surface (IOR 1.5), per-channel IOR
//          for dispersion, Fresnel reflection of a soft environment, a
//          directional rim light and Blinn-Phong glints.
const GLASS_FS = `#version 300 es
  precision highp float;
  in vec2 v_uv;
  out vec4 fragColor;

  uniform sampler2D u_bgTex;
  uniform sampler2D u_blurTex;
  uniform vec2 u_resolution;
  uniform vec2 u_center;
  uniform vec2 u_size;
  uniform float u_radius;
  uniform float u_squircle;
  uniform float u_bezel;
  uniform float u_px;          // physical pixels per CSS pixel
  uniform float u_refract;
  uniform float u_chroma;
  uniform float u_edgeHL;
  uniform float u_spec;
  uniform float u_fresnel;
  uniform float u_distort;
  uniform float u_alpha;
  uniform float u_sat;
  uniform float u_brightness;
  uniform float u_tintStrength;
  uniform float u_bevelMode;
  uniform float u_dark;
  uniform float u_shadowAlpha;
  uniform float u_shadowSpread;
  uniform float u_shadowOffY;

  const float IOR = 1.5;

  // Rounded rectangle whose corners are superellipses of exponent n
  // (n = 2: circular corners; larger: flatter, more continuous "squircle").
  float sdSquircleRect(vec2 p, vec2 b, float r, float n) {
    vec2 q = abs(p) - b + vec2(r);
    vec2 m = max(q, vec2(0.0)) / max(r, 1e-3);
    float corner = pow(pow(m.x, n) + pow(m.y, n), 1.0 / n) * r;
    return min(max(q.x, q.y), 0.0) + corner - r;
  }

  float shapeSDF(vec2 px) {
    vec2 halfSize = u_size * 0.5;
    float r = min(u_radius, min(halfSize.x, halfSize.y));
    return sdSquircleRect(px - u_center, halfSize, r, max(u_squircle, 2.0));
  }

  float hash(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
  }

  float valueNoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x),
               mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
  }

  vec3 sampleBg(vec2 px) {
    vec2 uv = clamp(px / u_resolution, vec2(0.0), vec2(1.0));
    return texture(u_blurTex, uv).rgb;
  }

  // Lateral displacement (px) of the ray that leaves the glass at this
  // point, for a given index of refraction. N is the surface normal.
  vec2 refractOffset(vec3 N, float ior, float depth) {
    vec3 T = refract(vec3(0.0, 0.0, -1.0), N, 1.0 / ior);
    return T.xy / max(-T.z, 0.25) * depth;
  }

  void main() {
    vec2 px = v_uv * u_resolution;
    float sdf = shapeSDF(px);
    float aa = 0.75 * u_px;

    // ------ Outside the panel: optional drop shadow ------
    if (sdf > aa) {
      float s = shapeSDF(px - vec2(0.0, u_shadowOffY));
      float spread = max(u_shadowSpread, 1.0);
      float shadow = exp(-max(s, 0.0) * max(s, 0.0) / (spread * spread)) * 0.6 * u_shadowAlpha;
      fragColor = vec4(0.0, 0.0, 0.0, shadow);
      return;
    }

    float mask = clamp(0.5 - sdf / aa, 0.0, 1.0);
    float d = max(-sdf, 0.0);                 // distance to the rim, inward

    // Outward 2D normal of the rim (SDF gradient).
    float e = 1.0;
    vec2 grad = vec2(shapeSDF(px + vec2(e, 0.0)) - shapeSDF(px - vec2(e, 0.0)),
                     shapeSDF(px + vec2(0.0, e)) - shapeSDF(px - vec2(0.0, e)));
    vec2 n2 = grad / max(length(grad), 1e-4);

    // ------ Surface profile -> 3D normal ------
    vec2 halfSize = u_size * 0.5;
    float W;          // width of the curved band
    float slope;      // dh/dd (height change per inward pixel)
    float t;
    if (u_bevelMode < 0.5) {
      // Convex bezel: a quarter-circle profile h(t) = sqrt(1 - (1-t)^2)
      // spreads the bending over the whole band (steepest at the rim, flat
      // where it meets the face), so the lensing reads clearly without
      // touching the content in the middle.
      W = max(u_bezel, 2.0);
      t = clamp(d / W, 0.0, 1.0);
      float u = 1.0 - t;
      slope = min(u / sqrt(max(1.0 - u * u, 1e-4)) * 0.6, 4.0);
    } else {
      // Dome: one big plano-convex lens magnifying the whole panel.
      W = min(halfSize.x, halfSize.y);
      t = clamp(d / W, 0.0, 1.0);
      float u = 1.0 - t;
      slope = min(u / sqrt(max(1.0 - u * u, 1e-4)) * 0.35, 4.0);
    }
    vec3 N = normalize(vec3(n2 * slope, 1.0));

    // ------ Refraction + dispersion ------
    float depth = W * u_refract * 1.6;
    vec2 off = refractOffset(N, IOR, depth);
    // Micro surface waviness (soft value noise, not per-pixel sparkle).
    if (u_distort > 0.0) {
      vec2 np = px / (6.0 * u_px);
      off += (vec2(valueNoise(np), valueNoise(np + 17.3)) - 0.5) * u_distort * 120.0 * u_px;
    }
    vec3 col;
    if (u_chroma > 0.001) {
      float dI = u_chroma * 0.25;
      vec2 offR = refractOffset(N, IOR * (1.0 - dI), depth);
      vec2 offB = refractOffset(N, IOR * (1.0 + dI), depth);
      vec2 noise = off - refractOffset(N, IOR, depth);
      col = vec3(sampleBg(px + offR + noise).r,
                 sampleBg(px + off).g,
                 sampleBg(px + offB + noise).b);
    } else {
      col = sampleBg(px + off);
    }

    // ------ Body tone ------
    float lum = dot(col, vec3(0.2126, 0.7152, 0.0722));
    col = mix(vec3(lum), col, 1.0 + u_sat);
    col *= 1.0 + u_brightness;
    col = mix(col, col * vec3(0.90, 0.95, 1.06) + vec3(0.0, 0.006, 0.02), u_tintStrength);

    // ------ Lighting ------
    // Key light from the upper left (y is down, so -y is up).
    vec2 L2 = normalize(vec2(-0.55, -0.85));
    float facing = dot(n2, L2);
    float bezelMask = 1.0 - smoothstep(0.0, 1.0, t);

    // Fresnel: grazing parts of the bezel reflect a soft sky/ground gradient.
    float cosT = clamp(N.z, 0.0, 1.0);
    float F = 0.04 + 0.96 * pow(1.0 - cosT, 5.0);
    vec3 R = reflect(vec3(0.0, 0.0, -1.0), N);
    float sky = clamp(0.5 - R.y * 0.8, 0.0, 1.0);
    vec3 env = mix(vec3(0.10, 0.11, 0.13), vec3(0.95, 0.97, 1.0), sky);
    col = mix(col, env, clamp(F * u_fresnel * 0.9, 0.0, 0.85));

    // Rim light: a crisp ~1.5px line on the lit edge, a fainter one on the
    // opposite edge (light bouncing inside the slab), plus a soft glow band.
    float line = exp(-d / (1.1 * u_px));
    float glow = exp(-d / (7.0 * u_px));
    float lit = pow(max(facing, 0.0), 2.0);
    float back = pow(max(-facing, 0.0), 2.0) * 0.55;
    float rim = line * (0.18 + 0.82 * lit + back) + glow * (0.35 * lit + 0.15 * back);
    col += vec3(rim) * u_edgeHL * 1.1;

    // Thickness: the side facing away from the light reads slightly darker.
    col *= 1.0 - 0.10 * bezelMask * max(-facing, 0.0) * u_edgeHL;

    // Specular glints on the curved bezel (key + soft fill light).
    vec3 V = vec3(0.0, 0.0, 1.0);
    vec3 L1 = normalize(vec3(-0.45, -0.70, 0.55));
    vec3 L3 = normalize(vec3(0.50, 0.65, 0.60));
    float s1 = pow(max(dot(N, normalize(L1 + V)), 0.0), 70.0);
    float s2 = pow(max(dot(N, normalize(L3 + V)), 0.0), 40.0) * 0.35;
    col += vec3(s1 + s2) * u_spec * bezelMask;

    // Gentle top-down sheen across the flat face.
    float yN = clamp((px.y - (u_center.y - halfSize.y)) / u_size.y, 0.0, 1.0);
    col += vec3(1.0) * u_spec * 0.045 * (1.0 - yN) * (1.0 - yN) * mix(1.0, 0.6, u_dark);

    col = clamp(col, 0.0, 1.0);

    // u_alpha blends refracted glass with the plain background behind it.
    vec3 plain = texture(u_bgTex, clamp(v_uv, vec2(0.0), vec2(1.0))).rgb;
    fragColor = vec4(mix(plain, col, u_alpha), mask);
  }`;

function initWebGL(canvas) {
  try {
    gl = canvas.getContext("webgl2", {
      alpha: true,
      depth: false,
      stencil: false,
      antialias: false, // full-screen quad: AA is done analytically in the shader
      preserveDrawingBuffer: false,
      premultipliedAlpha: false,
      powerPreference: "high-performance",
    });
    if (!gl) {
      const msg = "[FromZero] WebGL2 context not supported";
      console.warn(msg);
      invoke("debug_log", { msg: msg }).catch(() => {});
      return false;
    }

    glProgram = linkProgram(VS_SOURCE, GLASS_FS);
    blurProgram = linkProgram(VS_SOURCE, BLUR_FS);
    if (!glProgram) return false;

    for (const name of [
      "u_bgTex", "u_blurTex", "u_resolution", "u_center", "u_size",
      "u_radius", "u_squircle", "u_bezel", "u_px", "u_refract", "u_chroma",
      "u_edgeHL", "u_spec", "u_fresnel", "u_distort", "u_alpha", "u_sat",
      "u_brightness", "u_tintStrength", "u_bevelMode", "u_dark",
      "u_shadowAlpha", "u_shadowSpread", "u_shadowOffY",
    ]) {
      U[name] = gl.getUniformLocation(glProgram, name);
    }
    if (blurProgram) {
      for (const name of ["u_src", "u_dir", "u_sigma", "u_radius"]) {
        BU[name] = gl.getUniformLocation(blurProgram, name);
      }
    }

    quadBuffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, quadBuffer);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]),
      gl.STATIC_DRAW,
    );
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    bgTexture = createTexture();
    bgTexW = 0;
    bgTexH = 0;
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);

    canvas.style.filter = "none";
    webglInitialized = true;
    const msg = "[FromZero] WebGL2 liquid glass initialized";
    console.log(msg);
    invoke("debug_log", { msg: msg }).catch(() => {});
    return true;
  } catch (e) {
    const msg = "[FromZero] Failed to init WebGL2 context: " + e;
    console.error(msg);
    invoke("debug_log", { msg: msg }).catch(() => {});
    webglInitialized = false;
    return false;
  }
}

function createTexture() {
  const t = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, t);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  return t;
}

// Render targets for the separable blur. Cheap no-op when the size is
// unchanged.
function ensureBlurTargets(w, h) {
  if (blurTargets.a && blurTargets.w === w && blurTargets.h === h) return;
  for (const key of ["a", "b"]) {
    const old = blurTargets[key];
    if (old) {
      gl.deleteTexture(old.tex);
      gl.deleteFramebuffer(old.fbo);
    }
    const tex = createTexture();
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    const fbo = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    blurTargets[key] = { tex, fbo };
  }
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  blurTargets.w = w;
  blurTargets.h = h;
}

function uploadFrame(pixels, w, h) {
  if (!gl) return;
  if (bgCanvas.width !== w || bgCanvas.height !== h) {
    bgCanvas.width = w;
    bgCanvas.height = h;
  }
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, bgTexture);
  if (bgTexW === w && bgTexH === h) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
  } else {
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    bgTexW = w;
    bgTexH = h;
  }
  hasFrame = true;
  blurDirty = true;
  needsRedraw = true;
}

function runBlur() {
  const sigma = glassSettings.glassBlur * 0.18;
  if (!blurProgram || sigma < 0.35) {
    lastBlurSigma = sigma;
    return bgTexture;
  }
  const w = bgTexW;
  const h = bgTexH;
  ensureBlurTargets(w, h);
  const radius = Math.min(48, Math.ceil(sigma * 3.0));

  gl.useProgram(blurProgram);
  gl.uniform1f(BU.u_sigma, sigma);
  gl.uniform1i(BU.u_radius, radius);
  gl.uniform1i(BU.u_src, 0);
  gl.viewport(0, 0, w, h);
  gl.activeTexture(gl.TEXTURE0);

  gl.bindFramebuffer(gl.FRAMEBUFFER, blurTargets.a.fbo);
  gl.bindTexture(gl.TEXTURE_2D, bgTexture);
  gl.uniform2f(BU.u_dir, 1.0 / w, 0.0);
  gl.drawArrays(gl.TRIANGLES, 0, 6);

  gl.bindFramebuffer(gl.FRAMEBUFFER, blurTargets.b.fbo);
  gl.bindTexture(gl.TEXTURE_2D, blurTargets.a.tex);
  gl.uniform2f(BU.u_dir, 0.0, 1.0 / h);
  gl.drawArrays(gl.TRIANGLES, 0, 6);

  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  lastBlurSigma = sigma;
  return blurTargets.b.tex;
}

let blurResult = null;

function drawGlass() {
  if (!gl || !hasFrame) return;
  const w = bgTexW;
  const h = bgTexH;

  const sigma = glassSettings.glassBlur * 0.18;
  if (blurDirty || sigma !== lastBlurSigma || !blurResult) {
    blurResult = runBlur();
    blurDirty = false;
  }

  gl.viewport(0, 0, w, h);
  gl.useProgram(glProgram);
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, bgTexture);
  gl.uniform1i(U.u_bgTex, 0);
  gl.activeTexture(gl.TEXTURE1);
  gl.bindTexture(gl.TEXTURE_2D, blurResult);
  gl.uniform1i(U.u_blurTex, 1);

  // The capture covers the window plus 40 CSS px on each side (720x530 CSS
  // px for the 640x450 window), so canvas pixels / 720 = device pixel ratio.
  const scale = w / 720.0;
  const isDark = document.documentElement.getAttribute("data-theme") !== "light";
  gl.uniform2f(U.u_resolution, w, h);
  gl.uniform2f(U.u_center, 360.0 * scale, 265.0 * scale);
  gl.uniform2f(U.u_size, 640.0 * scale, 450.0 * scale);
  gl.uniform1f(U.u_radius, glassSettings.cornerRadius * scale);
  gl.uniform1f(U.u_squircle, glassSettings.squircleN);
  gl.uniform1f(U.u_bezel, glassSettings.zRadius * scale);
  gl.uniform1f(U.u_px, scale);
  gl.uniform1f(U.u_refract, glassSettings.strength / 40.0);
  gl.uniform1f(U.u_chroma, glassSettings.chroma);
  gl.uniform1f(U.u_edgeHL, glassSettings.edgeHl);
  gl.uniform1f(U.u_spec, glassSettings.specular);
  gl.uniform1f(U.u_fresnel, glassSettings.fresnel);
  gl.uniform1f(U.u_distort, glassSettings.distortion);
  gl.uniform1f(U.u_alpha, glassSettings.opacity);
  gl.uniform1f(U.u_sat, glassSettings.saturation);
  gl.uniform1f(U.u_brightness, glassSettings.brightness);
  gl.uniform1f(U.u_tintStrength, glassSettings.tintStrength);
  gl.uniform1f(U.u_bevelMode, glassSettings.bevelMode ? 1.0 : 0.0);
  gl.uniform1f(U.u_dark, isDark ? 1.0 : 0.0);
  gl.uniform1f(U.u_shadowAlpha, glassSettings.shadowOpacity);
  gl.uniform1f(U.u_shadowSpread, glassSettings.shadowSpread * scale);
  gl.uniform1f(U.u_shadowOffY, 8.0 * scale);

  gl.drawArrays(gl.TRIANGLES, 0, 6);
  needsRedraw = false;
  lastDrawTime = performance.now();

  if (glassState === "Starting") {
    glassState = "LiquidGlass";
    if (launcherContainer) {
      launcherContainer.classList.remove("blurred");
      launcherContainer.classList.add("liquid-glass-active");
    }
  }
}

// Development aid: render a static RGBA frame (used by the browser preview
// harness; harmless in the app).
export function renderStaticFrame(pixels, w, h) {
  if (!bgCanvas) return false;
  if (!webglInitialized && !initWebGL(bgCanvas)) return false;
  uploadFrame(pixels, w, h);
  drawGlass();
  return true;
}
