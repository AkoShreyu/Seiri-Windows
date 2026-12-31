# STATUS.md — Live Multi-Agent Tracker

> **Last Updated:** 2026-12-31 10:57 IST (2026-12-31 05:27 UTC)  
> **Current Version:** `0.3.0-beta.6` (post-beta.6 tag dedup, Inspector Edit Mode, live preview & drag-and-drop under `[Unreleased]`)  
> **Current Milestone:** `M8 Complete — Packaging, Core Audit, Polish & v1.0 Release` (`M0`–`M8` complete)

---

## Active Claims

*Claim your task here before starting work. Remove your row when you move the task to Completed.*

| Task ID | Agent | Branch | Started (UTC / IST) | Notes |
| --- | --- | --- | --- | --- |
| *(none)* | — | — | — | `v0.2.0-beta.5` tagged; `M0`–`M8` complete; ready for post-M8 QA & polish pass before `v1.0.0` |

---

## Milestone Progress

| Milestone | Name | Status | Progress | Target Version |
| --- | --- | --- | --- | --- |
| **M0** | Bootstrap, Repo & GPUI Windows Toolchain | Complete | 3 / 3 | `0.1.0-alpha.0` |
| **M1** | Core Domain, Query AST & SQLite v6 Engine | Complete | 5 / 5 | `0.1.0-alpha.1` |
| **M2** | Media Scanner, Watcher & Thumbnail Pipeline | Complete | 4 / 4 | `0.1.0-alpha.2` |
| **M3** | `seiri-ui` Kit, Theme System & Fluent Shell | Complete | 5 / 5 | `0.1.0-alpha.3` |
| **M4** | Gallery Views (Grid, River, Masonry) & Search UX | Complete | 5 / 5 | `0.1.0-alpha.4` |
| **M5** | Preview Pane, Overlay-HWND Video, Lightbox & In-App Updater | Complete | 7 / 7 | `0.1.0-alpha.5` (**first testable release**) |
| **M6** | Local AI Tagging Worker (ONNX + DirectML) & Tag UI | Complete | 5 / 5 | `0.2.0-beta.0` |
| **M7** | `seiri-bridge` Android Companion Protocol Parity | Complete | 3 / 3 | `0.2.0-beta.1` |
| **M8** | Packaging, Core Audit, Polish & v1.0 Release | Complete | 4 / 4 | `1.0.0` |
| **M9** | *(Deferred)* Natural-Language-to-Danbooru-Tags Search | Deferred | 0 / 3 | `1.1.0+` |

---

## Completed Tasks

