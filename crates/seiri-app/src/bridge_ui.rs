//! Android Companion Bridge runtime, pairing QR controller, and device/job state (`M7-T03`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use gpui::{
    AppContext as _, Context, Entity, ImageFrame, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderImage, StatefulInteractiveElement as _, Styled as _, Window, div,
    img, px,
};
use seiri_bridge::{
    BackupStore, BridgeHost, BridgePaths, BridgeTaggerBackend, CertStore, DeviceRecord, JobEngine,
    JobStore, JobSummaryRow, MdnsAdvertiser, PairingService, SpoolManager, WorkerTaggerBackend,
    build_pairing_uri, detect_lan_ipv4, render_qr_rgba, resolve_machine_name,
};
use seiri_core::Settings;
use seiri_ui::input::InputState;
use seiri_ui::tokens::{BORDER, icon, radius};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::shell::SeiriShell;
use crate::win_dialogs::pick_folder;

struct ActiveBridge {
    rt: tokio::runtime::Runtime,
    cert: Arc<CertStore>,
    store: Arc<JobStore>,
    pairing: Arc<PairingService>,
    engine: Arc<JobEngine>,
    host: Arc<BridgeHost>,
    mdns: Arc<MdnsAdvertiser>,
    settings_lock: Arc<RwLock<Settings>>,
    app_busy: Arc<AtomicBool>,
    low_disk: Arc<Mutex<Option<String>>>,
}

static BRIDGE_RUNTIME: OnceLock<Mutex<Option<ActiveBridge>>> = OnceLock::new();

fn runtime_slot() -> &'static Mutex<Option<ActiveBridge>> {
    BRIDGE_RUNTIME.get_or_init(|| Mutex::new(None))
}

/// Gracefully stop the Bridge server, mDNS advertiser, background job engine, and AI worker.
/// Safe to call multiple times during app exit or in-app update handoff (`M7-T03`).
pub(crate) fn shutdown() {
    let active = runtime_slot().lock().ok().and_then(|mut g| g.take());
    if let Some(b) = active {
        b.mdns.stop();
        b.rt.block_on(async {
            b.host.stop().await;
            b.engine.stop().await;
        });
        b.rt.shutdown_timeout(Duration::from_secs(2));
        tracing::info!("Bridge runtime stopped cleanly");
    }
}

pub(crate) struct BridgeUiState {
    pub running: bool,
    pub actual_port: u16,
    pub lan_ip: Option<String>,
    pub bridge_id: String,
    pub fingerprint_hex: String,
    pub fingerprint_short: String,
    pub pairing_code: Option<String>,
    pub pairing_remaining_sec: i64,
    pub qr_uri: Option<String>,
    pub qr_image: Option<Arc<RenderImage>>,
    pub devices: Vec<DeviceRecord>,
    pub jobs: Vec<JobSummaryRow>,
    pub pending_jobs: usize,
    pub low_disk_warning: Option<String>,
    pub last_error: Option<String>,
    pub port_input: Entity<InputState>,
}

impl BridgeUiState {
    pub fn new(settings: &Settings, window: &mut Window, cx: &mut Context<SeiriShell>) -> Self {
        let port_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("47821");
            s.set_value(settings.bridge.port.to_string(), window, cx);
            s
        });
        let data_dir = seiri_app::data_directory();
        let paths = BridgePaths::from_data_dir(&data_dir, &settings.bridge.spool_directory);
        let (fingerprint_hex, fingerprint_short) = CertStore::load_or_create(&paths.bridge_dir)
            .map(|c| {
                (
                    c.spki_sha256_hex().to_string(),
                    c.spki_fingerprint_short().to_string(),
                )
            })
            .unwrap_or_else(|_| (String::new(), String::new()));
        let (bridge_id, devices, jobs) = JobStore::open(&paths.db_path)
            .map(|st| {
                let bid = st.get_or_create_bridge_id().unwrap_or_default();
                let devs = st.list_devices().unwrap_or_default();
                let jobs = st.list_jobs(200).unwrap_or_default();
                (bid, devs, jobs)
            })
            .unwrap_or_default();

        Self {
            running: false,
            actual_port: 0,
            lan_ip: detect_lan_ipv4(),
            bridge_id,
            fingerprint_hex,
            fingerprint_short,
            pairing_code: None,
            pairing_remaining_sec: 0,
            qr_uri: None,
            qr_image: None,
            devices,
            jobs,
            pending_jobs: 0,
            low_disk_warning: None,
            last_error: None,
            port_input,
        }
    }

    pub fn sync_settings(&self, settings: &Settings) {
        if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            if let Ok(mut w) = active.settings_lock.write() {
                *w = settings.clone();
            }
            active
                .pairing
                .set_allow_backup_default(settings.bridge.backup_enabled);
        }
    }

    pub fn set_app_busy(&self, busy: bool) {
        if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            active.app_busy.store(busy, Ordering::Relaxed);
        }
    }

    pub fn clear_qr(&mut self, cx: &mut Context<SeiriShell>) {
        self.pairing_code = None;
        self.pairing_remaining_sec = 0;
        self.qr_uri = None;
        if let Some(prev) = self.qr_image.take() {
            cx.defer(move |cx| {
                cx.drop_image(prev, None);
            });
        }
    }
}

