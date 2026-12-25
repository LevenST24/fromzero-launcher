//! Native liquid glass (Windows).
//!
//! The page inside the WebView cannot see what is behind its own window, so
//! the WebGL glass has to be fed screen captures through the CPU (staging
//! readback, shared memory, texture upload, Chromium's compositor). That puts
//! it several frames behind the desktop. This module draws the glass natively
//! instead:
//!
//! * A DirectComposition visual is attached to the launcher window *below*
//!   the WebView2 child window and shows a premultiplied-alpha surface.
//! * The flat face of the glass is left transparent. DWM composes the real
//!   desktop through it in the same frame, so it has no latency at all; the
//!   shader only lays a flat tint and light over it, like a sheet of glass on
//!   a screen. (The tint follows the average brightness behind the window, so
//!   the launcher's text stays readable over white pages.)
//! * Only the curved rim, where real glass bends light, needs the pixels
//!   behind the window. They come from Windows.Graphics.Capture on our own
//!   D3D11 device; each new frame is drawn by the GPU straight from the
//!   capture texture and committed immediately, so the rim trails the desktop
//!   by one refresh (measured: 4.25 ms on a 240 Hz panel, p95 4.5 ms). On
//!   Windows 10, which would show a yellow frame around the screen meanwhile,
//!   they come from Desktop Duplication (desktop.rs).
//! * Frames identical to the one on screen (the capture re-delivers the
//!   desktop after each update of our own layer) are detected on the GPU and
//!   skipped, so a still screen costs no drawing at all. While the GPU is
//!   busy with other work, the thread sleeps until the answer is there.
//!
//! The launcher window (including this visual) is excluded from capture, so
//! the glass never sees itself. A DirectComposition surface is used rather
//! than a swap chain: there is no Present call, so FPS overlays that hook
//! Present (RivaTuner/Afterburner) do not paint themselves onto the launcher.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::Deserialize;
use windows::core::{Interface, PCSTR, PCWSTR};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureDirtyRegionMode,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, LUID, POINT, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11Device4, ID3D11Device5,
    ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11PixelShader,
    ID3D11Query, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader, D3D11_ASYNC_GETDATA_DONOTFLUSH,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_FENCE_FLAG_NONE, D3D11_FILTER_ANISOTROPIC, D3D11_QUERY_DESC, D3D11_QUERY_OCCLUSION,
    D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionDevice,
    IDCompositionSurface, IDCompositionTarget, IDCompositionVisual2,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32_FLOAT,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromWindow, DEVMODEW,
    ENUM_CURRENT_SETTINGS, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

mod desktop;

/// Told by what its screen capture lacks (`desktop`).
pub fn is_windows_10() -> bool {
    !desktop::frame_can_be_hidden()
}

/// Captured pixels kept around the window: the rim's refraction and its light
/// (a blur on mip 4) reach a little outside it, and the motion search looks
/// up to 64 px past the edge for where the content came from.
const MARGIN: i32 = 96;
const CAPTURE_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const POOL_BUFFERS: i32 = 2;

/// Rim optics (`rimShift` in the shader). The glass lies on the desktop
/// (no air gap), like a real sheet of glass laid on a screen; it is one rim
/// width thick at the default strength (strength scales the thickness), and
/// its edge rounds off as a superellipse of exponent 3: flat face and rim
/// meet without a kink, and up to this thickness the refracted image never
/// folds over (no mirrored copies at the edge).
const RIM_THICKNESS: f32 = 1.0;
const RIM_GAP: f32 = 0.0;
const RIM_PROFILE: f32 = 3.0;

/// Body tone (the readability layer over the clear face), in the 0..1
/// values of the desktop picture. The whole face gets one even tone, as a
/// tinted glass would: the dark theme dims what is behind until its bright
/// parts are no brighter than TONE_DARK, so white text keeps its contrast;
/// the light theme lifts it until its dark parts are at least TONE_LIGHT.
/// The bright (dark) level is a power mean of exponent TONE_POW of the
/// brightness (darkness) of blocks of 2^TONE_MIP px behind the panel: a
/// large bright region counts almost fully, a few small specks barely do.
const TONE_DARK: f32 = 0.45;
const TONE_LIGHT: f32 = 0.55;
const TONE_POW: f32 = 8.0;
const TONE_MIP: f32 = 6.0;

// =============================================
// Parameters (sent by the settings UI)
// =============================================

/// Glass look, mirroring the frontend's `glassSettings` (camelCase keys) plus
/// the theme. Unknown keys (layout, FPS) are ignored.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GlassParams {
    pub glass_blur: f32,
    pub strength: f32,
    pub chroma: f32,
    pub squircle_n: f32,
    pub edge_hl: f32,
    pub specular: f32,
    pub fresnel: f32,
    pub corner_radius: f32,
    pub z_radius: f32,
    pub opacity: f32,
    pub distortion: f32,
    pub saturation: f32,
    pub brightness: f32,
    pub tint_strength: f32,
    pub bevel_mode: bool,
    pub dark: bool,
    /// The search bar (left, top, width, height in CSS px of the page; zero
    /// width: none) and its corner radius: drawn as a smaller slab of glass
    /// lying on the face (`gLens` in the shader).
    pub lens: [f32; 4],
    pub lens_radius: f32,
}

impl GlassParams {
    pub fn from_settings(g: &crate::settings::GlassSettings, theme: &str) -> Self {
        Self {
            glass_blur: g.glass_blur as f32,
            strength: g.strength as f32,
            chroma: g.chroma as f32,
            squircle_n: g.squircle_n as f32,
            edge_hl: g.edge_hl as f32,
            specular: g.specular as f32,
            fresnel: g.fresnel as f32,
            corner_radius: g.corner_radius as f32,
            z_radius: g.z_radius as f32,
            opacity: g.opacity as f32,
            distortion: g.distortion as f32,
            saturation: g.saturation as f32,
            brightness: g.brightness as f32,
            tint_strength: g.tint_strength as f32,
            bevel_mode: g.bevel_mode,
            dark: theme != "light",
            lens: [0.0; 4],
            lens_radius: 0.0,
        }
    }
}

impl Default for GlassParams {
    fn default() -> Self {
        Self::from_settings(&crate::settings::GlassSettings::default(), "dark")
    }
}

/// Shader constants; layout must match `cbuffer Glass` (16-byte rows).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    res: [f32; 2],
    src_origin: [f32; 2],
    src_size: [f32; 2],
    center: [f32; 2],
    size: [f32; 2],
    radius: f32,
    squircle: f32,
    bezel: f32,
    px: f32,
    refract: f32,
    chroma: f32,
    edge_hl: f32,
    spec: f32,
    fresnel: f32,
    distort: f32,
    sat: f32,
    bright: f32,
    tint: f32,
    bevel: f32,
    dark: f32,
    has_frame: f32,
    blur: f32,
    opacity: f32,
    _pad0: [f32; 3],
    top_mip: f32,
    target_off: [f32; 2],
    adapt: f32,
    sweep: f32,
    thick_r: f32,
    gap_r: f32,
    prof_p: f32,
    _pad2: f32,
    tone_dark: f32,
    tone_light: f32,
    tone_pow: f32,
    tone_mip: f32,
    predict: f32,
    _pad4: [f32; 3],
    lens: [f32; 4],
    lens_r: f32,
    lens_w: f32,
    _pad5: [f32; 2],
}

// =============================================
// HLSL
// =============================================

/// Counts the pixels in which two copies of the backdrop differ (each one
/// that differs survives the discard and is counted by an occlusion query).
const COMPARE_SHADER: &str = r#"
Texture2D<float4> gA : register(t0);
Texture2D<float4> gB : register(t1);
float4 PSCompare(float4 pos : SV_Position) : SV_Target
{
    int3 p = int3(int2(pos.xy), 0);
    float3 d = abs(gA.Load(p).rgb - gB.Load(p).rgb);
    if (max(d.r, max(d.g, d.b)) < 0.5 / 255.0)
        discard;
    return float4(1.0, 1.0, 1.0, 1.0);
}
"#;

/// Motion of what is behind, for the rim's prediction. Between the last two
/// frames (gSrc and gPrev) and over the samples that changed: a coarse search
/// in 8 px steps (mip 3, up to 64 px each way of the shift found for the frame
/// before, so a fast scroll stays inside it) and a fine one in 1 px steps
/// (full resolution) around the best coarse match. Each search scores every
/// candidate shift on several bands of rows at once (the part passes, for the
/// GPU's sake) and then adds the bands up (the sum passes). The pick pass
/// turns the scores into a shift and a confidence; the gate pass marks, per
/// 32 px block, whether the content there moved with that shift.
const MOTION_SHADER: &str = r#"
Texture2D<float4> gSrc : register(t0);
Texture2D<float4> gPrev : register(t1);
Texture2D<float4> gPart : register(t2);    // band scores, one band per row of tiles
Texture2D<float4> gCoarse : register(t3);  // x = mean difference, y = samples
Texture2D<float4> gFine : register(t4);
Texture2D<float4> gMotion : register(t5);  // xy = shift (px), z = confidence
Texture2D<float4> gLast : register(t6);    // the same for the frame before (zero if none)
SamplerState gSamp : register(s0);

cbuffer Glass : register(b0)
{
    float2 gRes;
    float2 gSrcOrigin;
    float2 gSrcSize;
};

static const int COARSE_R = 8;
static const int FINE_R = 6;
static const int BANDS = 8;
static const float CHANGED = 2.0 / 255.0;
static const float MIN_SAMPLES = 32.0;