| Task ID | Summary | Agent | Commit | Date (IST) | Verification |
| --- | --- | --- | --- | --- | --- |
| `M0-T01` | Rename legacy repo to `Seiri-Windows-Legacy`, create `AkoShreyu/Seiri-Windows`, author `PLAN.md`, `AGENTS.md`, `STATUS.md`, `ISSUES.md`, versioning scripts, CI/release workflows, and `seiri-core` skeleton | Chief of Staff | *(initial commit)* | 2026-12-26 | `cargo test --workspace` passed locally; CI triggered on push |
| `M0-T02` | Pin `rf-gpui` `daa13689` and scaffold `seiri` MicaAlt window (`Seiri v{CARGO_PKG_VERSION}`) | Grok Build | `02b0f87` (window fix `f7ee66b`) | 2026-12-26 | `windows-latest` CI run `51963372539` passed: fmt, clippy, `cargo test --workspace` (GPUI app compiled). Not launched interactively on this Linux box |
| `M0-T03` | tracing daily log + panic hook (`crash.log`); startup logs version, renderer, adapter | Grok Build | `02b0f87` | 2026-12-26 | `cargo test -p seiri-app` (5 tests) on Linux rustc 1.85.1; `cargo clippy --workspace --all-targets -- -D warnings` clean on rustc 1.101.0 |
| `M1-T01` | Domain types, Danbooru normalizer, Settings TOML including `updates.*` | Grok Build | `02b0f87` | 2026-12-26 | `cargo test -p seiri-core` |
| `M1-T02` | `MediaQuery` AST, parser, pretty-printer (30+ tests) | Grok Build | `02b0f87` | 2026-12-26 | `cargo test -p seiri-core` (65 tests, query module included) |
| `M1-T03` | Natural sort, stable grouping, Grid / River / Masonry | Grok Build | `02b0f87` | 2026-12-26 | `cargo test -p seiri-core` including 100k sort+group+layout budget (passed in debug) |
| `M1-T04` | `seiri-db` SQLite v6, CRUD, distinct source upsert, v5→v6 backup migrator | Grok Build | `02b0f87` | 2026-12-26 | `cargo test -p seiri-db --test db` (v5 fixture `crates/seiri-db/tests/fixtures/library_v5.sql`) |
| `M1-T05` | MediaQuery SQL compiler, tag prefix search, CLIP cosine | Grok Build | `02b0f87` | 2026-12-26 | `cargo test -p seiri-db --test db` (50k tag query within debug budget) |
| `M2-T01` | `seiri-media` multi-root incremental scanner: hash, dimensions, EXIF, duration, color bucket, missing reconcile | Grok Build | `25f26ab` | 2026-12-26 | `cargo test -p seiri-media` on Linux, including a 10k-file rescan that skips unchanged rows and stores width/height. Windows `FindFirstFileExW` walk covered by CI run `51998050787` |
| `M2-T02` | Debounced `notify` watcher; rename rebinds the row by BLAKE3 hash and keeps tags | Grok Build | `25f26ab` | 2026-12-26 | Watcher integration test applied add, rename, and delete within 500 ms on Linux and on `windows-latest` |
| `M2-T03` | `ThumbPool` (2–4 workers), JPEG/QOI disk cache defaulting to 512 MB, Shell/WIC behind `cfg(windows)` | Grok Build | `25f26ab` (shell bound `c42aec3`, cache dir `a582317`) | 2026-12-26 | JPG/PNG/WebP/GIF/HEIC-with-embedded-JPEG/MP4 poster cached; cap evicts oldest files to 90%; stale viewport generation is dropped. Windows CI run `51998050787` passed this test |
| `M2-T04` | Recycle-by-default delete, reveal/open commands, clipboard payload, sidecar `.txt` read/write | Grok Build | `25f26ab` | 2026-12-26 | Permanent delete without `ConfirmedPermanent` leaves the file; Linux recycle moves it into the trash dir. Windows unit test recycled a temp file (`IFileOperation`) in CI run `51998050787` |
| `M3-T01` | Create `crates/seiri-ui` adapted from `rf-ui` (`tokens`, `title_bar`, `input`, `scrollbar`, `selection`, `dialog`, `glass`, `motion`, `tooltip`, `icons`, 283 Lucide SVGs, `Inal Sans` font, showcase smoke test) | Antigravity | `1743e51` | 2026-12-27 | `cargo clippy -p seiri-ui --all-targets -- -D warnings` clean; `cargo test -p seiri-ui` passed (119 tests) on Windows (`x86_64-pc-windows-msvc`) |
| `M3-T02` | Port `Palette`, Windows HKCU accent & dark/light registry tracking, 15 built-in themes, and `theme.toml` / Zed JSON loaders into `seiri-ui` with live switching | Antigravity | `e6873cf` | 2026-12-27 | `cargo clippy -p seiri-ui --all-targets -- -D warnings` clean; `cargo test -p seiri-ui` passed (131 tests) on Windows |
| `M3-T03` | Build `seiri-app` main Fluent shell matching `rustyfiles` visual proportions (`#101418` rounded title bar with browser tabs, `#0E1518` collapsible left sidebar, dockable Inspector pane, bottom status bar) | Antigravity | `0984955` | 2026-12-27 | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (247 tests passed); live `seiri.exe` D3D11 + MicaAlt launch visually verified (`1254x787`, RTX 3070) |
| `M3-T04` | Build `#192933` accent-tinted command bar (search input, Grid/River/Masonry switcher, thumbnail slider, sort/group/rating menus, Favorites/Videos/Untagged quick filters, Preview toggle) and Fluent context menus wired to M2 delete/reveal/open/copy/sidecar ops | Antigravity | `0984955` | 2026-12-27 | `cargo test --workspace` (9 tests in `seiri-app`, 247 total) + live single-row command bar screenshot verified |
| `M3-T05` | Build Settings view (library folders add/remove/rescan wired to `scan_roots` & `LibraryWatcher::spawn`, live Theme/Backdrop/Accent picker, cache limits, M6/M7/About placeholders) persisting to `settings.toml` | Antigravity | `0984955` | 2026-12-27 | `cargo test --workspace` (settings round-trip & snapshot tests passed) + live `dracula` + `Acrylic` startup screenshot verified |
| `M4-T01` | Add bounded GPU `ImageCache` (`BoundedImageLru` calling `cx.drop_image` on every eviction, viewport-prioritized queue, `decode_cached_thumb`, `record_thumb`, live cache limits UI) wired to `ThumbPool` | Antigravity | `d2e8058` | 2026-12-27 | `cargo clippy -p seiri-media -p seiri-app --all-targets -- -D warnings` clean; `cargo test -p seiri-app` (13 passed, including 20k scroll eviction ceiling test) |
| `M4-T02` | Implement virtualized River gallery (`uniform_list` 4 px slices, collapsible group headers, SQLite dimensions, video duration badges, favorite badges) | Antigravity | `c5a8771` | 2026-12-27 | `cargo clippy -p seiri-app --all-targets -- -D warnings` clean; `cargo test -p seiri-app` (16 passed, including 25k layout benchmark) |
| `M4-T03` | Implement virtualized Grid & Masonry views sharing `TabState` selection, click/Ctrl/Shift/marquee/arrow navigation, scroll-anchor preservation across layouts, and batch action bar | Antigravity | `c5a8771` | 2026-12-27 | `cargo clippy -p seiri-app --all-targets -- -D warnings` clean; `cargo test -p seiri-app` (spatial nav, marquee hit, range & 25k tests passed) |
| `M4-T04` | Add Danbooru prefix/alias search autocomplete (`suggest_tags_rich`), inline `MediaQuery` validation (`query_ux`), recent searches, and CLIP "Find Similar" filter chip (`first_embedding_for_media` + `similar`) | Antigravity | `9aa0438` | 2026-12-27 | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (258 passed: 19 `seiri-app`, 65 `seiri-core`, 11 `seiri-db`, 27 unit + 5 pipeline `seiri-media`, 131 `seiri-ui`) |
| `M4-T05` | Implement virtualized Tags Explorer (`tags_view`, `browse_tags`) grouped with category pills, alias/implication badges, counts, and one-click `-` / `<tag>` / `+` search actions | Antigravity | `9aa0438` | 2026-12-27 | `cargo test --workspace` (258 passed) + live River (`15` thumbs) & Masonry visual verification on Windows (`RTX 3070` / `d3d11`) |
| `M5-T01` | Upgrade right Preview Pane to dockable/resizable inspector (`preview_width_px`, EXIF summary, high-res preview decode, grouped Danbooru tags with source & confidence) | Antigravity | `d39775b` | 2026-12-27 | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (261 passed) |
| `M5-T02` | Inline manual tag & rating editor (`source = 'manual'`, Danbooru autocomplete, batch add/remove tags & rating, live `.txt` sidecar sync) | Antigravity | `d39775b` | 2026-12-27 | `cargo test --workspace` (`manual_tag_add_remove_batch_rating_survive_model_retag` + workspace 261 passed) |
| `M5-T03` | Owned borderless popup HWND video host (`seiri-video-sta` + MFPlay) synced to GPUI rect with play/pause, scrub, volume/mute, loop, and menu/modal/minimize occlusion hiding (`RSK-002`) | Antigravity | `d39775b` | 2026-12-27 | `cargo clippy --workspace --all-targets -- -D warnings` & `cargo test --workspace` (261 passed) |
| `M5-T04` | DirectLook-style Lightbox (`Space`/`Enter`/double-click open, `Esc` close, zoom/pan, fit vs 1:1, prev/next nav, animated GIF/WebP, video overlay, collapsible drawer) | Antigravity | `d39775b` | 2026-12-27 | `cargo test --workspace` (`zoom` unit tests + workspace 261 passed) |
| `M5-T05` | Extend `.github/workflows/release.yml` to verify `seiri.exe` + `seiri-update-helper.exe`, build `Seiri-Windows-v<ver>-x86_64-portable.zip`, generate & verify `SHA256SUMS.txt`, mark prerelease on `-` | Antigravity | `1f97813` | 2026-12-27 | Workflow YAML validated; zip + `SHA256SUMS.txt` format covered by `seiri-updater` tests |
| `M5-T06` | Pure-Rust `crates/seiri-updater`: GitHub Releases list API + `User-Agent`, SemVer vs `CARGO_PKG_VERSION`, Pre-release/Stable channel filtering, SHA-256 verification (delete on mismatch), safe zip staging, `UpdateBackend` trait | Antigravity | `1f97813` | 2026-12-27 | `cargo clippy -p seiri-updater --all-targets -- -D warnings` clean; `cargo test -p seiri-updater` (5 passed including local HTTP `TcpListener` tests) |
| `M5-T07` | `crates/seiri-update-helper` (`seiri-update-helper.exe`: PID wait, writability check, `*.old` backup + rollback swap, relaunch, `%LOCALAPPDATA%\Seiri\logs`), Settings -> Updates UI, non-blocking shell banner, WAL/watcher/video-host shutdown handoff & Windows E2E test | Antigravity | `8ef6d9d` | 2026-12-27 | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (270 passed incl. 2 `seiri-update-helper` E2E tests), live `seiri.exe` window launch (`HWND=854364`) |
| `M6-T01` | `crates/seiri-tagger` (`ModelCatalog` w/ 5 built-in models + custom ONNX models, resumable HuggingFace downloader w/ SHA-256, Danbooru `tag_aliases` & `tag_implications` sync, `TaggerSettings`) | Antigravity | `af37723` | 2026-12-27 | `cargo clippy -p seiri-core -p seiri-db -p seiri-tagger --all-targets -- -D warnings` clean; `cargo test -p seiri-tagger` (8 passed incl. Range 206, SHA mismatch, Danbooru HTTP sync & custom ONNX registration) |
| `M6-T02` | `crates/seiri-tagger-worker` (`ort` + DirectML EP on Windows w/ CPU fallback), `OnnxDmlSanitizer` (`Reshape` `allowzero` strip), `WdV3`/`PixaiV09`/`PixaiV10`/`Clip224` preprocessors & `seiri-media` video keyframe extraction | Antigravity | `19c0ea9` | 2026-12-27 | `cargo clippy -p seiri-media -p seiri-tagger -p seiri-tagger-worker --all-targets -- -D warnings` clean; `cargo test -p seiri-tagger` (12 passed) & `cargo test -p seiri-tagger-worker` (1 real ORT session test passed) |
| `M6-T03` | Worker IPC supervisor (`WorkerSupervisor` + stdio JSON-lines), batch queue manager (pause/resume/cancel/priority, crash restart recovery), Union-Max merge preserving `source = 'manual'`, & CLIP batch indexing | Antigravity | `8063d0d` | 2026-12-27 | `cargo clippy -p seiri-tagger --all-targets -- -D warnings` clean; `cargo test -p seiri-tagger` (12 unit + 3 `supervisor_queue` integration tests incl. 500-item manual-preservation retag & mid-batch crash recovery) |
| `M6-T04` | Tagging Queue & Model Manager UI in `seiri-app` (model download/delete/enable, custom ONNX picker, Danbooru graph sync, threshold sliders, live progress/throughput/log, gallery/preview/search live refresh) & release DML packaging | Antigravity | `f69e404` | 2026-12-27 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (287 passed), live `seiri.exe` launch verified (`No crash.log`) |
| `M6-T05` | End-to-end CLIP ViT-B/32 "Find Similar" wired from Preview Pane & context menu via on-demand worker inference and removable similarity chip (`<100 ms` cosine ranking) | Antigravity | `f69e404` | 2026-12-27 | `cargo test --workspace` (`clip_cosine_similarity_ranks_5k_512d_vectors_under_100ms` passed in `seiri-db`, 287 total) |
| `M7-T01` | `crates/seiri-bridge`: `JobStore` SQLite schema, persistent ECDSA P-256 `CertStore` (DPAPI key protection + SPKI pin), `MdnsAdvertiser` (`_seiribridge._tcp.local`), `SidecarProfiles`, & `BridgeSettings` | Antigravity | `6efbb7e` | 2026-12-27 | `cargo fmt --all -- --check`, `cargo clippy -p seiri-bridge -p seiri-core --all-targets -- -D warnings`, `cargo test -p seiri-bridge` (13 passed) |
| `M7-T02` | Full `seiri-bridge-contract/1.0` HTTPS REST API (`axum` + `tokio-rustls`), `LanFilter`, `ImageSniffer`, `SpoolManager`, `BackupStore` (`BackupPathSanitizer` + desktop sidecars), `PairingService` (HMAC + QR), `JobEngine` + `WorkerTaggerBackend`, & ported contract suite | Antigravity | `05ab3a5` | 2026-12-27 | `cargo fmt --all -- --check`, `cargo clippy -p seiri-bridge --all-targets -- -D warnings`, `cargo test -p seiri-bridge` (19 unit + 5 integration tests passed) |
| `M7-T03` | Bridge Pairing & Settings UI in `seiri-app` (enable toggle, port & backup folder config, 6-digit code + QR + countdown, SPKI fingerprint, paired devices + revoke/flags, live job status & status bar chip, graceful shutdown on exit & updater handoff) | Antigravity | `cd56d11` | 2026-12-27 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (316 passed), live `seiri.exe` HTTPS `/v1/info` `200 OK` & Settings UI verified (no `crash.log`) |
| `M8-T01` | *(Legacy Migration Wizard intentionally skipped — clean start; `seiri-db` v5→v6 migrator retained)* Core Gallery Audit & Bugfixes: added `DateModified`/`Dimensions`/`Rating`/`Random` sorts + sort/group persistence + direction indicator; added `Kind` grouping + `mtime_utc` fallback + non-empty fallback headers + Desc date group ordering; added `char:`/`series:`/`fav:` query parity & `:` quoting; made Lightbox drawer scrollable + closes on tag-click filter; fixed Tags Explorer `+` gallery switch, multi-select rating indicator, `.txt` sidecar rating export, gallery focus restore & modal guards | Antigravity | `91d1099` | 2026-12-27 | `cargo fmt --all -- --check`, `cargo clippy -p seiri-core -p seiri-app --all-targets -- -D warnings`, `cargo test -p seiri-core -p seiri-app` (92 passed incl. `core_gallery_audit_sort_group_search_favorites_tags_and_sidecar_roundtrip`) |
| `M8-T02` | 100k Performance & Memory Audit (`crates/seiri-app/tests/perf_audit.rs`) + fixed measured `BoundedImageLru` `O(K log K)` eviction bottleneck with monotonic `BTreeMap` order (**74× speedup** in release) | Antigravity | `5eeae13` | 2026-12-27 | `cargo test --release -p seiri-app --test perf_audit -- --nocapture` (`100k` release + debug benchmarks passed; see table below) |
| `M8-T03` | Windows Packaging Hardening: embedded `seiri.ico` & `VS_VERSION_INFO` (`build.rs` gated behind `cfg(windows)`), confirmed `PerMonitorV2` manifest via `gpui_platform_windows`, updated `THIRD-PARTY-NOTICES.md` (`rf-gpui`, `ort`, `DirectML`, `SQLite`, `Lucide`, `Inal Sans`), verified full-bundle swap + rollback (`release.yml` portable zip) | Antigravity | `396da25` | 2026-12-27 | `cargo build -p seiri-app` (`VersionInfo` + `IconSize={32,32}` + `PerMonitorV2=True`), `cargo test -p seiri-update-helper` (5 passed incl. `full_bundle_swap_replaces_all_release_files_and_rolls_back_on_error`) |
| `M8-T04` | Keyboard Shortcut Cheat Sheet modal (`F1`/`?`/`Ctrl+/` + command bar + Settings button), accessibility/tooltip/focus-ring/disabled-state pass, and `CHANGELOG.md` release notes prep | Antigravity | `96becf7` | 2026-12-27 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (323 passed), live `seiri.exe` verified (`1girl` filter `14768→110`, `F1` modal screenshot, clean exit, no `crash.log`) |
| `Settings-UI` | Redesign **Settings → Appearance** (`Themes` + `Gallery Card` 4-corner designer, numeric `0–24 px` corner roundness) and replace **Quick Actions** with dedicated **Sidebar** & **Floating Bar** pages wired end-to-end across `seiri-core`, `gallery_layout.rs`, `preview_pane.rs`, `quick_actions.rs`, `shell.rs`, and tag chip views | Antigravity | `198d60f` | 2026-12-29 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (385 passed across all crates), live `seiri.exe` launch verified (no `crash.log`) |
| `Settings-UI-2` | Port Figma (`143:686`) Appearance live preview, add 4-card Window Backdrops, move Themes folder icon & top bar accent toggle into Themes card, place Follow System theme/accent buttons below Accent Color, bundle preview doodle, increase Gallery Card corner-box spacing, fix gallery tile `img(...).rounded(...)` clipping, match real Inspector Tags/Rating layout in Sidebar preview, and add `inspector_preview_corner_radius` (`0–24 px`) | Antigravity | `9e6c1e5` | 2026-12-29 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (385 passed across all crates) |
| `Post-beta.5-QA` | Fix Lightbox video nav overlap (`64 px` video stage inset + vertical centering), Inspector video scroll escape (owned `WS_POPUP` clip container + `WS_CHILD` MFPlay HWND + `preview-scroll`/viewport clamping, ADR-013), Lightbox Prev/Next `320×240` flash (`stage_bounds` reuse + unmeasured guard + aspect-preserving swap), and `"Similar to"` clickable preview thumbnail (seed `MediaItem` cache + out-of-list Lightbox support) | Antigravity | `d7c80b6` | 2026-12-30 | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (388 passed across all crates) |
| `Post-beta.6-Inspector` | Fix duplicate tag display via `dedup_tag_links` (`Manual > Model > Sidecar`) + all-source removal, add `inspector_edit_mode` (default `true`) with staged `Edit` / `no changes`+`Cancel` / `Reset`+`Save` & dashed full-width `+ Tag` button, make Settings → Sidebar preview live/interactive (session-only demo), and replace Quick Actions + Tag Category arrows with native GPUI drag-and-drop (incl. dedicated Hidden drop zones) | Antigravity | *(current)* | 2026-12-31 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (394 passed across all crates) |

