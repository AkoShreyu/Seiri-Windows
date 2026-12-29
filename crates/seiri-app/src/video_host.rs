//! Owned popup HWND video host (`MFPlay`) for Preview Pane and Lightbox (`M5-T03`, `RSK-002`).
//!
//! Runs on a dedicated Win32 STA thread (`seiri-video-sta`) with a borderless
//! `WS_POPUP | WS_CLIPCHILDREN` host HWND kept in sync with GPUI bounds, hiding
//! cleanly whenever modals, context menus, or minimized states take precedence.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, E_NOTIMPL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, CreateSolidBrush, DeleteObject, FillRect, HBRUSH, HRGN, InvalidateRect,
    SetWindowRgn,
};
use windows::Win32::Media::MediaFoundation::{
    IMFPMediaPlayer, IMFPMediaPlayerCallback, IMFPMediaPlayerCallback_Impl, MF_VERSION,
    MFP_EVENT_HEADER, MFP_EVENT_TYPE_ERROR, MFP_EVENT_TYPE_MEDIAITEM_CREATED,
    MFP_EVENT_TYPE_MEDIAITEM_SET, MFP_EVENT_TYPE_PLAY, MFP_MEDIAPLAYER_STATE_PLAYING,
    MFP_MEDIAPLAYER_STATE_STOPPED, MFP_OPTION_NO_REMOTE_DESKTOP_OPTIMIZATION,
    MFP_POSITIONTYPE_100NS, MFSTARTUP_FULL,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_HWNDPARENT, GetMessageW,
    HWND_TOP, IsIconic, IsWindow, KillTimer, MSG, PostMessageW, RegisterClassW, SW_HIDE,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, TranslateMessage,
    WINDOW_EX_STYLE, WM_APP, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_CLIPCHILDREN, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, HRESULT, Interface, PCWSTR, implement, s, w};

const WM_APP_CMD: u32 = WM_APP + 42;
const WM_APP_QUIT: u32 = WM_APP + 43;
const PLAY_TIMER: usize = 1;

/// Shared snapshot read by GPUI transport controls.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoSnapshot {
    pub active_path: Option<PathBuf>,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: f32,
    pub muted: bool,
    pub loop_enabled: bool,
    pub error: Option<String>,
    /// MFPlay refused this file (`E_NOTIMPL`, usually AV1). A temporary H.264 copy is being made.
    pub converting: bool,
}

impl Default for VideoSnapshot {
    fn default() -> Self {
        Self {
            active_path: None,
            playing: false,
            position: 0.0,
            duration: 0.0,
            volume: 1.0,
            muted: false,
            loop_enabled: true,
            error: None,
            converting: false,
        }
    }
}

/// Layout bounds + active clip mask captured during GPUI paint for the video slot.
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoSlotBounds {
    pub slot: Bounds<Pixels>,
    pub mask: Bounds<Pixels>,
}

enum VideoCmd {
    Play {
        owner: isize,
        path: PathBuf,
        rect: [i32; 4],
        clip: Option<[i32; 4]>,
    },
    Reposition {
        owner: isize,
        rect: [i32; 4],
        clip: Option<[i32; 4]>,
    },
    SetPlaying(Option<bool>),
    Seek(f64),
    SetSound {
        volume: f32,
        muted: bool,
    },
    SetLoop(bool),
    Hide,
    ReleaseIfMatching(Vec<PathBuf>, mpsc::Sender<()>),
    /// Stop an in-flight H.264 conversion without closing a player that is already open.
    CancelFallback,
    /// MFPlay reported `E_NOTIMPL` for the player created with `serial`.
    Unsupported {
        serial: u64,
    },
    FallbackReady {
        epoch: u64,
        identity: PathBuf,
        temp: PathBuf,
    },
    FallbackFailed {
        epoch: u64,
    },
}

struct StaRuntime {
    tx: Sender<VideoCmd>,
    cmd_hwnd: AtomicIsize,
}

static RUNTIME: OnceLock<StaRuntime> = OnceLock::new();
static SNAPSHOT: OnceLock<Arc<Mutex<VideoSnapshot>>> = OnceLock::new();
static SHOWN_HWND: AtomicIsize = AtomicIsize::new(0);
static SHOWN_OWNER: AtomicIsize = AtomicIsize::new(0);
static VIDEO_EPOCH: AtomicU64 = AtomicU64::new(0);
static TRANSCODE_GEN: AtomicU64 = AtomicU64::new(0);
static SHUTDOWN_SENT: AtomicBool = AtomicBool::new(false);

fn shared_snapshot() -> &'static Arc<Mutex<VideoSnapshot>> {
    SNAPSHOT.get_or_init(|| Arc::new(Mutex::new(VideoSnapshot::default())))
}

#[must_use]
pub fn snapshot() -> VideoSnapshot {
    shared_snapshot()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

/// Extract the Win32 `HWND` integer for a GPUI `Window`.
#[must_use]
pub fn owner_hwnd(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Convert GPUI window-relative `Bounds<Pixels>` to physical screen `[left, top, right, bottom]`.
#[must_use]
pub fn screen_rect(bounds: Bounds<Pixels>, window: &Window) -> Option<[i32; 4]> {
    screen_rect_min(bounds, window, 8.0)
}

fn screen_rect_min(bounds: Bounds<Pixels>, window: &Window, min_px: f32) -> Option<[i32; 4]> {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w < min_px || h < min_px {
        return None;
    }
    let scale = window.scale_factor();
    let origin = window.bounds().origin;
    let left = ((f32::from(origin.x) + f32::from(bounds.origin.x)) * scale).round() as i32;
    let top = ((f32::from(origin.y) + f32::from(bounds.origin.y)) * scale).round() as i32;
    let right = ((f32::from(origin.x) + f32::from(bounds.origin.x) + w) * scale).round() as i32;
    let bottom = ((f32::from(origin.y) + f32::from(bounds.origin.y) + h) * scale).round() as i32;
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

/// Convert captured slot + content-mask bounds into `(full_slot_rect, visible_clip_rect)`.
/// Returns `None` if the slot has not been laid out or is clipped completely out of view.
#[must_use]
pub fn clipped_screen_rects(
    geom: VideoSlotBounds,
    window: &Window,
) -> Option<([i32; 4], Option<[i32; 4]>)> {
    let slot_rect = screen_rect(geom.slot, window)?;
    let mask_w = f32::from(geom.mask.size.width);
    let mask_h = f32::from(geom.mask.size.height);
    if mask_w <= 0.0 || mask_h <= 0.0 {
        return Some((slot_rect, None));
    }
    let visible = geom.slot.intersect(&geom.mask);
    let clip_rect = screen_rect_min(visible, window, 4.0)?;
    let clip_opt = (clip_rect != slot_rect).then_some(clip_rect);
    Some((slot_rect, clip_opt))
}

fn ensure_runtime() -> &'static StaRuntime {
    RUNTIME.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<VideoCmd>();
        let (hwnd_tx, hwnd_rx) = mpsc::sync_channel::<isize>(1);
        let _ = std::thread::Builder::new()
            .name("seiri-video-sta".to_string())
            .spawn(move || sta_thread_main(rx, hwnd_tx));
        let hwnd = hwnd_rx.recv().unwrap_or(0);
        StaRuntime {
            tx,
            cmd_hwnd: AtomicIsize::new(hwnd),
        }
    })
}

