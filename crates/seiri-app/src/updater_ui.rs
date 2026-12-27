//! In-app updater state, background check/download/stage orchestration,
//! non-blocking shell banner, and Settings -> Updates controls (`M5-T07`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement, IntoElement as _, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use seiri_ui::tokens::{BORDER, icon, radius, space};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};
use seiri_updater::{
    DownloadProgress, GitHubReleaseBackend, RELEASES_PAGE_URL, ReleaseCandidate, StagedUpdate,
    UpdateBackend, UpdateCheck, installed_version, is_version_skipped,
};

use crate::shell::SeiriShell;
use crate::video_host;

#[derive(Debug, Default)]
pub(crate) struct AppUpdateState {
    pub checking: bool,
    pub downloading: bool,
    pub progress_text: Option<String>,
    pub available: Option<ReleaseCandidate>,
    pub staged: Option<StagedUpdate>,
    pub status_text: Option<String>,
    pub error: Option<String>,
    pub banner_dismissed: bool,
}

fn current_install_dir() -> Result<(PathBuf, String), String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("cannot locate running seiri.exe path: {err}"))?;
    let dir = exe
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "cannot resolve install directory".to_string())?;
    let exe_name = exe
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "seiri.exe".to_string());
    Ok((dir, exe_name))
}