fn start_runtime(
    settings: Settings,
    app_busy: bool,
) -> Result<(u16, String, String, String), String> {
    shutdown();
    let data_dir = seiri_app::data_directory();
    let paths = BridgePaths::from_data_dir(&data_dir, &settings.bridge.spool_directory);
    let cert = Arc::new(CertStore::load_or_create(&paths.bridge_dir).map_err(|e| e.to_string())?);
    let store = Arc::new(JobStore::open(&paths.db_path).map_err(|e| e.to_string())?);
    let bridge_id = store.get_or_create_bridge_id().map_err(|e| e.to_string())?;
    let spool = Arc::new(SpoolManager::new(&paths.spool_dir).map_err(|e| e.to_string())?);

    let settings_lock = Arc::new(RwLock::new(settings.clone()));
    let s_backup = Arc::clone(&settings_lock);
    let backup = Arc::new(BackupStore::new(
        Arc::clone(&store),
        Arc::new(move || {
            s_backup
                .read()
                .map(|g| g.bridge.clone())
                .unwrap_or_default()
        }),
    ));
    let low_disk = Arc::new(Mutex::new(None::<String>));
    let low_ref = Arc::clone(&low_disk);
    backup.set_low_disk_callback(Arc::new(move |msg| {
        if let Ok(mut g) = low_ref.lock() {
            *g = Some(msg);
        }
    }));

    let busy_flag = Arc::new(AtomicBool::new(app_busy));
    let s_worker = Arc::clone(&settings_lock);
    let backend: Arc<dyn BridgeTaggerBackend> = Arc::new(WorkerTaggerBackend::new(
        data_dir,
        Arc::new(move || s_worker.read().map(|g| g.clone()).unwrap_or_default()),
        None,
        Arc::clone(&busy_flag),
    ));

    let s_eng = Arc::clone(&settings_lock);
    let engine = Arc::new(JobEngine::new(
        Arc::clone(&store),
        Arc::clone(&spool),
        backup,
        backend,
        Arc::new(move || s_eng.read().map(|g| g.clone()).unwrap_or_default()),
    ));

    let pairing = Arc::new(PairingService::new(
        Arc::clone(&cert),
        Arc::clone(&store),
        settings.bridge.backup_enabled,
    ));

    let s_host = Arc::clone(&settings_lock);
    let host = Arc::new(BridgeHost::new(
        Arc::clone(&cert),
        Arc::clone(&engine),
        Arc::clone(&pairing),
        Arc::new(move || s_host.read().map(|g| g.clone()).unwrap_or_default()),
    ));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("seiri-bridge")
        .build()
        .map_err(|e| format!("bridge tokio runtime: {e}"))?;

    engine.start(rt.handle()).map_err(|e| e.to_string())?;
    let port = rt
        .block_on(host.start(Some(settings.bridge.port)))
        .map_err(|e| e.to_string())?;

    let mdns = Arc::new(MdnsAdvertiser::new());
    let machine = resolve_machine_name();
    if let Err(err) = mdns.start(&bridge_id, &machine, port, cert.spki_fingerprint_short()) {
        tracing::warn!(error = %err, "mDNS advertisement failed");
    }

    let fp_hex = cert.spki_sha256_hex().to_string();
    let fp_short = cert.spki_fingerprint_short().to_string();
    if let Ok(mut slot) = runtime_slot().lock() {
        *slot = Some(ActiveBridge {
            rt,
            cert,
            store,
            pairing,
            engine,
            host,
            mdns,
            settings_lock,
            app_busy: busy_flag,
            low_disk,
        });
    }
    Ok((port, bridge_id, fp_hex, fp_short))
}