fn send_cmd(cmd: VideoCmd) -> bool {
    if SHUTDOWN_SENT.load(Ordering::SeqCst) {
        return false;
    }
    let rt = ensure_runtime();
    if rt.tx.send(cmd).is_err() {
        return false;
    }
    let hwnd_raw = rt.cmd_hwnd.load(Ordering::SeqCst);
    if hwnd_raw != 0 {
        #[expect(unsafe_code, reason = "PostMessageW wakes the STA message loop")]
        // SAFETY: `hwnd_raw` is a valid HWND created on `seiri-video-sta` with `WM_APP_CMD`.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
                WM_APP_CMD,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    true
}

pub fn play_or_attach(owner: isize, path: &Path, rect: [i32; 4], clip: Option<[i32; 4]>) {
    VIDEO_EPOCH.fetch_add(1, Ordering::SeqCst);
    SHOWN_OWNER.store(owner, Ordering::SeqCst);
    send_cmd(VideoCmd::Play {
        owner,
        path: path.to_path_buf(),
        rect,
        clip,
    });
}

pub fn reposition(owner: isize, rect: [i32; 4], clip: Option<[i32; 4]>) {
    if SHOWN_HWND.load(Ordering::SeqCst) == 0 {
        return;
    }
    SHOWN_OWNER.store(owner, Ordering::SeqCst);
    send_cmd(VideoCmd::Reposition { owner, rect, clip });
}

pub fn toggle() {
    send_cmd(VideoCmd::SetPlaying(None));
}

pub fn seek(fraction: f64) {
    send_cmd(VideoCmd::Seek(fraction.clamp(0.0, 1.0)));
}

pub fn set_sound(volume: f32, muted: bool) {
    send_cmd(VideoCmd::SetSound {
        volume: volume.clamp(0.0, 1.0),
        muted,
    });
}

pub fn set_loop(loop_enabled: bool) {
    if let Ok(mut s) = shared_snapshot().lock() {
        s.loop_enabled = loop_enabled;
    }
    send_cmd(VideoCmd::SetLoop(loop_enabled));
}

/// Immediately hide the overlay HWND (safe under modals, context menus, and collapse).
pub fn hide_immediate() {
    if SHOWN_HWND.load(Ordering::SeqCst) == 0 && SHOWN_OWNER.load(Ordering::SeqCst) == 0 {
        return;
    }
    VIDEO_EPOCH.fetch_add(1, Ordering::SeqCst);
    SHOWN_OWNER.store(0, Ordering::SeqCst);
    let hwnd_raw = SHOWN_HWND.load(Ordering::SeqCst);
    if hwnd_raw != 0 {
        #[expect(
            unsafe_code,
            reason = "Hide video overlay HWND asynchronously without deadlock"
        )]
        // SAFETY: `hwnd_raw` is a valid tool window HWND created by `seiri-video-sta`.
        unsafe {
            let _ = ShowWindowAsync(HWND(hwnd_raw as *mut _), SW_HIDE);
        }
    }
    if let Some(rt) = RUNTIME.get() {
        let _ = rt.tx.send(VideoCmd::Hide);
        let cmd_hwnd = rt.cmd_hwnd.load(Ordering::SeqCst);
        if cmd_hwnd != 0 {
            #[expect(unsafe_code, reason = "PostMessageW wakes STA thread to pause player")]
            // SAFETY: valid STA HWND.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(cmd_hwnd as *mut _)),
                    WM_APP_CMD,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// Release file handles cleanly before deleting or moving any of `paths`.
pub fn release_paths(paths: &[PathBuf]) {
    if RUNTIME.get().is_none() {
        return;
    }
    let active = snapshot().active_path;
    if !active
        .as_ref()
        .is_some_and(|p| paths.iter().any(|target| p.starts_with(target)))
    {
        return;
    }
    hide_immediate();
    let (done_tx, done_rx) = mpsc::channel();
    send_cmd(VideoCmd::ReleaseIfMatching(paths.to_vec(), done_tx));
    let _ = done_rx.recv_timeout(Duration::from_millis(500));
}

/// Stop an H.264 fallback that is no longer the video on screen. A playing file stays paused.
pub fn cancel_fallback() {
    if !snapshot().converting {
        return;
    }
    send_cmd(VideoCmd::CancelFallback);
}

pub fn shutdown() {
    SHUTDOWN_SENT.store(true, Ordering::SeqCst);
    cancel_transcode();
    let hwnd_raw = SHOWN_HWND.load(Ordering::SeqCst);
    if hwnd_raw != 0 {
        #[expect(unsafe_code, reason = "Hide and signal STA loop exit on shutdown")]
        // SAFETY: valid STA HWND.
        unsafe {
            let _ = ShowWindowAsync(HWND(hwnd_raw as *mut _), SW_HIDE);
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
                WM_APP_QUIT,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// STA thread internals

struct ActivePlayer {
    path: PathBuf,
    mp: IMFPMediaPlayer,
    _cb: IMFPMediaPlayerCallback,
    want_playing: bool,
    pending_start: u32,
    asked_at: Option<(bool, Instant)>,
    volume: f32,
    muted: bool,
    loop_enabled: bool,
}

#[allow(
    unsafe_code,
    reason = "windows::core::implement expands to unsafe COM vtable code on generated _Impl types"
)]
mod cb_impl {
    use super::*;

    #[implement(IMFPMediaPlayerCallback)]
    pub(super) struct PlayerCallback {
        pub(super) path: PathBuf,
        pub(super) hwnd_raw: isize,
        pub(super) serial: u64,
    }

    impl IMFPMediaPlayerCallback_Impl for PlayerCallback_Impl {
        fn OnMediaPlayerEvent(&self, peventheader: *const MFP_EVENT_HEADER) {
            if peventheader.is_null() {
                return;
            }
            // SAFETY: MFPlay supplies a valid `MFP_EVENT_HEADER` pointer for the duration of this call.
            let ev = unsafe { &*peventheader };
            let watched = matches!(
                ev.eEventType,
                MFP_EVENT_TYPE_ERROR
                    | MFP_EVENT_TYPE_MEDIAITEM_CREATED
                    | MFP_EVENT_TYPE_MEDIAITEM_SET
                    | MFP_EVENT_TYPE_PLAY
            );
            if !watched || !ev.hrEvent.is_err() {
                return;
            }
            // AV1 (and some AAC profiles) open, then Play completes with E_NOTIMPL.
            // Ask the STA thread to transcode once. Do not surface that as a hard error yet.
            if super::hresult_not_implemented(ev.hrEvent) {
                super::send_cmd(super::VideoCmd::Unsupported {
                    serial: self.serial,
                });
                if self.hwnd_raw != 0 {
                    // SAFETY: `hwnd_raw` is the live `seiri-video-sta` host window.
                    unsafe {
                        let _ = ShowWindowAsync(HWND(self.hwnd_raw as *mut _), SW_HIDE);
                    }
                }
                return;
            }
            let msg = super::format_mf_video_error(ev.hrEvent);
            if let Ok(mut snap) = super::shared_snapshot().lock()
                && snap.active_path.as_ref() == Some(&self.path)
            {
                snap.playing = false;
                snap.converting = false;
                snap.error = Some(msg);
            }
            if self.hwnd_raw != 0 {
                // SAFETY: `hwnd_raw` is the live `seiri-video-sta` host window.
                unsafe {
                    let _ = ShowWindowAsync(HWND(self.hwnd_raw as *mut _), SW_HIDE);
                    let _ = PostMessageW(
                        Some(HWND(self.hwnd_raw as *mut _)),
                        WM_APP_CMD,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }
}
use cb_impl::PlayerCallback;

fn hresult_not_implemented(hr: HRESULT) -> bool {
    hr == E_NOTIMPL
}

fn format_mf_video_error(hr: HRESULT) -> String {
    let code = hr.0 as u32;
    match code {
        // MF_E_TOPO_CODEC_NOT_FOUND, MF_E_UNSUPPORTED_BYTESTREAM_TYPE, MF_E_UNSUPPORTED_FORMAT
        0xC00D_5212 | 0xC00D_36B4 | 0xC00D_36C4 | 0xC00D_36B2 => {
            "Video codec not installed (e.g. AV1 / HEVC) — install the Windows AV1 Video Extension or click Open"
                .to_string()
        }
        0x8007_0035 => "Cannot access video path (network/UNC error 0x80070035)".to_string(),
        _ => format!("Video playback error (0x{code:08X}) — click Open to play externally"),
    }
}

struct StaState {
    hwnd: HWND,
    owner: isize,
    player: Option<ActivePlayer>,
    last_visible: bool,
    last_owner: isize,
    last_rect: [i32; 4],
    last_clip: Option<[i32; 4]>,
    /// Generation of the H.264 fallback started for this open. `0` means none.
    convert_epoch: u64,
    /// This open already tried FFmpeg. A second `E_NOTIMPL` is reported as an error.
    fallback_attempted: bool,
    converting: bool,
    /// Modal, scroll, or leaving the item hid the overlay. Keep converting, but do not show it.
    overlay_hidden: bool,
    /// Bumped whenever the MFPlay player is replaced so late callbacks are ignored.
    player_serial: u64,
    fallback_place: Option<FallbackPlace>,
    temp_playback: Option<PathBuf>,
}

#[derive(Clone)]
struct FallbackPlace {
    owner: isize,
    rect: [i32; 4],
    clip: Option<[i32; 4]>,
    identity: PathBuf,
}

thread_local! {
    static STA_STATE: RefCell<Option<StaState>> = const { RefCell::new(None) };
}

type MfpCreateFn = unsafe extern "system" fn(
    PCWSTR,
    BOOL,
    u32,
    *mut core::ffi::c_void,
    HWND,
    *mut *mut core::ffi::c_void,
) -> HRESULT;

fn load_mfp_create() -> Option<MfpCreateFn> {
    static FN: OnceLock<Option<MfpCreateFn>> = OnceLock::new();
    *FN.get_or_init(|| {
        #[expect(unsafe_code, reason = "Dynamically load Media Foundation MFPlay APIs")]
        // SAFETY: Standard Win32 system DLL lookup + documented MFStartup/MFPCreateMediaPlayer signatures.
        unsafe {
            if let Ok(plat) = LoadLibraryW(w!("mfplat.dll"))
                && let Some(startup) = GetProcAddress(plat, s!("MFStartup"))
            {
                let startup: unsafe extern "system" fn(u32, u32) -> HRESULT =
                    std::mem::transmute(startup);
                let _ = startup(MF_VERSION, MFSTARTUP_FULL);
            }
            let play = LoadLibraryW(w!("mfplay.dll")).ok()?;
            let proc = GetProcAddress(play, s!("MFPCreateMediaPlayer"))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                MfpCreateFn,
            >(proc))
        }
    })
}

fn wide_null(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let clean = seiri_core::strip_verbatim_path(path);
    clean
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn sta_thread_main(rx: mpsc::Receiver<VideoCmd>, hwnd_tx: mpsc::SyncSender<isize>) {
    #[expect(
        unsafe_code,
        reason = "Initialize STA apartment and create popup video HWND"
    )]
    // SAFETY: Dedicated single-threaded apartment owned by `seiri-video-sta`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(inst) = GetModuleHandleW(None) else {
            let _ = hwnd_tx.send(0);
            return;
        };
        let class = w!("SeiriVideoHostWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(sta_wndproc),
            hInstance: inst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
            class,
            w!(""),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            16,
            16,
            None,
            None,
            Some(inst.into()),
            None,
        ) else {
            let _ = hwnd_tx.send(0);
            return;
        };
        SHOWN_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        STA_STATE.with(|s| {
            *s.borrow_mut() = Some(StaState {
                hwnd,
                owner: 0,
                player: None,
                last_visible: false,
                last_owner: 0,
                last_rect: [0; 4],
                last_clip: None,
                convert_epoch: 0,
                fallback_attempted: false,
                converting: false,
                overlay_hidden: false,
                player_serial: 0,
                fallback_place: None,
                temp_playback: None,
            });
        });
        let _ = hwnd_tx.send(hwnd.0 as isize);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_APP_CMD {
                drain_commands(&rx);
            } else if msg.message == WM_APP_QUIT {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        shutdown_player_sta();
        discard_temp_playback();
        let _ = DestroyWindow(hwnd);
        SHOWN_HWND.store(0, Ordering::SeqCst);
        CoUninitialize();
    }
}

fn drain_commands(rx: &mpsc::Receiver<VideoCmd>) {
    while let Ok(cmd) = rx.try_recv() {
        handle_cmd(cmd);
    }
}

fn owner_visible(owner: isize) -> bool {
    if owner == 0 {
        return false;
    }
    #[expect(
        unsafe_code,
        reason = "Validate owner HWND state before attaching popup"
    )]
    // SAFETY: Win32 HWND query handles arbitrary isize safely via IsWindow.
    unsafe {
        let h = HWND(owner as *mut _);
        IsWindow(Some(h)).as_bool() && !IsIconic(h).as_bool()
    }
}

fn normalize_local_clip(rect: [i32; 4], clip: Option<[i32; 4]>) -> Option<[i32; 4]> {
    let c = clip?;
    if c == rect {
        return None;
    }
    let w = (rect[2] - rect[0]).max(1);
    let h = (rect[3] - rect[1]).max(1);
    let lc = [
        (c[0] - rect[0]).clamp(0, w),
        (c[1] - rect[1]).clamp(0, h),
        (c[2] - rect[0]).clamp(0, w),
        (c[3] - rect[1]).clamp(0, h),
    ];
    (lc != [0, 0, w, h]).then_some(lc)
}

#[expect(
    unsafe_code,
    reason = "Apply or clear Win32 window clip region on STA HWND"
)]
unsafe fn apply_window_region(hwnd: HWND, local_clip: Option<[i32; 4]>) {
    // SAFETY: `hwnd` is owned by `seiri-video-sta`. On non-zero return, Win32 owns `rgn`.
    unsafe {
        match local_clip {
            Some([l, t, r, b]) => {
                let rgn: HRGN = CreateRectRgn(l, t, r, b);
                if !rgn.is_invalid() && SetWindowRgn(hwnd, Some(rgn), true) == 0 {
                    let _ = DeleteObject(rgn.into());
                }
            }
            None => {
                let _ = SetWindowRgn(hwnd, None, true);
            }
        }
    }
}