impl SeiriShell {
    pub(crate) fn check_for_updates(&mut self, user_initiated: bool, cx: &mut Context<Self>) {
        if self.update_state.checking || self.update_state.downloading {
            return;
        }
        self.update_state.checking = true;
        if user_initiated {
            self.update_state.error = None;
            self.update_state.status_text = Some("Checking GitHub Releases…".to_string());
        }
        cx.notify();

        let channel = self.settings.updates.channel;
        let skipped = self.settings.updates.skipped_version.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let backend = GitHubReleaseBackend::new();
                    backend.check_for_update(installed_version(), channel)
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                shell.update_state.checking = false;
                match res {
                    Ok(UpdateCheck::UpToDate { current }) => {
                        shell.settings.updates.last_checked = Some(seiri_app::utc_now());
                        shell.persist_settings();
                        shell.update_state.available = None;
                        if user_initiated {
                            shell.update_state.status_text =
                                Some(format!("Up to date (v{current})"));
                        } else {
                            shell.update_state.status_text = None;
                        }
                    }
                    Ok(UpdateCheck::Available(candidate)) => {
                        shell.settings.updates.last_checked = Some(seiri_app::utc_now());
                        let is_skipped = is_version_skipped(&candidate, skipped.as_deref());
                        if user_initiated && is_skipped {
                            shell.settings.updates.skipped_version = None;
                        }
                        shell.persist_settings();
                        if !user_initiated && is_skipped {
                            shell.update_state.available = None;
                            shell.update_state.status_text = None;
                        } else {
                            shell.update_state.banner_dismissed = false;
                            shell.update_state.status_text =
                                Some(format!("Update available: v{}", candidate.version));
                            shell.update_state.available = Some(candidate);
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "update check failed");
                        if user_initiated {
                            shell.update_state.error = Some(err.to_string());
                            shell.update_state.status_text = None;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn start_update_download(&mut self, cx: &mut Context<Self>) {
        if self.update_state.downloading {
            return;
        }
        let Some(candidate) = self.update_state.available.clone() else {
            return;
        };
        let Ok((install_dir, _)) = current_install_dir() else {
            self.update_state.error = Some("Cannot determine installation directory.".to_string());
            cx.notify();
            return;
        };
        if !seiri_app::is_install_dir_writable(&install_dir) {
            self.update_state.error = Some(format!(
                "Install folder '{}' is read-only. Download the update manually from GitHub Releases.",
                seiri_core::display_path(&install_dir)
            ));
            cx.notify();
            return;
        }

        self.update_state.downloading = true;
        self.update_state.error = None;
        self.update_state.progress_text = Some("Starting download…".to_string());
        cx.notify();

        let dl_bytes = Arc::new(AtomicU64::new(0));
        let total_bytes = Arc::new(AtomicU64::new(candidate.zip_size));
        let dl_poll = Arc::clone(&dl_bytes);
        let tot_poll = Arc::clone(&total_bytes);

        // Poll atomic download counters smoothly so Settings & banner show live progress.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut still_running = false;
                let _ = this.update(cx, |shell, cx| {
                    if shell.update_state.downloading {
                        still_running = true;
                        let tot = tot_poll.load(Ordering::Relaxed);
                        let prog = DownloadProgress {
                            downloaded_bytes: dl_poll.load(Ordering::Relaxed),
                            total_bytes: (tot > 0).then_some(tot),
                        };
                        shell.update_state.progress_text =
                            Some(seiri_app::format_download_progress(prog));
                        cx.notify();
                    }
                });
                if !still_running {
                    break;
                }
            }
        })
        .detach();

        let updates_dir = seiri_app::updates_directory();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let backend = GitHubReleaseBackend::new();
                    backend.download_and_stage(&candidate, &updates_dir, &mut |p| {
                        dl_bytes.store(p.downloaded_bytes, Ordering::Relaxed);
                        if let Some(tot) = p.total_bytes {
                            total_bytes.store(tot, Ordering::Relaxed);
                        }
                    })
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                shell.update_state.downloading = false;
                shell.update_state.progress_text = None;
                match res {
                    Ok(staged) => {
                        shell.update_state.status_text = Some(format!(
                            "Verified SHA-256 & staged v{} — ready to restart",
                            staged.version
                        ));
                        shell.update_state.staged = Some(staged);
                        shell.update_state.banner_dismissed = false;
                    }
                    Err(err) => {
                        shell.update_state.error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn skip_available_update(&mut self, cx: &mut Context<Self>) {
        if let Some(candidate) = self.update_state.available.take() {
            self.settings.updates.skipped_version = Some(candidate.version.clone());
            self.persist_settings();
            self.update_state.status_text = Some(format!("Skipped v{}", candidate.version));
            self.update_state.banner_dismissed = true;
            cx.notify();
        }
    }

    pub(crate) fn open_release_notes_or_page(&mut self, cx: &mut Context<Self>) {
        let url = self
            .update_state
            .staged
            .as_ref()
            .map(|s| s.release_url.clone())
            .or_else(|| {
                self.update_state
                    .available
                    .as_ref()
                    .map(|a| a.html_url.clone())
            })
            .unwrap_or_else(|| RELEASES_PAGE_URL.to_string());
        if let Err(err) = seiri_app::open_external_url(&url) {
            self.update_state.error = Some(err);
            cx.notify();
        }
    }

    pub(crate) fn apply_staged_update_and_restart(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = self.update_state.staged.clone() else {
            return;
        };
        let (install_dir, exe_name) = match current_install_dir() {
            Ok(v) => v,
            Err(err) => {
                self.update_state.error = Some(err);
                cx.notify();
                return;
            }
        };
        if !seiri_app::is_install_dir_writable(&install_dir) {
            self.update_state.error = Some(format!(
                "Install folder '{}' is not writable. Please install manually from Releases.",
                seiri_core::display_path(&install_dir)
            ));
            cx.notify();
            return;
        }

        let helper_src = [
            staged.staging_dir.join("seiri-update-helper.exe"),
            install_dir.join("seiri-update-helper.exe"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let Some(helper_src) = helper_src else {
            self.update_state.error = Some(
                "seiri-update-helper.exe was not found in the staged update or install directory."
                    .to_string(),
            );
            cx.notify();
            return;
        };

        let updates_dir = seiri_app::updates_directory();
        if let Err(err) = std::fs::create_dir_all(&updates_dir) {
            self.update_state.error = Some(format!("Cannot create updates folder: {err}"));
            cx.notify();
            return;
        }
        let runner_path = updates_dir.join("seiri-update-helper-runner.exe");
        if let Err(err) = std::fs::copy(&helper_src, &runner_path) {
            self.update_state.error = Some(format!("Cannot prepare update helper: {err}"));
            cx.notify();
            return;
        }

        // Graceful shutdown before handing off to `seiri-update-helper`:
        // 1) shut down Bridge server, mDNS, and worker
        // 2) shut down STA overlay video host
        // 3) stop all filesystem watchers
        // 4) flush SQLite WAL & settings.toml
        crate::bridge_ui::shutdown();
        video_host::shutdown();
        self.watchers.clear();
        self.persist_settings();
        seiri_app::flush_sqlite_wal(&self.db_path);

        let pid = std::process::id().to_string();
        match Command::new(&runner_path)
            .arg("--pid")
            .arg(pid)
            .arg("--install-dir")
            .arg(&install_dir)
            .arg("--staging-dir")
            .arg(&staged.staging_dir)
            .arg("--exe-name")
            .arg(&exe_name)
            .spawn()
        {
            Ok(_) => {
                tracing::info!(version = %staged.version, "launched seiri-update-helper; exiting to apply update");
                cx.quit();
            }
            Err(err) => {
                self.update_state.error = Some(format!("Failed to launch update helper: {err}"));
                cx.notify();
            }
        }
    }
}

pub(crate) fn render_update_banner(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> Option<AnyElement> {
    if shell.update_state.banner_dismissed {
        return None;
    }
    let staged = shell.update_state.staged.as_ref();
    let avail = shell.update_state.available.as_ref();
    if staged.is_none() && avail.is_none() && shell.update_state.error.is_none() {
        return None;
    }
    if staged.is_none() && avail.is_none() {
        return None;
    }

    let ver = staged
        .map(|s| s.version.as_str())
        .or_else(|| avail.map(|a| a.version.as_str()))
        .unwrap_or("");
    let headline = if staged.is_some() {
        format!("Seiri v{ver} is verified and ready to install")
    } else if shell.update_state.downloading {
        let prog = shell
            .update_state
            .progress_text
            .as_deref()
            .unwrap_or("Downloading…");
        format!("Downloading Seiri v{ver}: {prog}")
    } else {
        format!("Update available: Seiri v{ver}")
    };

    Some(
        h_flex()
            .id("seiri-update-banner")
            .h(px(34.))
            .flex_shrink_0()
            .px(px(14.))
            .gap(space::SM)
            .justify_between()
            .bg(p.accent.opacity(0.14))
            .border_b(BORDER)
            .border_color(p.accent.opacity(0.35))
            .child(
                h_flex()
                    .gap(space::SM)
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Download)
                            .size(icon::XS)
                            .text_color(p.accent),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text)
                            .truncate()
                            .child(headline),
                    )
                    .when_some(shell.update_state.error.as_ref(), |d, err| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(p.danger)
                                .truncate()
                                .child(err.clone()),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .when(staged.is_some(), |d| {
                        d.child(
                            h_flex()
                                .id("banner-apply-upd")
                                .h(px(22.))
                                .px(px(10.))
                                .rounded(radius::SMALL)
                                .bg(p.accent)
                                .text_xs()
                                .text_color(gpui::white())
                                .cursor_pointer()
                                .child("Restart to apply")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.apply_staged_update_and_restart(cx);
                                })),
                        )
                    })
                    .when(staged.is_none() && !shell.update_state.downloading, |d| {
                        d.child(
                            h_flex()
                                .id("banner-dl-upd")
                                .h(px(22.))
                                .px(px(10.))
                                .rounded(radius::SMALL)
                                .bg(p.accent)
                                .text_xs()
                                .text_color(gpui::white())
                                .cursor_pointer()
                                .child("Update")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_update_download(cx);
                                })),
                        )
                    })
                    .child(
                        h_flex()
                            .id("banner-notes-upd")
                            .h(px(22.))
                            .px(px(8.))
                            .rounded(radius::SMALL)
                            .bg(p.hover)
                            .text_xs()
                            .text_color(p.text)
                            .cursor_pointer()
                            .child("Release notes")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_release_notes_or_page(cx);
                            })),
                    )
                    .when(staged.is_none(), |d| {
                        d.child(
                            h_flex()
                                .id("banner-skip-upd")
                                .h(px(22.))
                                .px(px(8.))
                                .rounded(radius::SMALL)
                                .bg(p.hover)
                                .text_xs()
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .child("Skip")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.skip_available_update(cx);
                                })),
                        )
                    })
                    .child(
                        h_flex()
                            .id("banner-close-upd")
                            .size(px(22.))
                            .justify_center()
                            .rounded(radius::SMALL)
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover).text_color(p.text))
                            .child(Icon::new(IconName::X).size(icon::XS))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.update_state.banner_dismissed = true;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element(),
    )
}