float luma(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

// Sum of |src(x) - prev(x - c)| and the number of samples, over one band of
// the panel on mip `mip` (every `step` texels), counting only the samples
// where the content changed.
float2 bandScore(int2 c, int mip, int step, int band)
{
    uint w, h, levels;
    gSrc.GetDimensions(0, w, h, levels);
    int2 dim = int2(max(w >> mip, 1u), max(h >> mip, 1u));
    float scale = 1.0 / (float)(1 << mip);
    int2 lo = clamp((int2)floor(gSrcOrigin * scale), int2(0, 0), dim - 1);
    int2 hi = clamp((int2)ceil((gSrcOrigin + gRes) * scale), lo + 1, dim);
    int rows = (hi.y - lo.y + step - 1) / step;
    int r0 = rows * band / BANDS;
    int r1 = rows * (band + 1) / BANDS;
    float s = 0.0;
    float n = 0.0;
    [loop] for (int r = r0; r < r1; r++)
    {
        int y = lo.y + r * step;
        [loop] for (int x = lo.x; x < hi.x; x += step)
        {
            float a = luma(gSrc.Load(int3(x, y, mip)).rgb);
            if (abs(a - luma(gPrev.Load(int3(x, y, mip)).rgb)) < CHANGED)
                continue;
            int2 q = int2(x, y) - c;
            if (q.x < 0 || q.y < 0 || q.x >= dim.x || q.y >= dim.y)
                continue;
            s += abs(a - luma(gPrev.Load(int3(q, mip)).rgb));
            n += 1.0;
        }
    }
    return float2(s, n);
}

// Centre of the coarse search (mip-3 texels): where the content went the frame
// before, if that was clear.
int2 centre()
{
    float4 m = gLast.Load(int3(0, 0, 0));
    return m.z >= 0.5 ? int2(round(m.xy / 8.0)) : int2(0, 0);
}

float4 sumBands(int2 p, int side)
{
    float2 t = 0.0;
    [loop] for (int b = 0; b < BANDS; b++)
        t += gPart.Load(int3(p.x, p.y + b * side, 0)).xy;
    return float4(t.y >= MIN_SAMPLES ? t.x / t.y : 1e3, t.y, 0.0, 0.0);
}

// Best candidate of a score grid; ties go to the smaller shift, since flat
// content matches anywhere.
int2 best(Texture2D<float4> scores, int r, out float score)
{
    float b = 1e9;
    int2 at = int2(0, 0);
    score = 1e3;
    [loop] for (int y = 0; y <= 2 * r; y++)
    {
        [loop] for (int x = 0; x <= 2 * r; x++)
        {
            int2 c = int2(x, y) - r;
            float v = scores.Load(int3(x, y, 0)).x;
            float k = v + 1e-5 * (float)dot(c, c);
            if (k < b)
            {
                b = k;
                at = c;
                score = v;
            }
        }
    }
    return at;
}

float4 PSCoarsePart(float4 pos : SV_Position) : SV_Target
{
    int2 p = int2(pos.xy);
    int side = 2 * COARSE_R + 1;
    int2 c = centre() + int2(p.x, p.y % side) - COARSE_R;
    return float4(bandScore(c, 3, 3, p.y / side), 0.0, 0.0);
}

float4 PSCoarseSum(float4 pos : SV_Position) : SV_Target
{
    return sumBands(int2(pos.xy), 2 * COARSE_R + 1);
}

// One more column scores standing still (in the first row of each band), for
// the confidence.
float4 PSFinePart(float4 pos : SV_Position) : SV_Target
{
    int2 p = int2(pos.xy);
    int side = 2 * FINE_R + 1;
    if (p.x == side)
        return p.y % side == 0 ? float4(bandScore(int2(0, 0), 0, 24, p.y / side), 0.0, 0.0) : 0.0;
    float s;
    int2 c = (centre() + best(gCoarse, COARSE_R, s)) * 8 + int2(p.x, p.y % side) - FINE_R;
    return float4(bandScore(c, 0, 24, p.y / side), 0.0, 0.0);
}

float4 PSFineSum(float4 pos : SV_Position) : SV_Target
{
    return sumBands(int2(pos.xy), 2 * FINE_R + 1);
}

float4 PSPick(float4 pos : SV_Position) : SV_Target
{
    float coarse;
    int2 bc = best(gCoarse, COARSE_R, coarse);
    float fine;
    int2 bf = best(gFine, FINE_R, fine);
    int2 cf = (centre() + bc) * 8 + bf;   // px
    if (fine >= 1e3 || (cf.x == 0 && cf.y == 0))
        return float4(0.0, 0.0, 0.0, 1.0);
    // Confidence: the shift must explain the change much better than
    // standing still.
    float ratio = fine / max(gFine.Load(int3(2 * FINE_R + 1, 0, 0)).x, 1e-4);
    // Whole pixels: pages scroll and windows move by whole pixels, and a
    // fraction would only blur the rim.
    return float4(float2(cf), saturate((0.8 - ratio) * 4.0), 1.0);
}

// One texel per 32 px block of the source: x = gate * weight, y = weight.
// gate: the content there moved with the shift found (1) or not (0);
// weight: how much a shift would show there. Flat blocks weigh nothing, so
// the glass takes the gate of their neighbours.
float4 PSGate(float4 pos : SV_Position) : SV_Target
{
    float2 mv = gMotion.Load(int3(0, 0, 0)).xy;
    uint w, h, levels;
    gSrc.GetDimensions(0, w, h, levels);
    int2 dim = int2(max(w >> 2, 1u), max(h >> 2, 1u));
    int2 cell = int2(pos.xy) * 8;   // 8 texels of mip 2 = 32 px
    float e0 = 0.0;
    float e1 = 0.0;
    float n = 0.0;
    [unroll] for (int y = 1; y < 8; y += 2)
    {
        [unroll] for (int x = 1; x < 8; x += 2)
        {
            int2 t = cell + int2(x, y);
            if (t.x < dim.x && t.y < dim.y)
            {
                float a = luma(gSrc.Load(int3(t, 2)).rgb);
                e0 += abs(a - luma(gPrev.Load(int3(t, 2)).rgb));
                float2 uv = (float2(t) + 0.5 - mv * 0.25) / float2(dim);
                e1 += abs(a - luma(gPrev.SampleLevel(gSamp, uv, 2.0).rgb));
                n += 1.0;
            }
        }
    }
    float wgt = (e0 + e1) / max(n, 1.0);
    float gate = saturate((e0 - e1) / max(e0 + e1, 1e-4) * 3.0);
    return float4(gate * wgt, wgt, 0.0, 1.0);
}
"#;
const SHADER: &str = r#"
Texture2D<float4> gSrc : register(t0);
// 1x1, from PSTone: x = bright level, y = dark level of what is behind;
// z, w = its mean colour's red and blue less its luma, v from -1 to 1 as
// (128 + 127 v) / 255: 8 bits hold a grey's 0 exactly, so it gets no tint.
Texture2D<float4> gTone : register(t1);
// Motion of what is behind (MOTION_SHADER): the shift between the last two
// frames with its confidence, and per 32 px block whether the content there
// moved with it.
Texture2D<float4> gMotion : register(t2);
Texture2D<float4> gGate : register(t3);
// gTone as last measured before the capture stopped (or no levels yet).
Texture2D<float4> gTonePrev : register(t4);
SamplerState gSamp : register(s0);

cbuffer Glass : register(b0)
{
    float2 gRes;
    float2 gSrcOrigin;   // client (0,0) in source-texture pixels
    float2 gSrcSize;
    float2 gCenter;      // panel centre (client px)
    float2 gSize;        // panel size
    float gRadius;
    float gSquircle;
    float gBezel;        // width of the curved rim
    float gPx;           // physical px per CSS px
    float gRefract;
    float gChroma;
    float gEdgeHL;
    float gSpec;
    float gFresnel;
    float gDistort;
    float gSat;
    float gBright;
    float gTint;
    float gBevel;
    float gDark;
    float gHasFrame;     // 0 without captured pixels; fades in to 1 once they come
    float gBlur;         // px
    float gOpacity;
    float3 gPad0;
    float gTopMip;       // mip level of the source copy that is 1x1 (its average)
    float2 gTargetOff;   // where this update lands inside the surface texture
    float gAdapt;        // 0..1: dim/lift the body tone to keep the UI readable
    float gSweep;        // over 0: how far the light has passed over the panel (to 1)
    float gThickR;       // glass thickness at the face, in rim widths (times strength)
    float gGapR;         // air gap under the glass, in rim widths
    float gProfP;        // rim cross-section: superellipse exponent
    float gPad2;
    float gToneDark;     // dark theme: dim what is behind down to this at most
    float gToneLight;    // light theme: lift it up to this at least
    float gTonePow;      // power-mean exponent of the bright and dark levels
    float gToneMip;      // mip level (block size) the levels are measured on
    float gPredict;      // 1: draw the rim where the moving content will be
    float3 gPad4;
    float4 gLens;        // search bar slab: left, top, width, height (px); width 0: none
    float gLensR;        // its corner radius (px)
    float gLensW;        // width of its curved rim (px)
    float2 gPad5;
};

struct VSOut { float4 pos : SV_Position; };

VSOut VSMain(uint id : SV_VertexID)
{
    VSOut o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

static const float IOR = 1.5;

// Rounded rectangle whose corners are superellipses of exponent n.
float sdSquircleRect(float2 p, float2 b, float r, float n)
{
    float2 q = abs(p) - b + r;
    float2 m = max(q, 0.0) / max(r, 1e-3);
    float corner = pow(pow(m.x, n) + pow(m.y, n), 1.0 / n) * r;
    return min(max(q.x, q.y), 0.0) + corner - r;
}

float shapeSDF(float2 px)
{
    float2 h = gSize * 0.5;
    float r = min(gRadius, min(h.x, h.y));
    return sdSquircleRect(px - gCenter, h, r, max(gSquircle, 2.0));
}

// Same outline with corners at least `rmin` round. Its gradient gives the rim
// normals: where the rim is wider than the corner radius, the true outline's
// inner offset has a crease, and normals taken from it would swirl.
float normalSDF(float2 px, float rmin)
{
    float2 h = gSize * 0.5;
    float r = min(max(gRadius, rmin), min(h.x, h.y));
    return sdSquircleRect(px - gCenter, h, r, max(gSquircle, 2.0));
}

float hash21(float2 p)
{
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float valueNoise(float2 p)
{
    float2 i = floor(p);
    float2 f = frac(p);
    f = f * f * (3.0 - 2.0 * f);
    return lerp(lerp(hash21(i), hash21(i + float2(1, 0)), f.x),
                lerp(hash21(i + float2(0, 1)), hash21(i + float2(1, 1)), f.x), f.y);
}

// Desktop pixels at px (client px), filtered over the footprint (gx, gy):
// the texture-space size of one screen pixel, so the strongly compressed
// edge is averaged instead of shimmering (anisotropic, mip-mapped).
float3 sampleAt(float2 px, float2 gx, float2 gy)
{
    return gSrc.SampleGrad(gSamp, (px + gSrcOrigin) / gSrcSize, gx, gy).rgb;
}

// Plus an optional light 5-tap disc of radius r (the glass blur setting).
float3 sampleGlass(float2 px, float r, float2 gx, float2 gy)
{
    if (r < 0.3) return sampleAt(px, gx, gy);
    return (sampleAt(px, gx, gy) * 2.0
          + sampleAt(px + float2( r,        r * 0.5), gx, gy)
          + sampleAt(px + float2(-r,       -r * 0.5), gx, gy)
          + sampleAt(px + float2( r * 0.5, -r), gx, gy)
          + sampleAt(px + float2(-r * 0.5,  r), gx, gy)) / 6.0;
}

// Height and slope of the glass's top surface at distance d inside the edge.
// Cross-section: a convex superellipse quarter of exponent p across the rim
// band W, rising from the desktop at the edge (a vertical wall) to the flat
// face at thickness T:  h(u) = T (1 - (1 - u)^p)^(1/p),  u = d / W.
// p = 2 is a quarter circle; larger p keep the face flat for longer and turn
// down closer to the edge.
float2 rimProfile(float d, float W, float T, float p)
{
    float u = saturate(d / W);
    float b = max(1.0 - pow(1.0 - u, p), 1e-5);
    float h = T * pow(b, 1.0 / p);
    float s = (T / W) * pow(1.0 - u, p - 1.0) * pow(b, 1.0 / p - 1.0);
    return float2(h, s);
}

// How far inward (px) the view ray through this point of the rim lands on
// the desktop, for glass of index n. The ray from the viewer comes straight
// down, refracts into the tilted top surface (Snell), crosses the glass
// (height h), refracts again out of the flat underside and crosses the air
// gap G between the glass and the desktop.
float rimShift(float d, float W, float T, float G, float p, float n)
{
    float2 hs = rimProfile(d, W, T, p);
    float s = min(hs.y, 60.0);
    float cosA = rsqrt(1.0 + s * s);           // surface tilt = angle of incidence
    float sinA = s * cosA;
    float sin1 = sinA / n;                      // refracted, from the surface normal
    float cos1 = sqrt(1.0 - sin1 * sin1);
    float sinP = sinA * cos1 - cosA * sin1;     // ray in the glass, from the vertical
    float cosP = cosA * cos1 + sinA * sin1;
    // Out of the underside; capped just short of total internal reflection,
    // which only the outermost pixel of the wall would reach.
    float sin2 = min(n * sinP, 0.985);
    float tan2 = sin2 * rsqrt(1.0 - sin2 * sin2);
    return hs.x * sinP / cosP + G * tan2;
}

float luma(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

// Composite a flat layer (colour c, coverage a) over premultiplied (P, A).
void over(inout float3 P, inout float A, float3 c, float a)
{
    P = c * a + P * (1.0 - a);
    A = a + A * (1.0 - a);
}

// Coverage of a tinted sheet that covers a seen through all of it, seen
// through the fraction t of its thickness instead (Beer and Lambert).
float thinned(float a, float t)
{
    return 1.0 - pow(max(1.0 - a, 1e-6), t);
}

// What the eye sees through a curved rim at distance d inside its edge
// (outward normal n, band W, thickness T, air gap G): the desktop refracted
// by rimShift with one index per colour channel (the dispersion), filtered
// over this pixel's footprint there (across the rim the mapping stretches
// by 1 + dD/dd, along it by about 1), then softened and saturated as the
// bend grows (`grow`). `extra` moves the sample point (distortion,
// prediction).
float3 rimColor(float2 px, float d, float W, float T, float G, float2 n, float2 extra, float grow)
{
    float2 inward = -n;
    float dD = rimShift(d + 0.5, W, T, G, gProfP, IOR)
             - rimShift(max(d - 0.5, 0.0), W, T, G, gProfP, IOR);
    float2 gx = (float2(1.0, 0.0) + dD * n * n.x) / gSrcSize;
    float2 gy = (float2(0.0, 1.0) + dD * n * n.y) / gSrcSize;
    float r = gBlur * grow;
    float D = rimShift(d, W, T, G, gProfP, IOR);
    float3 col;
    if (gChroma > 0.001)
    {
        // n_F - n_C; the default 0.012 is ordinary glass (Abbe number ~42).
        float dn = gChroma * 0.1;
        float Dr = rimShift(d, W, T, G, gProfP, IOR - 0.5 * dn);
        float Db = rimShift(d, W, T, G, gProfP, IOR + 0.5 * dn);
        col = float3(sampleGlass(px + inward * Dr + extra, r, gx, gy).r,
                     sampleGlass(px + inward * D + extra, r, gx, gy).g,
                     sampleGlass(px + inward * Db + extra, r, gx, gy).b);
    }
    else
    {
        col = sampleGlass(px + inward * D + extra, r, gx, gy);
    }
    return saturate(lerp(luma(col).xxx, col, 1.0 + gSat * grow));
}

// Prediction: while the content behind moves at every refresh, a rim drawn
// from a frame one refresh old shows the content at screen point p where it
// will be at the next refresh, like the live face. Only where the content
// there really moved that way: a static part next to a scrolling one keeps
// its place.
float2 predictAt(float2 p)
{
    float4 m = gMotion.Load(int3(0, 0, 0));
    if (m.z <= 0.0)
        return 0.0;
    uint gw, gh;
    gGate.GetDimensions(gw, gh);
    float2 g = gGate.SampleLevel(gSamp, (p + gSrcOrigin) / (float2(gw, gh) * 32.0), 0.0).xy;
    float gate = g.y > 0.004 ? saturate(g.x / g.y) : 0.0;
    return -m.xy * (m.z * gate);
}

// Tone levels (a 1x1 pass before the glass): how bright the bright parts
// behind the panel are, and how dark the dark parts, as power means of
// exponent gTonePow over the blocks of mip gToneMip that the panel covers.
// And its mean colour, as the differences red - luma and blue - luma.
float4 PSTone(VSOut i) : SV_Target
{
    uint w, h, levels;
    gSrc.GetDimensions(0, w, h, levels);
    uint mip = min((uint)gToneMip, levels - 1);
    int2 dim = int2(max(w >> mip, 1u), max(h >> mip, 1u));
    float scale = 1.0 / (float)(1u << mip);
    int2 lo = clamp((int2)floor(gSrcOrigin * scale), int2(0, 0), dim - 1);
    int2 hi = clamp((int2)ceil((gSrcOrigin + gRes) * scale), lo + 1, dim);
    float sb = 0.0;
    float sd = 0.0;
    float3 sum = 0.0;
    [loop] for (int y = lo.y; y < hi.y; y++)
    {
        [loop] for (int x = lo.x; x < hi.x; x++)
        {
            float3 c = gSrc.Load(int3(x, y, (int)mip)).rgb;
            float l = saturate(luma(c));
            sum += c;
            sb += pow(l, gTonePow);
            sd += pow(1.0 - l, gTonePow);
        }
    }
    float n = (float)((hi.x - lo.x) * (hi.y - lo.y));
    float3 mean = sum / n;
    return float4(pow(sb / n, 1.0 / gTonePow), 1.0 - pow(sd / n, 1.0 / gTonePow),
                  (128.0 + 127.0 * (mean.rb - luma(mean))) / 255.0);
}

float4 PSMain(VSOut i) : SV_Target
{
    float2 px = i.pos.xy - gTargetOff;


    float sdf = shapeSDF(px);
    float aa = 0.75 * gPx;

    if (sdf > aa)
        return float4(0, 0, 0, 0);

    float mask = saturate(0.5 - sdf / aa);
    float d = max(-sdf, 0.0);                // distance to the rim, inward
    float2 halfSize = gSize * 0.5;

    // ---- Geometry -----------------------------------------------------------
    // Rim mode: a slab with a flat face whose edge rounds off over a band of
    // width W (rimProfile). Dome mode: the whole panel is one lens.
    float W = gBevel < 0.5 ? max(gBezel, 2.0) : min(halfSize.x, halfSize.y);
    float T = W * gThickR * gRefract / 0.7;  // thickness at the face (strength 28: W)
    float G = W * gGapR;                     // air gap between glass and desktop
    float t = saturate(d / W);
    float slope = d < W ? min(rimProfile(d, W, T, gProfP).y, 60.0) : 0.0;
    // The outermost ~2 px: the polished edge, a thin line that catches light.
    float lip = exp(-d / (1.5 * gPx));

    // Outward rim normal (SDF gradient); only needed near the rim (and the
    // depth band just inside it, which ends before W + 36 px).
    float2 n2 = float2(0.0, -1.0);
    if (d < W + 40.0 * gPx)
    {
        float rn = W * 1.25;
        float2 g = float2(normalSDF(px + float2(1, 0), rn) - normalSDF(px - float2(1, 0), rn),
                          normalSDF(px + float2(0, 1), rn) - normalSDF(px - float2(0, 1), rn));
        n2 = g / max(length(g), 1e-4);
    }
    // Surface normal for reflections. The wall is drawn at most ~80 degrees
    // steep, so the edge keeps a visible facet instead of a hairline.
    float3 N = normalize(float3(n2 * (min(slope, 6.0) + 3.0 * lip), 1.0));

    // ---- Refracted layer -------------------------------------------------
    // The view ray through the rim refracts into the curved top surface and
    // again out of the flat underside, then crosses the air gap to the
    // desktop (rimShift). One index per colour channel gives the dispersion.
    // Drawn only where the surface visibly bends light: where the bend drops
    // below a pixel the coverage fades out and DWM's own, zero-latency view of
    // the desktop shows through instead of the captured copy.
    float2 inward = -n2;
    float Dg = d < W ? rimShift(d, W, T, G, gProfP, IOR) : 0.0;
    float2 off = inward * Dg;
    float2 noise = 0.0;
    if (gDistort > 0.0)
    {
        float2 np = px / (6.0 * gPx);
        noise = (float2(valueNoise(np), valueNoise(np + 17.3)) - 0.5) * gDistort * 120.0 * gPx;
    }
    float bend = length(off + noise);
    float w = gHasFrame * smoothstep(0.35, 1.6, bend);
    // Softening and colour boost grow with the bend, so where the rim meets
    // the flat face the copy matches the live desktop next to it (no seam).
    float grow = smoothstep(1.6, 12.0 * gPx, bend);

    float2 pred = 0.0;
    if (gPredict > 0.5 && w > 0.002)
        pred = predictAt(px + off);
    float3 P = 0.0;
    float A = 0.0;
    if (w > 0.002)
    {
        P = rimColor(px, d, W, T, G, n2, noise + pred, grow) * w;
        A = w;
    }

    // ---- Search bar slab ---------------------------------------------------
    // The search bar is a smaller slab of glass lying on the face. Its rim
    // refracts what is behind, seen through the clear face, the way the
    // panel's rim does (its thickness in proportion to its rim width); its
    // middle stays clear. Not in dome mode, where what lies under it is bent.
    float2 lh = gLens.zw * 0.5;
    float WL = max(gLensW, 2.0);
    float TL = WL * gThickR * gRefract / 0.7;
    float sl = 1e6;                     // signed distance to the slab's edge
    float dl = 1e6;                     // distance inside it, near it
    float2 nl = float2(0.0, -1.0);      // its outward normal there
    if (gLens.z > 0.0 && gBevel < 0.5)
    {
        float2 q = px - (gLens.xy + lh);
        float lr = min(gLensR, min(lh.x, lh.y));
        sl = sdSquircleRect(q, lh, lr, 2.0);
        if (sl < aa && sl > -(WL + 4.0 * gPx))
        {
            // Normals from corners at least 1.25 rim widths round (normalSDF).
            float lrn = min(max(lr, WL * 1.25), min(lh.x, lh.y));
            float2 g = float2(sdSquircleRect(q + float2(1, 0), lh, lrn, 2.0)
                                - sdSquircleRect(q - float2(1, 0), lh, lrn, 2.0),
                              sdSquircleRect(q + float2(0, 1), lh, lrn, 2.0)
                                - sdSquircleRect(q - float2(0, 1), lh, lrn, 2.0));
            nl = g / max(length(g), 1e-4);
            dl = max(-sl, 0.0);
        }
    }
    float maskL = saturate(0.5 - sl / aa);
    float DL = dl < WL ? rimShift(dl, WL, TL, 0.0, gProfP, IOR) : 0.0;
    if (DL > 0.0 && gHasFrame > 0.0)
    {
        float wL = gHasFrame * smoothstep(0.35, 1.6, DL) * maskL;
        if (wL > 0.002)
        {
            float2 predL = gPredict > 0.5 ? predictAt(px - nl * DL) : 0.0;
            float3 col = rimColor(px, dl, WL, TL, 0.0, nl, predL, smoothstep(1.6, 12.0 * gPx, DL));
            P = col * wL + P * (1.0 - wL);
            A = wL + A * (1.0 - wL);
        }
    }

    // ---- Body tone: flat layers over the rim and the clear face alike -----
    // The face itself stays clear (DWM shows the live desktop through it);
    // only its tone follows what is behind, one frame late, which is
    // invisible for an even tone: the dark theme dims just enough for white
    // text to stay readable over the brightest parts, the light theme lifts
    // the darkest parts for its dark text.
    // The layers take the hue of what is behind, as light scattered in the
    // glass does: black and white ones turned every colour muddy. Over a
    // colourless desktop they are black and white.
    // In the light theme the plain dimming is weaker: it greyed white pages.
    float dimA = saturate(-gBright) * lerp(0.6, 1.0, gDark);
    float liftA = saturate(gBright) * 0.6;
    float evenly = 0.0;         // the dark level: high only if all is bright
    float3 dimC = 0.0;
    float3 liftC = 1.0;
    if (gAdapt > 0.0)
    {
        // Until the capture's first frames, the levels measured before it
        // stopped (what is behind is often the same again), then a fade over
        // to the new ones: the tone does not jump when the glass appears.
        float4 lv = lerp(gTonePrev.Load(int3(0, 0, 0)), gTone.Load(int3(0, 0, 0)), gHasFrame);
        evenly = lv.y;
        float2 rb = (lv.zw * 255.0 - 128.0) / 127.0;
        float3 hue = float3(rb.x, -(0.2126 * rb.x + 0.0722 * rb.y) / 0.7152, rb.y);
        float low = min(hue.r, min(hue.g, hue.b));
        float high = max(hue.r, max(hue.g, hue.b));
        float chroma = high - low;
        if (gDark > 0.5)
        {
            // How bright the bright parts may stay: what a black layer would
            // leave of them, a little less over strong colours, whose light
            // counts for more against white text than their luma says.
            float black = max(dimA, saturate(1.0 - gToneDark / max(lv.x, 1e-3)) * gAdapt);
            float most = lv.x * (1.0 - black) * (1.0 - 0.05 * chroma);
            // The hue at its purest, dark: a pure yellow or cyan would
            // itself be brighter than that.
            dimC = saturate((hue - low) * 0.8);
            dimC *= min(1.0, min(0.16, 0.5 * most) / max(luma(dimC), 1e-3));
            dimA = saturate((lv.x - most) / max(lv.x - luma(dimC), 1e-3));
        }
        else
        {
            // White with a part of the hue, light enough that a thin layer
            // of it lifts the dark parts to their limit.
            liftC = 1.0 + (hue - high) * min(0.45, 0.12 / max(luma(high - hue), 1e-3));
            liftA = max(liftA, saturate((gToneLight - lv.y) / max(luma(liftC) - lv.y, 1e-3)) * gAdapt);
            // The footer's small text sits at the bottom, often over the
            // darkest part of a picture, which the level of the whole window
            // does not show: lift the bottom strip further, fading upwards.
            float up = halfSize.y - (px.y - gCenter.y);
            float strip = (1.0 - smoothstep(28.0 * gPx, 112.0 * gPx, up)) * step(200.0 * gPx, gSize.y);
            float now = max(lv.y, gToneLight);
            float more = saturate((0.67 - now) / max(luma(liftC) - now, 1e-3)) * strip * gAdapt;
            liftA = 1.0 - (1.0 - liftA) * (1.0 - more);
        }
    }
    // The tone is a tinted sheet: light that crosses less of it is toned
    // less (Beer and Lambert). The sheet rounds off over the outer 12 px of
    // the rim, to about a third of its tone, so the toning thins out there:
    // over bright content the dark theme's rim reads a little lighter, over
    // dark content the light theme's a little darker, and the rim shows its
    // rounding even over a plain backdrop. The outermost 1-2 px, the polished
    // wall seen through the sheet edge-on, keep the full tone: the outline
    // stays crisp. No text of the page comes this close to the edge.
    float tintA = saturate(gTint) * 0.4;
    float WC = min(W, 12.0 * gPx);
    [branch] if (gBevel < 0.5 && d < WC)
    {
        float sheet = lerp(0.3, 1.0, rimProfile(d, WC, 1.0, gProfP).x);
        float wall = 1.0 - smoothstep(1.0 * gPx, 3.0 * gPx, d);
        float thick = max(sheet, wall);
        dimA = thinned(dimA, thick);
        liftA = thinned(liftA, thick);
        tintA = thinned(tintA, thick);
    }
    over(P, A, dimC, dimA);
    over(P, A, liftC, liftA);
    float3 tintC = gDark > 0.5 ? float3(0.06, 0.11, 0.22) : float3(0.80, 0.89, 1.0);
    over(P, A, tintC, tintA);

    // ---- Lighting ----------------------------------------------------------
    float2 L2 = normalize(float2(-0.55, -0.85));   // key light, upper left
    float facing = dot(n2, L2);
    float bezelMask = 1.0 - smoothstep(0.0, 1.0, t);

    // Fresnel: grazing parts of the rim reflect a soft sky/ground gradient;
    // the face reflects the physical ~4% of it.
    float cosT = saturate(N.z);
    float F = 0.04 + 0.96 * pow(1.0 - cosT, 5.0);
    float3 R = reflect(float3(0.0, 0.0, -1.0), N);
    float sky = saturate(0.5 - R.y * 0.8);
    float3 env = lerp(float3(0.10, 0.11, 0.13), float3(0.95, 0.97, 1.0), sky);
    over(P, A, env, min(F * gFresnel * 0.9, 0.85));

    // The shading below ends 36 px past the rim; the face beyond skips it.
    float inner = 0.0;
    [branch] if (d < W + 36.0 * gPx)
    {
        // Thickness: the side facing away from the light reads slightly
        // darker. Not in the light theme: its text is dark, and the footer's
        // sits on the far side of the rim.
        over(P, A, float3(0, 0, 0), 0.10 * bezelMask * max(-facing, 0.0) * gEdgeHL * gDark);

        // Depth: light enters the slab through its lit side, so just inside
        // the rim the face is a touch brighter there and a touch darker on
        // the far side, fading out over ~20 px: the glass reads as a thick
        // slab. (Less shade in the light theme, whose text is dark, and there
        // it starts further in, clear of the footer's text on the rim.)
        inner = gBevel < 0.5
            ? smoothstep(lerp(0.6, 0.35, gDark) * W, 0.95 * W, d) * exp(-max(d - 0.95 * W, 0.0) / (14.0 * gPx))
              * (1.0 - smoothstep(W + 20.0 * gPx, W + 36.0 * gPx, d))
            : 0.0;
        over(P, A, float3(0, 0, 0), inner * max(-facing, 0.0) * lerp(0.03, 0.10, gDark) * gEdgeHL);
    }

    // Light the rim gathers from behind the glass: its inner glow takes the
    // colour of the content under the edge and is brighter over bright
    // content, as a real glass edge concentrates the light passing through;
    // its polished edge line takes on a little of that colour.
    float3 glowTint = 1.0;
    float glowGain = 0.7;
    float edgeLum = 0.0;
    if (gHasFrame > 0.0 && d < W)
    {
        float2 at = px + inward * min(Dg, 24.0 * gPx) + pred;
        float3 c = gSrc.SampleLevel(gSamp, (at + gSrcOrigin) / gSrcSize, 4.0).rgb;
        float m = max(max(c.r, c.g), max(c.b, 1e-3));
        glowTint = lerp(1.0.xxx, c / m, 0.6 * gHasFrame);
        glowGain = lerp(glowGain, 0.35 + 1.1 * luma(c), gHasFrame);
        edgeLum = luma(c) * gHasFrame;
    }

    // Over a bright backdrop a glass edge looks dark, not bright: its steep
    // wall refracts and reflects the darker surroundings. A faint dark line
    // there keeps the panel's outline, where a light line would vanish.
    float onBright = smoothstep(0.55, 0.95, edgeLum);
    over(P, A, float3(0, 0, 0), lerp(0.14, 0.26, gDark) * onBright * exp(-d / (1.1 * gPx)));

    // Additive light (premultiplied: added without coverage).
    // A crisp polished edge plus a short falloff; no broad haze, which would
    // read as frosted plastic rather than clear glass. Just inside the bright
    // edge line the polished edge turns the view away from the light: a fine
    // darker line, which sets the edge off crisply. Further in, the edge's own
    // reflection inside the glass: a second, faint bright line that follows
    // the outline. None of it is visible more than 16 px in.
    float line_ = 0.0;
    float glow = 0.0;
    [branch] if (d < 16.0 * gPx)
    {
        float under = (d - 2.3 * gPx) / (0.8 * gPx);
        float echo = (d - 5.0 * gPx) / gPx;
        over(P, A, float3(0, 0, 0),
             saturate(lerp(0.12, 0.22, gDark) * exp(-under * under) * (1.0 - 0.5 * max(facing, 0.0)) * gEdgeHL));
        line_ = exp(-d / (1.1 * gPx)) * (1.0 - 0.6 * onBright);
        glow = 0.45 * exp(-d / (3.0 * gPx)) + 0.55 * exp(-echo * echo);
    }
    float lit = pow(max(facing, 0.0), 2.0);
    float back = pow(max(-facing, 0.0), 2.0) * 0.55;
    float3 light = (line_ * (0.18 + 0.82 * lit + back) * lerp(1.0.xxx, glowTint, 0.5)
                  + glow * (0.10 + 0.22 * lit + 0.10 * back) * glowGain * glowTint)
                 * gEdgeHL * 1.1;
    light += inner * pow(max(facing, 0.0), 1.5) * 0.05 * gEdgeHL;

    // The rim's highlights (none reach past it: the face skips them).
    [branch] if (d < W)
    {
        // A broad gloss over the band that faces the key light (a soft light
        // seen in the gently curved part of the rim).
        float3 V = float3(0.0, 0.0, 1.0);
        float3 H1 = normalize(normalize(float3(-0.45, -0.70, 0.55)) + V);
        float s0 = pow(max(dot(N, H1), 0.0), 10.0) * 0.12;

        // Specular streaks on the polished edge. Its rounded lip holds every
        // tilt within a pixel or two, so the bright key light is mirrored
        // there wherever the edge faces it: a crisp crescent round the corner
        // that faces the light, fading along the edges next to it, as the
        // edge turns away. Light that enters the glass and is reflected inside
        // by the far wall leaves round the opposite corner, weaker and just
        // inside the edge.
        float nearLobe = pow(max(facing, 0.0), 8.0);
        float farLobe = pow(max(-facing, 0.0), 8.0);
        float core = exp(-d / (1.0 * gPx));
        float halo = exp(-d / (3.5 * gPx));
        float farBand = exp(-abs(d - 2.5 * gPx) / (1.5 * gPx));
        float streak = (nearLobe * (core + 0.35 * halo) + 0.45 * farLobe * farBand) * 1.4;
        light += (s0 + streak) * gSpec * bezelMask;
    }

    // On a white page the light theme's glass is nearly white itself: added
    // light would wash out the dark lines that draw its outline there.
    light *= 1.0 - 0.8 * smoothstep(0.8, 0.98, edgeLum) * (1.0 - gDark)
                       * (1.0 - smoothstep(4.0 * gPx, 24.0 * gPx, d));

    // The search bar slab's own light: its polished edge line, brighter on
    // the side facing the light, and the same streaks on its edge, smaller.
    if (dl < WL + 2.0 * gPx)
    {
        float fl = dot(nl, L2);
        float lineL = exp(-dl / gPx) * maskL
                    * (0.16 + 0.70 * pow(max(fl, 0.0), 2.0) + 0.45 * pow(max(-fl, 0.0), 2.0));
        float specL = (pow(max(fl, 0.0), 8.0) * (exp(-dl / gPx) + 0.35 * exp(-dl / (2.5 * gPx)))
                     + 0.45 * pow(max(-fl, 0.0), 8.0) * exp(-abs(dl - 1.5 * gPx) / gPx))
                    * (1.0 - smoothstep(0.0, 1.0, dl / (WL + 2.0 * gPx))) * maskL;
        // The same there: a fine dark line in place of the light.
        float white = smoothstep(0.8, 0.98, evenly) * (1.0 - gDark);
        over(P, A, float3(0, 0, 0), 0.16 * white * exp(-dl / gPx) * maskL);
        light += (lineL * gEdgeHL * 0.9 + specL * gSpec * 1.1) * (1.0 - 0.8 * white);
    }

    // As the glass appears, a beam of light passes over it once, from the
    // upper left to the lower right. The polished edge catches it, on the
    // panel and on the search bar; the face shows no more than a breath of it.
    [branch] if (gSweep > 0.0)
    {
        float2 dir = normalize(float2(1.0, 0.45));
        float reach = dot(halfSize, dir);
        float width = 70.0 * gPx;
        float off_ = (dot(px - gCenter, dir) - lerp(-1.0, 1.0, gSweep) * (reach + 2.0 * width)) / width;
        float beam = exp(-off_ * off_);
        float catches = 0.95 * line_ + 0.70 * glow + 0.10 * exp(-d / (6.0 * gPx));
        if (dl < WL)
            catches += 0.55 * exp(-dl / gPx) * maskL;
        light += beam * (catches + 0.035) * lerp(1.0.xxx, glowTint, 0.35) * gEdgeHL / 0.6;
    }

    // Gentle top-down sheen across the face.
    float yN = saturate((px.y - (gCenter.y - halfSize.y)) / gSize.y);
    light += gSpec * 0.045 * (1.0 - yN) * (1.0 - yN) * lerp(1.0, 0.6, gDark);
    P += light;

    float k = mask * saturate(gOpacity);
    return float4(saturate(P) * k, saturate(A) * k);
}
"#;

// =============================================
// State
// =============================================

/// Lets a thread sleep until the GPU has done the work queued so far,
/// instead of polling for it (a D3D11.4 fence; its event is `Native::done`).
struct Fence {
    fence: ID3D11Fence,
    context: ID3D11DeviceContext4,
    event: HANDLE,
    value: u64,
}

impl Fence {
    fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, event: HANDLE) -> Option<Self> {
        let device: ID3D11Device5 = device.cast().ok()?;
        let context: ID3D11DeviceContext4 = context.cast().ok()?;
        let mut fence: Option<ID3D11Fence> = None;
        unsafe { device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence) }.ok()?;
        Some(Fence {
            fence: fence?,
            context,
            event,
            value: 0,
        })
    }

    /// Submit the work queued so far with a signal after it; false if the
    /// signal could not be queued (the work is submitted all the same).
    fn signal(&mut self) -> bool {
        self.value += 1;
        unsafe {
            let queued = self.context.Signal(&self.fence, self.value).is_ok();
            self.context.Flush();
            queued
        }
    }

    /// Sleep until the GPU reaches the last signal; false if it does not
    /// within `limit`.
    fn sleep(&self, limit: std::time::Duration) -> bool {
        let started = std::time::Instant::now();
        if unsafe { self.fence.SetEventOnCompletion(self.value, self.event) }.is_err() {
            return false;
        }
        // The event may also have been set for an earlier value whose wait
        // gave up: the fence is checked again after every wake.
        while unsafe { self.fence.GetCompletedValue() } < self.value {
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() {
                return false;
            }
            unsafe { WaitForSingleObject(self.event, (left.as_micros() as u32).div_ceil(1000)) };
        }
        true
    }
}

struct SrcCopy {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
    /// Mip levels; the last one is 1x1, the average colour behind the glass.
    mips: u32,
    /// Screen position of the copy's top-left pixel.
    origin: (i32, i32),
}

struct Gpu {
    hwnd: HWND,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// WinRT view of `device`, which the capture frame pools are created on.
    winrt_device: IDirect3DDevice,
    /// The monitor `device` was created for, its adapter, and the factory
    /// that found it (no longer current once displays or GPUs change).
    monitor: HMONITOR,
    adapter: Option<LUID>,
    factory: Option<IDXGIFactory1>,
    /// Registration of `Native::lost` with the device (undone on drop).
    removed_cookie: Option<u32>,
    dcomp: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    visual: IDCompositionVisual2,
    surface: Option<IDCompositionSurface>,
    surface_size: (u32, u32),
    /// Render target view of the texture DComp handed out last (it hands out
    /// the same few textures over and over).
    rtv: Option<(usize, ID3D11RenderTargetView)>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cbuf: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    /// The backdrop the glass shows now, and the buffer the next frame is
    /// copied into before it is compared with it.
    src: Option<SrcCopy>,
    spare: Option<SrcCopy>,
    /// The window's client rect (screen px) when `src` was copied.
    src_window: Option<(i32, i32, u32, u32)>,
    cmp_ps: ID3D11PixelShader,
    cmp_rt: Option<(u32, u32, ID3D11RenderTargetView)>,
    query: ID3D11Query,
    /// Puts the wait for the compare's answer to sleep (None without fences).
    fence: Option<Fence>,
    /// Tone pass: one pixel holding the bright and dark levels of what is
    /// behind the panel, read by the glass pass; and the levels measured last
    /// before the capture stopped, which the glass keeps until new ones fade in.
    tone_ps: ID3D11PixelShader,
    tone: Target,
    tone_prev: Target,
    /// When the first frame of this capture was drawn: the captured layer
    /// (the rim's refraction, the tone, the glow) fades in from then on, over
    /// FADE_IN. The fade drawn last, and when the last draw was made.
    first_drawn: Option<std::time::Instant>,
    drawn_fade: f32,
    /// Whether the light that passes over the glass as it appears (`sweep_at`)
    /// was in the last draw; and whether Windows lets windows animate.
    sweeping: bool,
    animate: bool,
    last_draw: std::time::Instant,
    /// `src` changed since the last draw (a new frame, not a redraw).
    fresh: bool,
    motion: Motion,
    /// Capture times (100 ns) of `src` and of the changed frame before it,
    /// which `spare` holds until the next frame comes in.
    src_time: i64,
    prev_time: i64,
    /// Refresh period of the monitor captured (100 ns).
    refresh: i64,
    /// The next draw predicts the rim; the motion targets hold the result
    /// for `src` and the frame before it; when the last draw predicted.
    predict: bool,
    motion_valid: bool,
    predicted: Option<std::time::Instant>,
}

/// Grid sizes of MOTION_SHADER (2 * COARSE_R + 1, 2 * FINE_R + 1, BANDS)
/// and its gate block (px).
const ME_COARSE_SIDE: u32 = 17;
const ME_FINE_SIDE: u32 = 13;
const ME_BANDS: u32 = 8;
const ME_CELL: u32 = 32;

/// Motion search for the rim's prediction (MOTION_SHADER).
struct Motion {
    coarse_part_ps: ID3D11PixelShader,
    coarse_sum_ps: ID3D11PixelShader,
    fine_part_ps: ID3D11PixelShader,
    fine_sum_ps: ID3D11PixelShader,
    pick_ps: ID3D11PixelShader,
    gate_ps: ID3D11PixelShader,
    coarse_part: Target,
    coarse: Target,
    fine_part: Target,
    fine: Target,
    /// The result, in turns: `out[cur]` is the latest (found for the frame
    /// captured at `time`), the other one the one before, which the next
    /// search starts from.
    out: [Target; 2],
    cur: usize,
    time: i64,
    /// One texel per ME_CELL block of the source; sized with it.
    gate: Option<(u32, u32, Target)>,
}

/// A small texture that one pass renders and a later one reads.
struct Target {
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

fn small_target(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> windows::core::Result<Target> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
    let mut tex = None;
    let mut rtv = None;
    let mut srv = None;
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.ok_or_else(fail)?;
        device.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
    }
    Ok(Target {
        rtv: rtv.ok_or_else(fail)?,
        srv: srv.ok_or_else(fail)?,
    })
}

fn viewport(w: f32, h: f32) -> D3D11_VIEWPORT {
    D3D11_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: w,
        Height: h,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    }
}

struct Session {
    monitor: HMONITOR,
    /// None on Windows 10, where a thread feeds the glass until the epoch is
    /// over (`desktop`).
    capture: Option<Capture>,
}

struct Capture {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
}

struct KeptItem {
    monitor: HMONITOR,
    /// The monitor's size (px) when the item was made, and the item's.
    mon_size: (i32, i32),
    size: SizeInt32,
    item: GraphicsCaptureItem,
}

struct Native {
    hwnd: HWND,
    /// None only while lost GPU objects are being replaced (see `recover`).
    gpu: Mutex<Option<Gpu>>,
    session: Mutex<Option<Session>>,
    /// The capture item of the monitor last captured, kept for the next
    /// session (see `capture_item`).
    item: Mutex<Option<KeptItem>>,
    params: Mutex<GlassParams>,
    /// Bumped by every stop; frame callbacks of older sessions are ignored.
    epoch: AtomicU64,
    /// Auto-reset event, set by the device when the driver removes it, or by
    /// us when a GPU call fails on a dead device; `recover_loop` waits on it.
    lost: HANDLE,
    /// Auto-reset event the GPU sets when work a thread waits for is done
    /// (`Fence`); one thread waits at a time, holding `gpu`.
    done: HANDLE,
}

// SAFETY: the D3D11 device is created free-threaded (multithread protected);
// the immediate context and the DirectComposition objects are only used
// under the `gpu` mutex. The WinRT capture objects are agile. The HWND and
// the event are plain handle values.
unsafe impl Send for Native {}
unsafe impl Sync for Native {}

static NATIVE: OnceLock<Native> = OnceLock::new();

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// True once the native glass layer is attached to the window.
pub fn is_ready() -> bool {
    NATIVE.get().is_some()
}

/// A D3D11 device made ahead of `init` (`prepare`).
struct Early {
    /// The monitor it was made for: the primary one, where the window opens.
    monitor: HMONITOR,
    factory: Option<IDXGIFactory1>,
    made: windows::core::Result<(ID3D11Device, ID3D11DeviceContext)>,
}

// SAFETY: D3D11 devices, their immediate context and DXGI factories may be
// used from any thread; one thread at a time uses these.
unsafe impl Send for Early {}

impl Early {
    /// The device on the adapter of the primary monitor.
    fn make() -> Early {
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
        let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
        let adapter = factory
            .as_ref()
            .and_then(|f| unsafe { adapter_for_monitor(f, monitor) });
        let made = create_device(adapter.as_ref());
        Early {
            monitor,
            factory,
            made,
        }
    }

    /// Its factory and device, if they were made for `monitor`.
    fn take(
        self,
        monitor: HMONITOR,
    ) -> Option<(Option<IDXGIFactory1>, ID3D11Device, ID3D11DeviceContext)> {
        let (device, context) = self.made.ok()?;
        (self.monitor == monitor).then_some((self.factory, device, context))
    }
}

/// `Early::make`, on its own thread since `prepare`.
static EARLY: Mutex<Option<std::thread::JoinHandle<Early>>> = Mutex::new(None);

/// Starts making the glass's D3D11 device, which took about a quarter of a
/// second of `init`, on a thread of its own while Tauri still builds the
/// window and its WebView2. `init` takes it if the window opened on the
/// primary monitor; otherwise, and after a device loss, the device is made
/// as before.
pub fn prepare() {
    let mut slot = lock(&EARLY);
    if slot.is_none() && !is_ready() {
        *slot = std::thread::Builder::new()
            .name("glass-device".into())
            .spawn(Early::make)
            .ok();
    }
}

/// The device `prepare` made, if it was made for `monitor`.
fn early_device(
    monitor: HMONITOR,
) -> Option<(Option<IDXGIFactory1>, ID3D11Device, ID3D11DeviceContext)> {
    let made = lock(&EARLY).take()?;
    made.join().ok()?.take(monitor)
}

#[cfg(test)]
mod early_check;

// =============================================
// Setup (UI thread, once)
// =============================================

/// Attach the glass layer to the launcher window. Must run on the UI thread.
pub fn init(window: &tauri::WebviewWindow, params: GlassParams) -> Result<(), String> {
    if is_ready() {
        return Ok(());
    }
    let hwnd = HWND(window.hwnd().map_err(|e| e.to_string())?.0);
    init_inner(hwnd, params).map_err(|e| format!("{e}"))
}

fn init_inner(hwnd: HWND, params: GlassParams) -> windows::core::Result<()> {
    // Lets the capture and render calls run on any thread (implicit MTA).
    unsafe {
        let _ = CoIncrementMTAUsage();
    }
    let lost = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
    let done = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
    let gpu = Gpu::new(hwnd, lost, done)?;
    let native = Native {
        hwnd,
        gpu: Mutex::new(Some(gpu)),
        session: Mutex::new(None),
        item: Mutex::new(None),
        params: Mutex::new(params),
        epoch: AtomicU64::new(1),
        lost,
        done,
    };
    if NATIVE.set(native).is_err() {
        return Ok(());
    }
    if let Some(n) = NATIVE.get() {
        if let Ok(h) = std::thread::Builder::new()
            .name("glass-settle".into())
            .spawn(move || settle_loop(n))
        {
            let _ = SETTLE.set(h.thread().clone());
        }
        let _ = std::thread::Builder::new()
            .name("glass-recover".into())
            .spawn(move || recover_loop(n));
    }
    redraw();
    Ok(())
}

/// Compiled shaders, kept for the life of the process: rebuilding the GPU
/// objects after a device loss then needs no compiler.
struct Code {
    vs: Bytes,
    ps: Bytes,
    cmp: Bytes,
    tone: Bytes,
    /// MOTION_SHADER: coarse part and sum, fine part and sum, pick, gate.
    motion: [Bytes; 6],
    /// Compiled by build.rs, not here.
    precompiled: bool,
}

/// Shader code: build.rs's, in the program, or compiled here.
type Bytes = std::borrow::Cow<'static, [u8]>;

// What build.rs compiled: PRECOMPILED_FROM, the three sources above as it read
// them from this file, and PRECOMPILED_CODE, the code of VSMain, PSMain,
// PSCompare, PSTone and MOTION_SHADER's six entry points, in `Code`'s order;
// None for both where the build could not compile them.
include!(concat!(env!("OUT_DIR"), "/glass_shaders.rs"));

/// The code build.rs compiled, if it compiled the very sources above (decided
/// while this file compiles): then nothing is compiled at start, which took
/// about half a second.
static PRECOMPILED: Option<Code> = match (PRECOMPILED_FROM, PRECOMPILED_CODE) {
    (Some([shader, motion, compare]), Some([vs, ps, cmp, tone, m0, m1, m2, m3, m4, m5]))
        if same(shader, SHADER) && same(motion, MOTION_SHADER) && same(compare, COMPARE_SHADER) =>
    {
        Some(Code {
            vs: Bytes::Borrowed(vs),
            ps: Bytes::Borrowed(ps),
            cmp: Bytes::Borrowed(cmp),
            tone: Bytes::Borrowed(tone),
            motion: [
                Bytes::Borrowed(m0),
                Bytes::Borrowed(m1),
                Bytes::Borrowed(m2),
                Bytes::Borrowed(m3),
                Bytes::Borrowed(m4),
                Bytes::Borrowed(m5),
            ],
            precompiled: true,
        })
    }
    _ => None,
};

/// `a == b`, for constants.
const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The shaders compiled here (`compiled`).
static CODE: OnceLock<Code> = OnceLock::new();
/// Set once the driver refused the precompiled code (never seen): the code
/// compiled here is used from then on.
static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The shader code: build.rs's, else `compiled`.
fn code() -> windows::core::Result<&'static Code> {
    match &PRECOMPILED {
        Some(c) if !REFUSED.load(Ordering::Relaxed) => Ok(c),
        _ => compiled(),
    }
}