/// Position and optionally clip the overlay HWND. Returns `true` if a repaint/resize occurred.
fn position_host(hwnd: HWND, owner: isize, rect: [i32; 4], clip: Option<[i32; 4]>) -> bool {
    if !owner_visible(owner) {
        hide_host_sta(hwnd);
        return false;
    }
    let w = (rect[2] - rect[0]).max(1);
    let h = (rect[3] - rect[1]).max(1);
    let local_clip = normalize_local_clip(rect, clip);
    if let Some([l, t, r, b]) = local_clip
        && (r - l < 2 || b - t < 2)
    {
        hide_host_sta(hwnd);
        return false;
    }

    let prev = STA_STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        if st.last_visible
            && st.last_owner == owner
            && st.last_rect == rect
            && st.last_clip == local_clip
        {
            return None;
        }
        let was_visible = st.last_visible;
        let prev_owner = st.last_owner;
        let prev_rect = st.last_rect;
        let prev_clip = st.last_clip;
        st.last_visible = true;
        st.last_owner = owner;
        st.last_rect = rect;
        st.last_clip = local_clip;
        Some((was_visible, prev_owner, prev_rect, prev_clip))
    });

    let Some((was_visible, prev_owner, prev_rect, prev_clip)) = prev else {
        return false;
    };

    let prev_size = (prev_rect[2] - prev_rect[0], prev_rect[3] - prev_rect[1]);
    let size_changed = prev_size != (w, h);
    let clip_changed = !was_visible || prev_clip != local_clip;

    #[expect(
        unsafe_code,
        reason = "Attach and clip popup video HWND over GPUI rect"
    )]
    // SAFETY: `hwnd` lives on current STA thread and `owner` passed IsWindow.
    unsafe {
        if !was_visible || prev_owner != owner {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                rect[0],
                rect[1],
                w,
                h,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
        } else if prev_rect != rect {
            let _ = SetWindowPos(
                hwnd,
                None,
                rect[0],
                rect[1],
                w,
                h,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
            );
        }
        if clip_changed {
            apply_window_region(hwnd, local_clip);
        }
        if !was_visible || size_changed || clip_changed {
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
    }
    !was_visible || size_changed
}