pub(crate) fn render_updates_controls(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let st = &shell.update_state;
    let last_checked = shell
        .settings
        .updates
        .last_checked
        .as_deref()
        .unwrap_or("Never");
    let skipped = shell.settings.updates.skipped_version.as_deref();

    v_flex()
        .gap(px(8.))
        .child(
            h_flex()
                .gap(px(12.))
                .flex_wrap()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(format!("Last checked: {last_checked}")),
                )
                .when_some(skipped, |d, ver| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child(format!("Skipped: v{ver}")),
                    )
                }),
        )
        .child(
            h_flex()
                .gap(px(8.))
                .flex_wrap()
                .child(
                    h_flex()
                        .id("upd-check-now")
                        .h(px(28.))
                        .px(px(12.))
                        .gap(px(6.))
                        .rounded(radius::SMALL)
                        .bg(p.hover)
                        .border(BORDER)
                        .border_color(p.border)
                        .text_xs()
                        .text_color(p.text)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.pressed))
                        .child(
                            Icon::new(IconName::RefreshCw)
                                .size(icon::XS)
                                .text_color(p.accent),
                        )
                        .child(if st.checking {
                            "Checking…"
                        } else {
                            "Check now"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.check_for_updates(true, cx);
                        })),
                )
                .when(st.staged.is_some(), |d| {
                    let ver = st.staged.as_ref().map(|s| s.version.as_str()).unwrap_or("");
                    d.child(
                        h_flex()
                            .id("upd-restart-apply")
                            .h(px(28.))
                            .px(px(12.))
                            .gap(px(6.))
                            .rounded(radius::SMALL)
                            .bg(p.accent)
                            .text_xs()
                            .text_color(gpui::white())
                            .cursor_pointer()
                            .child(Icon::new(IconName::Download).size(icon::XS))
                            .child(format!("Restart to apply v{ver}"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_staged_update_and_restart(cx);
                            })),
                    )
                })
                .when(st.staged.is_none() && st.available.is_some(), |d| {
                    let ver = st
                        .available
                        .as_ref()
                        .map(|a| a.version.as_str())
                        .unwrap_or("");
                    d.child(
                        h_flex()
                            .id("upd-download-now")
                            .h(px(28.))
                            .px(px(12.))
                            .gap(px(6.))
                            .rounded(radius::SMALL)
                            .bg(p.accent)
                            .text_xs()
                            .text_color(gpui::white())
                            .cursor_pointer()
                            .child(Icon::new(IconName::Download).size(icon::XS))
                            .child(if st.downloading {
                                st.progress_text
                                    .as_deref()
                                    .unwrap_or("Downloading…")
                                    .to_string()
                            } else {
                                format!("Update to v{ver}")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_update_download(cx);
                            })),
                    )
                    .child(
                        h_flex()
                            .id("upd-skip-btn")
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(radius::SMALL)
                            .bg(p.hover)
                            .border(BORDER)
                            .border_color(p.border)
                            .text_xs()
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .child("Skip version")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.skip_available_update(cx);
                            })),
                    )
                })
                .child(
                    h_flex()
                        .id("upd-releases-link")
                        .h(px(28.))
                        .px(px(10.))
                        .gap(px(5.))
                        .rounded(radius::SMALL)
                        .bg(p.hover)
                        .border(BORDER)
                        .border_color(p.border)
                        .text_xs()
                        .text_color(p.text)
                        .cursor_pointer()
                        .child(
                            Icon::new(IconName::ExternalLink)
                                .size(icon::XS)
                                .text_color(p.accent),
                        )
                        .child(if st.available.is_some() || st.staged.is_some() {
                            "Release notes"
                        } else {
                            "Releases page"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_release_notes_or_page(cx);
                        })),
                ),
        )
        .when_some(st.status_text.as_ref(), |d, msg| {
            d.child(div().text_xs().text_color(p.accent).child(msg.clone()))
        })
        .when_some(st.error.as_ref(), |d, err| {
            d.child(div().text_xs().text_color(p.danger).child(err.clone()))
        })
        .into_any_element()
}
