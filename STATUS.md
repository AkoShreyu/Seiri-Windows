# STATUS.md — Live Multi-Agent Tracker

> **Last Updated:** 2026-12-27 11:46 IST (2026-12-27 06:16 UTC)  
> **Current Version:** `0.1.0-alpha.0` (not bumped; M4 is in tree, no tag)  
> **Current Milestone:** `M4 — Gallery Views (Grid, River, Masonry) & Search UX` (complete; next work is M5)

---

## Active Claims

*Claim your task here before starting work. Remove your row when you move the task to Completed.*

| Task ID | Agent | Branch | Started (UTC / IST) | Notes |
| --- | --- | --- | --- | --- |
| *None* | — | — | — | M4 complete; claim an M5 task before starting work |

---

## Milestone Progress

| Milestone | Name | Status | Progress | Target Version |
| --- | --- | --- | --- | --- |
| **M0** | Bootstrap, Repo & GPUI Windows Toolchain | Complete | 3 / 3 | `0.1.0-alpha.0` |
| **M1** | Core Domain, Query AST & SQLite v6 Engine | Complete | 5 / 5 | `0.1.0-alpha.1` |
| **M2** | Media Scanner, Watcher & Thumbnail Pipeline | Complete | 4 / 4 | `0.1.0-alpha.2` |
| **M3** | `seiri-ui` Kit, Theme System & Fluent Shell | Complete | 5 / 5 | `0.1.0-alpha.3` |
| **M4** | Gallery Views (Grid, River, Masonry) & Search UX | Complete | 5 / 5 | `0.1.0-alpha.4` |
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
| `M4-T01` | Add bounded GPU `ImageCache` (`BoundedImageLru` calling `cx.drop_image` on every eviction, viewport-prioritized queue, `decode_cached_thumb`, `record_thumb`, live cache limits UI) wired to `ThumbPool` | Antigravity | `d2e8058` | 2026-12-27 | `cargo clippy -p seiri-media -p seiri-app --all-targets -- -D warnings` clean; `cargo test -p seiri-app` (13 passed, including 20k scroll eviction ceiling test) |
| `M4-T02` | Implement virtualized River gallery (`uniform_list` 4 px slices, collapsible group headers, SQLite dimensions, video duration badges, favorite badges) | Antigravity | `c5a8771` | 2026-12-27 | `cargo clippy -p seiri-app --all-targets -- -D warnings` clean; `cargo test -p seiri-app` (16 passed, including 25k layout benchmark) |
| `M4-T03` | Implement virtualized Grid & Masonry views sharing `TabState` selection, click/Ctrl/Shift/marquee/arrow navigation, scroll-anchor preservation across layouts, and batch action bar | Antigravity | `c5a8771` | 2026-12-27 | `cargo clippy -p seiri-app --all-targets -- -D warnings` clean; `cargo test -p seiri-app` (spatial nav, marquee hit, range & 25k tests passed) |
| `M4-T04` | Add Danbooru prefix/alias search autocomplete (`suggest_tags_rich`), inline `MediaQuery` validation (`query_ux`), recent searches, and CLIP "Find Similar" filter chip (`first_embedding_for_media` + `similar`) | Antigravity | `9aa0438` | 2026-12-27 | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (258 passed: 19 `seiri-app`, 65 `seiri-core`, 11 `seiri-db`, 27 unit + 5 pipeline `seiri-media`, 131 `seiri-ui`) |
| `M4-T05` | Implement virtualized Tags Explorer (`tags_view`, `browse_tags`) grouped with category pills, alias/implication badges, counts, and one-click `-` / `<tag>` / `+` search actions | Antigravity | `9aa0438` | 2026-12-27 | `cargo test --workspace` (258 passed) + live River (`15` thumbs) & Masonry visual verification on Windows (`RTX 3070` / `d3d11`) |

---

## Ready Next Queue

Tasks whose dependencies are satisfied and can be claimed immediately:

1. **`M5-T01`–`M5-T04` (Preview Pane, Inline Tagging, Overlay-HWND Video & Lightbox):** Upgrade right Inspector to high-res Preview Pane (`M5-T01`), inline manual tag & rating editor (`M5-T02`), owned popup HWND video playback (`M5-T03`, never WebView2), and DirectLook-style Lightbox (`M5-T04`).
2. **`M5-T05`–`M5-T07` (Portable Release Artifacts + In-App Auto-Updater):** Release zip + `SHA256SUMS.txt` workflow (`M5-T05`), `crates/seiri-updater` (`M5-T06`), and `crates/seiri-update-helper` + Updates UI + Windows E2E test (`M5-T07`). All updater blockers must pass **before** bumping/tagging `v0.1.0-alpha.5` (ADR-007).

### Handoff Notes for Next Agent
- Both reference repositories are available locally on this Windows machine:
  - Legacy Seiri (C#/WinUI 3, commit `b1c4894`, v0.6.1): `C:\Users\Auraolis\OneDrive\Documents\Code\Seiri`
  - Rustyfiles (Rust/GPUI, commit `977e45b`, v1.3.5-beta.1, MIT): `C:\Users\Auraolis\AppData\Local\Temp\rustyfiles` (shallow clone; see `crates/rf-app/src/preview_host.rs` and `crates/rf-win` for `M5-T03` overlay HWND video)
- **In-app auto-update requirement (ADR-007, PLAN.md §1.3–§1.4):** the first testable Windows release is `v0.1.0-alpha.5` and must already include the in-app updater (`M5-T05`–`M5-T07`). Do not bump the version or tag before M5 completes and the Windows E2E update test passes.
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
- Workspace version is still `0.1.0-alpha.0`. Do not tag. Bump with `./scripts/bump-version.sh` only when a milestone version is actually being cut.