fn hide_host_sta(hwnd: HWND) {
    STA_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.last_visible = false;
            st.last_owner = 0;
            st.last_rect = [0; 4];
            st.last_clip = None;
        }
    });
    #[expect(unsafe_code, reason = "Hide popup video HWND and clear owner/region")]
    // SAFETY: `hwnd` lives on current STA thread.
    unsafe {
        let _ = KillTimer(Some(hwnd), PLAY_TIMER);
        let _ = SetWindowRgn(hwnd, None, false);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_HIDEWINDOW
                | SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOOWNERZORDER
                | SWP_NOACTIVATE,
        );
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenResult {
    Opened,
    Transcoding,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartMode {
    Play,
    Paused,
}

struct TranscodeJob {
    epoch: u64,
    child: Mutex<Option<std::process::Child>>,
    temp: PathBuf,
}

static TRANSCODE: Mutex<Option<Arc<TranscodeJob>>> = Mutex::new(None);

fn reap_transcode_child(job: &TranscodeJob) {
    let child = job.child.lock().ok().and_then(|mut slot| slot.take());
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn cancel_transcode() {
    let job = TRANSCODE.lock().ok().and_then(|mut slot| slot.take());
    if let Some(job) = job {
        reap_transcode_child(&job);
        let _ = std::fs::remove_file(&job.temp);
    }
}

fn transcode_is_current(job: &TranscodeJob) -> bool {
    if SHUTDOWN_SENT.load(Ordering::SeqCst) {
        return false;
    }
    TRANSCODE
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|current| current.epoch == job.epoch))
        .unwrap_or(false)
}

fn release_transcode_slot(job: &TranscodeJob) {
    if let Ok(mut slot) = TRANSCODE.lock()
        && slot
            .as_ref()
            .is_some_and(|current| current.epoch == job.epoch)
    {
        slot.take();
    }
}

fn replace_transcode_job(job: Arc<TranscodeJob>) {
    let previous = TRANSCODE.lock().ok().and_then(|mut slot| slot.replace(job));
    if let Some(previous) = previous {
        reap_transcode_child(&previous);
        let _ = std::fs::remove_file(&previous.temp);
    }
}

