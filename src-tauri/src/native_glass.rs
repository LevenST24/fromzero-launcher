//! Native liquid glass (Windows).
//!
//! The page inside the WebView cannot see what is behind its own window, so
//! the WebGL glass has to be fed screen captures through the CPU (staging
//! readback, shared memory, texture upload, Chromium's compositor). That puts
//! it several frames behind the desktop. This module draws the glass natively
//! instead:
//!
//! * A DirectComposition visual is attached to the launcher window *below*
//!   the WebView2 child window and shows a premultiplied-alpha layer.
//! * The flat face of the glass is left transparent. DWM composes the real
//!   desktop through it in the same frame, so it has no latency at all; the
//!   shader only lays a flat tint and light over it, like a sheet of glass on
//!   a screen. (The tint follows the average brightness behind the window, so
//!   the launcher's text stays readable over white pages.)
//! * Only the curved rim, where real glass bends light, needs the pixels
//!   behind the window. They come from Windows.Graphics.Capture on our own
//!   D3D11 device; each new frame is drawn by the GPU straight from the
//!   capture texture and handed to DWM at once. An update that is early
//!   enough is shown in the same refresh as the desktop it was drawn from;
//!   any other one is drawn ahead, to where the desktop has scrolled by the
//!   refresh that shows it (`Timing`). On Windows 10, which would show a
//!   yellow frame around the screen meanwhile, the pixels come from Desktop
//!   Duplication (desktop.rs).
//! * Frames identical to the one on screen (the capture re-delivers the
//!   desktop after each update of our own layer) are detected on the GPU and
//!   skipped, so a still screen costs no drawing at all. While the GPU is
//!   busy with other work, the thread sleeps until the answer is there.
//!
//! The launcher window (including this visual) is excluded from capture, so
//! the glass never sees itself. Its updates reach DWM through the composition
//! swapchain API of Windows 11, or a DirectComposition surface where that does
//! not serve, and never through a DXGI swap chain: FPS overlays that hook its
//! Present (RivaTuner/Afterburner) do not paint themselves onto the launcher.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::Deserialize;
use windows::core::{h, w, IUnknown, Interface, Owned, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureDirtyRegionMode,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{
    HANDLE, HMODULE, HWND, LUID, POINT, PRESENTATION_ERROR_LOST, RECT, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::CompositionSwapchain::{
    IPresentStatusPresentStatistics, IPresentationBuffer, IPresentationFactory,
    IPresentationManager, IPresentationSurface, PresentStatisticsKind_PresentStatus,
    PresentStatus_Canceled,
};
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
    D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS, D3D11_FENCE_FLAG_NONE,
    D3D11_FILTER_ANISOTROPIC, D3D11_QUERY_DESC, D3D11_QUERY_OCCLUSION,
    D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, DCompositionCreateSurfaceHandle, IDCompositionDesktopDevice,
    IDCompositionDevice, IDCompositionSurface, IDCompositionTarget, IDCompositionVisual2,
    COMPOSITION_FRAME_STATS, COMPOSITION_TARGET_ID,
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
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

mod backdrop;
mod desktop;

pub use backdrop::summoned;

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
    _pad1: f32,
    thick_r: f32,
    gap_r: f32,
    prof_p: f32,
    _pad2: f32,
    tone_dark: f32,
    tone_light: f32,
    tone_pow: f32,
    tone_mip: f32,
    predict: f32,
    step: f32,
    last_step: f32,
    changes: f32,
    lens: [f32; 4],
    lens_r: f32,
    lens_w: f32,
    _pad5: [f32; 2],
}

// MOTION_SHADER declares `step` and `last_step` at c11.y and c11.z.
const _: () = assert!(std::mem::offset_of!(Constants, step) == 11 * 16 + 4);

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
Texture2D<float4> gMotion : register(t5);  // PSPick (2x1): xy = shift (px), z = confidence, w
Texture2D<float4> gLast : register(t6);    // the same for the frame before (0, 0, 0, 1 if none)

cbuffer Glass : register(b0)
{
    float2 gRes : packoffset(c0.x);
    float2 gSrcOrigin : packoffset(c0.z);
    float2 gSrcSize : packoffset(c1.x);
    float gStep : packoffset(c11.y);      // refreshes between gPrev and gSrc
    float gLastStep : packoffset(c11.z);  // and between the frames of gLast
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
// the panel on mip `mip` (one in every `step` by `step` texels), counting
// only the samples where the content changed. Each one sits elsewhere in its
// square: on a plain grid, lines of text spaced like the grid show the same
// part of every line to all samples, and shifts a few px apart look alike.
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
        [loop] for (int c0 = 0; lo.x + c0 * step < hi.x; c0++)
        {
            int x = lo.x + c0 * step + (c0 * 5 + r * 7) % step;
            int y = lo.y + r * step + (c0 * 7 + r * 11) % step;
            if (x >= hi.x || y >= hi.y)
                continue;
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

// Centre of the coarse search (mip-3 texels): where the content goes if it
// keeps the speed found last, if that was clear.
int2 centre()
{
    float4 m = gLast.Load(int3(0, 0, 0));
    float further = m.w > 0.5 ? gStep / gLastStep : 1.0;
    return m.z >= 0.5 ? int2(round(m.xy * further / 8.0)) : int2(0, 0);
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

// The shift between the two frames: xy (px), z = confidence, w: timed.
float4 pick()
{
    float coarse;
    int2 bc = best(gCoarse, COARSE_R, coarse);
    float fine;
    int2 bf = best(gFine, FINE_R, fine);
    int2 cf = (centre() + bc) * 8 + bf;   // px
    // w: does the content go further the longer a frame takes (1: the page
    // follows the time and missed a refresh), or as far with every frame (0:
    // the page has its own pace)? Told where two steps took a different time.
    float4 l = gLast.Load(int3(0, 0, 0));
    float timed = l.w;
    if (l.z >= 0.5 && gStep != gLastStep)
        timed = distance(float2(cf), l.xy * gStep / gLastStep) <= distance(float2(cf), l.xy) ? 1.0 : 0.0;
    if (fine >= 1e3 || (cf.x == 0 && cf.y == 0))
        return float4(0.0, 0.0, 0.0, timed);
    // Confidence: the shift must explain the change much better than
    // standing still.
    float ratio = fine / max(gFine.Load(int3(2 * FINE_R + 1, 0, 0)).x, 1e-4);
    // Whole pixels: pages scroll and windows move by whole pixels, and a
    // fraction would only blur the rim.
    return float4(float2(cf), saturate((0.8 - ratio) * 4.0), timed);
}

// Each pick decays the ones before it by this in the recent motion, and by
// TURN where it goes against them (the content turned).
static const float DECAY = 0.7;
static const float TURN = 0.25;

// Texel 0 of the result: the pick. Texel 1: the recent motion, which the
// rim's lead may not outrun (SHADER's speedLimit): sums over the picks so
// far, each weighted by its confidence and by DECAY for every pick since,
// xy = shift (px), z = refreshes, w = 1 + picks; cleared to (0, 0, 0, 1),
// none yet. Where nothing behind the panel changed between the two frames
// right after a step that moved, the content stood still for the step, as
// surely as a shift found: a page that catches up after missing compositions
// moves twice as far in one step as in its time and not at all in the next.
// (Once it rests, the recent motion only fades.)
float4 PSPick(float4 pos : SV_Position) : SV_Target
{
    float4 m = pick();
    if (pos.x < 1.0)
        return m;
    float4 s = gLast.Load(int3(1, 0, 0));
    bool still = gFine.Load(int3(2 * FINE_R + 1, 0, 0)).y < MIN_SAMPLES
        && gLast.Load(int3(0, 0, 0)).z >= 0.5;
    float decay = m.z >= 0.5 && dot(s.xy, m.xy) < 0.0 ? TURN : DECAY;
    float4 add = still ? float4(0.0, 0.0, gStep, 1.0) : m.z * float4(m.xy, gStep, 1.0);
    return float4(s.xyz * decay, 1.0 + (s.w - 1.0) * decay) + add;
}

// One texel per 32 px block of the source: x = gate * weight, y = weight.
// gate: the content there moved with the shift found (1) or not (0);
// weight: how much a shift would show there. Flat blocks weigh nothing, so
// the glass takes the gate of their neighbours.
float4 PSGate(float4 pos : SV_Position) : SV_Target
{
    int2 mv = int2(round(gMotion.Load(int3(0, 0, 0)).xy));
    uint w, h, levels;
    gSrc.GetDimensions(0, w, h, levels);
    int2 dim = int2(w, h);
    int2 cell = int2(pos.xy) * 32;
    // On single pixels: what scrolled by whole pixels matches exactly, fine
    // text too, which a smaller copy would blur differently at every shift.
    float e0 = 0.0;
    float e1 = 0.0;
    float n = 0.0;
    [loop] for (int y = 2; y < 32; y += 4)
    {
        [loop] for (int x = 2; x < 32; x += 4)
        {
            // Odd rows and columns in turns, so that thin lines get hit.
            int2 t = cell + int2(x + ((y >> 2) & 1), y + ((x >> 2) & 1));
            if (t.x < dim.x && t.y < dim.y)
            {
                float a = luma(gSrc.Load(int3(t, 0)).rgb);
                e0 += abs(a - luma(gPrev.Load(int3(t, 0)).rgb));
                e1 += abs(a - luma(gPrev.Load(int3(clamp(t - mv, int2(0, 0), dim - 1), 0)).rgb));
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
// frames with its confidence and the recent motion (2x1, see PSPick), and per
// 32 px block whether the content there moved with it.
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
    float gPad1;
    float gThickR;       // glass thickness at the face, in rim widths (times strength)
    float gGapR;         // air gap under the glass, in rim widths
    float gProfP;        // rim cross-section: superellipse exponent
    float gPad2;
    float gToneDark;     // dark theme: dim what is behind down to this at most
    float gToneLight;    // light theme: lift it up to this at least
    float gTonePow;      // power-mean exponent of the bright and dark levels
    float gToneMip;      // mip level (block size) the levels are measured on
    float gPredict;      // over 0: draw the rim where the moving content will be,
                         // this many times the time between the last two frames on
    float gStep;         // that time, in refreshes
    float gLastStep;     // and the time between the two frames before
    float gChanges;      // how many times the content moves until then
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

// How much of a colour may stay for its linear light (what the contrast of
// text is reckoned with) to be `light` at most.
float dimTo(float3 c, float light)
{
    float l = luma(pow(clamp(c, 1e-3, 1.0), float3(2.2, 2.2, 2.2)));
    return min(1.0, pow(light / max(l, 1e-3), 1.0 / 2.2));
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

// How much of the latest shift m the rim may be drawn on with: no faster
// than the recent motion (texel 1 of gMotion, see MOTION_SHADER's PSPick),
// none against it. One pair of frames can show far more motion than its time
// (a page that missed compositions and then caught up at once); drawn on for
// several refreshes, that threw the rim far ahead. Rather a little late.
float speedLimit(float4 m)
{
    float4 s = gMotion.Load(int3(1, 0, 0));
    float d = dot(m.xy, m.xy);
    if (d <= 0.0 || s.z <= 0.0)
        return 1.0;
    // The recent motion along m, in shifts m.
    float along = dot(s.xy, m.xy) / d;
    // Timed content: px per refresh against the mean px per refresh.
    if (m.w > 0.5)
        return saturate(along * gStep / s.z);
    // Else px per frame against the mean px per frame, and gChanges frames
    // on no further than the mean px per refresh takes it in the time ahead
    // (a pair that caught up looks like content of its own pace, as far with
    // every frame).
    float k = s.w > 1.0 ? along / (s.w - 1.0) : 1.0;
    if (gChanges > 0.0)
        k = min(k, along * gPredict * gStep / (s.z * gChanges));
    return saturate(k);
}

// Prediction: while the content behind moves from frame to frame, a rim that
// is shown with a later one shows the content at screen point p where it
// will be by then, like the live face. Only where the content there really
// moved that way: a static part next to a scrolling one keeps its place.
float2 predictAt(float2 p)
{
    float4 m = gMotion.Load(int3(0, 0, 0));
    if (m.z <= 0.0)
        return 0.0;
    uint gw, gh;
    gGate.GetDimensions(gw, gh);
    float2 g = gGate.SampleLevel(gSamp, (p + gSrcOrigin) / (float2(gw, gh) * 32.0), 0.0).xy;
    float gate = g.y > 0.004 ? saturate(g.x / g.y) : 0.0;
    float k = speedLimit(m);
    float2 shift = round(m.xy * (m.w > 0.5 ? gPredict * k : gChanges * k));
    return -shift * (m.z * gate);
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
    if (gPredict > 0.0 && w > 0.002)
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
            float2 predL = gPredict > 0.0 ? predictAt(px - nl * DL) : 0.0;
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
    // In the light theme the default plain dimming is left out: it greyed
    // white pages and muddied colours. The setting still dims below that.
    float dimA = lerp(0.6 * saturate(-gBright - 0.12), saturate(-gBright), gDark);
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
        if (gDark > 0.5)
        {
            // How bright the bright parts may stay: no more than gToneDark,
            // a step less over white and pale content.
            float goal = gToneDark - 0.09 * smoothstep(0.7, 0.95, lv.x);
            float keep = min(1.0 - dimA, lerp(1.0, goal / max(lv.x, 1e-3), gAdapt));
            // And the light that counts against white text is the linear one:
            // greens and cyans give more of it than their luma says, blues
            // less. The middle between the levels stands for the backdrop.
            keep = min(keep, lerp(1.0, dimTo(0.5 * (lv.x + lv.y) + hue, 0.135), gAdapt));
            // The footer's small text: a little less at the bottom, going by
            // the bright parts, fading upwards.
            float up = halfSize.y - (px.y - gCenter.y);
            float strip = (1.0 - smoothstep(28.0 * gPx, 112.0 * gPx, up)) * step(200.0 * gPx, gSize.y);
            keep = min(keep, lerp(keep, dimTo(lv.x + hue, 0.16), strip * gAdapt));
            float most = lv.x * keep;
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
    float tintA = saturate(gTint) * lerp(0.7, 0.4, gDark);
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
    // (In the light theme the ground is light too: a dark one soiled the
    // lower edge over pale colours.
    // On the rim the dark theme's is lifted a little; its face stays dark.)
    float3 ground = lerp(float3(0.62, 0.66, 0.72),
                         lerp(float3(0.10, 0.11, 0.13), float3(0.24, 0.27, 0.34), saturate(F * 5.0 - 0.2)), gDark);
    float3 env = lerp(ground, float3(0.95, 0.97, 1.0), sky);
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

    // How bright it is under the edge: the edge's inner reflection is
    // stronger over bright content, as a real glass edge concentrates the
    // light passing through.
    float glowGain = 0.7;
    float edgeLum = 0.0;
    if (gHasFrame > 0.0 && d < W)
    {
        float2 at = px + inward * min(Dg, 24.0 * gPx) + pred;
        float l = luma(gSrc.SampleLevel(gSamp, (at + gSrcOrigin) / gSrcSize, 4.0).rgb);
        glowGain = lerp(glowGain, 0.35 + 1.1 * l, gHasFrame);
        edgeLum = l * gHasFrame;
    }

    // Over a bright backdrop a glass edge looks dark, not bright: its steep
    // wall refracts and reflects the darker surroundings. A faint dark line
    // there keeps the panel's outline, where a light line would vanish.
    float onBright = smoothstep(lerp(0.88, 0.55, gDark), lerp(0.99, 0.95, gDark), edgeLum);
    over(P, A, float3(0, 0, 0), lerp(0.16, 0.26, gDark) * onBright * exp(-d / (1.1 * gPx)));

    // The lines of light on the edge. They are mixed in as white, not added:
    // light added to a strong colour clips and shifts its hue (yellow lines
    // on orange). All are thin; a broad haze would read as frosted plastic.
    //  - The polished lip: one even, fine line all round, brighter towards
    //    the key light.
    //  - Just inside it a finer dark line, where the edge turns the view
    //    away from the light; it sets the lip off crisply.
    //  - Light reflected inside the glass by the far wall: a second line
    //    close to the lip, on the side that faces away from the key light.
    //  - The edge's own reflection in the glass: a faint, softer line
    //    further in that follows the outline all round.
    float white_ = 0.0;
    float toward = 0.5 + 0.5 * facing;
    [branch] if (d < 16.0 * gPx)
    {
        float u = d / gPx;
        float under = (u - 1.9) / 0.9;
        over(P, A, float3(0, 0, 0),
             saturate(lerp(0.06, 0.18, gDark) * exp(-under * under) * (0.55 + 0.25 * toward) * gEdgeHL / 0.6));
        float lip = (u - 0.55) / 0.75;
        float second = (u - 2.6) / 0.8;
        float echo = (u - 5.4) / 1.8;
        float away = 1.0 - toward;
        white_ = exp(-lip * lip) * (0.40 + 0.52 * toward * toward + 0.10 * away) * (1.0 - 0.6 * onBright)
               + exp(-second * second) * (0.03 + 0.38 * away * away)
               + exp(-echo * echo) * (0.10 + 0.10 * toward) * lerp(0.7, 1.3, glowGain);
        white_ *= gEdgeHL / 0.6;
    }
    float3 light = 1.0.xxx * (inner * pow(max(facing, 0.0), 1.5) * 0.05 * gEdgeHL);

    // A small bright spot in the corner that faces the light: the key light
    // itself, mirrored where the rounded rim has just the right tilt.
    [branch] if (d < W && gBevel < 0.5)
    {
        float v = 1.0 - saturate(d / W);
        float h = pow(max(1.0 - pow(v, 2.15), 1e-5), 1.0 / 2.15);
        float slope = min(16.0, 0.5 * pow(v / max(h, 0.006), 1.15));
        float3 M = normalize(float3(n2 * slope, 1.0));
        float3 mirrored = reflect(float3(0.0, 0.0, -1.0), M);
        float spot = pow(saturate(dot(mirrored, float3(-0.6117, -0.5757, 0.5426))), 80.0);
        white_ += 0.85 * spot * gSpec / 0.6;
    }

    // On a white page the light theme's glass is nearly white itself: more
    // white would wash out the dark lines that draw its outline there.
    float faint = 1.0 - 0.8 * smoothstep(0.9, 0.99, edgeLum) * (1.0 - gDark)
                            * (1.0 - smoothstep(4.0 * gPx, 24.0 * gPx, d));
    light *= faint;
    over(P, A, 1.0.xxx, min(white_ * faint, 0.97));

    // The search bar slab's own edge: the same fine line, fainter.
    if (dl < WL + 2.0 * gPx)
    {
        float fl = 0.5 + 0.5 * dot(nl, L2);
        float lip = (dl / gPx - 0.55) / 0.75;
        // On white pages a fine dark line in place of the light.
        float white = smoothstep(0.8, 0.98, evenly) * (1.0 - gDark);
        over(P, A, float3(0, 0, 0), 0.16 * white * exp(-dl / gPx) * maskL);
        over(P, A, 1.0.xxx, saturate(exp(-lip * lip) * maskL * (0.16 + 0.22 * fl * fl) * gEdgeHL / 0.6 * (1.0 - 0.8 * white)));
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

/// What the glass is drawn into.
enum Layer {
    /// Buffers of our own that DWM shows in turns (the composition swapchain
    /// API of Windows 11). An update takes less CPU time than through a
    /// surface, DWM can still take it up in the refresh it is working on, and
    /// it tells which refresh showed each one.
    Buffers(Buffers),
    /// A DirectComposition surface (older systems), and the render target
    /// view of the texture it handed out last (it hands out the same few
    /// textures over and over).
    Surface(
        IDCompositionSurface,
        Option<(usize, ID3D11RenderTargetView)>,
    ),
}

struct Buffers {
    manager: IPresentationManager,
    surface: IPresentationSurface,
    list: Vec<(ID3D11RenderTargetView, IPresentationBuffer)>,
    /// `surface` as content for the visual, until the first update is in it.
    content: Option<IUnknown>,
    /// Tells when a composition frame was shown (None: nothing is learned).
    frame_stats: Option<FrameStats>,
    /// The updates whose refresh is not known yet, the oldest first.
    sent: VecDeque<Sent>,
    /// Set once `manager` cannot show anything any more.
    lost: Owned<HANDLE>,
    /// What both APIs know `surface` by.
    _handle: Owned<HANDLE>,
}

/// One on the screen, two on their way there (`Timing::again_at`), one to
/// draw into, and room for those DWM still holds after a later update took
/// their place. With 4, about 100 draws a second at 240 Hz found none free
/// and were put off, and the rim showed later (p95 3 ms); with 8, none.
const BUFFERS: usize = 8;

/// An update handed to DWM, until it is known which refresh showed it.
#[derive(Clone, Copy)]
struct Sent {
    id: u64,
    /// When it was decided on, and when it is on the screen at the latest (on
    /// the clock of the capture's time stamps).
    decided: i64,
    due: i64,
    /// What is behind was moving: DWM then composes at every refresh, the
    /// timing that matters.
    moving: bool,
    /// The composition frame that took it up, once told (`u64::MAX`: none
    /// to learn from).
    frame: Option<u64>,
}

impl Buffers {
    fn new(
        device: &ID3D11Device,
        dcomp: &IDCompositionDesktopDevice,
        w: u32,
        h: u32,
    ) -> windows::core::Result<Self> {
        const COMPOSITIONOBJECT_ALL_ACCESS: u32 = 3;
        let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let factory = presentation_factory(device).ok_or_else(fail)?;
        unsafe {
            let manager = factory.CreatePresentationManager()?;
            // Which composition frame took up each update (or let a later one
            // replace it); about 15 us to read each, and they are read once.
            let frame_stats = frame_stats().filter(|_| {
                manager
                    .EnablePresentStatisticsKind(PresentStatisticsKind_PresentStatus, 1)
                    .is_ok()
            });
            let handle = Owned::new(DCompositionCreateSurfaceHandle(
                COMPOSITIONOBJECT_ALL_ACCESS,
                None,
            )?);
            let surface = manager.CreatePresentationSurface(*handle)?;
            surface.SetAlphaMode(DXGI_ALPHA_MODE_PREMULTIPLIED)?;
            surface.SetSourceRect(&RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            })?;
            let content = dcomp.CreateSurfaceFromHandle(*handle)?;
            let lost = Owned::new(manager.GetLostEvent()?);
            Ok(Buffers {
                manager,
                surface,
                list: Vec::with_capacity(BUFFERS),
                content: Some(content),
                frame_stats,
                sent: VecDeque::new(),
                lost,
                _handle: handle,
            })
        }
    }

    /// Reuse a returned buffer first. Grow up to the same high-refresh
    /// limit only when DWM still owns every buffer we already have.
    fn free(
        &mut self,
        device: &ID3D11Device,
        w: u32,
        h: u32,
    ) -> windows::core::Result<Option<&(ID3D11RenderTargetView, IPresentationBuffer)>> {
        if let Some(i) = self
            .list
            .iter()
            .position(|(_, b)| unsafe { b.IsAvailable().is_ok_and(|free| free != 0) })
        {
            return Ok(self.list.get(i));
        }
        if unsafe { WaitForSingleObject(*self.lost, 0) } == WAIT_OBJECT_0 {
            return Err(PRESENTATION_ERROR_LOST.into());
        }
        if self.list.len() == BUFFERS {
            return Ok(None);
        }
        let fail = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                    as u32,
            };
            let mut tex = None;
            let mut rtv = None;
            device.CreateTexture2D(&desc, None, Some(&mut tex))?;
            let tex = tex.ok_or_else(fail)?;
            device.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
            self.list.push((
                rtv.ok_or_else(fail)?,
                self.manager.AddBufferFromResource(&tex)?,
            ));
        }
        Ok(self.list.last())
    }

    /// Keep an update handed to DWM until it is told which refresh showed it.
    fn sent(&mut self, sent: Sent) {
        if self.frame_stats.is_none() {
            return;
        }
        // (Nothing is told while the window is hidden.)
        if self.sent.len() >= 4 * BUFFERS {
            self.sent.pop_front();
        }
        self.sent.push_back(sent);
    }

    /// The next update made while what is behind moved that DWM has told the
    /// refresh of: when it was decided on, and the time stamp of the refresh
    /// that showed it. DWM is asked only once one is due, since asking takes
    /// about 15 us.
    fn landed(&mut self) -> Option<(i64, i64)> {
        let frame_stats = self.frame_stats?;
        let now = clock();
        if self.sent.front()?.due <= now {
            while let Ok(told) = unsafe { self.manager.GetNextPresentStatistics() } {
                let id = unsafe { told.GetPresentId() };
                // Queued: shown in that composition frame. Skipped: a later
                // update took its place there (measured), so it made that
                // refresh too. Told in order: one before it is told no more.
                let frame = told
                    .cast::<IPresentStatusPresentStatistics>()
                    .ok()
                    .filter(|s| unsafe { s.GetPresentStatus() } != PresentStatus_Canceled)
                    .map_or(u64::MAX, |s| unsafe { s.GetCompositionFrameId() });
                for s in self.sent.iter_mut().take_while(|s| s.id <= id) {
                    if s.frame.is_none() {
                        s.frame = Some(if s.id == id { frame } else { u64::MAX });
                    }
                }
            }
        }
        // The time stamp of that frame's refresh, once DWM has it (a little
        // after it told the frame).
        while let Some(&s) = self.sent.front() {
            let Some(frame) = s.frame else {
                break;
            };
            if s.moving && frame != 0 && frame != u64::MAX {
                let mut stats = COMPOSITION_FRAME_STATS::default();
                let (ids, count) = (std::ptr::null_mut(), std::ptr::null_mut());
                // SAFETY: no targets are asked for.
                if unsafe { frame_stats(frame, &mut stats, 0, ids, count) }.is_ok() {
                    self.sent.pop_front();
                    return Some((s.decided, ticks_to_100ns(stats.targetTime as i64)));
                }
                if now < s.due + 1_000_000 {
                    break;
                }
            }
            self.sent.pop_front();
        }
        None
    }
}

/// Whether the capture can tell which parts of the screen a frame changed
/// (Windows 11 24H2 and later).
fn reports_dirty_regions() -> bool {
    ApiInformation::IsPropertyPresent(
        h!("Windows.Graphics.Capture.GraphicsCaptureSession"),
        h!("DirtyRegionMode"),
    )
    .unwrap_or(false)
}

/// `DCompositionGetStatistics` of dcomp.dll: among others, the refresh a
/// composition frame was made for (its target time, which is also the time
/// stamp of its capture).
type FrameStats = unsafe extern "system" fn(
    u64,
    *mut COMPOSITION_FRAME_STATS,
    u32,
    *mut COMPOSITION_TARGET_ID,
    *mut u32,
) -> HRESULT;

/// Looked up at run time, like `CreatePresentationFactory`.
fn frame_stats() -> Option<FrameStats> {
    unsafe {
        let dll = GetModuleHandleW(w!("dcomp.dll")).ok()?;
        let stats = GetProcAddress(dll, PCSTR(c"DCompositionGetStatistics".as_ptr().cast()))?;
        // SAFETY: the documented signature of that function.
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            FrameStats,
        >(stats))
    }
}

/// `CreatePresentationFactory` of dcomp.dll. It is looked up at run time:
/// Windows 10 does not have it, and the launcher would not start there with
/// an import of it.
fn presentation_factory(device: &ID3D11Device) -> Option<IPresentationFactory> {
    type Create = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT;
    unsafe {
        let dll = GetModuleHandleW(w!("dcomp.dll")).ok()?;
        let create = GetProcAddress(dll, PCSTR(c"CreatePresentationFactory".as_ptr().cast()))?;
        // SAFETY: the documented signature of that function.
        let create: Create = std::mem::transmute(create);
        let mut raw = std::ptr::null_mut();
        create(device.as_raw(), &IPresentationFactory::IID, &mut raw)
            .ok()
            .ok()?;
        if raw.is_null() {
            return None;
        }
        let factory = IPresentationFactory::from_raw(raw);
        (factory.IsPresentationSupported() != 0).then_some(factory)
    }
}

/// Which refresh shows an update of the glass. DWM takes up what it has been
/// handed when it composes, a while before the refresh it composes for: an
/// update that is early enough is shown in the refresh of the very frame it
/// was drawn from, any other one in a later one (several later where the GPU
/// is slow). Where that line runs depends on the system, the GPU and its load,
/// and it moves from refresh to refresh, so it is learned as a band from where
/// the updates landed (`Buffers::landed`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Landing {
    /// An update decided on before this moment, counted from the time stamp of
    /// a refresh (100 ns; negative: before it), makes that refresh; one decided
    /// on after `misses` does not. In between it may do either.
    makes: i64,
    misses: i64,
    /// The latest moment at which an update made its refresh lately, and the
    /// earliest at which one missed it, counted the same way. Each fades away
    /// over about a second of updates; until then the band stays clear of it.
    made: i64,
    missed: i64,
}

impl Landing {
    /// Around where the line was measured first (Windows 11, 240 Hz).
    fn new() -> Self {
        Landing {
            makes: -15_000,
            misses: 5_000,
            made: i64::MIN / 4,
            missed: i64::MAX / 4,
        }
    }

    /// The refreshes in which an update lands at the soonest and at the latest,
    /// counted from one stamped `phase` before it was decided on (0: that one).
    fn lands(&self, phase: i64, refresh: i64) -> (i64, i64) {
        let first = |line: i64| ((phase - line).div_euclid(refresh) + 1).max(0);
        (first(self.misses), first(self.makes))
    }

    /// An update decided on `late` after the time stamp of the refresh that
    /// showed it (before it: negative) made that refresh, and missed the one
    /// before. What agrees with the band narrows it a little; it is widened at
    /// once to take in what contradicts it, and stays so while that is recent.
    /// An update that lands other than the band says shows the rim a refresh
    /// off; one in the band costs a second draw at most (`Timing::plan`).
    fn landed(&mut self, late: i64, refresh: i64) {
        let (little, fade, margin) = (refresh / 80, refresh / 512, refresh / 8);
        let missed = late + refresh;
        self.made = (self.made - fade).max(late);
        self.missed = (self.missed + fade).min(missed);
        if (self.makes..self.misses).contains(&late) {
            self.makes += (late - self.makes) / 16 + little;
        }
        if (self.makes..self.misses).contains(&missed) {
            self.misses -= (self.misses - missed) / 16 + little;
        }
        self.makes = self
            .makes
            .min(self.missed - margin)
            .clamp(-8 * refresh, refresh);
        self.misses = self
            .misses
            .max(self.made + margin)
            .clamp(self.makes, refresh + refresh / 4);
    }
}

/// When what is behind moves next. Content slower than the panel (120 or 60 fps
/// on a 240 Hz one) moves at every few refreshes, and a page that cannot keep
/// up misses some, mostly in a pattern that comes back: what has mostly
/// followed two such steps lately is expected again.
struct Cadence {
    /// The last steps in refreshes, the latest at the end; 0: a pause.
    steps: [u8; 32],
}

impl Cadence {
    /// Anything that takes longer is a pause.
    const LONGEST: i64 = 8;

    fn new() -> Self {
        Cadence { steps: [0; 32] }
    }

    /// What is behind moved, `step` refreshes after the time before.
    fn moved(&mut self, step: i64) {
        self.steps.rotate_left(1);
        if let Some(latest) = self.steps.last_mut() {
            *latest = if step > Self::LONGEST { 0 } else { step as u8 };
        }
    }

    /// The step expected after these two (0: none to be told).
    fn after(&self, before: u8, latest: u8) -> u8 {
        let mut votes = [0; Self::LONGEST as usize + 1];
        // Unless more is known, the next step is like the latest.
        votes[usize::from(latest)] = 1;
        for s in self.steps.windows(3) {
            if (s[0], s[1]) == (before, latest) {
                votes[usize::from(s[2])] += 2;
            }
        }
        let most = votes.iter().max();
        votes.iter().position(|v| Some(v) == most).unwrap_or(0) as u8
    }

    /// When it moves again, and again after that, as far as can be told: in
    /// refreshes after the last time it moved.
    fn changes(&self) -> impl Iterator<Item = i64> + '_ {
        let [.., mut before, mut latest] = self.steps;
        let mut at = 0;
        std::iter::from_fn(move || {
            (before, latest) = (latest, self.after(before, latest));
            at += i64::from(latest);
            (latest > 0).then_some(at)
        })
    }
}

/// What an update of the glass shows: the last frame, moved on to where what
/// is behind will be `ahead` refreshes after it, having moved `changes` times
/// by then (0: as it is).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Plan {
    ahead: i64,
    changes: i64,
}

/// Decides what the rim is to show so that it matches the live face next to
/// it: what is behind the window at the refresh that shows the update. An
/// update that is sure to land in the refresh of its frame shows the frame as
/// it is. One that lands later is drawn ahead to that refresh. If what is
/// behind moves on before the next frame's own update can be on the screen,
/// the glass is drawn again for that change, as soon as an update can only
/// land with it. Nothing waits on a target time: DWM shows an update with a
/// target time up to about 22 ms before it (measured). All times are on the
/// clock of the capture's time stamps (100 ns).
struct Timing {
    /// Refresh period of the monitor captured.
    refresh: i64,
    /// Time stamps of `Gpu::src` and of the changed frame before it (which
    /// `Gpu::spare` holds until the next frame comes in), and the refreshes in
    /// between.
    frame: i64,
    before: i64,
    step: i64,
    cadence: Cadence,
    /// None where nothing tells which refresh showed an update (a surface):
    /// every one is then taken to land a refresh after its frame.
    landing: Option<Landing>,
    /// What is behind moves from frame to frame.
    moving: bool,
    /// `frame` has not been drawn yet.
    fresh: bool,
    /// The refresh after `frame` by which the next frame's own update is on
    /// the screen, if it comes when expected.
    own: i64,
    /// When the glass is to be drawn again for a change.
    again_at: Option<i64>,
    /// When what is behind counts as stopped unless a new frame comes, and
    /// whether the update drawn last is ahead of it.
    stops_at: i64,
    ahead: bool,
}

impl Timing {
    fn new(landing: Option<Landing>) -> Self {
        Timing {
            refresh: 10_000_000 / 60,
            frame: 0,
            before: 0,
            step: 1,
            cadence: Cadence::new(),
            landing,
            moving: false,
            fresh: false,
            own: 0,
            again_at: None,
            stops_at: 0,
            ahead: false,
        }
    }

    /// A frame with something new came in, stamped `stamp`. Its motion can be
    /// told if it shows the `same_place` as the one before.
    fn frame(&mut self, stamp: i64, same_place: bool) {
        self.before = std::mem::replace(&mut self.frame, stamp);
        self.step = ((stamp - self.before + self.refresh / 2) / self.refresh).max(1);
        self.cadence.moved(self.step);
        self.moving = same_place && self.step <= Cadence::LONGEST;
        self.fresh = true;
    }

    /// The refreshes after `frame` in which an update decided on at `now`
    /// lands at the soonest and at the latest.
    fn lands(&self, now: i64) -> (i64, i64) {
        match &self.landing {
            Some(l) => l.lands(now - self.frame, self.refresh),
            None => (1, 1),
        }
    }

    /// When an update decided on at `decided` is on the screen at the latest.
    fn lands_by(&self, decided: i64) -> i64 {
        self.frame + self.lands(decided).1 * self.refresh
    }

    /// An update decided on at `decided` was shown in the refresh stamped
    /// `stamp`.
    fn landed(&mut self, decided: i64, stamp: i64) {
        if let Some(l) = self.landing.as_mut() {
            l.landed(decided - stamp, self.refresh);
        }
    }

    /// What to draw at `now`: what is behind as it will be at the soonest
    /// refresh this update can land in. If what is behind moves on after that,
    /// before the next frame's own update is there, `again_at` is set.
    fn plan(&mut self, now: i64) -> Plan {
        let fresh = std::mem::take(&mut self.fresh);
        self.moving &= fresh || now < self.stops_at;
        self.again_at = None;
        let mut plan = Plan::default();
        if self.moving {
            let (soonest, latest) = self.lands(now);
            // Steps as long as at 60 fps at most: once what is behind stops,
            // the rim is ahead of it for that long.
            let longest = (166_667 + self.refresh * 3 / 4) / self.refresh;
            let mut last = 0;
            for (i, at) in self.cadence.changes().enumerate() {
                if at - last > longest {
                    break;
                }
                last = at;
                if fresh && i == 0 {
                    // The next frame's own update is there by then, if the
                    // frame comes when expected and is drawn no later.
                    self.own = at + latest;
                }
                if at > soonest {
                    // Once an update can only land with this change.
                    if at < self.own {
                        self.again_at = self
                            .landing
                            .map(|l| self.frame + (at - 1) * self.refresh + l.misses);
                    }
                    break;
                }
                plan = Plan {
                    ahead: at,
                    changes: i as i64 + 1,
                };
            }
        }
        self.ahead = plan.ahead > 0;
        plan
    }

    /// The update planned last was handed to DWM at `now`. For a new frame,
    /// the next one is due when what is behind moves again; 1.25 refreshes
    /// later (one that is a refresh late takes 1) it has stopped. Counted from
    /// now, since the GPU may be late with this one.
    fn drawn(&mut self, now: i64, fresh: bool) {
        if fresh {
            let next = self.cadence.changes().next().unwrap_or(0);
            self.stops_at = now + next * self.refresh + self.refresh * 5 / 4;
        }
    }

    /// When the glass is to be drawn next without a new frame: for a change,
    /// or as it is once what is behind has stopped.
    fn due(&self) -> Option<i64> {
        let stop = (self.moving && self.ahead).then_some(self.stops_at);
        [self.again_at, stop].into_iter().flatten().min()
    }

    /// The capture stopped, or its frames show nothing of the window.
    fn stop(&mut self) {
        self.moving = false;
        self.fresh = false;
        self.ahead = false;
        self.again_at = None;
    }
}

/// The clock of the capture's time stamps (100 ns).
fn clock() -> i64 {
    let mut now = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut now) };
    ticks_to_100ns(now)
}

/// A reading of the performance counter, on that clock.
fn ticks_to_100ns(ticks: i64) -> i64 {
    static HZ: OnceLock<i64> = OnceLock::new();
    let hz = *HZ.get_or_init(|| {
        let mut hz = 0;
        let _ = unsafe { QueryPerformanceFrequency(&mut hz) };
        hz.max(1)
    });
    (i128::from(ticks) * 10_000_000 / i128::from(hz)) as i64
}

/// Where one update of the glass is drawn (`Gpu::canvas`).
struct Canvas {
    rtv: ID3D11RenderTargetView,
    /// Where our rectangle lies in the view's texture.
    at: POINT,
    /// The buffer to show (None: the surface takes its texture back).
    buffer: Option<IPresentationBuffer>,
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
    /// Made at the first draw, and again for a new window size (the one
    /// before stays until the new one shows something).
    layer: Option<Layer>,
    old_layer: Option<Layer>,
    layer_size: (u32, u32),
    /// Cleared when buffers do not work here: the surface is used then.
    use_buffers: bool,
    /// Draws in a row that found no free buffer, and when the last one was:
    /// what they would have shown is still to be drawn (`settle`).
    owed: u32,
    owed_at: std::time::Instant,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cbuf: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    /// The backdrop the glass shows now, and the buffer the next frame is
    /// copied into before it is compared with it.
    src: Option<SrcCopy>,
    spare: Option<SrcCopy>,
    /// The window's client rect (screen px) when `src` was copied.
    src_window: Option<ClientRect>,
    cmp_ps: ID3D11PixelShader,
    cmp_rt: Option<(u32, u32, ID3D11RenderTargetView)>,
    query: ID3D11Query,
    /// Frames in a row that differed from the one before (as far as known),
    /// and whether the answer for one that was not waited for is still to be
    /// read (`ingest`).
    changing: u32,
    unread: bool,
    /// Puts the wait for the compare's answer to sleep (None without fences).
    fence: Option<Fence>,
    /// Tone pass: one pixel holding the bright and dark levels of what is
    /// behind the panel, read by the glass pass; and the levels measured last
    /// before the capture stopped, which the glass keeps until new ones fade in.
    tone_ps: ID3D11PixelShader,
    tone: Target,
    tone_prev: Target,
    /// PSTone reads only the current source pixels and this window rectangle.
    /// Fading and motion prediction change the glass, not the measured tone.
    tone_window: Option<ClientRect>,
    /// When the first frame of this capture was drawn: the captured layer
    /// (the rim's refraction, the tone, the glow) fades in from then on, over
    /// FADE_IN. The fade drawn last, and when the last draw was made.
    first_drawn: Option<std::time::Instant>,
    drawn_fade: f32,
    last_draw: std::time::Instant,
    motion: Motion,
    /// The motion targets hold the result for `src` and the frame before it.
    motion_valid: bool,
    /// What the rim is to show, and when to draw it again.
    timing: Timing,
}

/// Changed frames in a row after which the next one is taken to be changed
/// too (`Gpu::ingest`).
const SURE_CHANGING: u32 = 4;

/// Grid sizes of MOTION_SHADER (2 * COARSE_R + 1, 2 * FINE_R + 1, BANDS)
/// and its gate block (px).
const ME_COARSE_SIDE: u32 = 17;
const ME_FINE_SIDE: u32 = 13;
const ME_BANDS: u32 = 8;
const ME_CELL: u32 = 32;
/// Width of the motion result (MOTION_SHADER's PSPick), one row.
const ME_OUT: u32 = 2;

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
    /// The result (ME_OUT texels: the shift found and the recent motion), in
    /// turns: `out[cur]` is the latest (found for the frame captured at
    /// `time`), the other one the one before, which the next search starts
    /// from.
    out: [Target; 2],
    cur: usize,
    time: i64,
    /// Refreshes between the two frames it was found from.
    step: i64,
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

/// The pool and session may be made while Windows brings the launcher to
/// the front. No handler or live capture until the focus and epoch checks.
pub(crate) struct Capture {
    item: GraphicsCaptureItem,
    device: IDirect3DDevice,
    size: SizeInt32,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: Option<i64>,
    dirty: bool,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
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
    /// The first window show and WGC setup compete for the graphics stack.
    /// Later shows can overlap both operations from the start.
    captured_once: AtomicBool,
    /// Only the current summon owns its sender. A later focus event must
    /// neither keep a cancelled worker waiting nor start another capture.
    focus: Mutex<Weak<std::sync::mpsc::Sender<()>>>,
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
    /// Goes off at the glass's next deadline (`schedule`, `settle_loop`).
    timer: HANDLE,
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
    // High resolution where the system has it (Windows 10 1803 and later).
    let make_timer =
        |flags| unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), flags, TIMER_ALL_ACCESS.0) };
    let timer = make_timer(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION).or_else(|_| make_timer(0))?;
    let gpu = Gpu::new(hwnd, lost, done)?;
    let native = Native {
        hwnd,
        gpu: Mutex::new(Some(gpu)),
        session: Mutex::new(None),
        captured_once: AtomicBool::new(false),
        focus: Mutex::new(Weak::new()),
        item: Mutex::new(None),
        params: Mutex::new(params),
        epoch: AtomicU64::new(1),
        lost,
        done,
        timer,
    };
    if NATIVE.set(native).is_err() {
        return Ok(());
    }
    if desktop::frame_can_be_hidden() {
        // On the window thread. A failed registration just leaves the
        // normal signal after set_focus() in charge.
        unsafe {
            let _ = windows::Win32::UI::Shell::SetWindowSubclass(hwnd, Some(focus_message), 1, 0);
        }
    }
    if let Some(n) = NATIVE.get() {
        let _ = std::thread::Builder::new()
            .name("glass-settle".into())
            .spawn(move || settle_loop(n));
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
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
        let adapter = factory
            .as_ref()
            .and_then(|f| unsafe { adapter_for_monitor(f, monitor) });
        // On this thread, though it takes a quarter of a second: NVIDIA's driver
        // looks up a system folder while Windows holds its lock for loading
        // DLLs. Another thread that looks one up meanwhile, and loads a DLL for
        // it, waits for that lock, and neither ever goes on.
        let (device, context) = create_device(adapter.as_ref())?;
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
                small_target(&device, ME_OUT, 1, DXGI_FORMAT_R32G32B32A32_FLOAT)?,
                small_target(&device, ME_OUT, 1, DXGI_FORMAT_R32G32B32A32_FLOAT)?,
            ],
            cur: 0,
            time: 0,
            step: 1,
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
        // Buffers are used where the capture tells our own updates from what
        // is new behind the window (Windows 11 24H2); they were not tried on
        // older systems.
        let come_back = reports_dirty_regions();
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
            layer: None,
            old_layer: None,
            layer_size: (0, 0),
            use_buffers: come_back,
            owed: 0,
            owed_at: std::time::Instant::now(),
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
            changing: 0,
            unread: false,
            fence,
            tone_ps,
            tone,
            tone_prev,
            tone_window: None,
            first_drawn: None,
            drawn_fade: 0.0,
            last_draw: std::time::Instant::now(),
            motion,
            motion_valid: false,
            timing: Timing::new(come_back.then(Landing::new)),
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
/// on the default hardware adapter. Without the driver's own worker threads:
/// NVIDIA's took more CPU time for the glass's few draws per refresh than
/// our calls themselves.
fn create_device(
    adapter: Option<&IDXGIAdapter>,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT
        | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
    let mut device = None;
    let mut context = None;
    unsafe {
        let made = match adapter {
            Some(a) => D3D11CreateDevice(
                a,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                flags,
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
                flags,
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

type ClientRect = (i32, i32, u32, u32);

fn client_rect_screen(hwnd: HWND) -> Option<ClientRect> {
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
    ///
    /// With `dirty`, such a delivery has been told from a change already
    /// (`changes_near`). Then, while one frame after the other differs (a
    /// scroll, a video), the next one is taken to differ too, so that it is
    /// drawn without waiting for the GPU's answer. One in eight is compared
    /// all the same, its answer read at the frame after it; one that did not
    /// differ ends this.
    fn ingest(
        &mut self,
        frame: &ID3D11Texture2D,
        window: ClientRect,
        mon_origin: (i32, i32),
        time: i64,
        refresh: i64,
        dirty: bool,
    ) -> windows::core::Result<bool> {
        self.timing.refresh = refresh;
        let (cx, cy, cw, ch) = window;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { frame.GetDesc(&mut desc) };
        let (fw, fh) = (desc.Width as i32, desc.Height as i32);
        let x0 = (cx - mon_origin.0 - MARGIN).clamp(0, fw);
        let y0 = (cy - mon_origin.1 - MARGIN).clamp(0, fh);
        let x1 = (cx - mon_origin.0 + cw as i32 + MARGIN).clamp(0, fw);
        let y1 = (cy - mon_origin.1 + ch as i32 + MARGIN).clamp(0, fh);
        if x1 <= x0 || y1 <= y0 {
            self.timing.stop();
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
        if self.unread {
            if let Ok(Some(differing)) = self.compared() {
                self.unread = false;
                if differing == 0 {
                    self.changing = 0;
                }
            }
        }
        let same = if dirty && self.changing >= SURE_CHANGING {
            if !self.unread && self.changing % 8 == 0 {
                self.unread = self.start_compare(&next);
            }
            false
        } else {
            self.unread = false;
            self.same_as_shown(&next)
        };
        self.changing = if same {
            0
        } else {
            self.changing.saturating_add(1)
        };
        if same {
            // `spare` no longer holds the frame before `src`; the motion
            // found from it still holds.
            self.spare = Some(next);
            self.timing.moving &= self.motion_valid;
            return Ok(false);
        }
        unsafe { self.context.GenerateMips(&next.srv) };
        let prev = self.src.replace(next);
        self.src_window = Some(window);
        self.tone_window = None;
        // Predict only from two frames of the same place.
        let same_place = matches!((&prev, &self.src),
            (Some(p), Some(s)) if p.w == s.w && p.h == s.h && p.origin == s.origin);
        self.timing.frame(time, same_place);
        self.motion_valid = false;
        self.spare = prev;
        Ok(true)
    }

    /// Whether a frame may change what the glass shows: it reports a change
    /// where the glass reads the screen (the window and MARGIN around it, in
    /// the frame's monitor coordinates), or the window moved since `src` was
    /// copied. A region that is exactly the window (what of it is on the
    /// picture, `size`) is our own update coming back (the window is excluded
    /// from the capture, see `ingest`): nothing behind changed. Anything it
    /// cannot tell counts as a change.
    fn changes_near(
        &self,
        changed: Option<&[RECT]>,
        win: ClientRect,
        mon_origin: (i32, i32),
        size: (i32, i32),
    ) -> bool {
        if self.src.is_none() || Some(win) != self.src_window {
            return true;
        }
        let (cx, cy, cw, ch) = win;
        let (wx, wy, ww, wh) = (cx - mon_origin.0, cy - mon_origin.1, cw as i32, ch as i32);
        let (x0, y0, x1, y1) = (wx - MARGIN, wy - MARGIN, wx + ww + MARGIN, wy + wh + MARGIN);
        let own = RECT {
            left: wx.max(0),
            top: wy.max(0),
            right: (wx + ww).min(size.0),
            bottom: (wy + wh).min(size.1),
        };
        changed.map_or(true, |rects| {
            rects
                .iter()
                .any(|r| *r != own && r.left < x1 && r.right > x0 && r.top < y1 && r.bottom > y0)
        })
    }

    /// Called by the settle thread: draws the glass again when its rim is to
    /// show something else before a new frame comes (`Timing::due`), and,
    /// while the captured layer fades in, at every refresh that brought no new
    /// frame.
    fn settle(&mut self, p: &GlassParams) -> windows::core::Result<()> {
        if self.timing.due().is_some_and(|at| at <= clock())
            || (self.fading() && self.last_draw.elapsed() >= self.refresh_period())
            || (self.owed > 0 && self.owed_at.elapsed() >= self.owed_after())
        {
            self.draw(p)?;
        }
        Ok(())
    }

    /// When to try again after `owed` draws found no free buffer: at the next
    /// refresh, then less and less often while DWM takes none up.
    fn owed_after(&self) -> std::time::Duration {
        self.refresh_period() * (1 << (self.owed.clamp(1, 8) - 1))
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
        // Start from the shift found last, if that was not long ago (none is
        // looked for while the glass is drawn as it is).
        let (last, out) = (&m.out[m.cur], &m.out[1 - m.cur]);
        if self.timing.before - m.time > Cadence::LONGEST * self.timing.refresh {
            unsafe {
                self.context
                    .ClearRenderTargetView(&last.rtv, &[0.0, 0.0, 0.0, 1.0])
            };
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
            ME_OUT,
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
        self.motion.time = self.timing.frame;
        self.motion.step = self.timing.step;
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

    /// Have the GPU compare a fresh copy with the one on screen: an occlusion
    /// query counts the pixels that differ (`compared`). False if it could not
    /// (then the two count as different).
    fn start_compare(&mut self, next: &SrcCopy) -> bool {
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
        }
        true
    }

    /// How many pixels the last compare found to differ; None while the GPU
    /// has not got to it yet.
    fn compared(&self) -> windows::core::Result<Option<u64>> {
        let mut differing = u64::MAX;
        unsafe {
            self.context.GetData(
                &self.query,
                Some(&mut differing as *mut u64 as *mut _),
                std::mem::size_of::<u64>() as u32,
                D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
            )?;
        }
        Ok((differing != u64::MAX).then_some(differing))
    }

    /// Compare a fresh copy with the one on screen and wait for the answer. It
    /// comes after about 0.2 ms; a longer wait (the GPU busy with other work)
    /// is slept through on a fence rather than polled. Any failure counts as
    /// "changed".
    fn same_as_shown(&mut self, next: &SrcCopy) -> bool {
        if !self.start_compare(next) {
            return false;
        }
        // The answer comes after 0.1-0.5 ms (measured: 0.19 ms on average
        // while a page scrolls behind): polled for up to SPIN, which answers
        // soonest. Past that the GPU is busy with other work (a game, a
        // video), and the thread sleeps until it is done instead of polling
        // for up to 4 ms at every frame.
        const SPIN: std::time::Duration = std::time::Duration::from_micros(500);
        let limit = std::time::Duration::from_millis(4);
        let started = std::time::Instant::now();
        let mut signalled = match self.fence.as_mut() {
            Some(f) => f.signal(),
            None => {
                unsafe { self.context.Flush() };
                false
            }
        };
        loop {
            match self.compared() {
                Err(_) => return false,
                Ok(Some(differing)) => return differing == 0,
                Ok(None) => {}
            }
            let waited = started.elapsed();
            if waited > limit {
                return false;
            }
            if waited > SPIN && std::mem::take(&mut signalled) {
                let done = self.fence.as_ref().map(|f| f.sleep(limit - waited));
                if done != Some(true) {
                    return false;
                }
                continue;
            }
            std::hint::spin_loop();
        }
    }

    /// Where to draw the next update for a window of this size. None while
    /// DWM still holds every buffer.
    fn canvas(&mut self, w: u32, h: u32) -> windows::core::Result<Option<Canvas>> {
        if self.layer.is_none() || (w, h) != self.layer_size {
            let mut layer = None;
            if self.use_buffers {
                match Buffers::new(&self.device, &self.dcomp, w, h) {
                    Ok(b) => layer = Some(Layer::Buffers(b)),
                    Err(_) => {
                        self.use_buffers = false;
                        self.timing.landing = None;
                    }
                }
            }
            let layer = match layer {
                Some(l) => l,
                None => unsafe {
                    let surface = self.dcomp.CreateSurface(
                        w,
                        h,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_ALPHA_MODE_PREMULTIPLIED,
                    )?;
                    self.visual.SetContent(&surface)?;
                    Layer::Surface(surface, None)
                },
            };
            self.old_layer = self.layer.replace(layer);
            self.layer_size = (w, h);
        }
        match self.layer.as_mut() {
            Some(Layer::Buffers(b)) => {
                Ok(b.free(&self.device, w, h)?.map(|(rtv, buffer)| Canvas {
                    rtv: rtv.clone(),
                    at: POINT::default(),
                    buffer: Some(buffer.clone()),
                }))
            }
            // The whole surface is redrawn every time. DComp hands out a
            // texture (possibly an atlas) and where our rectangle lies in it.
            Some(Layer::Surface(surface, known)) => {
                let mut at = POINT::default();
                let target: ID3D11Texture2D = unsafe { surface.BeginDraw(None, &mut at)? };
                let key = target.as_raw() as usize;
                let rtv = match known.take() {
                    Some((k, rtv)) if k == key => Ok(Some(rtv)),
                    _ => {
                        let mut rtv = None;
                        unsafe {
                            self.device
                                .CreateRenderTargetView(&target, None, Some(&mut rtv))
                        }
                        .map(|()| rtv)
                    }
                };
                match rtv {
                    Ok(Some(rtv)) => {
                        *known = Some((key, rtv.clone()));
                        let buffer = None;
                        Ok(Some(Canvas { rtv, at, buffer }))
                    }
                    other => {
                        unsafe {
                            let _ = surface.EndDraw();
                        }
                        other.map(|_| None)
                    }
                }
            }
            None => Ok(None),
        }
    }

    /// Hand a drawn update, decided on at `decided`, to DWM, which shows it at
    /// its next composition (no vsync wait here).
    fn show(&mut self, canvas: Canvas, decided: i64) -> windows::core::Result<()> {
        unsafe {
            match (self.layer.as_mut(), canvas.buffer) {
                (Some(Layer::Buffers(b)), Some(buffer)) => {
                    let id = b.manager.GetNextPresentId();
                    b.surface.SetBuffer(&buffer)?;
                    b.manager.Present()?;
                    b.sent(Sent {
                        id,
                        decided,
                        due: self.timing.lands_by(decided),
                        moving: self.timing.moving,
                        frame: None,
                    });
                    if let Some(content) = b.content.take() {
                        self.visual.SetContent(&content)?;
                        self.dcomp.Commit()?;
                    }
                }
                (Some(Layer::Surface(surface, _)), _) => {
                    surface.EndDraw()?;
                    self.dcomp.Commit()?;
                }
                _ => {}
            }
        }
        self.old_layer = None;
        Ok(())
    }

    /// Draw the glass: from `src` as it is, or ahead, to where what is behind
    /// will be when this update is on the screen (`Timing::plan`).
    fn draw(&mut self, p: &GlassParams) -> windows::core::Result<()> {
        if let Some(Layer::Buffers(b)) = self.layer.as_mut() {
            while let Some((decided, stamp)) = b.landed() {
                self.timing.landed(decided, stamp);
            }
        }
        let now = clock();
        let fresh = self.timing.fresh;
        let plan = self.timing.plan(now);
        if let Err(error) = self.render(p, plan, now) {
            self.layer_failed(error, p)?;
        }
        self.timing.drawn(clock(), fresh);
        Ok(())
    }

    /// Draw `src` as `plan` says and hand it to DWM (decided on at `decided`).
    fn render(&mut self, p: &GlassParams, plan: Plan, decided: i64) -> windows::core::Result<()> {
        let Some((cx, cy, cw, ch)) = client_rect_screen(self.hwnd) else {
            return Ok(());
        };
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        let Some(canvas) = self.canvas(cw, ch)? else {
            self.owed = self.owed.saturating_add(1);
            self.owed_at = std::time::Instant::now();
            return Ok(());
        };
        self.owed = 0;
        let offset = canvas.at;

        let scale = (unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.0).max(0.5)
            * crate::text_size::page_scale();
        let lens = p.lens.map(|v| v * scale);
        let has_lens = lens[2] > 1.0 && lens[3] > 1.0;
        let now = std::time::Instant::now();
        let fade = match (&self.src, self.first_drawn) {
            (Some(_), Some(at)) => fade_in(now - at + self.refresh_period()),
            (Some(_), None) => {
                self.first_drawn = Some(now);
                fade_in(self.refresh_period())
            }
            (None, _) => 0.0,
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
            thick_r: RIM_THICKNESS,
            gap_r: RIM_GAP,
            prof_p: RIM_PROFILE,
            tone_dark: TONE_DARK,
            tone_light: TONE_LIGHT,
            tone_pow: TONE_POW,
            tone_mip: TONE_MIP,
            predict: plan.ahead as f32 / self.timing.step as f32,
            step: self.timing.step as f32,
            last_step: self.motion.step as f32,
            changes: plan.changes as f32,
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
            let window = (cx, cy, cw, ch);
            if srv.is_some() && self.tone_window != Some(window) {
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
                self.tone_window = Some(window);
            }
        }
        // Motion of what is behind, for a rim drawn ahead (about 0.15 ms of GPU
        // time per frame).
        let ahead =
            plan.ahead > 0 && srv.is_some() && (self.motion_valid || self.estimate_motion());
        self.motion_valid |= ahead;
        let (motion, gate) = match (ahead, self.motion.gate.as_ref()) {
            (true, Some((_, _, g))) => (
                Some(self.motion.out[self.motion.cur].srv.clone()),
                Some(g.srv.clone()),
            ),
            _ => (None, None),
        };
        unsafe {
            let ctx = &self.context;
            ctx.OMSetRenderTargets(Some(&[Some(canvas.rtv.clone())]), None);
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
            // Unbind the target before handing it to DWM, and the small
            // targets before the next passes render into them.
            ctx.PSSetShaderResources(0, Some(&[None, None, None, None, None]));
            ctx.OMSetRenderTargets(None, None);
        }
        self.show(canvas, decided)?;
        self.last_draw = std::time::Instant::now();
        self.drawn_fade = fade;
        Ok(())
    }

    /// Standby can invalidate the presentation manager while both devices
    /// survive. Replace just the lost layer and its timing samples. Keep the
    /// captured image, fade and shaders. A retry goes straight to render(),
    /// never through draw(), so another loss cannot recurse.
    fn layer_failed(
        &mut self,
        mut error: windows::core::Error,
        p: &GlassParams,
    ) -> windows::core::Result<()> {
        let mut retried = false;
        loop {
            if !self.use_buffers || !self.alive() {
                return Err(error);
            }
            self.layer = None;
            self.old_layer = None;
            if !retry_manager(error.code(), retried) {
                eprintln!("[FromZero] Native glass: buffers failed ({error}), using a surface");
                self.use_buffers = false;
                self.timing.landing = None;
                return self.render(p, Plan::default(), clock());
            }
            self.timing.landing = Some(Landing::new());
            retried = true;
            match self.render(p, Plan::default(), clock()) {
                Ok(()) => return Ok(()),
                Err(e) => error = e,
            }
        }
    }

    fn refresh_period(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.timing.refresh.max(10_000) as u64 * 100)
    }

    /// The captured layer is still fading in (see `first_drawn`).
    fn fading(&self) -> bool {
        self.src.is_some() && self.drawn_fade < 1.0
    }

    /// When the settle thread is next due: when `Timing` says, a refresh after
    /// the last draw while the captured layer fades in, and when a draw that
    /// found no free buffer is to be made.
    fn next_due(&self) -> Option<std::time::Instant> {
        let timing = self.timing.due().map(|at| {
            let left = (at - clock()).max(0) as u64;
            std::time::Instant::now() + std::time::Duration::from_nanos(left * 100)
        });
        let fade = self
            .fading()
            .then(|| self.last_draw + self.refresh_period());
        let owed = (self.owed > 0).then(|| self.owed_at + self.owed_after());
        [timing, fade, owed].into_iter().flatten().min()
    }

    /// The capture stopped: drop its pixels, so the next summon never shows a
    /// stale desktop, and keep its tone levels for the next one (what is
    /// behind is often the same again). The glass is redrawn without them.
    fn clear_capture(&mut self, p: &GlassParams) {
        // Both the native window and the page report a blur. The first
        // clear already replaced the desktop with the untextured glass.
        if self.src.is_none() && self.first_drawn.is_none() && self.owed == 0 {
            return;
        }
        if self.src.is_some() && self.first_drawn.is_some() {
            if let (Ok(to), Ok(from)) = (unsafe { self.tone_prev.rtv.GetResource() }, unsafe {
                self.tone.rtv.GetResource()
            }) {
                unsafe { self.context.CopyResource(&to, &from) };
            }
        }
        self.src = None;
        self.spare = None;
        self.changing = 0;
        self.timing.stop();
        self.motion_valid = false;
        self.first_drawn = None;
        self.drawn_fade = 0.0;
        let _ = self.draw(p);
    }
}

fn retry_manager(error: windows::core::HRESULT, retried: bool) -> bool {
    error == PRESENTATION_ERROR_LOST && !retried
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

/// Redraw with the current parameters and the last captured pixels.
fn redraw() {
    let Some(n) = NATIVE.get() else {
        return;
    };
    let params = *lock(&n.params);
    if let Some(gpu) = lock(&n.gpu).as_mut() {
        match gpu.draw(&params) {
            Ok(()) => schedule(n, gpu),
            Err(e) => {
                eprintln!("[FromZero] Native glass draw failed: {e}");
                if !gpu.alive() {
                    signal_lost(n);
                }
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
pub fn start(prepared: Option<Capture>) -> Result<(), String> {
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
    let session = open_session(n, &device, monitor, epoch, prepared)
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
    schedule(n, &g);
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
            match open_session(n, &device, monitor, epoch, None) {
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
    prepared: Option<Capture>,
) -> windows::core::Result<Session> {
    let kept = lock(&n.item).is_some();
    match try_session(n, device, monitor, epoch, prepared) {
        Err(_) if kept => {
            *lock(&n.item) = None;
            try_session(n, device, monitor, epoch, None)
        }
        opened => opened,
    }
}

/// At tray boot, resolve only the monitor handle Windows needs for the
/// first summon. No frame pool or capture session is kept in the tray.
pub fn prepare_monitor() {
    let Some(n) = NATIVE.get() else { return };
    if !desktop::frame_can_be_hidden() {
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let monitor = unsafe { MonitorFromWindow(n.hwnd, MONITOR_DEFAULTTONEAREST) };
        let (_, size) = monitor_bounds(monitor);
        let _ = capture_item(n, monitor, size);
    });
}

fn monitor_bounds(monitor: HMONITOR) -> ((i32, i32), (i32, i32)) {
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
    (mon_origin, mon_size)
}

/// The launcher already has keyboard focus at WM_SETFOCUS. WebView2 can
/// spend another few refreshes handling it before window.set_focus returns.
pub(crate) fn signal_on_focus(sender: &Arc<std::sync::mpsc::Sender<()>>) {
    if let Some(n) = NATIVE.get() {
        *lock(&n.focus) = Arc::downgrade(sender);
    }
}

fn notify_focus(slot: &Mutex<Weak<std::sync::mpsc::Sender<()>>>) {
    let pending = std::mem::take(&mut *lock(slot));
    if let Some(sender) = pending.upgrade() {
        let _ = sender.send(());
    }
}

unsafe extern "system" fn focus_message(
    hwnd: HWND,
    msg: u32,
    w: windows::Win32::Foundation::WPARAM,
    l: windows::Win32::Foundation::LPARAM,
    id: usize,
    _: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_SETFOCUS};
    if msg == WM_SETFOCUS {
        if let Some(n) = NATIVE.get().filter(|n| n.hwnd == hwnd) {
            notify_focus(&n.focus);
        }
    } else if msg == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(hwnd, Some(focus_message), id);
    }
    DefSubclassProc(hwnd, msg, w, l)
}

/// A focus message only wakes the worker. Check the live desktop state
/// again there, without dispatching back to the window handling that message.
pub(crate) fn has_keyboard_focus() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsChild, IsIconic,
        IsWindowVisible, GUITHREADINFO,
    };
    let Some(n) = NATIVE.get() else { return false };
    let hwnd = n.hwnd;
    let mut gui = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let mut pid = 0;
    // SAFETY: pid and gui outlive the calls. The focused child can be
    // WebView2's. Never accept a foreground window of another process.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        thread != 0
            && pid == std::process::id()
            && GetGUIThreadInfo(thread, &mut gui).is_ok()
            && gui.hwndActive == hwnd
            && !gui.hwndFocus.is_invalid()
            && (gui.hwndFocus == hwnd || IsChild(hwnd, gui.hwndFocus).as_bool())
            && GetForegroundWindow() == hwnd
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
    }
}

/// Whether WGC has yet to start for this process. The caller also checks
/// whether the page has already rested. No locks on the UI thread.
pub fn first_capture_pending() -> bool {
    NATIVE
        .get()
        .is_some_and(|n| !n.captured_once.load(Ordering::Relaxed))
        && desktop::frame_can_be_hidden()
}

/// Called on the pre-warm worker, in parallel with activating the window.
/// Only use an already-known monitor. The normal start handles a new screen,
/// device loss, an expired item or a failed speculative allocation.
pub fn prepare_capture() -> Option<Capture> {
    let n = NATIVE.get()?;
    if !desktop::frame_can_be_hidden() || n.session.try_lock().ok()?.is_some() {
        return None;
    }
    let monitor = unsafe { MonitorFromWindow(n.hwnd, MONITOR_DEFAULTTONEAREST) };
    let (item, size) = {
        let kept = n.item.try_lock().ok()?;
        let k = kept.as_ref().filter(|k| k.monitor == monitor)?;
        (k.item.clone(), k.size)
    };
    let device = n.gpu.try_lock().ok()?.as_ref()?.winrt_device.clone();
    capture_objects(&device, &item, size).ok()
}

fn try_session(
    n: &'static Native,
    device: &IDirect3DDevice,
    monitor: HMONITOR,
    epoch: u64,
    prepared: Option<Capture>,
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

    let (mon_origin, mon_size) = monitor_bounds(monitor);
    let refresh = refresh_period(monitor);

    let (item, size) = capture_item(n, monitor, mon_size)?;
    let mut capture = match prepared {
        Some(c) if c.item == item && c.device == *device && c.size == size => c,
        _ => capture_objects(device, &item, size)?,
    };
    let session = &capture.session;
    let pool = &capture.pool;

    let dirty = capture.dirty;
    let frames = Arc::new(Mutex::new(Frames {
        size,
        waiting: true,
    }));
    let pending = Arc::downgrade(&frames);
    let read = move |pool: &Direct3D11CaptureFramePool, frames: &mut Frames| {
        if let Err(e) = on_frame(n, pool, epoch, mon_origin, refresh, dirty, frames) {
            if n.epoch.load(Ordering::Acquire) == epoch {
                eprintln!("[FromZero] Native glass frame failed: {e}");
                if lock(&n.gpu).as_ref().is_some_and(|g| !g.alive()) {
                    signal_lost(n);
                }
            }
        }
    };
    let token = pool.FrameArrived(&TypedEventHandler::<
        Direct3D11CaptureFramePool,
        windows::core::IInspectable,
    >::new(move |pool, _| {
        if let Some(pool) = pool.as_ref() {
            read(pool, &mut lock(&frames));
        }
        Ok(())
    }))?;
    capture.token = Some(token);
    session.StartCapture()?;
    check_first_frame(n, epoch, pending, read);
    n.captured_once.store(true, Ordering::Relaxed);
    Ok(Session {
        monitor,
        capture: Some(capture),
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
) -> windows::core::Result<Capture> {
    let pool =
        Direct3D11CaptureFramePool::CreateFreeThreaded(device, CAPTURE_FORMAT, POOL_BUFFERS, size)?;
    let session = match pool.CreateCaptureSession(item) {
        Ok(session) => session,
        Err(e) => {
            let _ = pool.Close();
            return Err(e);
        }
    };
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

    Ok(Capture {
        item: item.clone(),
        device: device.clone(),
        size,
        pool,
        session,
        token: None,
        dirty,
    })
}

/// One reader at a time, from dequeue through submission. A delayed event
/// must not draw its older picture over one already drawn by the other path.
struct Frames {
    size: SizeInt32,
    waiting: bool,
}

impl Frames {
    fn try_first(
        slot: &Mutex<Self>,
        current: &AtomicU64,
        epoch: u64,
        read: impl FnOnce(&mut Frames),
    ) {
        // A callback can win after the timer fired but before the worker ran.
        if let Ok(mut frames) = slot.try_lock() {
            if frames.waiting && current.load(Ordering::Acquire) == epoch {
                read(&mut frames);
            }
        }
    }
}

/// WGC can have a picture queued before its first FrameArrived runs. Give
/// the event several refreshes, then try that same pool once. An empty pool
/// still needs Windows to produce a frame. No second capture or polling loop.
fn check_first_frame(
    n: &'static Native,
    epoch: u64,
    pending: Weak<Mutex<Frames>>,
    read: impl FnOnce(&Direct3D11CaptureFramePool, &mut Frames) + Send + 'static,
) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(48)).await;
        let Some(frames) = pending.upgrade() else {
            return;
        };
        if !frames.try_lock().is_ok_and(|f| f.waiting) {
            return;
        }
        // Only a late start queues blocking work. The timer holds neither
        // the pool nor the session alive, even if the window hid at once.
        tauri::async_runtime::spawn_blocking(move || {
            let Some(pool) = n.session.try_lock().ok().and_then(|slot| {
                let capture = slot.as_ref()?.capture.as_ref()?;
                (n.epoch.load(Ordering::Acquire) == epoch).then(|| capture.pool.clone())
            }) else {
                return;
            };
            Frames::try_first(&frames, &n.epoch, epoch, |frames| read(&pool, frames));
        });
    });
}

fn on_frame(
    n: &'static Native,
    pool: &Direct3D11CaptureFramePool,
    epoch: u64,
    mon_origin: (i32, i32),
    refresh: i64,
    dirty: bool,
    frames: &mut Frames,
) -> windows::core::Result<()> {
    if n.epoch.load(Ordering::Acquire) != epoch {
        return Ok(());
    }
    let frame = match pool.TryGetNextFrame() {
        Ok(frame) => Held(frame),
        // An empty pool returns a successful null interface. This can be
        // either the timed check or the event for a frame it already took.
        Err(e) if e.code().is_ok() => return Ok(()),
        Err(e) => return Err(e),
    };
    let frame = &frame.0;
    let size = frame.ContentSize()?;
    if size.Width != frames.size.Width || size.Height != frames.size.Height {
        frames.size = size;
        let _ = frame.Close();
        return match lock(&n.gpu).as_ref() {
            Some(g) => pool.Recreate(&g.winrt_device, CAPTURE_FORMAT, POOL_BUFFERS, size),
            None => Ok(()),
        };
    }
    frames.waiting = false;
    let tex: ID3D11Texture2D = unsafe {
        frame
            .Surface()?
            .cast::<IDirect3DDxgiInterfaceAccess>()?
            .GetInterface()?
    };

    let changed = if dirty { changed_parts(frame) } else { None };
    let shown = Frame {
        picture: &tex,
        size: (size.Width, size.Height),
        origin: mon_origin,
        time: frame.SystemRelativeTime().map(|t| t.Duration).unwrap_or(0),
        refresh,
        tells_own: dirty,
    };
    // `Held` gives the frame back once the glass is on its way.
    show_frame(n, epoch, shown, changed.as_deref(), || ())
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
    size: (i32, i32),
    /// Where it is on the screen.
    origin: (i32, i32),
    /// When it was made, and the refresh period of the monitor (100 ns).
    time: i64,
    refresh: i64,
    /// Our own updates coming back are told from what is new behind the
    /// window (`Gpu::ingest`'s `dirty`).
    tells_own: bool,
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
    let Some(window) = client_rect_screen(gpu.hwnd) else {
        release();
        return Ok(());
    };
    if n.epoch.load(Ordering::Acquire) != epoch
        || !gpu.changes_near(changed, window, frame.origin, frame.size)
    {
        release();
        return Ok(());
    }
    let changed = gpu.ingest(
        frame.picture,
        window,
        frame.origin,
        frame.time,
        frame.refresh,
        frame.tells_own,
    );
    release();
    if changed? {
        gpu.draw(&params)?;
        schedule(n, gpu);
        backdrop::drawn(n, gpu);
    }
    Ok(())
}

/// A capture frame, handed back to its pool when dropped: only once the glass
/// is on its way to the screen, since that alone takes about 0.1 ms.
struct Held(Direct3D11CaptureFrame);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

/// Set the settle thread's timer to the glass's next deadline, if there is
/// one. While frames keep coming, each one moves it on before it goes off.
fn schedule(n: &Native, gpu: &Gpu) {
    let Some(due) = gpu.next_due() else {
        return;
    };
    let left = due.saturating_duration_since(std::time::Instant::now());
    // Relative times are negative, in units of 100 ns.
    let ticks = -(left.as_nanos() as i64 / 100).max(1);
    unsafe {
        let _ = SetWaitableTimer(n.timer, &ticks, 0, None, None, false);
    }
}

/// The thread that draws the glass again when its rim is to show something
/// else before a new frame comes (`Timing::due`), and the fade-in steps that
/// no new frame brought.
fn settle_loop(n: &'static Native) {
    loop {
        unsafe {
            WaitForSingleObject(n.timer, INFINITE);
        }
        let params = *lock(&n.params);
        let mut guard = lock(&n.gpu);
        let Some(gpu) = guard.as_mut() else {
            continue;
        };
        if let Err(e) = gpu.settle(&params) {
            eprintln!("[FromZero] Native glass draw failed: {e}");
            if !gpu.alive() {
                signal_lost(n);
            }
            continue;
        }
        // A deadline that has passed and still stands (there was nothing to
        // draw) is left to the next frame.
        let now = std::time::Instant::now();
        if gpu.next_due().is_some_and(|due| due > now) {
            schedule(n, gpu);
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
    // On Windows 10 the feeding thread stops with the epoch instead.
    drop(s.capture);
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
        schedule(n, gpu);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focus_notification_can_only_wake_the_current_summon_once() {
        let (old, previous) = std::sync::mpsc::channel();
        let old = Arc::new(old);
        let pending = Mutex::new(Arc::downgrade(&old));
        let (current, signal) = std::sync::mpsc::channel();
        let current = Arc::new(current);
        *lock(&pending) = Arc::downgrade(&current);
        notify_focus(&pending);
        notify_focus(&pending);
        assert!(previous.try_recv().is_err());
        assert!(signal.try_recv().is_ok());
        assert!(signal.try_recv().is_err());
    }

    #[test]
    fn cancelling_a_summon_disconnects_the_worker_even_without_focus() {
        let (tx, signal) = std::sync::mpsc::channel();
        let sender = Arc::new(tx);
        let pending = Mutex::new(Arc::downgrade(&sender));
        drop(sender);
        assert_eq!(
            signal.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
        notify_focus(&pending);
    }

    #[test]
    fn late_check_yields_to_a_running_callback_and_a_finished_first_frame() {
        let epoch = AtomicU64::new(5);
        let slot = Mutex::new(Frames {
            size: SizeInt32::default(),
            waiting: true,
        });
        let drawing = lock(&slot);
        Frames::try_first(&slot, &epoch, 5, |_| panic!("callback owns the pool"));
        drop(drawing);
        Frames::try_first(&slot, &epoch, 5, |frames| frames.waiting = false);
        assert!(!lock(&slot).waiting);
        Frames::try_first(&slot, &epoch, 5, |_| panic!("already drawn"));
    }

    #[test]
    fn a_check_from_a_closed_session_cannot_read_a_new_pool() {
        let epoch = AtomicU64::new(6);
        let slot = Mutex::new(Frames {
            size: SizeInt32::default(),
            waiting: true,
        });
        Frames::try_first(&slot, &epoch, 5, |_| panic!("old session"));
        assert!(lock(&slot).waiting);
    }

    #[test]
    fn only_a_lost_presentation_manager_gets_one_retry() {
        assert!(retry_manager(PRESENTATION_ERROR_LOST, false));
        assert!(!retry_manager(PRESENTATION_ERROR_LOST, true));
        assert!(!retry_manager(windows::Win32::Foundation::E_FAIL, false));
    }

    /// One refresh at 240 Hz (100 ns).
    const R: i64 = 41_667;

    /// A small random source, the same in every run.
    struct Rand(u64);

    impl Rand {
        fn below(&mut self, n: i64) -> i64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) % n.max(1) as u64) as i64
        }

        fn range(&mut self, lo: i64, hi: i64) -> i64 {
            lo + self.below(hi - lo)
        }
    }

    /// A compositor: the refresh stamped `k * R` shows the last update decided
    /// on before `k * R + lines[k]`.
    struct Screen {
        lines: Vec<i64>,
    }

    impl Screen {
        /// Each refresh's line somewhere in lo..hi.
        fn new(refreshes: usize, lo: i64, hi: i64, rand: &mut Rand) -> Self {
            let lines = (0..refreshes).map(|_| rand.range(lo, hi)).collect();
            Screen { lines }
        }

        /// The refresh (its number) that shows an update decided on at `t`.
        fn lands(&self, t: i64) -> i64 {
            let mut k = (t.div_euclid(R) - 2).max(0);
            while t >= k * R + self.lines[k as usize] {
                k += 1;
            }
            k
        }
    }

    #[test]
    fn landing_tells_the_refreshes() {
        let l = Landing::new();
        assert_eq!(l.lands(-20_000, R), (0, 0));
        assert_eq!(l.lands(-15_000, R), (0, 1));
        assert_eq!(l.lands(0, R), (0, 1));
        assert_eq!(l.lands(5_000, R), (1, 1));
        assert_eq!(l.lands(R + 10_000, R), (2, 2));
        assert_eq!(l.lands(-3 * R, R), (0, 0));
    }

    /// Updates decided on at phases `from..to` after the time stamp of a
    /// refresh, against lines in `lo..hi`: how many landed before the band
    /// said they could, and how many after.
    fn learn(lo: i64, hi: i64, from: i64, to: i64) -> (usize, usize, Landing) {
        let mut rand = Rand(1);
        let n = 4000;
        let screen = Screen::new(n + 20, lo, hi, &mut rand);
        let mut landing = Landing::new();
        let (mut early, mut late) = (0, 0);
        for i in 0..n as i64 {
            let frame = (i + 5) * R;
            let t = frame + rand.range(from, to);
            let (soonest, latest) = landing.lands(t - frame, R);
            let k = screen.lands(t);
            if i >= 500 {
                early += usize::from(k - (i + 5) < soonest);
                late += usize::from(k - (i + 5) > latest);
            }
            landing.landed(t - k * R, R);
        }
        (early, late, landing)
    }

    #[test]
    fn landing_learns_the_band() {
        for (lo, hi, from, to) in [
            // A sharp line, every update in time.
            (-8_000, -7_999, -12_000, -9_000),
            // Every update a refresh late.
            (-8_000, -7_999, -6_000, -2_000),
            // Either.
            (-12_000, -4_000, -9_000, -5_000),
            // A slow GPU: two or three refreshes late.
            (-2 * R - 8_000, -2 * R - 7_999, -10_000, -6_000),
            // Updates at any time.
            (-12_000, -4_000, -R, R),
        ] {
            let (early, late, l) = learn(lo, hi, from, to);
            println!("lines {lo}..{hi}, updates at {from}..{to}: {early} early, {late} late of 3500, {l:?}");
            assert!(
                early <= 35 && late <= 175,
                "lines {lo}..{hi}, updates at {from}..{to}: {early} early, {late} late, {l:?}"
            );
        }
    }

    #[test]
    fn cadence_tells_the_next_changes() {
        let mut c = Cadence::new();
        for _ in 0..12 {
            c.moved(2);
        }
        assert_eq!(c.changes().take(3).collect::<Vec<_>>(), [2, 4, 6]);
        for s in [1, 2, 1, 2, 1, 2, 1, 2, 1, 2] {
            c.moved(s);
        }
        assert_eq!(c.changes().take(4).collect::<Vec<_>>(), [1, 3, 4, 6]);
        c.moved(20);
        assert_eq!(c.changes().next(), None);
    }

    /// What a run of the glass against a simulated screen showed.
    #[derive(Debug)]
    struct Run {
        /// Refreshes (after the first quarter) whose rim showed what is behind
        /// half a refresh or more later than the live face, or earlier.
        ahead: usize,
        behind: usize,
        refreshes: usize,
        /// Updates drawn per frame.
        draws: f64,
        /// Mean time between the content the rim shows and the live face's
        /// (ms), as the probe measures it.
        error_ms: f64,
        /// Refreshes whose rim was 30 ms or more ahead of the live face.
        far_ahead: usize,
    }

    /// How the content behind moves and is captured.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Content {
        /// It moves at every step and every move is captured (the steps in
        /// turn).
        Steps,
        /// The same, the steps drawn at random from the ones given.
        Random,
        /// It moves at every refresh, but only the frames at random steps are
        /// captured (a 240 fps page while the capture gets every 2nd or 3rd
        /// composition); the glass draws it ahead by the time.
        Timed,
        /// The same, but the page is uneven (see `uneven`): a pair of frames
        /// can show several times the motion of its time. `limit`: the rim's
        /// lead is held to the recent motion (MOTION_SHADER's PSPick,
        /// SHADER's speedLimit), as it is; else drawn on from the last pair
        /// alone.
        Uneven { limit: bool },
    }

    /// The decay of the recent motion, as the shader has it.
    fn decay() -> f64 {
        MOTION_SHADER
            .split("static const float DECAY = ")
            .nth(1)
            .and_then(|s| s.split(';').next())
            .and_then(|s| s.trim().parse().ok())
            .expect("DECAY in MOTION_SHADER")
    }

    /// The time what the page shows at each refresh is of (100 ns), for a
    /// page drawn on one GPU and shown by another (as recorded on a laptop):
    /// `newer` refreshes in 100 show a frame three refreshes newer than the
    /// usual ones, `older` in 100 one a refresh older, and what was shown
    /// stays until the page's time passes it. A frame can then come in with
    /// five refreshes of motion after two, and the next one with none.
    fn uneven(refreshes: usize, newer: i64, older: i64, rand: &mut Rand) -> Vec<i64> {
        let mut shows = vec![0; refreshes];
        for v in 1..refreshes {
            let r = rand.below(100);
            let off = match r < newer {
                true => 3 * R,
                false if r < newer + older => -R,
                false => 0,
            };
            shows[v] = shows[v - 1].max(v as i64 * R + off);
        }
        shows
    }

    /// `Timing` against `screen`, for content that moves as `content` says,
    /// at `steps` refreshes, its frames coming in `arrive` after their time
    /// stamps, the settle thread waking up `slack` after it is due. Every
    /// update shows the content it plans for (the motion search is right).
    /// `off` frames in 1000 are stamped a refresh early or late.
    fn run(
        screen: &Screen,
        steps: &[i64],
        arrive: (i64, i64),
        slack: i64,
        frames: usize,
        content: Content,
        off: i64,
    ) -> Run {
        let mut rand = Rand(2);
        let mut pick = Rand(4);
        let mut timing = Timing::new(Some(Landing::new()));
        timing.refresh = R;
        let mut k = 10;
        let stamps: Vec<i64> = (0..frames)
            .map(|j| {
                k += match content {
                    Content::Steps => steps[j % steps.len()],
                    _ => steps[pick.below(steps.len() as i64) as usize],
                };
                k * R
            })
            .collect();
        // The time what the page shows at each refresh is of. A frame that
        // shows nothing new still comes in as new while the content keeps
        // changing (the glass does not wait to compare it then).
        let page = match content {
            Content::Uneven { .. } => uneven(k as usize + 1, 8, 24, &mut Rand(6)),
            _ => (0..=k).map(|v| v * R).collect(),
        };
        let shows = |s: i64| page[(s / R) as usize];
        // The time stamps as the capture tells them (the frames still show
        // their own time).
        let mut told: Vec<i64> = Vec::with_capacity(frames);
        for &s in &stamps {
            let e = match pick.below(1000) < off {
                true => [-R, R][pick.below(2) as usize],
                false => 0,
            };
            let before = told.last().copied().unwrap_or(i64::MIN);
            told.push(if s + e > before { s + e } else { s });
        }
        let arrivals: Vec<i64> = stamps
            .iter()
            .map(|s| s + rand.range(arrive.0, arrive.1))
            .collect();
        // Updates: when decided on, the refresh that shows them, the time the
        // content they show is of.
        let mut shown: Vec<(i64, i64, i64)> = Vec::new();
        let mut untold: Vec<(i64, i64)> = Vec::new();
        let (mut next, mut cur, mut last) = (0, 0, i64::MIN);
        // The recent motion (the shader's texel 1: time moved, refreshes),
        // whether the last pair moved, and how much of the last pair's speed
        // the rim takes.
        let (decay, mut moved, mut took, mut limit) = (decay(), 0.0, 0.0, 1.0);
        let mut moving = false;
        loop {
            let arrival = arrivals.get(next).copied();
            let wake = timing.due().map(|at| at + slack);
            let (now, new) = match (arrival, wake) {
                (Some(a), Some(w)) if w < a => (w, false),
                (Some(a), _) => (a, true),
                (None, Some(w)) => (w, false),
                (None, None) => break,
            };
            assert!(now > last, "no progress at {now}");
            last = now;
            // What DWM has told by now.
            untold.retain(|&(decided, stamp)| {
                let told = stamp <= now;
                if told {
                    timing.landed(decided, stamp);
                }
                !told
            });
            if new {
                timing.frame(told[next], true);
                cur = next;
                next += 1;
                if cur > 0 {
                    // As PSPick: a shift found counts, and so does a step that
                    // shows nothing new right after one that moved.
                    let d = (shows(stamps[cur]) - shows(stamps[cur - 1])) as f64;
                    let step = timing.step as f64;
                    moved *= decay;
                    took *= decay;
                    if d != 0.0 || moving {
                        moved += d;
                        took += step;
                    }
                    moving = d != 0.0;
                    limit = match content {
                        Content::Uneven { limit: false } => 1.0,
                        _ if d != 0.0 => (moved / took / (d / step)).clamp(0.0, 1.0),
                        _ => 1.0,
                    };
                }
            }
            let plan = timing.plan(now);
            let k = screen.lands(now);
            let of = match content {
                // The shader moves the motion found on by `ahead` over the
                // step it was found over, as told, held to the recent motion.
                Content::Timed | Content::Uneven { .. } if cur > 0 => {
                    let d = shows(stamps[cur]) - shows(stamps[cur - 1]);
                    let lead = d as f64 * plan.ahead as f64 / timing.step as f64 * limit;
                    shows(stamps[cur]) + lead.round() as i64
                }
                Content::Timed | Content::Uneven { .. } => shows(stamps[cur]),
                _ => stamps[(cur + plan.changes as usize).min(frames - 1)],
            };
            shown.push((now, k, of));
            if timing.moving {
                untold.push((now, k * R));
            }
            timing.drawn(now, new);
        }
        let (from, to) = (stamps[frames / 4] / R, stamps[frames - 1] / R);
        let mut on_screen = None;
        let mut u = 0;
        let mut r = Run {
            ahead: 0,
            behind: 0,
            refreshes: (to - from) as usize,
            draws: shown.len() as f64 / frames as f64,
            error_ms: 0.0,
            far_ahead: 0,
        };
        let mut error = 0;
        for v in 0..to {
            while u < shown.len() && shown[u].1 <= v {
                on_screen = Some(shown[u].2);
                u += 1;
            }
            let live = match content {
                Content::Timed | Content::Uneven { .. } => shows(v * R),
                _ => match stamps.partition_point(|&s| s <= v * R) {
                    0 => continue,
                    n => stamps[n - 1],
                },
            };
            match on_screen {
                Some(c) if v >= from => {
                    error += (c - live).abs();
                    if c - live >= 300_000 {
                        r.far_ahead += 1;
                    }
                    if c - live >= R / 2 {
                        r.ahead += 1;
                    } else if live - c >= R / 2 {
                        r.behind += 1;
                    }
                }
                _ => {}
            }
        }
        r.error_ms = error as f64 / r.refreshes as f64 / 10_000.0;
        r
    }

    #[test]
    fn rim_shows_what_is_behind_at_its_refresh() {
        let mut rand = Rand(3);
        let frames = 3000;
        for (name, steps, lo, hi, from, to) in [
            (
                "240 fps, in time",
                &[1][..],
                -8_000,
                -7_999,
                -15_000,
                -10_000,
            ),
            ("240 fps, a refresh late", &[1], -8_000, -7_999, -5_000, 0),
            ("240 fps, either", &[1], -10_000, -4_000, -8_000, -6_000),
            (
                "240 fps, slow GPU",
                &[1],
                -2 * R - 8_000,
                -2 * R - 7_999,
                -10_000,
                -6_000,
            ),
            ("120 fps, in time", &[2], -8_000, -7_999, -15_000, -10_000),
            ("120 fps, a refresh late", &[2], -8_000, -7_999, -5_000, 0),
            ("120 fps, either", &[2], -10_000, -4_000, -8_000, -6_000),
            ("60 fps, either", &[4], -10_000, -4_000, -8_000, -6_000),
            ("60 fps, a refresh late", &[4], -8_000, -7_999, -5_000, 0),
            (
                "steps 2 2 1, either",
                &[2, 2, 1],
                -10_000,
                -4_000,
                -8_000,
                -6_000,
            ),
        ] {
            let refreshes = frames * steps.iter().sum::<i64>() as usize + 100;
            let screen = Screen::new(refreshes, lo, hi, &mut rand);
            let r = run(&screen, steps, (from, to), 3_000, frames, Content::Steps, 0);
            println!("{name}: {r:?}");
            assert!(
                r.ahead == 0 && r.behind * 200 <= r.refreshes && r.draws < 3.0,
                "{name}: {r:?}"
            );
        }
    }

    /// A capture that gets every 2nd or 3rd composition, at random, as the
    /// glass got it on the GPU that does not drive the panel (12-23, display
    /// on, iGPU scan-out: about 100 frames a second at 240 Hz), its frames
    /// coming in in time or up to 9 ms late, some stamped a refresh off.
    #[test]
    fn rim_follows_an_uneven_capture() {
        let mut rand = Rand(5);
        let frames = 3000;
        // Content, lines, arrival, frames in 1000 stamped a refresh off; at
        // most that many refreshes in 100 a frame off, and that error (ms).
        for (content, lo, hi, from, to, off, wrong, error_ms) in [
            (Content::Random, -10_000, -4_000, -8_000, -6_000, 0, 18, 2.2),
            (Content::Random, -4 * R, -3 * R, 20_000, 90_000, 0, 48, 5.5),
            (
                Content::Random,
                -4 * R,
                -3 * R,
                20_000,
                90_000,
                100,
                50,
                6.5,
            ),
            // What moves at every refresh: the rim shows it as of the last
            // change of the capture before it lands (up to two refreshes
            // behind), never ahead of it.
            (Content::Timed, -10_000, -4_000, -8_000, -6_000, 0, 65, 3.6),
            (Content::Timed, -4 * R, -3 * R, 20_000, 90_000, 0, 68, 4.6),
            (Content::Timed, -4 * R, -3 * R, 20_000, 90_000, 100, 72, 7.0),
        ] {
            let screen = Screen::new(frames * 3 + 100, lo, hi, &mut rand);
            let r = run(&screen, &[2, 3], (from, to), 3_000, frames, content, off);
            println!(
                "{content:?}, lines {lo}..{hi}, frames {from}..{to} late, {off}/1000 off: {r:?}"
            );
            assert!(
                (r.ahead + r.behind) * 100 <= r.refreshes * wrong
                    && r.error_ms <= error_ms
                    && r.draws < 3.0,
                "{content:?}, lines {lo}..{hi}, frames {from}..{to} late, {off}/1000 off: {r:?}"
            );
            if content == Content::Timed && off == 0 {
                assert!(r.ahead * 100 <= r.refreshes, "{r:?}");
            }
        }
    }

    #[test]
    fn rim_is_not_thrown_ahead_by_an_uneven_page() {
        let mut rand = Rand(7);
        let frames = 3000;
        let screen = Screen::new(frames * 3 + 100, -4 * R, -3 * R, &mut rand);
        let with = |limit| {
            let content = Content::Uneven { limit };
            run(
                &screen,
                &[2, 3],
                (20_000, 90_000),
                3_000,
                frames,
                content,
                0,
            )
        };
        let (last_pair, held) = (with(false), with(true));
        println!("drawn on from the last pair alone: {last_pair:?}");
        println!("held to the recent motion: {held:?}");
        // As recorded (the page drawn on another GPU than the one showing
        // it): drawn on from the last pair alone, the rim was 30 ms or more
        // ahead of the live face now and then; held to the recent motion,
        // hardly ever, and not further off on the whole.
        assert!(
            last_pair.far_ahead * 100 >= last_pair.refreshes,
            "{last_pair:?}"
        );
        assert!(held.far_ahead * 1000 <= held.refreshes, "{held:?}");
        assert!(held.error_ms <= last_pair.error_ms + 0.5, "{held:?}");
        assert!(held.draws < 3.0, "{held:?}");
    }

    #[test]
    fn rim_is_drawn_as_it_is_once_what_is_behind_stops() {
        let mut timing = Timing::new(Some(Landing::new()));
        timing.refresh = R;
        let mut now = 0;
        for k in 10..400 {
            timing.frame(k * R, true);
            now = k * R - 7_000;
            timing.plan(now);
            timing.drawn(now, true);
            while let Some(at) = timing.due().filter(|&at| at < (k + 1) * R - 7_000) {
                now = at;
                timing.plan(now);
            }
        }
        // No new frame: what is still due ends with the frame as it is.
        let mut last = Plan::default();
        while let Some(at) = timing.due() {
            assert!(at > now);
            now = at;
            last = timing.plan(now);
        }
        assert_eq!(last, Plan::default());
        assert!(now < 400 * R + 4 * R, "{now}");
    }
}
