# ISSUES.md — Blockers, Risks & Architecture Decision Records

---

## 1. Active Blockers & Bugs

*Log any active bug, failing CI check, or cross-agent blocker here with an ID (`ISS-001`, etc.). Move resolved items to Resolved.*

| ID | Severity | Component | Summary | Status | Owner |
| --- | --- | --- | --- | --- | --- |
| *(none)* | — | — | No active blockers | — | — |

---

## 2. Known Architectural Risks & Mitigations

| Risk ID | Area | Risk Description | Planned Mitigation |
| --- | --- | --- | --- |
| `RSK-001` | GPUI Windows Fork | Upstream GPUI has Windows D3D11, DPI, and AccessKit quirks; `rustyfiles` relies on its own `gelenmedya/rf-gpui` fork. | Pin `rf-gpui` to a known-good rev (`daa13689`), document patches used, and isolate GPUI calls inside `seiri-ui` and `seiri-app` so we can rebase or return to upstream GPUI later. |
| `RSK-002` | Overlay HWND Video | Hosting a Win32 popup HWND over a GPUI preview rect requires tight sync on window move, resize, minimize, DPI change, and modal dialog z-order. | Follow `rustyfiles/crates/rf-win` + `rf-app` `preview_host.rs` pattern: track bounds every layout pass, hide overlay whenever a modal/context menu opens or preview pane collapses. |
| `RSK-003` | WIC Codec Availability | HEIC, AVIF, and JXL decoding via Windows Imaging Component (WIC) depends on Microsoft Store codec extensions being installed on the user's PC. | Fall back gracefully from WIC to pure-Rust decoders (`image`, `jxl-oxide`, `libheif`/`dav1d` as needed) and surface a clear non-blocking hint in Settings if a codec is missing. |
| `RSK-004` | ONNX + DirectML Stability | DirectML can fail on `Reshape` nodes with `allowzero` (e.g. PixAI / dynamo exports) or hang on certain GPU drivers. | Port Legacy's `OnnxDmlSanitizer` into `seiri-tagger-worker`, run inference in an isolated child process with timeout/restart supervision, and fall back cleanly to CPU execution provider. |
| `RSK-005` | GPUI Sprite Atlas VRAM Leak | Default GPUI `img()` caches textures indefinitely in the GPU sprite atlas, causing OOM on large photo libraries. | Enforce a bounded LRU `ImageCache` (default 64–128 MB) in `seiri-app` that explicitly invokes `cx.drop_image(...)` on every eviction, verified against a 10k+ synthetic library scroll test. |
| `RSK-006` | Legacy DB Migration | Existing users have SQLite v5 databases from `Seiri-Windows-Legacy` where manual and sidecar tags both used `source = 'sidecar'`. | Provide a non-destructive v5 → v6 migrator in `seiri-db` (auto-backup `library.db.v5.bak` before migrating) and preserve all existing tags, favorites, embeddings, and metadata. |
| `RSK-007` | In-App Updates | A broken updater shipped in the first release would strand testers on that version (manual re-download), and unsigned binaries / non-writable install folders / antivirus file locks can make the swap fail. | Ship the updater before `v0.1.0-alpha.5` (ADR-007), verify SHA-256 before staging, swap via backups with rollback, keep user data outside the install folder, support portable installs in user-writable folders, and run the Windows end-to-end update test (`M5-T07`) before every release that changes updater code. |

---

## 3. Architecture Decision Records (ADRs)

### ADR-001: Rebuild Seiri for Windows in Rust + GPUI
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** Replace the C# / WinUI 3 app (`Seiri-Windows-Legacy`) with a Rust + GPUI desktop application (`AkoShreyu/Seiri-Windows`), adopting `gelenmedya/rustyfiles` (MIT) as the primary UI component, theme, and Windows GPUI plumbing reference.
- **Rationale:** WinUI 3 imposed heavy virtualization, thumbnail memory, and styling friction for 100k+ media libraries. `rustyfiles` proves GPUI on Windows (D3D11 + MicaAlt + WIC/Shell thumbs + overlay-HWND video) achieves native-speed rendering and clean Windows 11 aesthetics.

### ADR-002: Clean-Room Gallery Shell Reusing `rf-ui` & Theme Tokens (Not a Fork of `rustyfiles`)
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** Do NOT fork `rustyfiles` (~606k LOC file manager). Instead, adapt its standalone `crates/rf-ui` kit, `Palette` / `theme.toml` system, `Inal Sans` + Lucide icons, and justified River row math into Seiri's own workspace crates.
- **Rationale:** Keeps Seiri lean, focused on a SQLite-backed photo/video library, and free of Windows Explorer shell-manager complexity while retaining the exact visual polish of `rustyfiles`.