/// The shaders compiled here, once.
fn compiled() -> windows::core::Result<&'static Code> {
    if let Some(c) = CODE.get() {
        return Ok(c);
    }
    let ps4 = PCSTR(c"ps_4_0".as_ptr().cast());
    let motion = |entry: &std::ffi::CStr| compile(MOTION_SHADER, PCSTR(entry.as_ptr().cast()), ps4);
    let c = Code {
        vs: compile(
            SHADER,
            PCSTR(c"VSMain".as_ptr().cast()),
            PCSTR(c"vs_4_0".as_ptr().cast()),
        )?,
        ps: compile(SHADER, PCSTR(c"PSMain".as_ptr().cast()), ps4)?,
        cmp: compile(COMPARE_SHADER, PCSTR(c"PSCompare".as_ptr().cast()), ps4)?,
        tone: compile(SHADER, PCSTR(c"PSTone".as_ptr().cast()), ps4)?,
        motion: [
            motion(c"PSCoarsePart")?,
            motion(c"PSCoarseSum")?,
            motion(c"PSFinePart")?,
            motion(c"PSFineSum")?,
            motion(c"PSPick")?,
            motion(c"PSGate")?,
        ],
        precompiled: false,
    };
    Ok(CODE.get_or_init(|| c))
}

#[cfg(test)]
mod precompiled_check;