fn discard_temp_playback() {
    let path = STA_STATE.with(|state| {
        state
            .borrow_mut()
            .as_mut()
            .and_then(|st| st.temp_playback.take())
    });
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

fn note_playback_error(message: String) {
    if let Ok(mut snap) = shared_snapshot().lock() {
        snap.playing = false;
        snap.converting = false;
        snap.error = Some(message);
    }
    STA_STATE.with(|state| {
        if let Some(st) = state.borrow_mut().as_mut() {
            st.converting = false;
        }
    });
}

fn playback_geometry() -> Option<(PathBuf, isize, [i32; 4], Option<[i32; 4]>)> {
    STA_STATE.with(|state| {
        let st = state.borrow();
        let st = st.as_ref()?;
        if let Some(player) = st.player.as_ref() {
            return Some((player.path.clone(), st.owner, st.last_rect, st.last_clip));
        }
        let place = st.fallback_place.as_ref()?;
        Some((place.identity.clone(), place.owner, place.rect, place.clip))
    })
}

/// MFPlay cannot play this file. Convert it once, off this thread, and keep the original path as the UI identity.
fn start_transcode(
    hwnd: HWND,
    identity: PathBuf,
    owner: isize,
    rect: [i32; 4],
    clip: Option<[i32; 4]>,
) {
    let already = STA_STATE.with(|state| {
        state
            .borrow()
            .as_ref()
            .is_some_and(|st| st.fallback_attempted)
    });
    if already {
        let converting =
            STA_STATE.with(|state| state.borrow().as_ref().is_some_and(|st| st.converting));
        if !converting {
            discard_temp_playback();
            note_playback_error(format_mf_video_error(E_NOTIMPL));
            hide_host_sta(hwnd);
        }
        return;
    }
    let epoch = TRANSCODE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    STA_STATE.with(|state| {
        if let Some(st) = state.borrow_mut().as_mut() {
            st.convert_epoch = epoch;
            st.fallback_attempted = true;
            st.converting = true;
            st.fallback_place = Some(FallbackPlace {
                owner,
                rect,
                clip,
                identity: identity.clone(),
            });
        }
    });
    shutdown_player_sta();
    discard_temp_playback();
    hide_host_sta(hwnd);
    if let Ok(mut snap) = shared_snapshot().lock() {
        snap.active_path = Some(identity.clone());
        snap.playing = false;
        snap.position = 0.0;
        snap.duration = 0.0;
        snap.error = None;
        snap.converting = true;
    }
    let Some(ffmpeg) = seiri_media::find_ffmpeg_path(None) else {
        note_playback_error("FFmpeg is not installed — click Open to play externally".to_string());
        hide_host_sta(hwnd);
        return;
    };
    let temp =
        std::env::temp_dir().join(format!("seiri-playback-{}-{epoch}.mp4", std::process::id()));
    let job = Arc::new(TranscodeJob {
        epoch,
        child: Mutex::new(None),
        temp: temp.clone(),
    });
    replace_transcode_job(Arc::clone(&job));
    let _ = std::thread::Builder::new()
        .name("seiri-video-transcode".to_string())
        .spawn(move || transcode_worker(job, ffmpeg, identity, temp));
}

fn transcode_worker(job: Arc<TranscodeJob>, ffmpeg: PathBuf, identity: PathBuf, temp: PathBuf) {
    let mut cmd = std::process::Command::new(&ffmpeg);
    cmd.args(seiri_media::h264_playback_args(&identity, &temp));
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(_) => {
            let _ = std::fs::remove_file(&temp);
            if transcode_is_current(&job) {
                let _ = send_cmd(VideoCmd::FallbackFailed { epoch: job.epoch });
            }
            release_transcode_slot(&job);
            return;
        }
    };
    if let Ok(mut slot) = job.child.lock() {
        *slot = Some(child);
    }
    loop {
        if !transcode_is_current(&job) {
            reap_transcode_child(&job);
            let _ = std::fs::remove_file(&temp);
            return;
        }
        let polled = job.child.lock().ok().and_then(|mut slot| {
            let child = slot.as_mut()?;
            Some(child.try_wait())
        });
        match polled {
            Some(Ok(None)) => std::thread::sleep(Duration::from_millis(40)),
            Some(Ok(Some(status))) => {
                if !transcode_is_current(&job) {
                    let _ = std::fs::remove_file(&temp);
                    return;
                }
                if status.success() && temp.is_file() {
                    let sent = send_cmd(VideoCmd::FallbackReady {
                        epoch: job.epoch,
                        identity,
                        temp: temp.clone(),
                    });
                    if !sent {
                        let _ = std::fs::remove_file(&temp);
                    }
                } else {
                    let _ = std::fs::remove_file(&temp);
                    if transcode_is_current(&job) {
                        let _ = send_cmd(VideoCmd::FallbackFailed { epoch: job.epoch });
                    }
                }
                reap_transcode_child(&job);
                release_transcode_slot(&job);
                return;
            }
            Some(Err(_)) | None => {
                reap_transcode_child(&job);
                let _ = std::fs::remove_file(&temp);
                if transcode_is_current(&job) {
                    let _ = send_cmd(VideoCmd::FallbackFailed { epoch: job.epoch });
                }
                release_transcode_slot(&job);
                return;
            }
        }
    }
}

fn start_transcode_from_state(hwnd: HWND) {
    let Some((identity, owner, rect, clip)) = playback_geometry() else {
        note_playback_error(format_mf_video_error(E_NOTIMPL));
        hide_host_sta(hwnd);
        return;
    };
    start_transcode(hwnd, identity, owner, rect, clip);
}

fn play_result_is_unsupported(result: windows::core::Result<()>, hwnd: HWND) -> bool {
    match result {
        Ok(()) => false,
        Err(err) if hresult_not_implemented(err.code()) => {
            start_transcode_from_state(hwnd);
            true
        }
        Err(err) => {
            note_playback_error(format_mf_video_error(err.code()));
            hide_host_sta(hwnd);
            true
        }
    }
}