struct PollSnapshot {
    running: bool,
    actual_port: u16,
    pairing_code: Option<String>,
    pairing_remaining_sec: i64,
    devices: Vec<DeviceRecord>,
    jobs: Vec<JobSummaryRow>,
    pending_jobs: usize,
    low_disk: Option<String>,
}

fn read_poll_snapshot() -> PollSnapshot {
    if let Ok(guard) = runtime_slot().lock()
        && let Some(active) = guard.as_ref()
    {
        let running = active.host.is_listening();
        let actual_port = active.host.actual_port();
        let (pairing_code, pairing_remaining_sec) = match active.pairing.remaining_seconds() {
            Some((code, rem)) => (Some(code), rem),
            None => (None, 0),
        };
        let devices = active.store.list_devices().unwrap_or_default();
        let jobs = active.store.list_jobs(200).unwrap_or_default();
        let pending_jobs = active.store.count_pending_jobs().unwrap_or(0).max(0) as usize;
        let low_disk = active.low_disk.lock().ok().and_then(|g| g.clone());
        return PollSnapshot {
            running,
            actual_port,
            pairing_code,
            pairing_remaining_sec,
            devices,
            jobs,
            pending_jobs,
            low_disk,
        };
    }
    PollSnapshot {
        running: false,
        actual_port: 0,
        pairing_code: None,
        pairing_remaining_sec: 0,
        devices: Vec::new(),
        jobs: Vec::new(),
        pending_jobs: 0,
        low_disk: None,
    }
}