### ADR-003: SQLite v6 Schema with Distinct Tag Sources, Aliases & Implications
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** Upgrade the Legacy v5 schema to v6 by: (1) enforcing distinct `media_tags.source` values (`'manual'`, `'sidecar'`, `'model'`) so retagging never wipes manual edits, and (2) adding `tag_aliases` and `tag_implications` tables populated from Danbooru metadata.
- **Rationale:** Prevents data loss during multi-model retagging and provides the exact tag graph required for both accurate manual search and future natural-language-to-tags search.

### ADR-004: Structured `MediaQuery` AST Supporting `OR` Groups & Confidence Filters
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** Design `MediaQuery` in `seiri-core` as a composable AST (`And`, `Or`, `Not`, `Tag`, `Wildcard`, `Category`, `MinConfidence`, `Rating`, `Kind`, `Favorite`, `Folder`, `ColorBucket`) completely decoupled from the text parser.
- **Rationale:** Future `M9` natural-language search (e.g. *"black top"* → `(black shirt OR black tank top OR black sweater)`) requires `OR` groups and confidence thresholds. Building this AST in `M1` avoids rewriting search and SQL compilation later.

### ADR-005: Preserve `seiri-bridge-contract/1.0` Exact Wire Compatibility
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** Implement `seiri-bridge` in Rust (`axum` + `rustls` + mDNS) with 100% wire compatibility with `seiri-bridge-contract/1.0` from `Seiri-Windows-Legacy`, rather than replacing it with `rustyfiles`'s QUIC Ferry transfer protocol.
- **Rationale:** Seiri Android already implements `seiri-bridge-contract/1.0` for LAN backup and remote AI tagging jobs.

### ADR-006: Single-Source-of-Truth SemVer & Frugal CI
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** Root `Cargo.toml` `[workspace.package].version` is the single version source of truth (accessed via `env!("CARGO_PKG_VERSION")`). GitHub Actions `ci.yml` uses `paths` filters so documentation-only updates spend zero CI minutes.
- **Rationale:** Prevents version drift across crates/installers and preserves GitHub Actions quota during active multi-agent planning and handoffs.