fn open_player(
    hwnd: HWND,
    identity: PathBuf,
    source: &Path,
    owner: isize,
    rect: [i32; 4],
    clip: Option<[i32; 4]>,
    start: StartMode,
) -> OpenResult {
    let Some(create) = load_mfp_create() else {
        if let Ok(mut snap) = shared_snapshot().lock() {
            snap.active_path = Some(identity);
            snap.playing = false;
            snap.converting = false;
            snap.error = Some("Media Foundation unavailable".to_string());
        }
        return OpenResult::Failed;
    };
    let clean_path = seiri_core::strip_verbatim_path(source);
    let wide = wide_null(&clean_path);
    let serial = STA_STATE.with(|state| {
        state
            .borrow_mut()
            .as_mut()
            .map(|st| {
                st.player_serial = st.player_serial.wrapping_add(1).max(1);
                st.player_serial
            })
            .unwrap_or(1)
    });
    let cb: IMFPMediaPlayerCallback = PlayerCallback {
        path: identity.clone(),
        hwnd_raw: hwnd.0 as isize,
        serial,
    }
    .into();
    let mut raw: *mut core::ffi::c_void = std::ptr::null_mut();
    #[expect(unsafe_code, reason = "Create MFPlay player bound to host HWND")]
    // SAFETY: `wide` is null-terminated UTF-16, `cb` is valid COM callback, `hwnd` is alive on this STA thread.
    let hr = unsafe {
        create(
            PCWSTR(wide.as_ptr()),
            BOOL(0),
            MFP_OPTION_NO_REMOTE_DESKTOP_OPTIMIZATION.0 as u32,
            cb.as_raw(),
            hwnd,
            &mut raw,
        )
    };
    if hresult_not_implemented(hr) {
        if !raw.is_null() {
            #[expect(
                unsafe_code,
                reason = "Release a player MFPlay returned with E_NOTIMPL"
            )]
            // SAFETY: a non-null `raw` from MFPCreateMediaPlayer is an owned IMFPMediaPlayer.
            unsafe {
                let mp = IMFPMediaPlayer::from_raw(raw);
                let _ = mp.Shutdown();
            }
        }
        start_transcode(hwnd, identity, owner, rect, clip);
        return OpenResult::Transcoding;
    }
    if hr.is_err() || raw.is_null() {
        if let Ok(mut snap) = shared_snapshot().lock() {
            snap.active_path = Some(identity);
            snap.playing = false;
            snap.converting = false;
            snap.error = Some(format_mf_video_error(hr));
        }
        hide_host_sta(hwnd);
        return OpenResult::Failed;
    }
    #[expect(
        unsafe_code,
        reason = "Take ownership of created IMFPMediaPlayer COM ptr"
    )]
    // SAFETY: `MFPCreateMediaPlayer` succeeded and wrote non-null `raw`.
    let mp = unsafe { IMFPMediaPlayer::from_raw(raw) };
    let (vol, mutd, looping) = shared_snapshot()
        .lock()
        .map(|s| (s.volume, s.muted, s.loop_enabled))
        .unwrap_or((1.0, false, true));
    let autoplay = start == StartMode::Play;
    STA_STATE.with(|state| {
        if let Some(st) = state.borrow_mut().as_mut() {
            st.owner = owner;
            st.converting = false;
            st.player = Some(ActivePlayer {
                path: identity.clone(),
                mp,
                _cb: cb,
                want_playing: autoplay,
                pending_start: if autoplay { 200 } else { 0 },
                asked_at: autoplay.then_some((true, Instant::now())),
                volume: vol,
                muted: mutd,
                loop_enabled: looping,
            });
        }
    });
    if let Ok(mut snap) = shared_snapshot().lock() {
        snap.active_path = Some(identity);
        snap.playing = autoplay;
        snap.converting = false;
        snap.position = 0.0;
        snap.error = None;
    }
    OpenResult::Opened
}

fn shutdown_player_sta() {
    let player = STA_STATE.with(|s| {
        let mut slot = s.borrow_mut();
        let Some(st) = slot.as_mut() else {
            return None;
        };
        st.player_serial = st.player_serial.wrapping_add(1);
        st.player.take()
    });
    if let Some(p) = player {
        #[expect(unsafe_code, reason = "Shutdown IMFPMediaPlayer cleanly on STA thread")]
        // SAFETY: `p.mp` is owned and used solely on `seiri-video-sta`.
        unsafe {
            let _ = p.mp.Shutdown();
        }
    }
}