---

## M8-T02 Performance & Memory Audit (100k Synthetic Library)

Measured via `crates/seiri-app/tests/perf_audit.rs` (`N = 100,000` SQLite rows + `2,500` tagged items + `1,000` IPC/DB worker tagging batch):

| Metric | Target | Release (`--release`) | Debug | Status |
| --- | --- | --- | --- | --- |
| Cold DB open (100k rows) | < 100 ms | `1.34 ms` | `1.37 ms` | Pass |
| Initial 100k `query_snapshot` (query + natural sort + Month group) | < 1,000 ms | `255.63 ms` | `454.39 ms` | Pass |
| Complex Danbooru `MediaQuery` (`char:hatsune_miku (black_shirt OR white_shirt) -rating:explicit`) | < 50 ms | `27.12 ms` | `49.83 ms` | Pass |
| 100k Natural Sort + Month Group | < 500 ms | `139.52 ms` | `265.13 ms` | Pass |
| 100k Layout Build: River / Grid / Masonry | < 50 ms | `11.96 ms` / `9.95 ms` / `13.05 ms` | `91.02 ms` / `84.96 ms` / `95.65 ms` | Pass |
| `BoundedImageLru` 100k scroll @ `128.00 MiB` cap (`99,488` evictions) | Flat <= `128 MiB`, 0 leaks | `11.55 ms` *(was `858.61 ms`)*, `128.00 MiB` max | `147.50 ms` *(was `10,438.49 ms`)* | Pass (**74× faster** after fix) |
| `ThumbDisk` default cap & eviction (`32 KiB` test cap / `512 MiB` default) | `<= cap` | `32.10 ms` (`7,520 B <= 32,768 B`) | `42.54 ms` | Pass |
| Tagger Queue IPC + SQLite throughput (`1,000` items) | Sustained batch | `591.6 items/s` (`1,690.25 ms`) | `530.5 items/s` (`1,884.93 ms`) | Pass |

