//! Windows accent color palette and theme preference tracking via HKCU registry.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::App;
use windows::Win32::Foundation::{ERROR_SUCCESS, WAIT_OBJECT_0};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_BINARY, REG_DWORD,
    REG_NOTIFY_CHANGE_LAST_SET, REG_VALUE_TYPE, RegCloseKey, RegNotifyChangeKeyValue,
    RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::w;

/// Shades of the Windows accent color as `0xRRGGBB`:
/// `[light3, light2, light1, base, dark1, dark2, dark3]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPalette {
    pub shades: [u32; 7],
}

impl AccentPalette {
    #[must_use]
    pub const fn light2(self) -> u32 {
        self.shades[1]
    }

    #[must_use]
    pub const fn dark1(self) -> u32 {
        self.shades[4]
    }

    #[must_use]
    pub const fn base(self) -> u32 {
        self.shades[3]
    }
}

/// Default Windows Fluent blue when the registry palette is unavailable.
pub const DEFAULT_ACCENT: u32 = 0x0078D4;

const NO_OVERRIDE: u32 = u32::MAX;
static OVERRIDE: AtomicU32 = AtomicU32::new(NO_OVERRIDE);
static CACHED_SYSTEM: Mutex<Option<Option<AccentPalette>>> = Mutex::new(None);

/// Parse the 28-byte (7 RGBA quadruples) prefix of Windows' `AccentPalette` registry blob.
#[must_use]
pub fn parse_palette(raw: &[u8]) -> Option<AccentPalette> {
    if raw.len() < 28 {
        return None;
    }
    let mut shades = [0u32; 7];
    for (i, shade) in shades.iter_mut().enumerate() {
        let c = &raw[i * 4..i * 4 + 4];
        *shade = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
    }
    Some(AccentPalette { shades })
}

/// Set or clear a process-wide user accent color override (`0xRRGGBB`).
pub fn set_override(color: Option<u32>) {
    OVERRIDE.store(
        color.map_or(NO_OVERRIDE, |c| c & 0xFF_FFFF),
        Ordering::Relaxed,
    );
}

/// Current user accent override, if set.
#[must_use]
pub fn override_color() -> Option<u32> {
    let c = OVERRIDE.load(Ordering::Relaxed);
    (c != NO_OVERRIDE).then_some(c)
}

/// Synthesize a 7-shade palette from a single `0xRRGGBB` base color.
#[must_use]
pub fn from_color(base: u32) -> AccentPalette {
    let base = base & 0xFF_FFFF;
    AccentPalette {
        shades: [
            mix_rgb(base, 0xFF_FFFF, 0.54),
            mix_rgb(base, 0xFF_FFFF, 0.36),
            mix_rgb(base, 0xFF_FFFF, 0.18),
            base,
            mix_rgb(base, 0, 0.15),
            mix_rgb(base, 0, 0.30),
            mix_rgb(base, 0, 0.45),
        ],
    }
}

fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32).min(255) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// Parse `#RRGGBB`, `RRGGBB`, or `#RGB` into `0xRRGGBB`.
#[must_use]
pub fn parse_hex_rgb(text: &str) -> Option<u32> {
    let t = text.trim().trim_start_matches('#');
    if !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match t.len() {
        6 => u32::from_str_radix(t, 16).ok(),
        3 => {
            let digits: Vec<u32> = t.chars().filter_map(|c| c.to_digit(16)).collect();
            Some((digits[0] * 17) << 16 | (digits[1] * 17) << 8 | (digits[2] * 17))
        }
        _ => None,
    }
}

/// Format `0xRRGGBB` as `#RRGGBB`.
#[must_use]
pub fn to_hex_rgb(color: u32) -> String {
    format!("#{:06X}", color & 0xFF_FFFF)
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was opened via `RegOpenKeyExW` and is closed once on drop.
            #[expect(unsafe_code, reason = "Close Windows registry handle on drop")]
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn open_hkcu_read(subkey: windows::core::PCWSTR) -> Option<RegKeyGuard> {
    let mut handle = HKEY::default();
    // SAFETY: `subkey` is a valid null-terminated wide literal; `handle` receives the opened key.
    #[expect(unsafe_code, reason = "Query HKCU theme/accent registry key")]
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut handle) };
    if status == ERROR_SUCCESS {
        Some(RegKeyGuard(handle))
    } else {
        None
    }
}

