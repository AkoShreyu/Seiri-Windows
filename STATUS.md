# STATUS.md — Live Multi-Agent Tracker

> **Last Updated:** 2026-12-27 11:09 IST (2026-12-27 05:39 UTC)  
> **Current Version:** `0.1.0-alpha.0` (not bumped; M3 is in tree, no tag)  
> **Current Milestone:** `M3 — seiri-ui Kit, Theme System & Fluent Shell` (complete; next work is M4)

---

## Active Claims

*Claim your task here before starting work. Remove your row when you move the task to Completed.*

| Task ID | Agent | Branch | Started (UTC / IST) | Notes |
| --- | --- | --- | --- | --- |
| *None* | — | — | — | M3 complete; claim an M4 task before starting work |

---

## Milestone Progress

| Milestone | Name | Status | Progress | Target Version |
| --- | --- | --- | --- | --- |
| **M0** | Bootstrap, Repo & GPUI Windows Toolchain | Complete | 3 / 3 | `0.1.0-alpha.0` |
| **M1** | Core Domain, Query AST & SQLite v6 Engine | Complete | 5 / 5 | `0.1.0-alpha.1` |
| **M2** | Media Scanner, Watcher & Thumbnail Pipeline | Complete | 4 / 4 | `0.1.0-alpha.2` |
| **M3** | `seiri-ui` Kit, Theme System & Fluent Shell | Complete | 5 / 5 | `0.1.0-alpha.3` |
| **M4** | Gallery Views (Grid, River, Masonry) & Search UX | Not Started | 0 / 5 | `0.1.0-alpha.4` |
| **M5** | Preview Pane, Overlay-HWND Video, Lightbox & In-App Updater | Not Started | 0 / 7 | `0.1.0-alpha.5` (**first testable release**) |
| **M6** | Local AI Tagging Worker (ONNX + DirectML) & Tag UI | Not Started | 0 / 5 | `0.2.0-beta.0` |
| **M7** | `seiri-bridge` Android Companion Protocol Parity | Not Started | 0 / 3 | `0.2.0-beta.1` |
| **M8** | Packaging, Legacy Migration, Polish & v1.0 Release | Not Started | 0 / 4 | `1.0.0` |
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

---

## Ready Next Queue

Tasks whose dependencies are satisfied and can be claimed immediately:

1. **`M4-T01`–`M4-T05` (Gallery Views, Thumb Cache & Search UX):** Wire `ThumbPool` + bounded GPU LRU thumbnail cache (`cx.drop_image` on eviction) into `seiri-app` (`M4-T01`), virtualized Grid (`M4-T02`), River (`M4-T03`), Masonry (`M4-T04`) layouts, and tag autocomplete / Tags Explorer (`M4-T05`).
2. **`M5-T05` (release zip + `SHA256SUMS.txt`):** Unblocked by `M0-T02`, but do not tag anything until `M5-T07` finishes. Settings already stores `updates.channel`, `updates.check_on_startup`, `updates.last_checked`, and `updates.skipped_version`.

### Handoff Notes for Next Agent
- Both reference repositories are available locally on this Windows machine:
  - Legacy Seiri (C#/WinUI 3, commit `b1c4894`, v0.6.1): `C:\Users\Auraolis\OneDrive\Documents\Code\Seiri`
  - Rustyfiles (Rust/GPUI, commit `977e45b`, v1.3.5-beta.1, MIT): `C:\Users\Auraolis\AppData\Local\Temp\rustyfiles` (shallow clone)
- **In-app auto-update requirement (ADR-007, PLAN.md §1.3–§1.4):** the first testable Windows release is `v0.1.0-alpha.5` and must already include the in-app updater (`M5-T05` release zip + `SHA256SUMS.txt`, `M5-T06` `seiri-updater`, `M5-T07` helper + Updates UI + end-to-end test). Do not bump the version or tag before M5 completes.
- **M3 status & wiring notes:**
  - `M3-T01`–`M3-T05` are complete, merged to `main`, and verified on Windows 11 (`rustc 1.101.0`, `x86_64-pc-windows-msvc`, `NVIDIA GeForce RTX 3070` / `d3d11`) via `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (247 tests passed: 9 `seiri-app`, 65 `seiri-core`, 10 `seiri-db`, 27 unit + 5 pipeline `seiri-media`, 131 `seiri-ui`), and live window launches (`MicaAlt` dark default and `dracula` + `Acrylic`).
  - Folder add/remove/rescan (`scan_roots` + `LibraryWatcher::spawn`), Fluent context menus (`delete_paths` recycle-by-default & confirmed permanent delete, `reveal_path`, `open_path`, `copy_paths`, sidecar `.txt` export/import), and TOML settings persistence (`settings.toml` including `[appearance].accent_override` and `[cache]`) are all wired live in `crates/seiri-app/src/{shell.rs,settings_view.rs,library.rs}`.
  - Left intentionally for **M4**: `ThumbPool` outcome consumption + GPUI sprite atlas LRU (`cx.drop_image` on eviction), full virtualized image-tile Grid/River/Masonry canvases (shell currently renders metadata rows for indexed items), multi-select marquee/range semantics, search autocomplete dropdown, and full Tags Explorer directory (`M4-T05`).
- **M2 behavior the next agent should keep:**
  - `rel_path` stays globally unique. A second root with the same relative name is stored as `{root-dir}/{rel}`, then `{root-dir}-{hash8}/{rel}` (ADR-010).
  - Unchanged rows (size, mtime, hash, and dimensions or video duration) are not probed again. A rename rebinds that id so manual tags stay.
  - Recycle is the default. `DeleteMode::Permanent` requires `ConfirmedPermanent::after_explicit_confirm()`. Windows recycle times out after 8 seconds and must not fall back to `remove_file`.
  - Disk cache default is `ThumbDisk::DEFAULT_LIMIT_BYTES` (512 MiB). JPEG when opaque, QOI when any pixel has alpha. Shell `GetImage` runs on an STA thread and is abandoned after 3 seconds; video then gets the sized poster. Two abandoned Shell calls skip further Shell requests until one returns.
  - The thumbnail cache directory is created before workers start. Do not delete another worker's fresh `.tmp` during trim.
- **Schema notes:** `rel_path` stays globally `UNIQUE` (PLAN.md §4.1) and `folder_id` is an extra nullable column. v5 sidecar rows whose media has no `sidecar_rel` become `source = 'manual'`. Model `replace_tags` deletes only `source = 'model'` (and only that `model_id` when one is passed).
- **Query notes:** `TagWildcard` carries `min_confidence` so `*_hair conf>=0.4` survives parsing. Exact tags default `expand_implications` to true. `-is:fav` is `Favorite(false)`.
- **River:** 4 px unit pitch from `rustyfiles` `photos.rs`, last-row stretch when natural width > 65% of the viewport (ADR-008).
- Workspace version is still `0.1.0-alpha.0`. Do not tag. Bump with `./scripts/bump-version.sh` only when a milestone version is actually being cut.