impl Gpu {
    /// Every GPU object of the glass, on the adapter that drives the window's
    /// monitor (so capture frames and composition never cross adapters on
    /// hybrid-GPU laptops): the device, shaders and small targets, and the
    /// DirectComposition visual under the window's content.
    fn new(hwnd: HWND, lost: HANDLE, done: HANDLE) -> windows::core::Result<Self> {
        Self::with_code(hwnd, lost, done, code()?)
    }

    /// `new`, with this shader code. Should the driver refuse code build.rs
    /// compiled (never seen), the shaders compiled here, as before, are the
    /// fallback, from then on.
    fn with_code(
        hwnd: HWND,
        lost: HANDLE,
        done: HANDLE,
        code: &Code,
    ) -> windows::core::Result<Self> {
        let refused = std::cell::Cell::new(false);
        match Self::create(hwnd, lost, done, code, &refused) {
            Err(e) if code.precompiled && refused.get() => {
                eprintln!("[FromZero] Glass: precompiled shaders refused ({e}), compiling them");
                REFUSED.store(true, Ordering::Relaxed);
                Self::create(hwnd, lost, done, compiled()?, &refused)
            }
            gpu => gpu,
        }
    }

    /// `with_code` without the fallback; `refused` is set when the driver
    /// refuses a shader's code.
    fn create(
        hwnd: HWND,
        lost: HANDLE,
        done: HANDLE,
        code: &Code,
        refused: &std::cell::Cell<bool>,
    ) -> windows::core::Result<Self> {
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let (factory, device, context) = match early_device(monitor) {
            Some(early) => early,
            None => {
                let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
                let adapter = factory
                    .as_ref()
                    .and_then(|f| unsafe { adapter_for_monitor(f, monitor) });
                let (device, context) = create_device(adapter.as_ref())?;
                (factory, device, context)
            }
        };
        if let Ok(mt) = context.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let pixel_shader = |code: &[u8]| -> windows::core::Result<ID3D11PixelShader> {
            let mut ps = None;
            unsafe { device.CreatePixelShader(code, None, Some(&mut ps)) }
                .inspect_err(|_| refused.set(true))?;
            ps.ok_or_else(fail)
        };
        let [coarse_part, coarse_sum, fine_part, fine_sum, pick, gate] = &code.motion;
        let motion = Motion {
            coarse_part_ps: pixel_shader(coarse_part)?,
            coarse_sum_ps: pixel_shader(coarse_sum)?,
            fine_part_ps: pixel_shader(fine_part)?,
            fine_sum_ps: pixel_shader(fine_sum)?,
            pick_ps: pixel_shader(pick)?,
            gate_ps: pixel_shader(gate)?,
            coarse_part: small_target(
                &device,
                ME_COARSE_SIDE,
                ME_COARSE_SIDE * ME_BANDS,
                DXGI_FORMAT_R32G32_FLOAT,
            )?,
            coarse: small_target(
                &device,
                ME_COARSE_SIDE,
                ME_COARSE_SIDE,
                DXGI_FORMAT_R32G32_FLOAT,
            )?,
            fine_part: small_target(
                &device,
                ME_FINE_SIDE + 1,
                ME_FINE_SIDE * ME_BANDS,
                DXGI_FORMAT_R32G32_FLOAT,
            )?,
            fine: small_target(
                &device,
                ME_FINE_SIDE + 1,
                ME_FINE_SIDE,
                DXGI_FORMAT_R32G32_FLOAT,
            )?,
            out: [
                small_target(&device, 1, 1, DXGI_FORMAT_R32G32B32A32_FLOAT)?,
                small_target(&device, 1, 1, DXGI_FORMAT_R32G32B32A32_FLOAT)?,
            ],
            cur: 0,
            time: i64::MIN,
            gate: None,
        };
        let ps = pixel_shader(&code.ps)?;
        let cmp_ps = pixel_shader(&code.cmp)?;
        let tone_ps = pixel_shader(&code.tone)?;
        let mut vs = None;
        let mut query = None;
        unsafe {
            device
                .CreateVertexShader(&code.vs, None, Some(&mut vs))
                .inspect_err(|_| refused.set(true))?;
            let q = D3D11_QUERY_DESC {
                Query: D3D11_QUERY_OCCLUSION,
                MiscFlags: 0,
            };
            device.CreateQuery(&q, Some(&mut query))?;
        }
        let fence = Fence::new(&device, &context, done);

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<Constants>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut cbuf = None;
        unsafe { device.CreateBuffer(&cb_desc, None, Some(&mut cbuf))? };

        let s_desc = D3D11_SAMPLER_DESC {
            // The rim is sampled with its footprint (SampleGrad): anisotropic, so
            // content squeezed across the edge is averaged without blurring along it.
            Filter: D3D11_FILTER_ANISOTROPIC,
            MaxAnisotropy: 8,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        unsafe { device.CreateSamplerState(&s_desc, Some(&mut sampler))? };

        let tone = small_target(&device, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM)?;
        let tone_prev = small_target(&device, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM)?;
        // No levels measured yet: black as the brightest, white as the darkest
        // (neither theme then dims or lifts more than its base amount).
        unsafe {
            context.ClearRenderTargetView(&tone_prev.rtv, &[0.0, 1.0, 128.0 / 255.0, 128.0 / 255.0])
        };

        // DirectComposition visual below the window's child windows (the
        // WebView2). Its surfaces are allocated on our device.
        let dxgi_device: IDXGIDevice = device.cast()?;
        let dcomp: IDCompositionDesktopDevice = unsafe { DCompositionCreateDevice2(&dxgi_device)? };
        let target = unsafe { dcomp.CreateTargetForHwnd(hwnd, false)? };
        let visual = unsafe { dcomp.CreateVisual()? };
        unsafe {
            target.SetRoot(&visual)?;
            dcomp.Commit()?;
        }

        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)? }.cast()?;
        // The adapter the device got (the fallback may not be the one asked for).
        let adapter = unsafe { dxgi_device.GetAdapter() }
            .ok()
            .and_then(|a| adapter_luid(&a));
        // Wakes the recovery thread when the driver removes the device.
        let removed_cookie = device
            .cast::<ID3D11Device4>()
            .ok()
            .and_then(|d| unsafe { d.RegisterDeviceRemovedEvent(lost) }.ok());