impl SeiriShell {
    pub(crate) fn start_bridge_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let snap = read_poll_snapshot();
                let Ok(()) = this.update(cx, |shell, cx| {
                    let app_busy = shell.tagger_ui.running_job.is_some();
                    shell.bridge_ui.set_app_busy(app_busy);

                    let changed = shell.bridge_ui.running != snap.running
                        || shell.bridge_ui.actual_port != snap.actual_port
                        || shell.bridge_ui.pairing_remaining_sec != snap.pairing_remaining_sec
                        || shell.bridge_ui.pending_jobs != snap.pending_jobs
                        || shell.bridge_ui.devices.len() != snap.devices.len()
                        || shell.bridge_ui.jobs.len() != snap.jobs.len()
                        || shell.bridge_ui.low_disk_warning != snap.low_disk;

                    if snap.running {
                        shell.bridge_ui.running = true;
                        shell.bridge_ui.actual_port = snap.actual_port;
                        shell.bridge_ui.devices = snap.devices;
                        shell.bridge_ui.jobs = snap.jobs;
                        shell.bridge_ui.pending_jobs = snap.pending_jobs;
                        shell.bridge_ui.low_disk_warning = snap.low_disk;
                        if snap.pairing_code.is_none() && shell.bridge_ui.pairing_code.is_some() {
                            shell.bridge_ui.clear_qr(cx);
                        } else {
                            shell.bridge_ui.pairing_code = snap.pairing_code;
                            shell.bridge_ui.pairing_remaining_sec = snap.pairing_remaining_sec;
                        }
                    } else if shell.bridge_ui.running {
                        shell.bridge_ui.running = false;
                        shell.bridge_ui.actual_port = 0;
                        shell.bridge_ui.pending_jobs = 0;
                        shell.bridge_ui.clear_qr(cx);
                    }
                    if changed {
                        cx.notify();
                    }
                }) else {
                    break;
                };
            }
        })
        .detach();
    }

    pub(crate) fn start_bridge_server(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.clone();
        let app_busy = self.tagger_ui.running_job.is_some();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { start_runtime(settings, app_busy) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok((port, bridge_id, fp_hex, fp_short)) => {
                        shell.bridge_ui.running = true;
                        shell.bridge_ui.actual_port = port;
                        shell.bridge_ui.bridge_id = bridge_id;
                        shell.bridge_ui.fingerprint_hex = fp_hex;
                        shell.bridge_ui.fingerprint_short = fp_short;
                        shell.bridge_ui.lan_ip = detect_lan_ipv4();
                        shell.bridge_ui.last_error = None;
                        let snap = read_poll_snapshot();
                        shell.bridge_ui.devices = snap.devices;
                        shell.bridge_ui.jobs = snap.jobs;
                    }
                    Err(err) => {
                        shell.bridge_ui.running = false;
                        shell.bridge_ui.last_error = Some(err.clone());
                        shell.status_notice = Some(format!("Bridge failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn stop_bridge_server(&mut self, cx: &mut Context<Self>) {
        self.bridge_ui.clear_qr(cx);
        self.bridge_ui.running = false;
        self.bridge_ui.actual_port = 0;
        self.bridge_ui.pending_jobs = 0;
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async { shutdown() }).await;
            let _ = this.update(cx, |shell, cx| {
                shell.status_notice = Some("Bridge stopped".to_string());
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_bridge_enabled(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.bridge.enabled;
        self.settings.bridge.enabled = next;
        self.persist_settings();
        if next {
            self.start_bridge_server(cx);
        } else {
            self.stop_bridge_server(cx);
        }
    }

    pub(crate) fn apply_bridge_port(&mut self, raw: &str, cx: &mut Context<Self>) {
        let Ok(port) = raw.trim().parse::<u16>() else {
            self.status_notice = Some("Enter a valid port (1024–65535)".to_string());
            cx.notify();
            return;
        };
        if port == 0 {
            self.status_notice = Some("Port must be > 0".to_string());
            cx.notify();
            return;
        }
        self.settings.bridge.port = port;
        self.persist_settings();
        if self.settings.bridge.enabled {
            self.start_bridge_server(cx);
        } else {
            self.status_notice = Some(format!("Bridge port set to {port}"));
            cx.notify();
        }
    }

    pub(crate) fn pick_bridge_backup_folder(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx.background_spawn(async { pick_folder() }).await;
            if let Some(dir) = picked {
                let _ = this.update(cx, |shell, cx| {
                    let clean = seiri_core::display_path(&dir);
                    shell.settings.bridge.backup_root = clean.clone();
                    shell.persist_settings();
                    shell.status_notice = Some(format!("Bridge backup folder: {clean}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_bridge_pairing(&mut self, cx: &mut Context<Self>) {
        if !self.bridge_ui.running {
            self.status_notice = Some("Enable Bridge server first to start pairing".to_string());
            cx.notify();
            return;
        }
        let info = if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            let win = active.pairing.start_pairing_window();
            let port = active.host.actual_port();
            let fp_hex = active.cert.spki_sha256_hex().to_string();
            Some((win, port, fp_hex))
        } else {
            None
        };
        let Some((win, port, fp_hex)) = info else {
            return;
        };
        let host_ip = self
            .bridge_ui
            .lan_ip
            .clone()
            .unwrap_or_else(|| "127.0.0.1".to_string());
        self.bridge_ui.clear_qr(cx);
        self.bridge_ui.pairing_code = Some(win.code.clone());
        self.bridge_ui.pairing_remaining_sec = 120;
        if let Ok(uri) = build_pairing_uri(&host_ip, port, &win.code, &fp_hex) {
            self.bridge_ui.qr_uri = Some(uri.clone());
            if let Ok((w, h, mut bgra)) = render_qr_rgba(&uri, 4, 2) {
                for pixel in bgra.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                if let Ok(frame) = ImageFrame::from_bgra(w, h, bgra, Duration::ZERO) {
                    self.bridge_ui.qr_image = Some(Arc::new(RenderImage::from_frames(vec![frame])));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn close_bridge_pairing(&mut self, cx: &mut Context<Self>) {
        if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            active.pairing.close_pairing_window();
        }
        self.bridge_ui.clear_qr(cx);
        cx.notify();
    }

    pub(crate) fn toggle_device_backup(&mut self, device_id: String, cx: &mut Context<Self>) {
        if let Some(dev) = self
            .bridge_ui
            .devices
            .iter()
            .find(|d| d.device_id == device_id)
            .cloned()
        {
            let next_backup = !dev.allow_backup;
            let req_app = dev.require_approval;
            let _ = update_device_flags(&device_id, next_backup, req_app);
            let snap = read_poll_snapshot();
            self.bridge_ui.devices = snap.devices;
            cx.notify();
        }
    }

    pub(crate) fn toggle_device_approval(&mut self, device_id: String, cx: &mut Context<Self>) {
        if let Some(dev) = self
            .bridge_ui
            .devices
            .iter()
            .find(|d| d.device_id == device_id)
            .cloned()
        {
            let next_app = !dev.require_approval;
            let _ = update_device_flags(&device_id, dev.allow_backup, next_app);
            let snap = read_poll_snapshot();
            self.bridge_ui.devices = snap.devices;
            cx.notify();
        }
    }

    pub(crate) fn revoke_bridge_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            let _ = active.store.revoke_device(&device_id);
        } else {
            let paths = BridgePaths::from_data_dir(
                &seiri_app::data_directory(),
                &self.settings.bridge.spool_directory,
            );
            if let Ok(store) = JobStore::open(&paths.db_path) {
                let _ = store.revoke_device(&device_id);
            }
        }
        if let Some(d) = self
            .bridge_ui
            .devices
            .iter_mut()
            .find(|d| d.device_id == device_id)
        {
            d.revoked_at = Some("revoked".to_string());
        }
        cx.notify();
    }

    pub(crate) fn approve_bridge_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            let _ = active.engine.approve_job(&job_id);
            let snap = read_poll_snapshot();
            self.bridge_ui.jobs = snap.jobs;
            self.bridge_ui.pending_jobs = snap.pending_jobs;
            cx.notify();
        }
    }

    pub(crate) fn cancel_bridge_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        if let Ok(guard) = runtime_slot().lock()
            && let Some(active) = guard.as_ref()
        {
            let _ = active.engine.cancel_job(&job_id);
            let snap = read_poll_snapshot();
            self.bridge_ui.jobs = snap.jobs;
            self.bridge_ui.pending_jobs = snap.pending_jobs;
            cx.notify();
        }
    }
}

fn update_device_flags(
    device_id: &str,
    allow_backup: bool,
    require_approval: bool,
) -> Result<(), String> {
    if let Ok(guard) = runtime_slot().lock()
        && let Some(active) = guard.as_ref()
    {
        return active
            .store
            .set_device_flags(device_id, allow_backup, require_approval)
            .map_err(|e| e.to_string());
    }
    Ok(())
}

fn port_input_menu(
    _: &Entity<InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut Window,
    _: &mut gpui::App,
) {
}

/// Render the full Android Companion Bridge card inside Settings (`M7-T03`).
pub(crate) fn render_bridge_settings_card(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> gpui::Div {
    let enabled = shell.settings.bridge.enabled;
    let running = shell.bridge_ui.running;
    let port = if running && shell.bridge_ui.actual_port > 0 {
        shell.bridge_ui.actual_port
    } else {
        shell.settings.bridge.port
    };
    let backup_on = shell.settings.bridge.backup_enabled;
    let backup_root = shell.settings.bridge.backup_root.clone();
    let allow_tailscale = shell.settings.bridge.allow_tailscale;
    let fp_short = if shell.bridge_ui.fingerprint_short.is_empty() {
        "—".to_string()
    } else {
        shell.bridge_ui.fingerprint_short.clone()
    };
    let status_line = if running {
        format!(
            "Active · https://{}:{port} · Fingerprint {fp_short}",
            shell.bridge_ui.lan_ip.as_deref().unwrap_or("127.0.0.1")
        )
    } else if enabled {
        "Starting server…".to_string()
    } else {
        format!("Stopped · Fingerprint {fp_short}")
    };

    let mut card = v_flex()
        .max_w(px(740.))
        .p(px(16.))
        .gap(px(12.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Companion Bridge"),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(
                            "Connect Seiri Android over Wi-Fi for remote tagging and phone backup.",
                        )),
                )
                .child(crate::settings_view::fluent_switch(
                    "br-toggle-enabled",
                    enabled,
                    p,
                    cx.listener(|this, _, _, cx| this.toggle_bridge_enabled(cx)),
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(if running { p.accent } else { p.text_secondary })
                .child(status_line),
        )
        .when_some(shell.bridge_ui.last_error.clone(), |d, err| {
            d.child(
                div()
                    .text_xs()
                    .text_color(p.danger)
                    .child(format!("Error: {err}")),
            )
        })
        .when_some(shell.bridge_ui.low_disk_warning.clone(), |d, warn| {
            d.child(div().text_xs().text_color(p.danger).child(warn))
        })
        .child(
            h_flex()
                .gap(px(10.))
                .items_center()
                .flex_wrap()
                .child(div().text_xs().text_color(p.text_secondary).child("Port"))
                .child(div().w(px(90.)).child(seiri_ui::input::Input::new(
                    &shell.bridge_ui.port_input,
                    port_input_menu,
                )))
                .child(pill_btn(
                    "br-apply-port",
                    "Apply",
                    IconName::Check,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        let txt = this.bridge_ui.port_input.read(cx).value().to_string();
                        this.apply_bridge_port(&txt, cx);
                    }),
                ))
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Allow Tailscale"),
                        )
                        .child(crate::settings_view::fluent_switch(
                            "br-tailscale",
                            allow_tailscale,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.bridge.allow_tailscale =
                                    !this.settings.bridge.allow_tailscale;
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                ),
        )
        .child(
            h_flex()
                .gap(px(10.))
                .items_center()
                .flex_wrap()
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Phone backup"),
                        )
                        .child(crate::settings_view::fluent_switch(
                            "br-backup-toggle",
                            backup_on,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.bridge.backup_enabled =
                                    !this.settings.bridge.backup_enabled;
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                )
                .child(pill_btn(
                    "br-pick-backup",
                    "Backup Folder…",
                    IconName::FolderOpen,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| this.pick_bridge_backup_folder(cx)),
                ))
                .child(div().text_xs().text_color(p.text_tertiary).child(
                    if backup_root.trim().is_empty() {
                        "Not set".to_string()
                    } else {
                        seiri_core::strip_verbatim_str(&backup_root)
                    },
                )),
        );

    // Paired devices + dashed-outline Pair New Device card
    let active_devices: Vec<DeviceRecord> = shell
        .bridge_ui
        .devices
        .iter()
        .filter(|d| d.revoked_at.is_none())
        .cloned()
        .collect();
    let mut devs_grid = h_flex().flex_wrap().gap(px(10.)).items_stretch();
    for (ix, dev) in active_devices.iter().enumerate() {
        let did_b = dev.device_id.clone();
        let did_a = dev.device_id.clone();
        let did_r = dev.device_id.clone();
        let last_seen = dev
            .last_seen_at
            .as_deref()
            .map(seiri_app::format_utc_as_local)
            .unwrap_or_else(|| "Just paired".to_string());
        let conn_label = if running && dev.last_seen_at.is_some() {
            "Connected"
        } else if running {
            "Ready"
        } else {
            "Server off"
        };
        let conn_active = running && dev.last_seen_at.is_some();

        devs_grid = devs_grid.child(
            v_flex()
                .w(px(344.))
                .p(px(12.))
                .gap(px(8.))
                .rounded(radius::MEDIUM)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(if conn_active {
                    p.selection_border
                } else {
                    p.border
                })
                .child(
                    h_flex().justify_between().items_center().gap(px(8.)).child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_shrink_0()
                                    .rounded(radius::SMALL)
                                    .bg(p.selection)
                                    .border(BORDER)
                                    .border_color(p.selection_border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Icon::new(IconName::Wifi).size(icon::SM).text_color(
                                        if conn_active {
                                            p.accent
                                        } else {
                                            p.text_secondary
                                        },
                                    )),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(1.))
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(p.text)
                                                    .child(format!(
                                                        "{} ({})",
                                                        dev.name, dev.platform
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded(radius::SMALL)
                                                    .bg(if conn_active {
                                                        p.selection
                                                    } else {
                                                        p.hover
                                                    })
                                                    .text_xs()
                                                    .text_color(if conn_active {
                                                        p.accent
                                                    } else {
                                                        p.text_secondary
                                                    })
                                                    .child(conn_label),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.text_tertiary)
                                            .truncate()
                                            .child(format!(
                                                "Seen {last_seen} · IP {}",
                                                dev.last_ip.as_deref().unwrap_or("—")
                                            )),
                                    ),
                            ),
                    ),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .justify_between()
                        .items_center()
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .child(pill_btn(
                                    ("br-dev-bk", ix),
                                    if dev.allow_backup {
                                        "Backup"
                                    } else {
                                        "No backup"
                                    },
                                    IconName::Server,
                                    dev.allow_backup,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_device_backup(did_b.clone(), cx);
                                    }),
                                ))
                                .child(pill_btn(
                                    ("br-dev-app", ix),
                                    if dev.require_approval {
                                        "Approval"
                                    } else {
                                        "Auto-Run"
                                    },
                                    IconName::ShieldCheck,
                                    dev.require_approval,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_device_approval(did_a.clone(), cx);
                                    }),
                                )),
                        )
                        .child(crate::settings_view::icon_action_btn(
                            ("br-dev-rev", ix),
                            IconName::Trash,
                            "Revoke device",
                            false,
                            true,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                this.revoke_bridge_device(did_r.clone(), cx);
                            }),
                        )),
                ),
        );
    }

    if let Some(code) = shell.bridge_ui.pairing_code.clone() {
        let formatted_code = if code.len() == 6 {
            format!("{}-{}", &code[..3], &code[3..])
        } else {
            code
        };
        devs_grid = devs_grid.child(
            h_flex()
                .w(px(344.))
                .p(px(12.))
                .gap(px(12.))
                .items_center()
                .rounded(radius::MEDIUM)
                .bg(p.selection)
                .border(BORDER)
                .border_color(p.accent)
                .when_some(shell.bridge_ui.qr_image.clone(), |d, qr| {
                    d.child(
                        div()
                            .p(px(4.))
                            .rounded(radius::SMALL)
                            .bg(gpui::rgb(0xFFFFFF))
                            .child(img(qr).size(px(96.))),
                    )
                })
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(p.accent)
                                .child(formatted_code),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "Expires in {}s · scan with Seiri Android",
                            shell.bridge_ui.pairing_remaining_sec
                        )))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .child(crate::settings_view::icon_action_btn(
                                    "br-regen-pair",
                                    IconName::RefreshCw,
                                    "Regenerate code",
                                    false,
                                    false,
                                    p,
                                    cx.listener(|this, _, _, cx| this.start_bridge_pairing(cx)),
                                ))
                                .child(crate::settings_view::icon_action_btn(
                                    "br-close-pair",
                                    IconName::X,
                                    "Close pairing",
                                    false,
                                    false,
                                    p,
                                    cx.listener(|this, _, _, cx| this.close_bridge_pairing(cx)),
                                )),
                        ),
                ),
        );
    } else {
        devs_grid = devs_grid.child(
            h_flex()
                .id("br-start-pair")
                .relative()
                .w(px(344.))
                .min_h(px(74.))
                .p(px(12.))
                .gap(px(10.))
                .items_center()
                .rounded(radius::MEDIUM)
                .bg(p.tile_bg.opacity(0.45))
                .cursor_pointer()
                .hover(|s| s.bg(p.hover.opacity(0.55)))
                .child(crate::settings_view::dashed_border_overlay(
                    p.border.opacity(0.95),
                ))
                .child(
                    div()
                        .size(px(32.))
                        .flex_shrink_0()
                        .rounded(radius::SMALL)
                        .bg(p.hover)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::ShieldCheck)
                                .size(icon::SM)
                                .text_color(p.accent),
                        ),
                )
                .child(
                    v_flex()
                        .gap(px(1.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child("Pair New Device"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .child("Generate QR code & 6-digit pairing PIN"),
                        ),
                )
                .on_click(cx.listener(|this, _, _, cx| this.start_bridge_pairing(cx))),
        );
    }

    let devs_box = v_flex()
        .gap(px(8.))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child(format!("Paired Devices ({})", active_devices.len())),
        )
        .child(devs_grid);
    card = card.child(devs_box);

    // Collapsible Bridge Jobs history section with local date & time and status badges
    let jobs_open = shell.settings_bridge_jobs_open;
    let total_jobs = shell.bridge_ui.jobs.len();
    let mut jobs_section = v_flex()
        .gap(px(8.))
        .pt(px(2.))
        .child(div().h(px(1.)).bg(p.divider))
        .child(
            h_flex()
                .id("br-jobs-collapse")
                .justify_between()
                .items_center()
                .cursor_pointer()
                .py(px(2.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            Icon::new(if jobs_open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(seiri_ui::tokens::icon::XS)
                            .text_color(p.text_tertiary),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child(format!(
                                    "Bridge Jobs ({total_jobs} total · {} active)",
                                    shell.bridge_ui.pending_jobs
                                )),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child(if jobs_open {
                            "Click to collapse"
                        } else {
                            "Show history"
                        }),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_bridge_jobs_open = !this.settings_bridge_jobs_open;
                    cx.notify();
                })),
        );

    if jobs_open {
        if shell.bridge_ui.jobs.is_empty() {
            jobs_section = jobs_section.child(
                div()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child("No Bridge jobs recorded yet."),
            );
        } else {
            for (ix, job) in shell.bridge_ui.jobs.iter().enumerate() {
                let jid_app = job.job_id.clone();
                let jid_can = job.job_id.clone();
                let is_await = job.state == seiri_bridge::job_states::AWAITING_APPROVAL;
                let is_open = !seiri_bridge::job_states::is_terminal(&job.state);
                let is_err = job.state.eq_ignore_ascii_case("failed")
                    || job.state.eq_ignore_ascii_case("canceled")
                    || job.failed > 0;
                let when_local = seiri_app::format_utc_as_local(&job.created_at);
                let badge_bg = if is_await || is_open {
                    p.selection
                } else if is_err {
                    gpui::hsla(0.0, 0.72, 0.50, 0.16)
                } else {
                    gpui::hsla(0.36, 0.55, 0.45, 0.16)
                };
                let badge_fg = if is_await || is_open {
                    p.accent
                } else if is_err {
                    p.danger
                } else {
                    gpui::hsla(0.36, 0.65, 0.68, 1.0)
                };

                jobs_section = jobs_section.child(
                    h_flex()
                        .p(px(10.))
                        .gap(px(10.))
                        .justify_between()
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    h_flex()
                                        .gap(px(6.))
                                        .items_center()
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(p.text)
                                                .child(format!(
                                                    "{} · {}",
                                                    job.device_name,
                                                    if job.album_name.is_empty() {
                                                        "Batch"
                                                    } else {
                                                        &job.album_name
                                                    }
                                                )),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(radius::SMALL)
                                                .bg(badge_bg)
                                                .text_xs()
                                                .text_color(badge_fg)
                                                .child(job.state.clone()),
                                        ),
                                )
                                .child(div().text_xs().text_color(p.text_tertiary).child(format!(
                                    "{when_local} · {}/{} tagged{}",
                                    job.tagged,
                                    job.total,
                                    if job.failed > 0 {
                                        format!(" · {} failed", job.failed)
                                    } else {
                                        String::new()
                                    }
                                ))),
                        )
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .when(is_await, |d| {
                                    d.child(pill_btn(
                                        ("br-job-app", ix),
                                        "Approve",
                                        IconName::Check,
                                        true,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.approve_bridge_job(jid_app.clone(), cx);
                                        }),
                                    ))
                                })
                                .when(is_open, |d| {
                                    d.child(pill_btn(
                                        ("br-job-can", ix),
                                        "Cancel",
                                        IconName::X,
                                        false,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.cancel_bridge_job(jid_can.clone(), cx);
                                        }),
                                    ))
                                }),
                        ),
                );
            }
        }
    }
    card = card.child(jobs_section);

    card
}

fn pill_btn(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    icon_name: IconName,
    active: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = p.pressed;
    h_flex()
        .id(id)
        .h(px(30.))
        .px(px(10.))
        .gap(px(6.))
        .items_center()
        .rounded(radius::SMALL)
        .border(BORDER)
        .border_color(if active { p.selection_border } else { p.border })
        .bg(if active { p.selection } else { p.hover })
        .text_xs()
        .text_color(if active { p.accent } else { p.text })
        .cursor_pointer()
        .hover(move |s| s.bg(if active { p.selection } else { hover }))
        .child(Icon::new(icon_name).size(seiri_ui::tokens::icon::XS))
        .child(label.into())
        .on_click(on_click)
}