---

## Ready Next Queue

Tasks whose dependencies are satisfied and can be claimed immediately:

1. **Post-M8 QA, Bugfix & UI Polish Pass (`v1.0.0` prep):** Hands-on testing across live Windows libraries, visual/UX polish, and final release verification before bumping to `1.0.0` (`.\scripts\bump-version.ps1 1.0.0`) and tagging `v1.0.0`.
2. **`M9-T01`–`M9-T03` *(Deferred Post-v1.0)*:** Natural-Language-to-Danbooru-Tags Search (`1.1.0+`).

### Handoff Notes for Next Agent
- Both reference repositories are available locally on this Windows machine:
  - Legacy Seiri (C#/WinUI 3, commit `b1c4894`, v0.6.1): `C:\Users\Auraolis\OneDrive\Documents\Code\Seiri`
  - Rustyfiles (Rust/GPUI, commit `977e45b`, v1.3.5-beta.1, MIT): `C:\Users\Auraolis\AppData\Local\Temp\rustyfiles` (shallow clone; see `crates/rf-app/src/preview_host.rs` and `crates/rf-win` for `M5-T03` overlay HWND video)
- **ONNX / DirectML packaging notes (ADR-011):** `ort` (`2.0.0-rc.15`) links `onnxruntime.lib` statically into `seiri-tagger-worker.exe` on Windows and creates `DirectML.dll` in `target\<profile>\` as a filesystem symlink into `%LOCALAPPDATA%\ort.pyke.io\...`. `.github/workflows/release.yml` now verifies `seiri-tagger-worker.exe` and copies `DirectML.dll` using `[System.IO.File]::Copy` (dereferencing the symlink) with a `>= 1 MB` size check. `directml` stays gated behind `cfg(windows)` so Linux CI builds stay CPU-only.
- **M4 status & wiring notes:**
  - `M4-T01`–`M4-T05` are complete, merged to `main`, and verified on Windows 11 (`rustc 1.101.0`, `x86_64-pc-windows-msvc`, `NVIDIA GeForce RTX 3070` / `d3d11`) via `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**258 passed**: 19 `seiri-app`, 65 `seiri-core`, 11 `seiri-db`, 27 unit + 5 pipeline `seiri-media`, 131 `seiri-ui`), and live `seiri.exe` captures for River and Masonry layouts with real generated thumbnails.
  - `seiri-db`'s `LibraryDb::in_transaction` now uses an immediate RAII transaction (`BEGIN IMMEDIATE`) and `LibraryDb::open` retries `SQLITE_BUSY` during cold-start WAL initialization so concurrent gallery queries, startup `scan_roots`, watcher updates, and `record_thumb` writes do not hit `database is locked`.
  - GPU `ImageCache` (`gpu_thumbs.rs` + `thumb_cache.rs`) uses straight-alpha `BGRA` (`rgba_to_bgra` -> `ImageFrame::from_bgra`) and releases every evicted/cleared `Arc<RenderImage>` via `cx.defer` -> `cx.drop_image(..., None)`.