        Ok(Gpu {
            hwnd,
            device,
            context,
            winrt_device,
            monitor,
            adapter,
            factory,
            removed_cookie,
            dcomp,
            _target: target,
            visual,
            surface: None,
            surface_size: (0, 0),
            rtv: None,
            vs: vs.ok_or_else(fail)?,
            ps,
            cbuf: cbuf.ok_or_else(fail)?,
            sampler: sampler.ok_or_else(fail)?,
            src: None,
            src_window: None,
            spare: None,
            cmp_ps,
            cmp_rt: None,
            query: query.ok_or_else(fail)?,
            fence,
            tone_ps,
            tone,
            tone_prev,
            first_drawn: None,
            drawn_fade: 0.0,
            sweeping: false,
            animate: false,
            last_draw: std::time::Instant::now(),
            fresh: false,
            motion,
            src_time: 0,
            prev_time: 0,
            refresh: 10_000_000 / 60,
            predict: false,
            motion_valid: false,
            predicted: None,
        })
    }

    /// False once the device or the composition device is dead: a driver
    /// update or reset, a GPU switched off, DWM restarted.
    fn alive(&self) -> bool {
        if unsafe { self.device.GetDeviceRemovedReason() }.is_err() {
            return false;
        }
        match self.dcomp.cast::<IDCompositionDevice>() {
            Ok(d) => unsafe { d.CheckDeviceState() }.is_ok_and(|ok| ok.as_bool()),
            Err(_) => true,
        }
    }

    /// Whether these objects still serve `monitor`: alive, and on the adapter
    /// that drives it (a hybrid-GPU laptop can move its panel to the other
    /// GPU). The adapters are looked up again only once the displays changed
    /// or the window moved to another monitor.
    fn fits(&mut self, monitor: HMONITOR) -> bool {
        if !self.alive() {
            return false;
        }
        let current = self
            .factory
            .as_ref()
            .is_some_and(|f| unsafe { f.IsCurrent() }.as_bool());
        if monitor == self.monitor && current {
            return true;
        }
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return true;
        };
        let now = unsafe { adapter_for_monitor(&factory, monitor) }.and_then(|a| adapter_luid(&a));
        let same = match (now, self.adapter) {
            (Some(now), Some(own)) => now == own,
            _ => true,
        };
        if same {
            self.monitor = monitor;
            self.factory = Some(factory);
        }
        same
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if let (Some(cookie), Ok(d)) = (self.removed_cookie, self.device.cast::<ID3D11Device4>()) {
            unsafe { d.UnregisterDeviceRemoved(cookie) };
        }
    }
}