fn handle_cmd(cmd: VideoCmd) {
    let Some(hwnd) = STA_STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd)) else {
        return;
    };
    match cmd {
        VideoCmd::Play {
            owner,
            path,
            rect,
            clip,
        } => {
            if !owner_visible(owner) {
                hide_host_sta(hwnd);
                return;
            }
            cancel_transcode();
            let same = STA_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .and_then(|st| st.player.as_ref())
                    .is_some_and(|p| p.path == path)
            });
            if !same {
                shutdown_player_sta();
                discard_temp_playback();
                STA_STATE.with(|state| {
                    if let Some(st) = state.borrow_mut().as_mut() {
                        st.converting = false;
                        st.fallback_attempted = false;
                        st.convert_epoch = 0;
                        st.fallback_place = None;
                        st.overlay_hidden = false;
                        st.owner = owner;
                    }
                });
                if let Ok(mut snap) = shared_snapshot().lock() {
                    snap.converting = false;
                    snap.error = None;
                }
                if open_player(
                    hwnd,
                    path.clone(),
                    &path,
                    owner,
                    rect,
                    clip,
                    StartMode::Play,
                ) != OpenResult::Opened
                {
                    return;
                }
            } else {
                STA_STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.owner = owner;
                        st.overlay_hidden = false;
                        if let Some(p) = st.player.as_mut() {
                            p.want_playing = true;
                            p.asked_at = Some((true, Instant::now()));
                            p.pending_start = 200;
                        }
                    }
                });
            }
            let _ = position_host(hwnd, owner, rect, clip);
            #[expect(unsafe_code, reason = "Start 30ms playback poll timer on STA HWND")]
            // SAFETY: valid STA HWND.
            unsafe {
                let _ = SetTimer(Some(hwnd), PLAY_TIMER, 30, None);
            }
            tick_player_sta(hwnd);
        }
        VideoCmd::Reposition { owner, rect, clip } => {
            let converting = STA_STATE.with(|state| {
                let mut slot = state.borrow_mut();
                let Some(st) = slot.as_mut() else {
                    return false;
                };
                st.overlay_hidden = false;
                st.owner = owner;
                if !st.converting {
                    return false;
                }
                if let Some(place) = st.fallback_place.as_mut() {
                    place.owner = owner;
                    place.rect = rect;
                    place.clip = clip;
                }
                true
            });
            if converting {
                return;
            }
            let has_player = STA_STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.owner = owner;
                    st.player.is_some()
                } else {
                    false
                }
            });
            if has_player
                && position_host(hwnd, owner, rect, clip)
                && let Some(mp) = STA_STATE.with(|s| {
                    s.borrow()
                        .as_ref()
                        .and_then(|st| st.player.as_ref())
                        .map(|p| p.mp.clone())
                })
            {
                #[expect(unsafe_code, reason = "Repaint MFPlay video frame after resize/show")]
                // SAFETY: STA COM call.
                unsafe {
                    let _ = mp.UpdateVideo();
                }
            }
        }
        VideoCmd::SetPlaying(want) => {
            let info = STA_STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                let p = st.player.as_mut()?;
                let next = want.unwrap_or(!p.want_playing);
                p.want_playing = next;
                p.asked_at = Some((next, Instant::now()));
                p.pending_start = if next { 200 } else { 0 };
                Some((p.mp.clone(), next, p.volume, p.muted))
            });
            if let Some((mp, next, vol, muted)) = info {
                #[expect(unsafe_code, reason = "Play or pause IMFPMediaPlayer on STA thread")]
                // SAFETY: STA COM call.
                let failed = unsafe {
                    if next {
                        let _ = mp.SetVolume(vol);
                        let _ = mp.SetMute(muted);
                        let failed = if mp.GetMediaItem().is_ok() {
                            let failed = play_result_is_unsupported(mp.Play(), hwnd);
                            if !failed {
                                let _ = mp.UpdateVideo();
                            }
                            failed
                        } else {
                            false
                        };
                        let _ = SetTimer(Some(hwnd), PLAY_TIMER, 30, None);
                        failed
                    } else {
                        let _ = mp.Pause();
                        false
                    }
                };
                if !failed && let Ok(mut snap) = shared_snapshot().lock() {
                    snap.playing = next;
                }
            }
        }
        VideoCmd::Seek(fraction) => {
            let mp_opt = STA_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .and_then(|st| st.player.as_ref())
                    .map(|p| p.mp.clone())
            });
            if let Some(mp) = mp_opt {
                #[expect(unsafe_code, reason = "Seek MFPlay position in 100ns units")]
                // SAFETY: STA COM call.
                unsafe {
                    if let Ok(dur) = mp.GetDuration(&MFP_POSITIONTYPE_100NS)
                        && let Ok(total) = i64::try_from(&dur)
                    {
                        let target = (total as f64 * fraction.clamp(0.0, 1.0)) as i64;
                        let pos = PROPVARIANT::from(target);
                        let _ = mp.SetPosition(&MFP_POSITIONTYPE_100NS, &pos);
                        let _ = mp.UpdateVideo();
                        if let Ok(mut snap) = shared_snapshot().lock() {
                            snap.position = target as f64 / 1e7;
                        }
                    }
                }
            }
        }
        VideoCmd::SetSound { volume, muted } => {
            let mp_opt = STA_STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                let p = st.player.as_mut()?;
                p.volume = volume;
                p.muted = muted;
                Some(p.mp.clone())
            });
            if let Some(mp) = mp_opt {
                #[expect(unsafe_code, reason = "Update MFPlay volume and mute")]
                // SAFETY: STA COM call.
                unsafe {
                    let _ = mp.SetVolume(volume);
                    let _ = mp.SetMute(muted);
                }
            }
            if let Ok(mut snap) = shared_snapshot().lock() {
                snap.volume = volume;
                snap.muted = muted;
            }
        }
        VideoCmd::SetLoop(looping) => {
            STA_STATE.with(|s| {
                if let Some(p) = s.borrow_mut().as_mut().and_then(|st| st.player.as_mut()) {
                    p.loop_enabled = looping;
                }
            });
        }
        VideoCmd::CancelFallback => {
            let converting =
                STA_STATE.with(|state| state.borrow().as_ref().is_some_and(|st| st.converting));
            if !converting {
                return;
            }
            cancel_transcode();
            STA_STATE.with(|state| {
                if let Some(st) = state.borrow_mut().as_mut() {
                    st.converting = false;
                    st.fallback_attempted = false;
                    st.convert_epoch = 0;
                    st.fallback_place = None;
                }
            });
            discard_temp_playback();
            if let Ok(mut snap) = shared_snapshot().lock() {
                snap.active_path = None;
                snap.playing = false;
                snap.converting = false;
                snap.error = None;
            }
        }
        VideoCmd::Unsupported { serial } => {
            let current = STA_STATE.with(|state| {
                state
                    .borrow()
                    .as_ref()
                    .map(|st| st.player_serial)
                    .unwrap_or(0)
            });
            if serial == current {
                start_transcode_from_state(hwnd);
            }
        }
        VideoCmd::FallbackReady {
            epoch,
            identity,
            temp,
        } => {
            let accept = !SHUTDOWN_SENT.load(Ordering::SeqCst)
                && STA_STATE.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .is_some_and(|st| st.converting && st.convert_epoch == epoch)
                });
            if !accept {
                let _ = std::fs::remove_file(&temp);
                return;
            }
            let place = STA_STATE.with(|state| {
                state.borrow().as_ref().and_then(|st| {
                    st.fallback_place
                        .as_ref()
                        .filter(|place| place.identity == identity)
                        .cloned()
                })
            });
            let Some(place) = place else {
                let _ = std::fs::remove_file(&temp);
                return;
            };
            let show = !STA_STATE
                .with(|state| state.borrow().as_ref().is_some_and(|st| st.overlay_hidden))
                && owner_visible(place.owner);
            let mode = if show {
                StartMode::Play
            } else {
                StartMode::Paused
            };
            STA_STATE.with(|state| {
                if let Some(st) = state.borrow_mut().as_mut() {
                    st.temp_playback = Some(temp.clone());
                    st.converting = false;
                }
            });
            if open_player(
                hwnd,
                identity,
                &temp,
                place.owner,
                place.rect,
                place.clip,
                mode,
            ) != OpenResult::Opened
            {
                discard_temp_playback();
                return;
            }
            if show {
                let _ = position_host(hwnd, place.owner, place.rect, place.clip);
                #[expect(unsafe_code, reason = "Start playback poll after H.264 fallback")]
                // SAFETY: valid STA HWND.
                unsafe {
                    let _ = SetTimer(Some(hwnd), PLAY_TIMER, 30, None);
                }
                tick_player_sta(hwnd);
            }
        }
        VideoCmd::FallbackFailed { epoch } => {
            let accept = !SHUTDOWN_SENT.load(Ordering::SeqCst)
                && STA_STATE.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .is_some_and(|st| st.converting && st.convert_epoch == epoch)
                });
            if !accept {
                return;
            }
            note_playback_error(
                "Could not convert this video for playback — click Open to play externally"
                    .to_string(),
            );
            hide_host_sta(hwnd);
        }
        VideoCmd::Hide => {
            STA_STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.overlay_hidden = true;
                    if let Some(p) = st.player.as_mut() {
                        p.want_playing = false;
                        #[expect(unsafe_code, reason = "Pause MFPlay on overlay hide")]
                        // SAFETY: STA COM call.
                        unsafe {
                            let _ = p.mp.Pause();
                        }
                    }
                }
            });
            hide_host_sta(hwnd);
            if let Ok(mut snap) = shared_snapshot().lock() {
                snap.playing = false;
            }
        }
        VideoCmd::ReleaseIfMatching(paths, done) => {
            let hit = STA_STATE.with(|s| {
                s.borrow().as_ref().is_some_and(|st| {
                    let identity = st
                        .player
                        .as_ref()
                        .map(|player| &player.path)
                        .or_else(|| st.fallback_place.as_ref().map(|place| &place.identity));
                    identity.is_some_and(|path| paths.iter().any(|target| path.starts_with(target)))
                })
            });
            if hit {
                cancel_transcode();
                STA_STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.converting = false;
                        st.fallback_attempted = false;
                        st.convert_epoch = 0;
                        st.fallback_place = None;
                        st.overlay_hidden = true;
                    }
                });
                shutdown_player_sta();
                discard_temp_playback();
                hide_host_sta(hwnd);
                if let Ok(mut snap) = shared_snapshot().lock() {
                    snap.active_path = None;
                    snap.playing = false;
                    snap.converting = false;
                    snap.error = None;
                }
            }
            let _ = done.send(());
        }
    }
}

