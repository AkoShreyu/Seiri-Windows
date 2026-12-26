# STATUS.md — Live Multi-Agent Tracker

> **Last Updated:** 2026-12-27 01:39 IST (2026-12-26 20:09 UTC)  
> **Current Version:** `0.1.0-alpha.0` (not bumped; M2 is in tree, no tag)  
> **Current Milestone:** `M2 — Media Scanner, Watcher & Thumbnail Pipeline` (complete; next work is M3)

---

## Active Claims

*Claim your task here before starting work. Remove your row when you move the task to Completed.*

| Task ID | Agent | Branch | Started (UTC / IST) | Notes |
| --- | --- | --- | --- | --- |
| *(none)* | — | — | — | M2 is complete. Next claim is `M3-T01`. |

---

## Milestone Progress

| Milestone | Name | Status | Progress | Target Version |
| --- | --- | --- | --- | --- |
| **M0** | Bootstrap, Repo & GPUI Windows Toolchain | Complete | 3 / 3 | `0.1.0-alpha.0` |
| **M1** | Core Domain, Query AST & SQLite v6 Engine | Complete | 5 / 5 | `0.1.0-alpha.1` |
| **M2** | Media Scanner, Watcher & Thumbnail Pipeline | Complete | 4 / 4 | `0.1.0-alpha.2` |
| **M3** | `seiri-ui` Kit, Theme System & Fluent Shell | Not Started | 0 / 5 | `0.1.0-alpha.3` |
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

---

## Ready Next Queue

Tasks whose dependencies are satisfied and can be claimed immediately:

1. **`M3-T01` (`seiri-ui` kit):** Adapt `rustyfiles/crates/rf-ui` now that `M0-T02` has pinned `rf-gpui`. Windows-only, same pattern as `seiri-app`. Do not start M4 until the shell exists.
2. **`M5-T05` (release zip + `SHA256SUMS.txt`):** Unblocked by `M0-T02`, but do not tag anything. The updater crates (`M5-T06`, `M5-T07`) are still later; Settings already stores `updates.channel`, `updates.check_on_startup`, `updates.last_checked`, and `updates.skipped_version`.

### Handoff Notes for Next Agent
- Both reference repositories are available locally on the build box:
  - Legacy Seiri (C#/WinUI 3, commit `b1c4894`, v0.6.1): `/workspace/seiri-windows`
  - Rustyfiles (Rust/GPUI, commit `977e45b`, v1.3.5-beta.1, MIT): `/workspace/rustyfiles`
- **In-app auto-update requirement (ADR-007, PLAN.md §1.3–§1.4):** the first testable Windows release is `v0.1.0-alpha.5` and must already include the in-app updater (`M5-T05` release zip + `SHA256SUMS.txt`, `M5-T06` `seiri-updater`, `M5-T07` helper + Updates UI + end-to-end test). Do not tag `v0.1.0-alpha.5` before those pass. The updater itself is not implemented; only the Settings fields exist.
- **Not wired into `seiri-app` yet (no dead UI hooks were added):**
  - `M3-T05` should call `scan_roots` and `LibraryWatcher::spawn` when library folders are added or the app starts.
  - `M4-T01` should consume `ThumbPool` outcomes and call `record_thumb` plus `cx.drop_image` on GPU eviction.
  - `M3-T04` context menus should call `delete_paths`, `reveal_path`, `open_path`, `copy_paths`, and the sidecar read/write helpers.
- **Linux vs Windows (M2):**
  - Verified on this box with rustup stable `rustc 1.101.0`: `cargo test --workspace` (`seiri-app` 5, `seiri-core` 65, `seiri-db` 10, `seiri-media` 24 unit + 5 pipeline, including the 10k rescan and the 500 ms watcher) and `cargo clippy --workspace --all-targets -- -D warnings`. After the cache-directory fix, thumbnail unit tests and the gallery-format pipeline test were re-run; the 10k scan was not repeated because that path did not change. The 10k debug scan takes about 10 minutes here.
  - `windows-latest` CI run [`51998050787`](https://github.com/AkoShreyu/Seiri-Windows/actions/runs/51998050787) on `a582317` passed: fmt, clippy `-D warnings`, and `cargo test --workspace` (GPUI app compiled). That run is the Windows compile of Shell, WIC, and `IFileOperation`. Earlier runs `51981013997` (thumbnail wait, 5 of 6 ready) and `51993738649` (`Access is denied` from a raced `create_dir_all`) failed and are fixed on `main`.
  - `cargo check --target x86_64-pc-windows-msvc` still cannot be finished on this Linux box (`ml64.exe` / `lib.exe` missing). Do not `cargo update -p time` past `0.3.36` if you test on rustc 1.85. The lockfile pins `0.3.36`.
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