/// Read the system accent palette from `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Accent`.
#[must_use]
pub fn system_palette() -> Option<AccentPalette> {
    let key = open_hkcu_read(w!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"
    ))?;
    let mut kind = REG_VALUE_TYPE::default();
    let mut buf = [0u8; 64];
    let mut len = buf.len() as u32;
    // SAFETY: `key.0` is an open HKCU key; `buf` is stack-allocated with `len = 64`.
    #[expect(unsafe_code, reason = "Read AccentPalette REG_BINARY value")]
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            w!("AccentPalette"),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS || kind != REG_BINARY {
        return None;
    }
    parse_palette(&buf[..len as usize])
}

/// Cached or freshly read active accent palette (respecting user override).
#[must_use]
pub fn active_palette() -> Option<AccentPalette> {
    match override_color() {
        Some(c) => Some(from_color(c)),
        None => *CACHED_SYSTEM
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(system_palette),
    }
}

/// Refresh cached Windows accent palette; returns `true` if it changed.
pub fn refresh_system_palette() -> bool {
    let now = system_palette();
    let mut guard = CACHED_SYSTEM.lock().unwrap_or_else(|e| e.into_inner());
    let changed = *guard != Some(now);
    *guard = Some(now);
    changed
}

/// Read `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
#[must_use]
pub fn apps_use_dark() -> bool {
    dark_from_value(read_personalize_dword(w!("AppsUseLightTheme")))
}

/// Interpret Windows `AppsUseLightTheme` DWORD (`0` means dark mode).
#[must_use]
pub const fn dark_from_value(light_theme: Option<u32>) -> bool {
    matches!(light_theme, Some(0))
}

fn read_personalize_dword(value_name: windows::core::PCWSTR) -> Option<u32> {
    let key = open_hkcu_read(w!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"
    ))?;
    let mut kind = REG_VALUE_TYPE::default();
    let mut val = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    // SAFETY: `key.0` is an open HKCU key and `val` is a 4-byte stack buffer.
    #[expect(unsafe_code, reason = "Read AppsUseLightTheme REG_DWORD value")]
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            value_name,
            None,
            Some(&mut kind),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut len),
        )
    };
    if status == ERROR_SUCCESS && kind == REG_DWORD && len == 4 {
        Some(val)
    } else {
        None
    }
}

/// Watch Windows accent and light/dark registry keys without polling.
/// Invokes `on_change` on the GPUI app thread whenever the system palette or
/// `AppsUseLightTheme` changes.
pub fn follow_system_accent(cx: &mut App, on_change: impl Fn(&mut App) + Send + Sync + 'static) {
    let (tx, mut rx) = futures_unbounded();
    let watcher = spawn_registry_watcher(move || {
        let _ = tx.unbounded_send(());
    });
    let on_change = Arc::new(on_change);
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        use futures_channel_stream::NextExt as _;
        while rx.next().await.is_some() {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            while rx.try_recv().is_ok() {}
            let accent_changed = refresh_system_palette();
            cx.update(|cx| {
                if accent_changed {
                    tracing::info!("Windows accent palette changed; refreshing theme");
                }
                on_change(cx);
            });
        }
    })
    .detach();
}

mod futures_channel_stream {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::mpsc;
    use std::task::{Context, Poll, Waker};

    pub struct UnboundedSender {
        tx: mpsc::Sender<()>,
        waker: std::sync::Arc<std::sync::Mutex<Option<Waker>>>,
    }

    impl UnboundedSender {
        pub fn unbounded_send(&self, _: ()) -> Result<(), ()> {
            self.tx.send(()).map_err(|_| ())?;
            if let Some(waker) = self.waker.lock().ok().and_then(|mut w| w.take()) {
                waker.wake();
            }
            Ok(())
        }
    }

    pub struct UnboundedReceiver {
        rx: mpsc::Receiver<()>,
        waker: std::sync::Arc<std::sync::Mutex<Option<Waker>>>,
    }