fn tick_player_sta(hwnd: HWND) {
    if shared_snapshot().lock().is_ok_and(|s| s.error.is_some()) {
        hide_host_sta(hwnd);
        #[expect(unsafe_code, reason = "Stop poll timer when player hit async error")]
        // SAFETY: valid STA HWND.
        unsafe {
            let _ = KillTimer(Some(hwnd), PLAY_TIMER);
        }
        return;
    }
    let mut play_now = None;
    let info = STA_STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        let p = st.player.as_mut()?;
        let ready = {
            #[expect(unsafe_code, reason = "Check if MFPlay media item finished loading")]
            // SAFETY: STA COM call.
            unsafe {
                p.mp.GetMediaItem().is_ok()
            }
        };
        if p.want_playing && ready && p.pending_start > 0 {
            p.pending_start = 0;
            #[expect(unsafe_code, reason = "Start MFPlay once media item finishes opening")]
            // SAFETY: STA COM call. The result is handled after this borrow ends.
            let started = unsafe {
                let _ = p.mp.SetVolume(p.volume);
                let _ = p.mp.SetMute(p.muted);
                p.mp.Play()
            };
            play_now = Some(started);
        } else if p.pending_start > 0 {
            p.pending_start -= 1;
        }
        Some((p.mp.clone(), p.want_playing, p.loop_enabled, p.asked_at))
    });
    if let Some(result) = play_now {
        if play_result_is_unsupported(result, hwnd) {
            return;
        }
        if let Some((mp, _, _, _)) = &info {
            #[expect(unsafe_code, reason = "Repaint the first MFPlay frame")]
            // SAFETY: STA COM call on the player that just started.
            unsafe {
                let _ = mp.UpdateVideo();
            }
        }
    }

    let Some((mp, want_playing, loop_enabled, asked_at)) = info else {
        #[expect(unsafe_code, reason = "Stop poll timer when no player active")]
        // SAFETY: valid STA HWND.
        unsafe {
            let _ = KillTimer(Some(hwnd), PLAY_TIMER);
        }
        return;
    };

    #[expect(
        unsafe_code,
        reason = "Poll MFPlay state, position, duration, and handle looping"
    )]
    // SAFETY: STA COM calls on `mp` owned by `seiri-video-sta`.
    unsafe {
        let pos = mp
            .GetPosition(&MFP_POSITIONTYPE_100NS)
            .ok()
            .and_then(|v| i64::try_from(&v).ok())
            .map_or(0.0, |t| t as f64 / 1e7);
        let dur = mp
            .GetDuration(&MFP_POSITIONTYPE_100NS)
            .ok()
            .and_then(|v| i64::try_from(&v).ok())
            .map_or(0.0, |t| t as f64 / 1e7);
        let state = mp.GetState().ok();

        if want_playing
            && loop_enabled
            && dur > 0.05
            && state == Some(MFP_MEDIAPLAYER_STATE_STOPPED)
            && asked_at.is_none_or(|(_, at)| at.elapsed() > Duration::from_millis(250))
        {
            let zero = PROPVARIANT::from(0i64);
            let _ = mp.SetPosition(&MFP_POSITIONTYPE_100NS, &zero);
            let replay = mp.Play();
            if play_result_is_unsupported(replay, hwnd) {
                return;
            }
        } else if state == Some(MFP_MEDIAPLAYER_STATE_STOPPED) && !loop_enabled && want_playing {
            STA_STATE.with(|s| {
                if let Some(p) = s.borrow_mut().as_mut().and_then(|st| st.player.as_mut()) {
                    p.want_playing = false;
                }
            });
        }

        let is_playing = STA_STATE.with(|s| {
            s.borrow()
                .as_ref()
                .and_then(|st| st.player.as_ref())
                .is_some_and(|p| p.want_playing)
        }) || state == Some(MFP_MEDIAPLAYER_STATE_PLAYING);

        if let Ok(mut snap) = shared_snapshot().lock() {
            snap.playing = is_playing;
            snap.position = pos;
            snap.duration = dur;
        }
    }
}

#[expect(
    unsafe_code,
    reason = "Win32 window procedure for borderless MFPlay video host"
)]
unsafe extern "system" fn sta_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam.0 == PLAY_TIMER => {
            tick_player_sta(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            // SAFETY: WPARAM carries valid HDC for WM_ERASEBKGND on `hwnd`.
            unsafe {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                let mut rc = RECT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                let brush: HBRUSH = CreateSolidBrush(COLORREF(0x0000_0000));
                FillRect(hdc, &rc, brush);
                let _ = DeleteObject(brush.into());
            }
            LRESULT(1)
        }
        WM_SIZE => {
            let mp_opt = STA_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .and_then(|st| st.player.as_ref())
                    .map(|p| p.mp.clone())
            });
            if let Some(mp) = mp_opt {
                // SAFETY: STA COM call on `mp`.
                unsafe {
                    let _ = mp.UpdateVideo();
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            handle_cmd(VideoCmd::SetPlaying(None));
            LRESULT(0)
        }
        _ => {
            // SAFETY: Standard fallback DefWindowProcW.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_null_strips_verbatim_prefixes_for_media_foundation() {
        let decode_utf16_nul = |units: Vec<u16>| -> String {
            assert_eq!(units.last().copied(), Some(0));
            String::from_utf16_lossy(&units[..units.len() - 1])
        };
        assert_eq!(
            decode_utf16_nul(wide_null(Path::new(r"\\?\C:\Users\Test\video.mp4"))),
            r"C:\Users\Test\video.mp4"
        );
        assert_eq!(
            decode_utf16_nul(wide_null(Path::new(r"\\?\UNC\nas\media\clip.mp4"))),
            r"\\nas\media\clip.mp4"
        );
    }
}