/// D3D11 device on `adapter` (the one that drives the window's monitor), or
/// on the default hardware adapter.
fn create_device(
    adapter: Option<&IDXGIAdapter>,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut device = None;
    let mut context = None;
    unsafe {
        let made = match adapter {
            Some(a) => D3D11CreateDevice(
                a,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            ),
            None => Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            )),
        };
        if made.is_err() {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
    }
    let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
    Ok((device.ok_or_else(fail)?, context.ok_or_else(fail)?))
}

unsafe fn adapter_for_monitor(factory: &IDXGIFactory1, monitor: HMONITOR) -> Option<IDXGIAdapter> {
    let mut i = 0;
    while let Ok(adapter) = factory.EnumAdapters1(i) {
        let adapter: IDXGIAdapter1 = adapter;
        let mut j = 0;
        while let Ok(output) = adapter.EnumOutputs(j) {
            if let Ok(desc) = output.GetDesc() {
                if desc.Monitor == monitor {
                    return adapter.cast().ok();
                }
            }
            j += 1;
        }
        i += 1;
    }
    None
}

fn adapter_luid(adapter: &IDXGIAdapter) -> Option<LUID> {
    unsafe { adapter.GetDesc() }.ok().map(|d| d.AdapterLuid)
}

fn compile(src: &str, entry: PCSTR, target: PCSTR) -> windows::core::Result<Bytes> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let result = unsafe {
        D3DCompile(
            src.as_ptr() as *const _,
            src.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = result {
        let log = errors
            .map(|b| unsafe { blob_bytes(&b) })
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        eprintln!("[FromZero] Glass shader compile failed: {log}");
        return Err(e);
    }
    let code =
        code.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    Ok(Bytes::Owned(unsafe { blob_bytes(&code) }))
}

unsafe fn blob_bytes(blob: &ID3DBlob) -> Vec<u8> {
    std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec()
}

// =============================================
// Rendering
// =============================================

fn client_rect_screen(hwnd: HWND) -> Option<(i32, i32, u32, u32)> {
    let mut rc = RECT::default();
    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        GetClientRect(hwnd, &mut rc).ok()?;
        if !ClientToScreen(hwnd, &mut pt).as_bool() {
            return None;
        }
    }
    Some((
        pt.x,
        pt.y,
        (rc.right - rc.left).max(0) as u32,
        (rc.bottom - rc.top).max(0) as u32,
    ))
}

impl Gpu {
    /// Copy the part of a capture frame around the window into our own
    /// texture (a GPU copy of ~1 MP), so the frame can go straight back to the
    /// pool and later redraws (slider changes) still have pixels to refract.
    ///
    /// Returns whether those pixels differ from the ones the glass shows now.
    /// They often do not: the window is excluded from capture, so each update
    /// of our own layer makes the capture deliver the unchanged desktop once
    /// more. Drawing that would trigger the next such delivery, and the glass
    /// would keep DWM and the GPU busy at the full refresh rate for nothing.
    fn ingest(
        &mut self,
        frame: &ID3D11Texture2D,
        mon_origin: (i32, i32),
        time: i64,
        refresh: i64,
    ) -> windows::core::Result<bool> {
        self.refresh = refresh;
        let Some((cx, cy, cw, ch)) = client_rect_screen(self.hwnd) else {
            return Ok(false);
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { frame.GetDesc(&mut desc) };
        let (fw, fh) = (desc.Width as i32, desc.Height as i32);
        let x0 = (cx - mon_origin.0 - MARGIN).clamp(0, fw);
        let y0 = (cy - mon_origin.1 - MARGIN).clamp(0, fh);
        let x1 = (cx - mon_origin.0 + cw as i32 + MARGIN).clamp(0, fw);
        let y1 = (cy - mon_origin.1 + ch as i32 + MARGIN).clamp(0, fh);
        if x1 <= x0 || y1 <= y0 {
            self.predict = false;
            return Ok(self.src.take().is_some());
        }
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let next = match self.spare.take() {
            Some(s) if s.w == w && s.h == h => s,
            _ => self.new_copy(w, h, desc.Format)?,
        };
        let region = D3D11_BOX {
            left: x0 as u32,
            top: y0 as u32,
            front: 0,
            right: x1 as u32,
            bottom: y1 as u32,
            back: 1,
        };
        unsafe {
            self.context
                .CopySubresourceRegion(&next.tex, 0, 0, 0, 0, frame, 0, Some(&region));
        }
        let next = SrcCopy {
            origin: (x0 + mon_origin.0, y0 + mon_origin.1),
            ..next
        };
        if self.same_as_shown(&next) {
            // `spare` no longer holds the frame before `src`; the motion
            // found from it still holds.
            self.spare = Some(next);
            self.predict &= self.motion_valid;
            return Ok(false);
        }
        unsafe { self.context.GenerateMips(&next.srv) };
        let prev = self.src.replace(next);
        self.src_window = Some((cx, cy, cw, ch));
        self.prev_time = std::mem::replace(&mut self.src_time, time);
        // Predict only from two frames of the same place about a refresh apart.
        // Up to two: a frame is sometimes composed (and stamped) a refresh
        // late, and the next one on time. Content that changes less often
        // than that would be shown ahead of itself.
        self.predict = self.src_time - self.prev_time <= refresh * 9 / 4
            && matches!((&prev, &self.src),
                (Some(p), Some(s)) if p.w == s.w && p.h == s.h && p.origin == s.origin);
        self.motion_valid = false;
        self.spare = prev;
        self.fresh = true;
        Ok(true)
    }

    /// Whether a frame may change what the glass shows: it reports a change
    /// where the glass reads the screen (the window and MARGIN around it, in
    /// the frame's monitor coordinates), or the window moved since `src` was
    /// copied. A region that is exactly the window is our own update coming
    /// back (the window is excluded from the capture, see `ingest`): nothing
    /// behind changed. Anything it cannot tell counts as a change.
    fn changes_near(&self, changed: Option<&[RECT]>, mon_origin: (i32, i32)) -> bool {
        let Some(win) = client_rect_screen(self.hwnd) else {
            return true;
        };
        if self.src.is_none() || Some(win) != self.src_window {
            return true;
        }
        let (cx, cy, cw, ch) = win;
        let (wx, wy, ww, wh) = (cx - mon_origin.0, cy - mon_origin.1, cw as i32, ch as i32);
        let (x0, y0, x1, y1) = (wx - MARGIN, wy - MARGIN, wx + ww + MARGIN, wy + wh + MARGIN);
        let own = RECT {
            left: wx,
            top: wy,
            right: wx + ww,
            bottom: wy + wh,
        };
        changed.map_or(true, |rects| {
            rects
                .iter()
                .any(|r| *r != own && r.left < x1 && r.right > x0 && r.top < y1 && r.bottom > y0)
        })
    }

    /// Called by the settle thread: once nothing new came in for 2.25
    /// refreshes after a predicted draw (a frame a refresh late takes 2),
    /// what is behind has stopped, and the rim (drawn one refresh ahead of
    /// it) is drawn again where it is. While the captured layer fades in, the
    /// glass is drawn again at every refresh that brought no new frame.
    fn settle(&mut self, p: &GlassParams) -> windows::core::Result<()> {
        let settled = self
            .predicted
            .is_some_and(|at| at.elapsed() >= self.settle_after());
        if settled {
            self.predict = false;
        }
        if settled || (self.fading() && self.last_draw.elapsed() >= self.refresh_period()) {
            self.draw(p)?;
        }
        Ok(())
    }

    fn settle_after(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.refresh.max(0) as u64 * 225)
    }