- **M2 behavior the next agent should keep:**
  - `rel_path` stays globally unique. A second root with the same relative name is stored as `{root-dir}/{rel}`, then `{root-dir}-{hash8}/{rel}` (ADR-010).
  - Unchanged rows (size, mtime, hash, and dimensions or video duration) are not probed again. A rename rebinds that id so manual tags stay.
  - Recycle is the default. `DeleteMode::Permanent` requires `ConfirmedPermanent::after_explicit_confirm()`. Windows recycle times out after 8 seconds and must not fall back to `remove_file`.
  - Disk cache default is `ThumbDisk::DEFAULT_LIMIT_BYTES` (512 MiB). JPEG when opaque, QOI when any pixel has alpha. Shell `GetImage` runs on an STA thread and is abandoned after 3 seconds; video then gets the sized poster. Two abandoned Shell calls skip further Shell requests until one returns.
  - The thumbnail cache directory is created before workers start. Do not delete another worker's fresh `.tmp` during trim.
- **Schema notes:** `rel_path` stays globally `UNIQUE` (PLAN.md §4.1) and `folder_id` is an extra nullable column. v5 sidecar rows whose media has no `sidecar_rel` become `source = 'manual'`. Model `replace_tags` deletes only `source = 'model'` (and only that `model_id` when one is passed).
- **Query notes:** `TagWildcard` carries `min_confidence` so `*_hair conf>=0.4` survives parsing. Exact tags default `expand_implications` to true. `-is:fav` is `Favorite(false)`.
- **River:** 4 px unit pitch from `rustyfiles` `photos.rs`, last-row stretch when natural width > 65% of the viewport (ADR-008).
- Workspace version is `0.1.0-alpha.5`. Bump with `./scripts/bump-version.ps1` (or `.sh`) only when cutting the next milestone version (`0.2.0-beta.0` after M6 review).