    impl UnboundedReceiver {
        pub fn try_recv(&mut self) -> Result<(), mpsc::TryRecvError> {
            self.rx.try_recv()
        }
    }

    pub trait NextExt {
        fn next(&mut self) -> impl Future<Output = Option<()>> + '_;
    }

    impl NextExt for UnboundedReceiver {
        fn next(&mut self) -> impl Future<Output = Option<()>> + '_ {
            struct NextFut<'a>(&'a mut UnboundedReceiver);
            impl Future for NextFut<'_> {
                type Output = Option<()>;
                fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                    match self.0.rx.try_recv() {
                        Ok(()) => Poll::Ready(Some(())),
                        Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
                        Err(mpsc::TryRecvError::Empty) => {
                            if let Ok(mut guard) = self.0.waker.lock() {
                                *guard = Some(cx.waker().clone());
                            }
                            Poll::Pending
                        }
                    }
                }
            }
            NextFut(self)
        }
    }

    pub fn unbounded() -> (UnboundedSender, UnboundedReceiver) {
        let (tx, rx) = mpsc::channel();
        let waker = std::sync::Arc::new(std::sync::Mutex::new(None));
        (
            UnboundedSender {
                tx,
                waker: waker.clone(),
            },
            UnboundedReceiver { rx, waker },
        )
    }
}

fn futures_unbounded() -> (
    futures_channel_stream::UnboundedSender,
    futures_channel_stream::UnboundedReceiver,
) {
    futures_channel_stream::unbounded()
}