    /// Run the motion passes (MOTION_SHADER) for `src` and the frame before
    /// it, once this frame's constants are set. False if it could not.
    fn estimate_motion(&mut self) -> bool {
        let (Some(src), Some(prev)) = (self.src.as_ref(), self.spare.as_ref()) else {
            return false;
        };
        let (gw, gh) = (src.w.div_ceil(ME_CELL), src.h.div_ceil(ME_CELL));
        if !matches!(&self.motion.gate, Some((w, h, _)) if *w == gw && *h == gh) {
            self.motion.gate = small_target(&self.device, gw, gh, DXGI_FORMAT_R16G16_FLOAT)
                .ok()
                .map(|t| (gw, gh, t));
        }
        let m = &self.motion;
        let Some((_, _, gate)) = m.gate.as_ref() else {
            return false;
        };
        // Start from the shift found for the frame before, if there was one.
        let (last, out) = (&m.out[m.cur], &m.out[1 - m.cur]);
        if m.time != self.prev_time {
            unsafe { self.context.ClearRenderTargetView(&last.rtv, &[0.0; 4]) };
        }
        let s = Some(src.srv.clone());
        let p = Some(prev.srv.clone());
        let read = |t: &Target| Some(t.srv.clone());
        let ctx = &self.context;
        let pass = |ps: &ID3D11PixelShader,
                    rt: &Target,
                    w: u32,
                    h: u32,
                    srvs: [Option<ID3D11ShaderResourceView>; 7]| unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(rt.rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[viewport(w as f32, h as f32)]));
            ctx.PSSetShader(ps, None);
            ctx.PSSetShaderResources(0, Some(&srvs));
            ctx.Draw(3, 0);
        };
        let (cs, fs, bands) = (ME_COARSE_SIDE, ME_FINE_SIDE, ME_BANDS);
        pass(
            &m.coarse_part_ps,
            &m.coarse_part,
            cs,
            cs * bands,
            [s.clone(), p.clone(), None, None, None, None, read(last)],
        );
        pass(
            &m.coarse_sum_ps,
            &m.coarse,
            cs,
            cs,
            [None, None, read(&m.coarse_part), None, None, None, None],
        );
        pass(
            &m.fine_part_ps,
            &m.fine_part,
            fs + 1,
            fs * bands,
            [
                s.clone(),
                p.clone(),
                None,
                read(&m.coarse),
                None,
                None,
                read(last),
            ],
        );
        pass(
            &m.fine_sum_ps,
            &m.fine,
            fs + 1,
            fs,
            [
                None,
                None,
                read(&m.fine_part),
                read(&m.coarse),
                None,
                None,
                None,
            ],
        );
        pass(
            &m.pick_ps,
            out,
            1,
            1,
            [
                None,
                None,
                None,
                read(&m.coarse),
                read(&m.fine),
                None,
                read(last),
            ],
        );
        pass(
            &m.gate_ps,
            gate,
            gw,
            gh,
            [s, p, None, None, None, read(out), None],
        );
        unsafe { ctx.PSSetShaderResources(0, Some(&[None, None, None, None, None, None, None])) };
        self.motion.cur = 1 - self.motion.cur;
        self.motion.time = self.src_time;
        true
    }

    fn new_copy(&self, w: u32, h: u32, format: DXGI_FORMAT) -> windows::core::Result<SrcCopy> {
        let mips = 32 - w.max(h).max(1).leading_zeros();
        let tdesc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: mips,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // Render target: needed to generate the mip chain.
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        };
        let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let mut tex = None;
        let mut srv = None;
        unsafe {
            self.device.CreateTexture2D(&tdesc, None, Some(&mut tex))?;
            let tex_ref = tex.as_ref().ok_or_else(fail)?;
            self.device
                .CreateShaderResourceView(tex_ref, None, Some(&mut srv))?;
        }
        Ok(SrcCopy {
            tex: tex.ok_or_else(fail)?,
            srv: srv.ok_or_else(fail)?,
            w,
            h,
            mips,
            origin: (0, 0),
        })
    }

    /// Compare a fresh copy with the one on screen, on the GPU: an occlusion
    /// query counts the pixels that differ. The answer comes after about
    /// 0.2 ms; a longer wait (the GPU busy with other work) is slept through
    /// on a fence rather than polled. Any failure counts as "changed".
    fn same_as_shown(&mut self, next: &SrcCopy) -> bool {
        let (w, h) = (next.w, next.h);
        let cur_srv = match &self.src {
            Some(c) if c.w == w && c.h == h && c.origin == next.origin => c.srv.clone(),
            _ => return false,
        };
        if !matches!(&self.cmp_rt, Some((rw, rh, _)) if *rw == w && *rh == h) {
            self.cmp_rt = None;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            let mut rtv = None;
            unsafe {
                if self
                    .device
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                    .is_err()
                {
                    return false;
                }
                let Some(tex) = tex else {
                    return false;
                };
                if self
                    .device
                    .CreateRenderTargetView(&tex, None, Some(&mut rtv))
                    .is_err()
                {
                    return false;
                }
            }
            let Some(rtv) = rtv else {
                return false;
            };
            self.cmp_rt = Some((w, h, rtv));
        }
        let Some((_, _, rtv)) = self.cmp_rt.as_ref() else {
            return false;
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: w as f32,
            Height: h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            let ctx = &self.context;
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.OMSetBlendState(None, None, 0xffff_ffff);
            ctx.RSSetViewports(Some(&[viewport]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.cmp_ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(next.srv.clone()), Some(cur_srv)]));
            ctx.Begin(&self.query);
            ctx.Draw(3, 0);
            ctx.End(&self.query);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.OMSetRenderTargets(None, None);
            // The answer comes after 0.1-0.5 ms (measured: 0.19 ms on average
            // while a page scrolls behind): polled for up to SPIN, which
            // answers soonest. Past that the GPU is busy with other work (a
            // game, a video), and the thread sleeps until it is done instead
            // of polling for up to 4 ms at every frame.
            const SPIN: std::time::Duration = std::time::Duration::from_micros(500);
            let limit = std::time::Duration::from_millis(4);
            let started = std::time::Instant::now();
            let mut fence = match self.fence.as_mut() {
                Some(f) => f.signal().then_some(&*f),
                None => {
                    ctx.Flush();
                    None
                }
            };
            loop {
                let mut differing = u64::MAX;
                let polled = ctx.GetData(
                    &self.query,
                    Some(&mut differing as *mut u64 as *mut _),
                    std::mem::size_of::<u64>() as u32,
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
                );
                if polled.is_err() {
                    return false;
                }
                if differing != u64::MAX {
                    return differing == 0;
                }
                let waited = started.elapsed();
                if waited > limit {
                    return false;
                }
                if waited > SPIN {
                    if let Some(f) = fence.take() {
                        if !f.sleep(limit - waited) {
                            return false;
                        }
                        continue;
                    }
                }
                std::hint::spin_loop();
            }
        }
    }
    fn draw(&mut self, p: &GlassParams) -> windows::core::Result<()> {
        let Some((cx, cy, cw, ch)) = client_rect_screen(self.hwnd) else {
            return Ok(());
        };
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        if self.surface.is_none() || (cw, ch) != self.surface_size {
            let surface = unsafe {
                self.dcomp.CreateSurface(
                    cw,
                    ch,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_ALPHA_MODE_PREMULTIPLIED,
                )?
            };
            unsafe { self.visual.SetContent(&surface)? };
            self.surface = Some(surface);
            self.surface_size = (cw, ch);
            self.rtv = None;
        }
        let Some(surface) = self.surface.clone() else {
            return Ok(());
        };

        // The whole surface is redrawn every time. DComp hands out a texture
        // (possibly an atlas) and the offset of our rectangle inside it.
        let mut offset = POINT { x: 0, y: 0 };
        let target: ID3D11Texture2D = unsafe { surface.BeginDraw(None, &mut offset)? };
        let key = target.as_raw() as usize;
        if !matches!(&self.rtv, Some((k, _)) if *k == key) {
            let mut rtv = None;
            let made = unsafe {
                self.device
                    .CreateRenderTargetView(&target, None, Some(&mut rtv))
            };
            match (made, rtv) {
                (Ok(()), Some(rtv)) => self.rtv = Some((key, rtv)),
                (Err(e), _) => {
                    unsafe {
                        let _ = surface.EndDraw();
                    }
                    return Err(e);
                }
                _ => {
                    unsafe {
                        let _ = surface.EndDraw();
                    }
                    return Ok(());
                }
            }
        }
        let rtv = self.rtv.as_ref().map(|(_, v)| v.clone());

        let scale = (unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.0).max(0.5)
            * crate::text_size::page_scale();
        let lens = p.lens.map(|v| v * scale);
        let has_lens = lens[2] > 1.0 && lens[3] > 1.0;
        let now = std::time::Instant::now();
        let fade = match (&self.src, self.first_drawn) {
            (Some(_), Some(at)) => fade_in(now - at + self.refresh_period()),
            (Some(_), None) => {
                self.first_drawn = Some(now);
                self.animate = animations_on();
                fade_in(self.refresh_period())
            }
            (None, _) => 0.0,
        };
        // Without captured pixels nothing redraws the glass at each refresh
        // (`fading`), and a light would stop halfway.
        let sweep = match (&self.src, self.first_drawn) {
            (Some(_), Some(at)) if self.animate => sweep_at(now - at),
            _ => 0.0,
        };
        let (src_origin, src_size, has_frame, top_mip) = match &self.src {
            Some(s) => (
                [(cx - s.origin.0) as f32, (cy - s.origin.1) as f32],
                [s.w as f32, s.h as f32],
                fade,
                s.mips.saturating_sub(1) as f32,
            ),
            None => ([0.0, 0.0], [1.0, 1.0], 0.0, 0.0),
        };
        let c = Constants {
            res: [cw as f32, ch as f32],
            src_origin,
            src_size,
            center: [cw as f32 * 0.5, ch as f32 * 0.5],
            size: [cw as f32, ch as f32],
            radius: p.corner_radius * scale,
            squircle: p.squircle_n,
            bezel: p.z_radius * scale,
            px: scale,
            refract: p.strength / 40.0,
            chroma: p.chroma,
            edge_hl: p.edge_hl,
            spec: p.specular,
            fresnel: p.fresnel,
            distort: p.distortion,
            sat: p.saturation,
            bright: p.brightness,
            tint: p.tint_strength,
            bevel: if p.bevel_mode { 1.0 } else { 0.0 },
            dark: if p.dark { 1.0 } else { 0.0 },
            has_frame,
            blur: p.glass_blur * 0.18,
            opacity: p.opacity,
            top_mip,
            adapt: 1.0,
            sweep,
            thick_r: RIM_THICKNESS,
            gap_r: RIM_GAP,
            prof_p: RIM_PROFILE,
            tone_dark: TONE_DARK,
            tone_light: TONE_LIGHT,
            tone_pow: TONE_POW,
            tone_mip: TONE_MIP,
            predict: if self.predict && has_frame > 0.0 {
                1.0
            } else {
                0.0
            },
            target_off: [offset.x as f32, offset.y as f32],
            lens: if has_lens { lens } else { [0.0; 4] },
            lens_r: p.lens_radius * scale,
            // A quarter of the panel's rim width, at most half its height.
            lens_w: (p.z_radius * 0.25 * scale)
                .max(2.0 * scale)
                .min(lens[3] * 0.5),
            ..Default::default()
        };

        let viewport = D3D11_VIEWPORT {
            TopLeftX: offset.x as f32,
            TopLeftY: offset.y as f32,
            Width: cw as f32,
            Height: ch as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let srv = self.src.as_ref().map(|s| s.srv.clone());
        unsafe {
            let ctx = &self.context;
            ctx.UpdateSubresource(
                &self.cbuf,
                0,
                None,
                &c as *const Constants as *const _,
                0,
                0,
            );
            ctx.OMSetBlendState(None, None, 0xffff_ffff);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            // Tone levels of what is behind: one pixel, a few hundred reads.
            if srv.is_some() {
                let one = D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: 1.0,
                    Height: 1.0,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                ctx.OMSetRenderTargets(Some(&[Some(self.tone.rtv.clone())]), None);
                ctx.RSSetViewports(Some(&[one]));
                ctx.PSSetShader(&self.tone_ps, None);
                ctx.PSSetShaderResources(0, Some(&[srv.clone(), None]));
                ctx.Draw(3, 0);
            }
        }
        // Motion of what is behind, for the rim's prediction (about 0.15 ms of
        // GPU time per frame, and only while it moves at every refresh).
        let predict =
            self.predict && srv.is_some() && (self.motion_valid || self.estimate_motion());
        self.motion_valid = predict;
        let (motion, gate) = match (predict, self.motion.gate.as_ref()) {
            (true, Some((_, _, g))) => (
                Some(self.motion.out[self.motion.cur].srv.clone()),
                Some(g.srv.clone()),
            ),
            _ => (None, None),
        };
        unsafe {
            let ctx = &self.context;
            ctx.OMSetRenderTargets(Some(&[rtv]), None);
            ctx.RSSetViewports(Some(&[viewport]));
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetShaderResources(
                0,
                Some(&[
                    srv,
                    Some(self.tone.srv.clone()),
                    motion,
                    gate,
                    Some(self.tone_prev.srv.clone()),
                ]),
            );
            ctx.Draw(3, 0);
            // Unbind the surface texture before handing it back to DComp, and
            // the small targets before the next passes render into them.
            ctx.PSSetShaderResources(0, Some(&[None, None, None, None, None]));
            ctx.OMSetRenderTargets(None, None);
            surface.EndDraw()?;
            // Shown at DWM's next composition; no vsync wait here.
            self.dcomp.Commit()?;
        }
        // The settle deadline runs from when the last new frame drawn ahead
        // went out (after the GPU work, or a frame a refresh late would find
        // its prediction taken back); a redraw of the same frame (a fade
        // step, new parameters) keeps it.
        let sent = std::time::Instant::now();
        self.predicted = match (predict, self.fresh) {
            (false, _) => None,
            (true, true) => Some(sent),
            (true, false) => self.predicted.or(Some(sent)),
        };
        self.fresh = false;
        self.drawn_fade = fade;
        self.sweeping = sweep > 0.0;
        self.last_draw = sent;
        Ok(())
    }

    fn refresh_period(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.refresh.max(10_000) as u64 * 100)
    }

    /// The captured layer is still fading in (see `first_drawn`), or the light
    /// still passing over the glass.
    fn fading(&self) -> bool {
        self.src.is_some() && (self.drawn_fade < 1.0 || self.sweeping)
    }

    /// When the settle thread is next due: when the prediction is to be taken
    /// back, and a refresh after the last draw while the captured layer fades in.
    fn next_due(&self) -> Option<std::time::Instant> {
        let settle = self.predicted.map(|at| at + self.settle_after());
        let fade = self
            .fading()
            .then(|| self.last_draw + self.refresh_period());
        match (settle, fade) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The capture stopped: drop its pixels, so the next summon never shows a
    /// stale desktop, and keep its tone levels for the next one (what is
    /// behind is often the same again). The glass is redrawn without them.
    fn clear_capture(&mut self, p: &GlassParams) {
        if self.src.is_some() && self.first_drawn.is_some() {
            if let (Ok(to), Ok(from)) = (unsafe { self.tone_prev.rtv.GetResource() }, unsafe {
                self.tone.rtv.GetResource()
            }) {
                unsafe { self.context.CopyResource(&to, &from) };
            }
        }
        self.src = None;
        self.spare = None;
        self.predict = false;
        self.motion_valid = false;
        self.first_drawn = None;
        self.drawn_fade = 0.0;
        self.sweeping = false;
        let _ = self.draw(p);
    }
}

/// How long the captured layer takes to fade in when the capture starts.
/// The capture's first frame comes 20 to 550 ms after it starts (measured),
/// when Windows next serves screen captures, however busy the screen is: no
/// redraw of the glass, the page or another window brings it forward, and a
/// GDI screen read waits for the same moment. Until then the glass shows its
/// lighting without refraction, in the tone of the last capture.
const FADE_IN: std::time::Duration = std::time::Duration::from_millis(120);