### ADR-007: In-App Auto-Updater via Portable Zip + SHA-256 + Swap-and-Relaunch Helper (Required Before First Testable Release)
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** The user asked that the first testable release be reported when it is made and released, and that **every version after it can be updated in-app**. The first testable release is `v0.1.0-alpha.5` (PLAN.md §1.3); early releases are unsigned pre-releases (`0.1.0-alpha.x` / `0.2.0-beta.x`).
- **Decision:** Build a self-contained updater instead of adopting Velopack for now:
  1. `crates/seiri-updater` (pure Rust) queries `https://api.github.com/repos/AkoShreyu/Seiri-Windows/releases` (list endpoint, includes pre-releases), compares SemVer tags against `env!("CARGO_PKG_VERSION")`, and applies a **Pre-release / Stable channel** (default Pre-release while the running build is a pre-release or the user opts in).
  2. It downloads `Seiri-Windows-v<ver>-x86_64-portable.zip` and `SHA256SUMS.txt`, verifies SHA-256, and extracts to a staging folder under `%LOCALAPPDATA%\Seiri\updates\`.
  3. `seiri-update-helper.exe` (tiny Windows binary) is copied out of the install folder and launched; Seiri exits; the helper waits for the PID, backs up and swaps files (rollback on failure), and relaunches `seiri.exe`. User data in `%LOCALAPPDATA%\Seiri` is untouched.
  4. `.github/workflows/release.yml` publishes the portable zip **and `SHA256SUMS.txt`** from the very first release onward.
  5. UI: Settings → Updates (channel, check on startup, Check now, Update / Restart to apply, skip) plus a non-blocking update banner.
- **Alternatives considered:** **Velopack** (MIT, used by `rustyfiles`) — good installer/delta story, but needs its install layout, `Update.exe`, `RELEASES`/`releases.<channel>.json` + `.nupkg` metadata, and startup hook; `rustyfiles` vendors a patched copy for Windows certificate-store trust. Heavier than needed for an unsigned portable alpha. Kept behind an `UpdateBackend` trait so it can be reconsidered at `M8-T03`.
- **Consequences:** Tasks `M5-T05`, `M5-T06`, `M5-T07` must be completed, including the Windows end-to-end update test, **before** tagging `v0.1.0-alpha.5`. No release may be published without `SHA256SUMS.txt`.

### ADR-008: River layout combines 4 px virtualization units with Legacy last-row stretch
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** `seiri-core` River rows use `rustyfiles`' 4 px `uniform_list` pitch (gap included in the slice, widths taken from stored width/height) and stretch a trailing partial row only when its natural width exceeds 65% of the viewport, matching Legacy `GalleryLayoutMath`.
- **Rationale:** `M1-T03` asks for both behaviors. Full rows still break by which height is closer to the target (the `rustyfiles` rule). The last-row rule is the Legacy one so a nearly full row does not sit short.

### ADR-009: GPUI is a Windows-only dependency of `seiri-app`
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** `gpui` and `gpui_platform` are declared under `[target.'cfg(windows)'.dependencies]` and patched to `gelenmedya/rf-gpui` rev `daa1368912dd9d7d5db97aeeb258a6f3fcca5f16`. On Linux, `seiri` logs and exits. `cargo test --workspace` on Linux builds `seiri-core`, `seiri-db`, and the non-UI part of `seiri-app`. Windows compilation of the MicaAlt window is the `windows-latest` CI job (`cargo clippy --workspace --all-targets` and `cargo test --workspace`).
- **Rationale:** `rf-gpui`'s D3D11 backend does not build on Linux. Keeping it out of the Linux dependency graph lets the pure-Rust crates stay tested on the Linux build box (ADR-006).

### ADR-010: Media pipeline is pure Rust first, Windows shell second
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** `seiri-media` keeps one code path for scan, hash, color, disk cache, debounce, sidecar text, and the recycle-versus-permanent rule. Windows-only calls sit behind `cfg(windows)`:
  1. Directory listing uses `FindFirstFileExW` on Windows and `walkdir` elsewhere.
  2. Thumbnail order is the `image` crate, then an embedded JPEG preview, then Shell `IShellItemImageFactory`, then WIC for still images, then a sized poster for video. Shell runs on its own STA thread and is abandoned after 3 seconds (the call cannot be cancelled). After two abandoned calls, further Shell requests are skipped until one of them returns. WIC is not used for video. The cache directory is created before workers start. `create_dir_all` is retried because Windows returns "Access is denied" (os error 5) when several threads create the same missing directory. Trim does not delete a `.tmp` file newer than 60 seconds.
  3. Recycle uses `IFileOperation` with `FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE` on Windows (8 second timeout, no permanent fallback). Other targets move the file into a caller-supplied trash directory with a `.trashinfo` record.
  4. Two library roots that share a relative path keep `rel_path` globally unique by prefixing the later file with the root directory name, then `name-<hash8>` if that still collides.
- **Rationale:** M2 has to be tested on the Linux build box (ADR-006, ADR-009) and still match the Windows acceptance criteria. Full HEIC/AVIF/JXL/RAW bitmap decode stays on WIC (RSK-003). The gallery does not call `seiri-media` yet; `M3-T05` starts scan and watch, `M4-T01` attaches `ThumbPool`, and `M3-T04` calls the file operations from context menus.

### ADR-011: ONNX Runtime static linking + `DirectML.dll` symlink dereferencing in releases
- **Date:** 2026-12-27
- **Status:** Accepted
- **Context:** `crates/seiri-tagger-worker` uses `ort = "2.0.0-rc.15"` (`download-binaries` + `copy-dylibs`), with the `directml` feature enabled only under `[target.'cfg(windows)'.dependencies]`. On Windows, `ort-sys` links `onnxruntime.lib` statically into `seiri-tagger-worker.exe` and places `DirectML.dll` in `target\<profile>\` as a filesystem symlink pointing into `%LOCALAPPDATA%\ort.pyke.io\dfbin\x86_64-pc-windows-msvc\...` (`~18.5 MB`).
- **Decision:**
  1. Keep `directml` target-gated under `cfg(windows)` so Linux CI/dev builds (`cargo test --workspace`) run CPU-only ORT cleanly.
  2. In `.github/workflows/release.yml`, explicitly require both `target\release\seiri-tagger-worker.exe` and `target\release\DirectML.dll`, copy `DirectML.dll` using `[System.IO.File]::Copy` (dereferencing the `ort-sys` symlink instead of copying a broken NTFS link), and fail the release build if `DirectML.dll` is smaller than 1 MB.
  3. Sanitize ONNX graphs at load time via `dml_sanitizer` (stripping `allowzero` from `Reshape` nodes into a `.dml.onnx` cache file) with automatic fallback from DirectML EP to CPU EP if DirectML initialization or execution fails (`RSK-004`).

### ADR-012: M8 Scope Adjustments — Clean Start, Portable Updater & Windows Resource Split
- **Date:** 2026-12-27
- **Status:** Accepted
- **Decision:**
  1. **Legacy v5 Migration Wizard (`M8-T01`) intentionally skipped:** Clean start is preferred for `v1.0.0`, while `seiri-db`'s underlying v5→v6 schema migrator (`library_v5.sql` tested) remains intact if ever needed; `M8-T01` effort was redirected to a full Core Gallery Functional Audit & Bugfix pass.
  2. **Portable `.zip` + `seiri-update-helper.exe` retained (skip Velopack):** Verified full 7-file bundle swaps (`seiri.exe`, `seiri-update-helper.exe`, `seiri-tagger-worker.exe`, `DirectML.dll`, notices) with automatic rollback in `M8-T03`.
  3. **Windows Resource Embedding Split:** `gpui_platform_windows` (`windows-manifest` feature) already embeds the `1 RT_MANIFEST` (`PerMonitorV2`, `SegmentHeap`, Common-Controls v6), so `crates/seiri-app/build.rs` embeds `1 ICON` (`seiri.ico`) and `1 VERSIONINFO` (`CARGO_PKG_VERSION`) behind `#[cfg(windows)]` / `CARGO_CFG_TARGET_OS == "windows"` without emitting a duplicate manifest (`CVT1100`) and without breaking Linux builds.