struct RegistryWatcher {
    stop_event: usize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for RegistryWatcher {
    fn drop(&mut self) {
        if self.stop_event != 0 {
            let h = windows::Win32::Foundation::HANDLE(self.stop_event as *mut core::ffi::c_void);
            // SAFETY: `h` is a valid manual-reset Win32 Event handle owned by this watcher.
            #[expect(unsafe_code, reason = "Signal registry watcher shutdown event")]
            unsafe {
                let _ = SetEvent(h);
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if self.stop_event != 0 {
            let h = windows::Win32::Foundation::HANDLE(self.stop_event as *mut core::ffi::c_void);
            // SAFETY: Worker thread has joined; close the stop event handle once.
            #[expect(unsafe_code, reason = "Close registry watcher shutdown event handle")]
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
    }
}

fn spawn_registry_watcher(notify: impl Fn() + Send + 'static) -> Option<RegistryWatcher> {
    // SAFETY: CreateEventW with default security and manual reset returns an owned event handle.
    #[expect(
        unsafe_code,
        reason = "Create manual-reset stop event for registry watcher"
    )]
    let stop = unsafe { CreateEventW(None, true, false, None) }.ok()?;
    let stop_usize = stop.0 as usize;
    let thread = std::thread::Builder::new()
        .name("seiri-accent-watch".to_string())
        .spawn(move || watch_loop(stop_usize, notify))
        .ok()?;
    Some(RegistryWatcher {
        stop_event: stop_usize,
        thread: Some(thread),
    })
}

fn watch_loop(stop_usize: usize, notify: impl Fn()) {
    let mut accent_key = HKEY::default();
    let mut theme_key = HKEY::default();
    // SAFETY: Valid null-terminated wide key names and stack HKEYs.
    #[expect(
        unsafe_code,
        reason = "Open HKCU accent and personalize keys for notification"
    )]
    unsafe {
        let _ = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
            Some(0),
            KEY_NOTIFY,
            &mut accent_key,
        );
        let _ = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            Some(0),
            KEY_NOTIFY,
            &mut theme_key,
        );
    }
    let _g1 = RegKeyGuard(accent_key);
    let _g2 = RegKeyGuard(theme_key);
    // SAFETY: Auto-reset events for async registry change notifications.
    #[expect(
        unsafe_code,
        reason = "Create Win32 notification events for registry keys"
    )]
    let Ok(ev_accent) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    // SAFETY: Same as above for Themes\Personalize key.
    #[expect(
        unsafe_code,
        reason = "Create Win32 notification event for personalize key"
    )]
    let Ok(ev_theme) = (unsafe { CreateEventW(None, false, false, None) }) else {
        #[expect(unsafe_code, reason = "Close accent event handle on error")]
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(ev_accent);
        }
        return;
    };

    let stop_handle = windows::Win32::Foundation::HANDLE(stop_usize as *mut core::ffi::c_void);
    loop {
        let mut handles = Vec::with_capacity(3);
        handles.push(stop_handle);
        if !accent_key.is_invalid() {
            // SAFETY: `accent_key` and `ev_accent` are valid handles for async notification.
            #[expect(unsafe_code, reason = "Arm RegNotifyChangeKeyValue for Accent key")]
            let status = unsafe {
                RegNotifyChangeKeyValue(
                    accent_key,
                    false,
                    REG_NOTIFY_CHANGE_LAST_SET,
                    Some(ev_accent),
                    true,
                )
            };
            if status == ERROR_SUCCESS {
                handles.push(ev_accent);
            }
        }
        if !theme_key.is_invalid() {
            // SAFETY: `theme_key` and `ev_theme` are valid handles for async notification.
            #[expect(
                unsafe_code,
                reason = "Arm RegNotifyChangeKeyValue for Personalize key"
            )]
            let status = unsafe {
                RegNotifyChangeKeyValue(
                    theme_key,
                    false,
                    REG_NOTIFY_CHANGE_LAST_SET,
                    Some(ev_theme),
                    true,
                )
            };
            if status == ERROR_SUCCESS {
                handles.push(ev_theme);
            }
        }
        // SAFETY: `handles` contains valid non-null Win32 event handles owned by this watcher.
        #[expect(unsafe_code, reason = "Wait on stop or registry notification events")]
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        notify();
    }

    // SAFETY: Loop exited; close watcher-owned notification events.
    #[expect(
        unsafe_code,
        reason = "Close registry watcher notification event handles"
    )]
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(ev_accent);
        let _ = windows::Win32::Foundation::CloseHandle(ev_theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing_and_formatting_round_trip() {
        assert_eq!(parse_hex_rgb("#1A2B3C"), Some(0x1A2B3C));
        assert_eq!(parse_hex_rgb("  1a2b3c "), Some(0x1A2B3C));
        assert_eq!(parse_hex_rgb("#abc"), Some(0xAABBCC));
        assert_eq!(parse_hex_rgb("#GGGGGG"), None);
        assert_eq!(to_hex_rgb(0xF7630C), "#F7630C");
    }

    #[test]
    fn synthesized_palette_orders_light_to_dark() {
        let p = from_color(0x60CDFF);
        assert_eq!(p.base(), 0x60CDFF);
        let sum = |c: u32| ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF);
        for pair in p.shades.windows(2) {
            assert!(sum(pair[0]) >= sum(pair[1]));
        }
    }

    #[test]
    fn registry_accent_blob_parses_seven_shades() {
        let raw = [
            0xF0, 0xC0, 0xF4, 0, 0xDB, 0x9E, 0xE5, 0, 0xB7, 0x63, 0xCB, 0, 0xA9, 0x4D, 0xC1, 0,
            0x8E, 0x3A, 0xA7, 0, 0x69, 0x27, 0x82, 0, 0x40, 0x0E, 0x59, 0, 0x88, 0x17, 0x98, 0,
        ];
        let p = parse_palette(&raw).expect("valid 32-byte palette");
        assert_eq!(p.light2(), 0xDB9EE5);
        assert_eq!(p.dark1(), 0x8E3AA7);
        assert!(parse_palette(&raw[..20]).is_none());
    }

    #[test]
    fn override_replaces_system_palette_until_cleared() {
        set_override(Some(0x107C10));
        assert_eq!(override_color(), Some(0x107C10));
        assert_eq!(active_palette(), Some(from_color(0x107C10)));
        set_override(None);
        assert_eq!(override_color(), None);
    }

    #[test]
    fn personalize_dword_maps_zero_to_dark() {
        assert!(dark_from_value(Some(0)));
        assert!(!dark_from_value(Some(1)));
        assert!(!dark_from_value(None));
    }
}