/// The fade `t` after the first frame was drawn: eased, 0 to 1 over FADE_IN.
fn fade_in(t: std::time::Duration) -> f32 {
    let x = (t.as_secs_f32() / FADE_IN.as_secs_f32()).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// How long the light takes to pass over the glass once it has appeared.
const SWEEP: std::time::Duration = std::time::Duration::from_millis(650);

/// How far that light has come `t` after the first frame was drawn: quick at
/// first, then slowing down; just over 0 to 1 over SWEEP, and 0 (no light) after.
fn sweep_at(t: std::time::Duration) -> f32 {
    let left = 1.0 - t.as_secs_f32() / SWEEP.as_secs_f32();
    if left <= 0.0 {
        return 0.0;
    }
    (1.0 - left * left).max(1e-3)
}

/// Whether the user left animations on in Windows' accessibility settings.
fn animations_on() -> bool {
    let mut on = windows::core::BOOL(1);
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    on.as_bool()
}

/// Redraw with the current parameters and the last captured pixels.
fn redraw() {
    let Some(n) = NATIVE.get() else {
        return;
    };
    let params = *lock(&n.params);
    if let Some(gpu) = lock(&n.gpu).as_mut() {
        if let Err(e) = gpu.draw(&params) {
            eprintln!("[FromZero] Native glass draw failed: {e}");
            if !gpu.alive() {
                signal_lost(n);
            }
        }
    }
}

/// Wake the recovery thread (`recover_loop`).
fn signal_lost(n: &Native) {
    unsafe {
        let _ = SetEvent(n.lost);
    }
}

/// New look from the settings UI (slider drag, theme switch).
pub fn set_params(params: GlassParams) {
    let Some(n) = NATIVE.get() else {
        return;
    };
    *lock(&n.params) = params;
    redraw();
}

// =============================================
// Capture lifecycle (window shown/focused <-> hidden)
// =============================================

/// Start feeding the rim with live pixels. Idempotent.
pub fn start() -> Result<(), String> {
    let Some(n) = NATIVE.get() else {
        return Err("native glass not initialised".into());
    };
    let mut slot = lock(&n.session);
    let monitor = unsafe { MonitorFromWindow(n.hwnd, MONITOR_DEFAULTTONEAREST) };
    if let Some(s) = slot.as_ref() {
        if s.monitor == monitor {
            return Ok(());
        }
    }
    if let Some(old) = slot.take() {
        n.epoch.fetch_add(1, Ordering::AcqRel);
        close_session(old);
    }
    let (device, rebuilt) =
        ensure_gpu(n, monitor).map_err(|e| format!("glass GPU objects unavailable: {e}"))?;
    if rebuilt {
        // Frames still in flight from the closed session are on the old device.
        n.epoch.fetch_add(1, Ordering::AcqRel);
    }
    let epoch = n.epoch.load(Ordering::Acquire);
    let session = open_session(n, &device, monitor, epoch)
        .map_err(|e| format!("capture start failed: {e}"))?;
    *slot = Some(session);
    Ok(())
}

/// The WinRT device to capture `monitor` with, and whether the GPU objects
/// had to be rebuilt for it, being dead or on the wrong adapter
/// (`Gpu::fits`). New objects are drawn once, without captured pixels.
fn ensure_gpu(n: &Native, monitor: HMONITOR) -> windows::core::Result<(IDirect3DDevice, bool)> {
    let params = *lock(&n.params);
    let mut gpu = lock(&n.gpu);
    if let Some(g) = gpu.as_mut() {
        if g.fits(monitor) {
            return Ok((g.winrt_device.clone(), false));
        }
        eprintln!("[FromZero] Native glass: rebuilding its GPU objects");
    }
    // The old objects go first: a window holds one composition target.
    *gpu = None;
    let mut g = Gpu::new(n.hwnd, n.lost, n.done)?;
    let _ = g.draw(&params);
    let device = g.winrt_device.clone();
    *gpu = Some(g);
    Ok((device, true))
}

/// Waits for device losses (`Native::lost`) and rebuilds.
fn recover_loop(n: &'static Native) {
    loop {
        unsafe {
            WaitForSingleObject(n.lost, INFINITE);
        }
        // Several reports of one loss (the device's own and failed calls)
        // need one rebuild.
        if lock(&n.gpu).as_ref().map_or(true, |g| !g.alive()) {
            recover(n);
        }
    }
}

/// The device is gone (driver update or reset, GPU switched off) or the
/// composition device died (DWM restarted): nothing drawn with them shows any
/// more. Close the capture and drop the dead objects, so that the window shows
/// no glass rather than what is left of it; then build new ones and draw. The
/// capture resumes if it was running and the window is still in use. While
/// the GPU is still resetting the build can fail: it is retried for a few
/// seconds, then left to the next summon (`start` builds what is missing).
fn recover(n: &'static Native) {
    let started = std::time::Instant::now();
    let (running, epoch) = {
        let mut slot = lock(&n.session);
        let epoch = n.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let old = slot.take();
        let running = old.is_some();
        if let Some(old) = old {
            close_session(old);
        }
        (running, epoch)
    };
    *lock(&n.gpu) = None;
    let monitor = unsafe { MonitorFromWindow(n.hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut device = None;
    for wait_ms in [0, 250, 500, 1000, 2000, 4000] {
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        match ensure_gpu(n, monitor) {
            Ok((d, _)) => {
                device = Some(d);
                break;
            }
            Err(e) => eprintln!("[FromZero] Native glass rebuild failed: {e}"),
        }
    }
    let Some(device) = device else {
        return;
    };
    eprintln!(
        "[FromZero] Native glass rebuilt after a device loss in {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    if running {
        let mut slot = lock(&n.session);
        // Not if the window was hidden meanwhile (a stop bumps the epoch).
        if slot.is_none() && n.epoch.load(Ordering::Acquire) == epoch {
            match open_session(n, &device, monitor, epoch) {
                Ok(s) => *slot = Some(s),
                Err(e) => eprintln!("[FromZero] Native glass capture restart failed: {e}"),
            }
        }
    }
}

/// Captures `monitor`. A kept capture item may no longer work (its monitor went
/// away, or Explorer was restarted): then once more with a new one.
fn open_session(
    n: &'static Native,
    device: &IDirect3DDevice,
    monitor: HMONITOR,
    epoch: u64,
) -> windows::core::Result<Session> {
    let kept = lock(&n.item).is_some();
    match try_session(n, device, monitor, epoch) {
        Err(_) if kept => {
            *lock(&n.item) = None;
            try_session(n, device, monitor, epoch)
        }
        opened => opened,
    }
}

fn try_session(
    n: &'static Native,
    device: &IDirect3DDevice,
    monitor: HMONITOR,
    epoch: u64,
) -> windows::core::Result<Session> {
    if !desktop::frame_can_be_hidden() {
        let Some(own) = lock(&n.gpu).as_ref().map(|g| g.device.clone()) else {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        };
        desktop::start(n, own, epoch)?;
        return Ok(Session {
            monitor,
            capture: None,
        });
    }

    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut mi);
    }
    let mon_origin = (mi.rcMonitor.left, mi.rcMonitor.top);
    let mon_size = (
        mi.rcMonitor.right - mi.rcMonitor.left,
        mi.rcMonitor.bottom - mi.rcMonitor.top,
    );
    let refresh = refresh_period(monitor);

    let (item, size) = capture_item(n, monitor, mon_size)?;
    let (pool, session) = capture_objects(device, &item, size)?;

    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetIsBorderRequired(false);
    // Do not throttle: deliver every composed frame (240 Hz panels included).
    let _ = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000 });
    // With each frame, the parts of the screen that changed: a frame that
    // changes nothing near the window (another window's animation, a clock)
    // then costs no copy and no comparison. Windows 11 24H2 and later.
    let dirty = session
        .SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly)
        .is_ok();

    let last_size = Mutex::new(size);
    let token = pool.FrameArrived(&TypedEventHandler::<
        Direct3D11CaptureFramePool,
        windows::core::IInspectable,
    >::new(move |pool, _| {
        if let Some(pool) = pool.as_ref() {
            if let Err(e) = on_frame(n, pool, epoch, mon_origin, refresh, dirty, &last_size) {
                if n.epoch.load(Ordering::Acquire) == epoch {
                    eprintln!("[FromZero] Native glass frame failed: {e}");
                    if lock(&n.gpu).as_ref().is_some_and(|g| !g.alive()) {
                        signal_lost(n);
                    }
                }
            }
        }
        Ok(())
    }))?;
    session.StartCapture()?;
    Ok(Session {
        monitor,
        capture: Some(Capture {
            item,
            pool,
            session,
            token,
        }),
    })
}

/// The capture item for `monitor` and its size. Making one takes about 50 ms,
/// most of a capture start, so it is kept for the next session; a new one is
/// made for another monitor and after a mode change.
fn capture_item(
    n: &Native,
    monitor: HMONITOR,
    mon_size: (i32, i32),
) -> windows::core::Result<(GraphicsCaptureItem, SizeInt32)> {
    let mut kept = lock(&n.item);
    if let Some(k) = kept.as_ref() {
        if k.monitor == monitor && k.mon_size == mon_size {
            return Ok((k.item.clone(), k.size));
        }
    }
    *kept = None;
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
    let size = item.Size()?;
    *kept = Some(KeptItem {
        monitor,
        mon_size,
        size,
        item: item.clone(),
    });
    Ok((item, size))
}

/// A frame pool on `device` for `item` (of `size`), and a capture session on it.
fn capture_objects(
    device: &IDirect3DDevice,
    item: &GraphicsCaptureItem,
    size: SizeInt32,
) -> windows::core::Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession)> {
    let pool =
        Direct3D11CaptureFramePool::CreateFreeThreaded(device, CAPTURE_FORMAT, POOL_BUFFERS, size)?;
    match pool.CreateCaptureSession(item) {
        Ok(session) => Ok((pool, session)),
        Err(e) => {
            let _ = pool.Close();
            Err(e)
        }
    }
}

fn on_frame(
    n: &'static Native,
    pool: &Direct3D11CaptureFramePool,
    epoch: u64,
    mon_origin: (i32, i32),
    refresh: i64,
    dirty: bool,
    last_size: &Mutex<SizeInt32>,
) -> windows::core::Result<()> {
    let frame = pool.TryGetNextFrame()?;
    if n.epoch.load(Ordering::Acquire) != epoch {
        let _ = frame.Close();
        return Ok(());
    }
    let size = frame.ContentSize()?;
    {
        let mut last = lock(last_size);
        if size.Width != last.Width || size.Height != last.Height {
            *last = size;
            let _ = frame.Close();
            return match lock(&n.gpu).as_ref() {
                Some(g) => pool.Recreate(&g.winrt_device, CAPTURE_FORMAT, POOL_BUFFERS, size),
                None => Ok(()),
            };
        }
    }
    let tex: ID3D11Texture2D = unsafe {
        frame
            .Surface()?
            .cast::<IDirect3DDxgiInterfaceAccess>()?
            .GetInterface()?
    };

    let changed = if dirty { changed_parts(&frame) } else { None };
    let shown = Frame {
        picture: &tex,
        origin: mon_origin,
        time: frame.SystemRelativeTime().map(|t| t.Duration).unwrap_or(0),
        refresh,
    };
    show_frame(n, epoch, shown, changed.as_deref(), || {
        let _ = frame.Close();
    })
}

/// Where the frame differs from the one before; None if it cannot be told.
fn changed_parts(frame: &Direct3D11CaptureFrame) -> Option<Vec<RECT>> {
    let rects = frame.DirtyRegions().ok()?;
    (0..rects.Size().ok()?)
        .map(|i| {
            let r = rects.GetAt(i).ok()?;
            Some(RECT {
                left: r.X,
                top: r.Y,
                right: r.X + r.Width,
                bottom: r.Y + r.Height,
            })
        })
        .collect()
}

/// A picture of the screen, or of a part of it.
struct Frame<'a> {
    picture: &'a ID3D11Texture2D,
    /// Where it is on the screen.
    origin: (i32, i32),
    /// When it was made, and the refresh period of the monitor (100 ns).
    time: i64,
    refresh: i64,
}

/// Draws the glass with a new picture of what is behind it, if that changed.
/// `release` gives the picture back, as soon as the glass has its copy.
fn show_frame(
    n: &'static Native,
    epoch: u64,
    frame: Frame,
    changed: Option<&[RECT]>,
    release: impl FnOnce(),
) -> windows::core::Result<()> {
    let params = *lock(&n.params);
    let mut guard = lock(&n.gpu);
    let Some(gpu) = guard.as_mut() else {
        release();
        return Ok(());
    };
    // A stop that ran while we waited for the lock wins; a frame that
    // changes nothing the glass shows is skipped.
    if n.epoch.load(Ordering::Acquire) != epoch || !gpu.changes_near(changed, frame.origin) {
        release();
        return Ok(());
    }
    let changed = gpu.ingest(frame.picture, frame.origin, frame.time, frame.refresh);
    release();
    if changed? {
        gpu.draw(&params)?;
        if gpu.predicted.is_some() || gpu.fading() {
            if let Some(t) = SETTLE.get() {
                t.unpark();
            }
        }
    }
    Ok(())
}

/// The thread that takes the prediction back once what is behind stops, and
/// draws the fade-in steps that no new frame brought.
static SETTLE: OnceLock<std::thread::Thread> = OnceLock::new();

fn settle_loop(n: &'static Native) {
    loop {
        std::thread::park();
        // Sleep until the next deadline (`Gpu::next_due`); a newer frame
        // moves it. (std's sleep is high resolution.) Back to waiting once
        // nothing is due, or when a call did not move the deadline on (it
        // failed, or there was nothing to draw).
        loop {
            let due = lock(&n.gpu).as_ref().and_then(|g| g.next_due());
            let Some(due) = due else {
                break;
            };
            let now = std::time::Instant::now();
            if now < due {
                std::thread::sleep(due - now);
                continue;
            }
            let params = *lock(&n.params);
            let mut guard = lock(&n.gpu);
            let Some(gpu) = guard.as_mut() else {
                break;
            };
            if let Err(e) = gpu.settle(&params) {
                eprintln!("[FromZero] Native glass draw failed: {e}");
                if !gpu.alive() {
                    signal_lost(n);
                }
                break;
            }
            if gpu.next_due().is_some_and(|next| next <= due) {
                break;
            }
        }
    }
}

/// Refresh period of a monitor (100 ns); 60 Hz if unknown.
fn refresh_period(monitor: HMONITOR) -> i64 {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let mut hz = 0;
    unsafe {
        if GetMonitorInfoW(monitor, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm)
                .as_bool()
            {
                hz = dm.dmDisplayFrequency;
            }
        }
    }
    10_000_000 / i64::from(if hz > 1 { hz } else { 60 })
}

fn close_session(s: Session) {
    // Without one, the feeding thread stops with the epoch.
    let Some(s) = s.capture else {
        return;
    };
    let _ = s.pool.RemoveFrameArrived(s.token);
    let _ = s.session.Close();
    let _ = s.pool.Close();
    drop(s.item);
}

/// Stop capturing (window hidden or unfocused). The captured pixels are
/// dropped and the glass is redrawn without them (`Gpu::clear_capture`), so
/// the next summon never flashes a stale desktop.
pub fn stop() {
    let Some(n) = NATIVE.get() else {
        return;
    };
    n.epoch.fetch_add(1, Ordering::AcqRel);
    let old = lock(&n.session).take();
    if let Some(old) = old {
        close_session(old);
    }
    let params = *lock(&n.params);
    if let Some(gpu) = lock(&n.gpu).as_mut() {
        gpu.clear_capture(&params);
    }
}