### ADR-013: Clip-Container HWND (`WS_POPUP` + `WS_CHILD`) for MFPlay Video Overlays
- **Date:** 2026-12-30
- **Status:** Accepted
- **Context:** Relying solely on `SetWindowRgn` on a top-level `WS_POPUP` HWND hosting `MFPlay` allowed scrolled Inspector video previews to render outside window bounds when `rect.top` moved past the Inspector header/window edge or when `preview-video-slot` was culled during scroll.
- **Decision:** Host `MFPlay` inside a `WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN` window (`SeiriVideoChildWindow`) owned by a borderless `WS_POPUP | WS_CLIPCHILDREN` clip container (`SeiriVideoHostWindow`) sized strictly to the intersection of the slot, `window.content_mask()`, `preview-scroll` bounds, and the window viewport. Position the child window at negative offset `(slot.left - clip.left, slot.top - clip.top)` with the full unscaled slot size.
- **Rationale:** Guarantees OS/DWM-level clipping across all GPU drivers and DPI scales without squishing video aspect ratios, and keeps Lightbox navigation buttons outside the video HWND bounds via a horizontal stage inset (`64 px`).

### ADR-014: Unified `.seiri.json` Sidecars (No `.txt` / No `version`), `Franchise` Rename & PixAI v1.0 Style Mapping
- **Date:** 2026-12-31
- **Status:** Accepted
- **Context:** Storing tags in flat `.txt` files prevented storing per-tag confidence scores, model provenance, and timestamps without fragile syntax hacks, and required keeping two sidecar files synchronized alongside `.seiri.json`. Separately, PixAI v1.0 emitted `"style"` tags that fell through to `General`, and the user preferred `"franchise"` over Danbooru's `"copyright"` terminology across both Windows and the upcoming Seiri Android update.
- **Decision:**
  1. Replace `.txt` tag sidecars completely with unified `<stem>.seiri.json` (no `.txt` read or write fallback, no per-file `version` field, empty sections omitted).
  2. Store AI tags grouped by category (`rating`, `character`, `artist`, `meta`, `franchise`, `general`) as `BTreeMap<String, Option<f32>>` with optional 4-decimal confidence scores (`save_tag_confidences`, default `true`), plus `last_tagged_at`, `models_used`, `captions`, `transcripts`, and `manual_tags` (arrays per non-rating category and optional `manual_tags.rating`). Manual rating overrides remove top-level model `rating` and persist across retagging.
  3. Rename `TagCategory::Copyright` to `TagCategory::Franchise` everywhere (`seiri-core`, `seiri-media`, `seiri-tagger`, `seiri-bridge`, `seiri-app`) with no legacy fallbacks; translate external model vocabulary `"copyright"` / CSV code `3` strictly at the `seiri-tagger/src/labels.rs` boundary.
  4. Always map PixAI v1.0 `"style"` tags to `TagCategory::Artist`.
- **Consequences:** Existing `.txt` sidecars are ignored (still paired on Recycle Bin deletion and flagged by Cleanup). Users rebuild `library.db` and retag under the new schema; Seiri Android will be updated to match the same unified `.seiri.json` contract and `"franchise"` category name. Note: Windows watcher `paths_match` must strip `\\?\` verbatim prefixes on both sides so `seiri_sidecar_path_for` matches `notify` paths cleanly.
