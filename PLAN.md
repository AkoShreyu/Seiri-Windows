# PLAN.md — Seiri for Windows (Rust + GPUI) Rebuild Plan

> **Repository:** `AkoShreyu/Seiri-Windows`  
> **Legacy Reference:** `AkoShreyu/Seiri-Windows-Legacy` (C# / WinUI 3, commit `b1c4894`, v0.6.1)  
> **UI / GPUI Reference:** `gelenmedya/rustyfiles` (Rust / GPUI, commit `977e45b`, v1.3.5-beta.1, MIT)  
> **Primary Contributors:** Grok Build & Antigravity (operating under `AGENTS.md`)

---

## 1. Vision & Scope

### 1.1 Immediate Rebuild Scope (`M0`–`M8`)
Rebuild Seiri for Windows from the ground up in **Rust + GPUI** to deliver a fast, native, local-first photo & video gallery with:
- **Fluent / MicaAlt Windows 11 UI** modeled visually on `rustyfiles` (rounded `#101418` title bar with browser-style tabs, `#0E1518` collapsible sidebar, accent-tinted `#192933` command bar, dockable right preview pane, bottom status bar, `Inal Sans` + Lucide icons, `theme.toml` + Zed themes).
- **High-throughput virtualized gallery** supporting **100k+ media items** across **Grid**, **River** (justified rows), and **Masonry** layouts, using stored SQLite dimensions (no reflows), off-thread natural sorting & grouping (Year / Month / Day / Folder / Rating / Color), Windows Shell + WIC thumbnails, 512 MB disk cache, and bounded LRU GPU texture eviction (`cx.drop_image`).
- **Native preview pane & Lightbox** with hardware-accelerated video playback via an **owned popup HWND overlay** (Media Foundation `MFPlay` / D3D11 Video — never WebView2) and grouped Danbooru tag inspection/editing.
- **Local ONNX Runtime + DirectML AI tagging** in an isolated worker process (`seiri-tagger-worker`) with full model catalog parity (WD EVA02-Large v3, WD SwinV2 v3, PixAI v0.9, PixAI v1.0, CLIP ViT-B/32 similarity, custom models), Union-Max multi-model merge, sidecar import/export, and CPU fallback.
- **Exact Android Companion Bridge parity** (`seiri-bridge-contract/1.0` HTTPS REST + ECDSA TLS + mDNS + pairing).
- **Seamless Legacy v5 → v6 SQLite migration** so existing libraries upgrade safely without losing tags, favorites, or embeddings.
- **In-app auto-update from the very first testable release:** every release after the first one can be installed from inside Seiri (Settings → Updates / update banner) by downloading the GitHub Release portable zip, verifying its SHA-256 against the published `SHA256SUMS.txt`, and swapping files via a small updater helper that relaunches Seiri. See §1.3 and ADR-007.

### 1.2 Deferred Post-v1.0 Goal (`M9`)
- **Natural-language-to-Danbooru-tags search:** Allow the user to type natural descriptions (e.g. *"I want images of a girl that has her fingers on her lips and wearing a black top"*), translate them via a lightweight self-trained uncensored model + Danbooru wiki into canonical Danbooru tags, display the resolved tag query in the search bar for optional tweaking, and execute it through Seiri's normal tag search.
- **Why it matters right now:** We are **not** training or integrating the NL model during `M0`–`M8`, *but* `M1` builds the exact foundations `M9` needs:
  1. Structured `MediaQuery` AST with `OR` groups, wildcards, category prefixes, and `conf>=` thresholds, decoupled from raw text parsing.
  2. SQLite v6 `tag_aliases` and `tag_implications` tables.
  3. Distinct `media_tags.source` (`'manual'`, `'sidecar'`, `'model'`) so retagging never erases manual edits.


### 1.3 First Testable Release Target: `v0.1.0-alpha.5`
The **first testable Windows release** is **`v0.1.0-alpha.5`** (end of `M5`, after the new `M5-T05`–`M5-T07` updater tasks). `v0.1.0-alpha.1` (end of `M1`) is **not** a testable release: `M1` only delivers pure-Rust domain/query/SQLite crates with no runnable gallery UI. Intermediate milestone versions (`0.1.0-alpha.0`–`0.1.0-alpha.4`) are internal checkpoints and are not published as GitHub Releases unless the user asks.

`v0.1.0-alpha.5` must be a runnable Windows 10/11 GPUI build of Seiri containing:
- **`rustyfiles`-inspired Fluent / MicaAlt UI shell** (`seiri-ui` kit, theme system, title bar/tabs, sidebar, command bar, status bar, Settings view) — `M3`.
- **Multi-folder scanning**, debounced watcher, and SQLite **v6** library index — `M1`, `M2`.
- **Thumbnailing** (Shell/WIC + disk cache) with bounded GPU texture LRU (`cx.drop_image`) — `M2`, `M4`.
- **Grid, River, and Masonry** gallery views with sorting, grouping, and selection — `M4`.
- **Preview pane** (image + metadata + grouped Danbooru tags), overlay-HWND **video playback**, and **Lightbox** — `M5`.
- **Basic tagging & search:** manual tag editing (add/remove, rating, favorites) and `MediaQuery` tag search with autocomplete — `M4-T04`, `M5-T02`. (Local AI tagging arrives in `M6` / `v0.2.0-beta.0`.)
- **In-app auto-updater already wired up** (`M5-T05`–`M5-T07`), with `release.yml` publishing the portable zip **and** `SHA256SUMS.txt`, so `v0.1.0-alpha.5` can update itself to `v0.2.0-beta.0` and every later version in-app.

**Release gate:** do **not** tag `v0.1.0-alpha.5` until `M5-T05`, `M5-T06`, and `M5-T07` are complete and the end-to-end update test in `M5-T07` has passed. After release, notify the user that the first release is out and ready to test.

### 1.4 In-App Auto-Updater Design (ADR-007)
- **Source of truth:** GitHub Releases of the public repo, `https://api.github.com/repos/AkoShreyu/Seiri-Windows/releases` (list endpoint, so pre-releases are visible; `/releases/latest` excludes pre-releases and must not be used). Send a `User-Agent` header; unauthenticated rate limits are ample for periodic checks.
- **Version compare:** parse each release `tag_name` (strip leading `v`) and compare with `semver` against `env!("CARGO_PKG_VERSION")`. Ignore drafts and tags that are not valid SemVer. Never hardcode the app version.
- **Channels:** **Pre-release channel** (includes `alpha`/`beta`/`rc` releases) and **Stable channel** (only non-prerelease versions). Default: Pre-release while the running build is itself a pre-release (all `0.1.0-alpha.x` / `0.2.0-beta.x` builds) **or** the user opted in; otherwise Stable. Setting persisted in `Settings` TOML (`updates.channel`, `updates.check_on_startup`, `updates.last_checked`, `updates.skipped_version`).
- **Packaging approach — chosen: self-contained portable zip + SHA-256 + swap-and-relaunch helper.**
  - `release.yml` publishes, for every tag from the first release onward: `Seiri-Windows-v<ver>-x86_64-portable.zip` and `SHA256SUMS.txt` (sha256sum format: `<hex>  <filename>`).
  - Update flow: check → user clicks **Update** (or automatic download if enabled) → download zip + `SHA256SUMS.txt` over HTTPS to `%LOCALAPPDATA%\Seiri\updates\<ver>\` → verify SHA-256 (abort and delete on mismatch) → extract to a staging folder → copy the bundled `seiri-update-helper.exe` to the updates folder and launch it → Seiri exits cleanly (flush SQLite WAL, stop video overlay/worker) → helper waits for the Seiri PID to exit, renames current files to `*.old` backups, moves staged files into the install folder, relaunches `seiri.exe`, and removes backups on success (rolls back from backups on failure). User data lives in `%LOCALAPPDATA%\Seiri` and is never touched by the swap.
  - Works for unsigned builds on Windows 10/11 because nothing depends on Authenticode or an installer; SmartScreen may warn once on first manual download, which is acceptable for alpha testing.
  - If the install folder is not writable (e.g. `Program Files`), the helper reports this and offers to open the release page instead of failing silently. Portable zip in a user-writable folder is the supported layout for the first releases.
- **Alternative considered: Velopack** (MIT; used by `rustyfiles`, which vendors a patched copy). Velopack gives install/uninstall, shortcuts, and delta updates, but requires its install layout, `Update.exe`, `RELEASES`/`releases.<channel>.json` + `-full.nupkg` metadata, and `VelopackApp::build().run()` at startup; `rustyfiles` also had to vendor it for Windows certificate-store trust. It is heavier than needed for a portable alpha. Revisit at `M8-T03` if a full installer is wanted; the updater UI talks to a small `UpdateBackend` trait so the backend can be swapped without UI changes.
- **Crates:** `seiri-updater` (pure Rust, testable on Linux with a mock HTTP server / fixture JSON) and `seiri-update-helper` (tiny Windows binary, no GPUI). UI in `seiri-app`: Settings → Updates section + non-blocking "Update available" banner in the shell.

---

## 2. Reference Architecture Mapping

| Subsystem | `gelenmedya/rustyfiles` (MIT) Reference | `AkoShreyu/Seiri-Windows-Legacy` (C#) Reference | Notes for Rust Rebuild |
| --- | --- | --- | --- |
| **GPUI Windows Fork** | Root `Cargo.toml` (`gelenmedya/rf-gpui` rev `daa13689`, `gpui_renderer_d3d11`, `accesskit_windows`) | — | Pin rev in root `Cargo.toml`; track patches in `ISSUES.md`. |
| **UI Component Kit** | `crates/rf-ui/src/{title_bar,input,scrollbar,selection,dialog,glass,motion,icons,tokens,theme}.rs` | — | Adapt into `crates/seiri-ui` (~8.4k LOC base, GPUI-only dep). |
| **Theme & Fonts** | `crates/rf-app/src/{theme.rs,themes.rs,ui_font.rs}`, `Inal Sans`, 284 Lucide SVGs | — | Keep `Palette`, Windows accent tracking, `theme.toml` + Zed themes. |
| **Shell Layout** | `crates/rf-app/src/workspace.rs` (visual reference only) | `Seiri.App/MainWindow.xaml`, Views | Recreate cleanly for Seiri surfaces (All Media, Favorites, Folders, Tags, Tagging, Settings). |
| **River Layout** | `crates/rf-app/src/folder_view/photos.rs` (4 px vertical units for `uniform_list`) | `Seiri.App` River & Masonry calculators | Use `rf`'s 4 px `uniform_list` slice trick **with stored SQLite dimensions** + Legacy's last-row stretch rule. |
| **Masonry Layout** | *(none)* | `Seiri.App` Masonry layout | Build virtualized column-based Masonry in `seiri-core` + `seiri-app`. |
| **Sorting & Grouping** | `crates/rf-core/src/sort.rs`, `folder_view.rs` | `Seiri.Core` query sort/group | Precomputed natural-sort ranks + counting-sort grouping off-thread. |
| **Scanning & Watcher** | `crates/rf-win/src/listing.rs`, debounced `notify` | `Seiri.Infrastructure` library scanner | Multi-folder incremental scan into SQLite + debounced `notify` patches. |
| **Thumbnails & Cache** | `crates/rf-win/src/thumbs.rs`, `rf-app/src/{image_cache.rs,thumb_disk.rs}` | `Seiri.Infrastructure` thumb generator | `ThumbPool` (Shell `IShellItemImageFactory`, WIC, embedded JPEG) + 512 MB disk cache + LRU `cx.drop_image`. |
| **Video Playback** | `crates/rustdecoder`, `crates/rf-app/src/preview_host.rs` (MFPlay + D3D11 overlay HWND) | `Seiri.App` MediaPlayerElement | Start with MFPlay overlay HWND (`M5`), optionally add `rustdecoder` D3D11 path for exotic codecs. |
| **SQLite Library & Search** | *(none)* | `Seiri.Infrastructure/SqliteLibraryIndex.cs`, `Seiri.Core` query parser | Upgrade v5 → v6: add `tag_aliases`, `tag_implications`, distinct `source`, and `MediaQuery` SQL compiler. |
| **AI Tagging & CLIP** | *(none)* | `Seiri.Core/Tagging/{ModelCatalog.cs,OnnxDmlSanitizer.cs}`, `Seiri.Onnx`, `Seiri.TaggerWorker` | Port exact catalog, preprocessing, Union-Max merge, DML sanitizer, and isolated worker IPC. |
| **Android Bridge** | `crates/rf-nearby` (mDNS / cert ideas only) | `Seiri.Bridge/{BridgeHost.cs,BridgeApiDtos.cs,JobStore.cs}` | Implement exact `seiri-bridge-contract/1.0` over `axum` + `rustls` + mDNS. |

---

## 3. Rust Workspace & Crate Architecture

```
seiri-app (GPUI binary)
 ├── seiri-ui          (GPUI component kit, themes, tokens, glass, Lucide SVGs, Inal Sans)
 ├── seiri-core        (pure Rust: domain models, MediaQuery AST/parser, River/Masonry/Grid math, sort/group, settings)
 ├── seiri-db          (SQLite v6, v5→v6 migrator, MediaQuery SQL compiler, aliases/implications, embeddings)
 ├── seiri-media       (Windows Shell/WIC thumbs, EXIF/dims/color, scanner, notify watcher, 512MB disk cache, Recycle Bin)
 ├── seiri-tagger      (model catalog, downloader, Union-Max merge, sidecars, worker supervisor IPC)
 │    └── spawns ──> seiri-tagger-worker (isolated binary: ort + DirectML + CPU fallback + Reshape sanitizer)
 ├── seiri-bridge      (axum + rustls HTTPS server for seiri-bridge-contract/1.0, JobStore SQLite, mDNS)
 ├── seiri-updater     (pure Rust: GitHub Releases check, SemVer compare, channel filter, download + SHA-256 verify, staging)
 └── seiri-update-helper (tiny Windows binary: waits for Seiri to exit, swaps files, relaunches)
```

### Crate Responsibilities & Platform Rules
- **Pure cross-platform crates** (must build and pass `cargo test` on both Linux and Windows): `seiri-core`, `seiri-db`, `seiri-bridge`, `seiri-updater`, and core logic in `seiri-tagger`.
- **Windows-native crates** (`cfg(windows)` / verified on Windows & `windows-latest` CI): `seiri-media` (WIC, Shell, Recycle Bin), `seiri-tagger-worker` (DirectML EP), `seiri-ui` (GPUI + MicaAlt), `seiri-app` (GPUI + overlay HWND video), `seiri-update-helper` (file swap + relaunch).
- Every crate inherits `version.workspace = true`, `edition.workspace = true`, and `license.workspace = true` from root `Cargo.toml`.

---

## 4. Data Model & Search Contract

### 4.1 SQLite v6 Schema (`crates/seiri-db`)
All tables use `PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;`.

- **`library_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)`** — stores `schema_version = "6"`, library root metadata, Danbooru metadata sync timestamps.
- **`media`** — preserves all Legacy v5 columns (`id`, `rel_path UNIQUE`, `file_name`, `ext`, `kind`, `byte_size`, `width`, `height`, `duration_ms`, `content_hash`, `mtime_utc`, `taken_at`, `added_at`, `is_favorite`, `is_missing`, `sidecar_rel`, `sidecar_mtime`, `tag_count`, `tagged_at`, `thumb_rel`, `rating`, `tag_error`, `color_bucket`) plus `folder_id` / multi-root support.
- **`tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, category TEXT NOT NULL DEFAULT 'general', use_count INTEGER NOT NULL DEFAULT 0)`** — canonical lowercase, space-separated Danbooru names; categories: `general`, `artist`, `copyright`, `character`, `meta`, `rating`.
- **`media_tags (media_id, tag_id, source, model_id, confidence, PRIMARY KEY (media_id, tag_id, source))`**
  - **Key v6 improvement:** `source` is strictly `'manual'`, `'sidecar'`, or `'model'`. Retagging deletes/replaces only rows where `source = 'model'` (or for the specific `model_id`), **never** wiping `'manual'` tags.
- **`tag_aliases (alias_name TEXT PRIMARY KEY, canonical_name TEXT NOT NULL)`** — indexed on `canonical_name`; populated from Danbooru `tag-aliases.json`.
- **`tag_implications (antecedent TEXT NOT NULL, consequent TEXT NOT NULL, PRIMARY KEY (antecedent, consequent))`** — indexed on `consequent`; searching for a consequent (e.g. `shirt`) can expand to antecedents (e.g. `black shirt`, `collared shirt`) via recursive CTE or precomputed closure.
- **`embeddings (media_id, model_id, dim, vector BLOB, PRIMARY KEY (media_id, model_id))`** — L2-normalized CLIP ViT-B/32 embeddings for "Find Similar".

### 4.2 Legacy v5 → v6 Migration
- Before migrating an existing `library.db`, copy it to `library.db.v5.bak`.
- Migrate `media_tags` PK to `(media_id, tag_id, source)`, preserving existing rows (mapping legacy `'sidecar'` rows without a `sidecar_rel` to `'manual'` when distinguishable, otherwise keeping `'sidecar'` untouched by model retagging).
- Create `tag_aliases` and `tag_implications` tables and bump `schema_version` to `6`.

### 4.3 Structured `MediaQuery` AST (`crates/seiri-core`)
```rust
pub enum QueryExpr {
    And(Vec<QueryExpr>),
    Or(Vec<QueryExpr>),
    Not(Box<QueryExpr>),
    Tag { name: String, category: Option<TagCategory>, min_confidence: Option<f32>, expand_implications: bool },
    TagWildcard { pattern: String, category: Option<TagCategory> },
    Rating(Rating),
    Kind(MediaKind),
    Favorite(bool),
    FolderPrefix(String),
    ColorBucket(String),
    Untagged,
    TextFilename(String),
}
```
- **Text syntax supported by parser:** space-separated AND, `(a OR b)` / `~` OR groups, `-tag` exclusion, `character:name`, `artist:name`, `rating:general`, `type:video`, `is:fav`, `is:untagged`, `conf>=0.65`, wildcards `*_hair`, quoted phrases `"black shirt"`.
- **Future `M9` hook:** The NL-to-tags translator takes a user prompt, outputs a `QueryExpr` + canonical query string, populates the search bar so the user can edit tags, and runs the exact same `seiri-db` compiler.

---

## 5. Detailed Phased Milestones (`M0`–`M8`, plus `M9` Deferred)

### Milestone M0: Bootstrap, Repo & GPUI Windows Toolchain (`0.1.0-alpha.0`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M0-T01` | Rename legacy repo, create `AkoShreyu/Seiri-Windows`, author `PLAN.md`, `AGENTS.md`, `STATUS.md`, `ISSUES.md`, `CHANGELOG.md`, `LICENSE`, `THIRD-PARTY-NOTICES.md`, workspace skeleton, version scripts, frugal CI/release workflows | — | None | `cargo test --workspace` passes; repo pushed to `main`; CI workflow triggers cleanly on Rust paths only |
| `M0-T02` | Pin `gelenmedya/rf-gpui` (rev `daa13689`) in workspace `Cargo.toml` and scaffold minimal `crates/seiri-app` opening a dark Windows 11 MicaAlt GPUI window displaying `Seiri v{VERSION}` | `rustyfiles/Cargo.toml`, `crates/rf-app/src/main.rs` | `M0-T01` | Compiles on `windows-latest` CI & launches cleanly on Windows 11 with D3D11 renderer |
| `M0-T03` | Add `tracing` structured logging (rolling file log in `%LOCALAPPDATA%\Seiri\logs`) and panic hook + crash dump path | `rustyfiles/crates/rf-app` | `M0-T02` | Startup logs version from `CARGO_PKG_VERSION`, GPU adapter info, and clean shutdown |

### Milestone M1: Core Domain, Query AST & SQLite v6 Engine (`0.1.0-alpha.1`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M1-T01` | Implement `seiri-core` domain types (`MediaItem`, `MediaKind`, `Rating`, `Tag`, `TagCategory`, `TagSource`), canonical Danbooru tag normalizer, and app `Settings` schema (TOML) | `Seiri.Core/Models`, `rustyfiles/crates/rf-settings` | `M0-T01` | Unit tests for normalization (underscores→spaces, lowercase, dedupe) & settings round-trip |
| `M1-T02` | Implement `MediaQuery` AST + text parser (AND, OR groups, NOT, category prefixes, wildcards, `conf>=`, `is:fav`, `is:untagged`, `type:`, `rating:`) + pretty-printer | `Seiri.Core` query parser | `M1-T01` | 30+ unit tests covering nested OR/AND/NOT, quoted tags, wildcards, and malformed input recovery |
| `M1-T03` | Implement pure-Rust layout engines & off-thread sort/group in `seiri-core`: natural sort with precomputed ranks, stable counting-sort grouping (Year/Month/Day/Folder/Rating/Color), Grid, River (4 px `uniform_list` slice math + stored aspect ratios + last-row stretch), and Masonry column packer | `rustyfiles/crates/rf-core/src/sort.rs`, `folder_view/photos.rs`, Legacy Masonry | `M1-T01` | Deterministic unit tests + 100k-item benchmark (<150 ms sort+group, <50 ms River/Masonry layout) |
| `M1-T04` | Create `crates/seiri-db` with SQLite v6 schema, WAL setup, CRUD for media/tags/embeddings, distinct `source` upsert (retagging preserves `manual` tags), and Legacy v5 → v6 backup & migrator | `Seiri.Infrastructure/SqliteLibraryIndex.cs` | `M1-T01` | Integration tests on in-memory & temp SQLite DBs, including real v5 fixture migration preserving all data |
| `M1-T05` | Implement `seiri-db` `MediaQuery` SQL compiler with `tag_aliases` and `tag_implications` resolution, tag autocomplete prefix search, and CLIP cosine-similarity query | `Seiri.Infrastructure/SqliteLibraryIndex.cs` | `M1-T02`, `M1-T04` | Integration tests verifying AND/OR/NOT, alias expansion, implication expansion, `conf>=`, and query speed (<20 ms on 50k synthetic rows) |

### Milestone M2: Media Scanner, Watcher & Thumbnail Pipeline (`0.1.0-alpha.2`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M2-T01` | Create `crates/seiri-media`: fast multi-folder incremental scanner (`FindFirstFileExW` on Windows, `walkdir` fallback), dimension/EXIF/duration/color-bucket/BLAKE3-hash extraction, missing-file reconciliation | `rustyfiles/crates/rf-win/src/listing.rs`, `Seiri.Infrastructure` | `M1-T04` | Scans 10k files incrementally; unchanged files skipped on rescan; dimensions populated before UI draw |
| `M2-T02` | Debounced filesystem watcher (`notify`) patching SQLite + emitting incremental UI change events without full rescans | `rustyfiles/crates/rf-app` watcher | `M2-T01` | Adding/renaming/deleting a file updates DB within 500 ms and preserves existing tags on rename (via hash) |
| `M2-T03` | `ThumbPool` (2–4 low-priority workers): Windows Shell `IShellItemImageFactory`, embedded camera JPEG previews, WIC decoding (HEIC/AVIF/JXL/RAW) with pure-Rust fallback, and 512 MB QOI/JPEG disk cache (`thumb_disk`) | `rustyfiles/crates/rf-win/src/thumbs.rs`, `thumb_disk.rs` | `M2-T01` | Generates/caches thumbs for JPG/PNG/WebP/GIF/MP4/HEIC; respects 512 MB disk cap; cancels stale viewport requests |
| `M2-T04` | Safe Windows file operations: Recycle Bin delete (`IFileOperation`), Reveal in Explorer, Open with default app, Copy file/path to clipboard, sidecar `.txt` read/write | `rustyfiles/crates/rf-win` | `M2-T01` | Verified delete moves to Recycle Bin (never permanent delete without explicit shift/confirm) |

### Milestone M3: `seiri-ui` Kit, Theme System & Fluent Shell (`0.1.0-alpha.3`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M3-T01` | Create `crates/seiri-ui` adapted from `rustyfiles/crates/rf-ui` (MIT): `tokens`, `title_bar`, `input`, `scrollbar`, `selection`, `dialog`, `glass` (MicaAlt/Acrylic/Solid), `motion`, `tooltip`, `icons` + 284 Lucide SVGs + `Inal Sans` font; update `THIRD-PARTY-NOTICES.md` | `rustyfiles/crates/rf-ui` | `M0-T02` | Compiles cleanly on Windows with zero warnings; component showcase smoke test renders |
| `M3-T02` | Port `Palette`, Windows accent color tracking, 15 built-in themes + `theme.toml` / Zed theme loader into `seiri-ui` | `rustyfiles/crates/rf-app/src/{theme.rs,themes.rs,ui_font.rs}` | `M3-T01` | Live theme switching updates title bar, sidebar, command bar, and cards without restart |
| `M3-T03` | Build `seiri-app` main shell: custom rounded `#101418` title bar with browser-style tabs, `#0E1518` collapsible left sidebar (All Media, Favorites, Folders tree, Tags, Tagging Queue, Settings pinned bottom), and bottom status bar | `rustyfiles/crates/rf-app/src/workspace.rs` | `M3-T02` | Matches `rustyfiles` visual proportions; tabs open/close/switch views; sidebar collapses smoothly |
| `M3-T04` | Build accent-tinted `#192933` command bar (view switcher Grid/River/Masonry, thumbnail size slider, sort/group menus, quick filters: Favorites/Videos/Untagged/Rating, Preview Pane toggle) + Fluent context menus | `rustyfiles/crates/rf-app/src/workspace.rs` | `M3-T03` | All controls wired to reactive app state; keyboard shortcuts work |
| `M3-T05` | Build Settings view (Library folders add/remove/rescan, Theme & Backdrop picker, Cache limits, Tagger model config placeholder, Bridge status placeholder, About/Version) | `rustyfiles/crates/rf-app` settings | `M3-T03`, `M1-T01` | Settings persist to TOML and apply immediately |

### Milestone M4: Gallery Views (Grid, River, Masonry) & Search UX (`0.1.0-alpha.4`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M4-T01` | Implement bounded in-memory GPU `ImageCache` (default 64–128 MB LRU) calling `cx.drop_image` on every eviction, wired to `ThumbPool` with viewport prioritization & cancellation | `rustyfiles/crates/rf-app/src/image_cache.rs` | `M2-T03`, `M3-T03` | Scrolling 20k+ items keeps VRAM/RAM bounded and flat; zero leaked atlas textures |
| `M4-T02` | Implement virtualized **River** view using 4 px `uniform_list` vertical units, collapsible group headers (Month/Year/Day/etc.), stored SQLite dimensions, ~4 px gaps, video duration badges, and favorite overlays | `rustyfiles/crates/rf-app/src/folder_view/photos.rs`, `M1-T03` | `M4-T01`, `M1-T03` | Smooth 60+ fps scrolling on 25k+ items; zero reflow on thumbnail load |
| `M4-T03` | Implement virtualized **Grid** and **Masonry** views sharing the same selection model (click, Ctrl+click, Shift+range, rubber-band drag, arrow keys) and multi-select batch bar | `M1-T03`, `rustyfiles/crates/rf-ui/src/selection.rs` | `M4-T01`, `M1-T03` | Switching Grid ↔ River ↔ Masonry preserves scroll anchor and selection |
| `M4-T04` | Implement Search bar with live Danbooru tag autocomplete (category-colored chips, alias hints, use counts), `MediaQuery` syntax validation, recent searches, and "Find Similar" (CLIP) filter chip | `M1-T02`, `M1-T05` | `M3-T04`, `M1-T05` | Typing `character:miku (black_shirt OR white_shirt) -rating:explicit` filters live in <50 ms |
| `M4-T05` | Implement Tags Explorer view (searchable Danbooru tag directory grouped by category with counts, alias/implication badges, one-click filter or exclude) | `Seiri.App` Tags view | `M1-T05`, `M3-T03` | Displays 10k+ tags smoothly via `uniform_list` |

### Milestone M5: Preview Pane, Overlay-HWND Video & Lightbox (`0.1.0-alpha.5`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M5-T01` | Implement dockable, resizable right Preview Pane: high-res image display, file metadata (dims, size, date, path, EXIF, rating), favorite toggle, and grouped Danbooru tag chips (color-coded by category, showing source & confidence) | `rustyfiles` preview pane, `Seiri.App` inspector | `M4-T02` | Selecting any item updates preview instantaneously; resizing pane smoothly reflows River/Masonry |
| `M5-T02` | Implement inline manual tag editing (add/remove tags with autocomplete, batch tag/untag multi-selection, rating edit, sidecar sync) writing `source = 'manual'` | `M1-T04`, `M5-T01` | `M5-T01` | Manual edits persist immediately, survive model retagging, and update tag counts |
| `M5-T03` | Implement owned popup HWND video host (`MFPlay` first, optional D3D11/rustdecoder path) synced to the GPUI preview rect with play/pause, scrub bar, volume, mute, loop, and DPI/resize/modal z-order handling | `rustyfiles/crates/rf-app/src/preview_host.rs`, `rf-win` | `M5-T01` | Plays H.264/HEVC/VP9/AV1 MP4/WebM/MKV in preview pane; hides cleanly behind modals/context menus |
| `M5-T04` | Implement in-app DirectLook-style Lightbox (Space/Enter/double-click): full-window zoom/pan, fit-to-screen, 1:1 toggle, next/prev keyboard navigation, video overlay support, collapsible info/tag drawer, and animated GIF/WebP playback | `Seiri.App` Lightbox | `M5-T01`, `M5-T03` | Instant open/close with Space/Esc; smooth pan/zoom on 8K images |
| `M5-T05` | **Release artifacts for updates:** extend `.github/workflows/release.yml` to package `seiri.exe` + `seiri-update-helper.exe` (+ later worker/DLLs) into `Seiri-Windows-v<ver>-x86_64-portable.zip`, generate `SHA256SUMS.txt`, upload both to the GitHub Release, mark pre-release when the version contains `-`, and fail if `seiri-update-helper.exe` is missing | `.github/workflows/release.yml` | `M0-T02` | A dry-run tag (or `workflow_dispatch` build) produces the zip and `SHA256SUMS.txt`; `sha256sum -c SHA256SUMS.txt` passes |
| `M5-T06` | **`crates/seiri-updater` (pure Rust):** GitHub Releases client (list endpoint), SemVer comparison vs `CARGO_PKG_VERSION`, Pre-release/Stable channel filtering, asset selection (portable zip + `SHA256SUMS.txt`), download with progress, SHA-256 verification, zip extraction to staging, and `UpdateBackend` trait; update settings fields in `seiri-core` `Settings` | ADR-007, §1.4 | `M1-T01` | Unit tests on Linux with fixture release JSON + local HTTP server: newer/older/equal versions, alpha→beta ordering, channel filtering, checksum mismatch rejected, corrupt zip rejected |
| `M5-T07` | **Updater helper + in-app UI:** `crates/seiri-update-helper` (`seiri-update-helper.exe`: wait for PID, backup/swap/rollback, relaunch, log to `%LOCALAPPDATA%\Seiri\logs`); Settings → Updates (current version, channel toggle, check on startup toggle, Check now, Update / Restart to apply, skip version, release notes link) and shell update banner; graceful shutdown before launching helper | ADR-007, §1.4 | `M5-T05`, `M5-T06`, `M3-T05` | **End-to-end on Windows 10/11:** install portable `v0.1.0-alpha.5` (or a pre-release test build), publish a newer test release, and confirm Seiri detects it, verifies SHA-256, swaps files, relaunches on the new version with library/settings intact. Must pass **before** tagging the first testable release `v0.1.0-alpha.5` |

### Milestone M6: Local AI Tagging Worker (ONNX + DirectML) & Tag UI (`0.2.0-beta.0`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M6-T01` | Create `crates/seiri-tagger` with Legacy's full `ModelCatalog` (WD EVA02-Large v3, WD SwinV2 v3, PixAI v0.9, PixAI v1.0, CLIP ViT-B/32, custom ONNX models), HuggingFace resumable downloader with progress + SHA verification, and Danbooru `tag-aliases.json` / implications sync | `Seiri.Core/Tagging/ModelCatalog.cs` | `M1-T04` | Downloads and validates model + CSV/JSON label files cleanly; custom model registration works |
| `M6-T02` | Create isolated `crates/seiri-tagger-worker` binary using `ort` (ONNX Runtime) + DirectML EP with CPU fallback, port `OnnxDmlSanitizer` (`Reshape` `allowzero` strip), and implement model-specific image preprocessors (`WdV3`, `PixaiV09`, `PixaiV10`, `Clip224`) | `Seiri.Core/Tagging/OnnxDmlSanitizer.cs`, `Seiri.Onnx`, `Seiri.TaggerWorker` | `M6-T01` | Produces matching top tags & CLIP vectors vs Legacy on reference test images; survives GPU fallback to CPU |
| `M6-T03` | Implement worker IPC supervisor (JSON-lines over stdio), batch queue manager (pause/resume/cancel/priority), multi-model **Union-Max** tag merge, per-category thresholds, video keyframe sampling, and automatic crash recovery | `Seiri.Tagging` | `M6-T02`, `M1-T04` | Retagging a 500-item batch preserves all `source='manual'` tags, writes `source='model'`, and recovers cleanly if worker is killed |
| `M6-T04` | Build Tagging Queue & Model Manager UI in `seiri-app` (model download/enable/threshold sliders, "Tag Untagged" / "Tag Selection" / "Compute CLIP Embeddings" actions, live throughput & error log) | `Seiri.App` Tagging view | `M6-T03`, `M3-T03` | End-to-end tagging from UI updates gallery badges and search immediately |
| `M6-T05` | Wire "Find Similar" using CLIP ViT-B/32 embeddings from Preview Pane / context menu into gallery view | `M1-T05`, `M6-T03` | `M6-T04`, `M4-T04` | Returns visually similar images ranked by cosine similarity in <100 ms |

### Milestone M7: `seiri-bridge` Android Companion Protocol Parity (`0.2.0-beta.1`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M7-T01` | Create `crates/seiri-bridge`: `JobStore` SQLite schema (`bridge_meta`, `devices`, `jobs`, `job_items`, `results`, `backup_index`), ECDSA self-signed TLS cert generator + fingerprint, and mDNS service advertiser | `Seiri.Bridge/JobStore.cs`, `BridgeHost.cs` | `M1-T01` | mDNS advertises correctly on LAN; cert persists across restarts |
| `M7-T02` | Implement full `seiri-bridge-contract/1.0` HTTPS REST API via `axum` + `rustls` (`/v1/info`, `/v1/pair`, `/v1/devices/me`, `/v1/jobs`, proxy/original upload, results, ack, cancel, delete) + wire to `seiri-tagger` queue & backup folder | `Seiri.Bridge/{BridgeHost.cs,BridgeApiDtos.cs}`, `Seiri.Bridge.Tests` | `M7-T01`, `M6-T03` | Ported contract tests pass 100%; tested end-to-end with Seiri Android companion |
| `M7-T03` | Add Bridge pairing UI (6-digit code / QR, paired devices list, revoke, live job progress) in Settings & status bar | `Seiri.App` Bridge settings | `M7-T02`, `M3-T05` | Android app pairs, uploads proxy/original, receives tags, and acks cleanly |

### Milestone M8: Packaging, Legacy Migration, Polish & v1.0 Release (`1.0.0`)
| Task ID | Deliverable | Reference | Deps | Verification / Acceptance Criteria |
| --- | --- | --- | --- | --- |
| `M8-T01` | *(Intentionally skipped — clean start)* End-to-end Legacy v5 library migration wizard replaced by Core Gallery Functional Audit & Bugfixes (`seiri-db` v5→v6 migrator remains intact if needed) | `M1-T04` | `M4-T05`, `M6-T04` | All core sorting, grouping, tag search/filter, selection, preview, and lightbox controls verified end-to-end with regression tests |
| `M8-T02` | Performance & memory audit on 50k–100k item library (startup time, scroll FPS, VRAM ceiling, thumbnail disk budget, tagger throughput) | `ISSUES.md` risks | `M5-T04`, `M6-T04` | All targets met and documented in `STATUS.md` |
| `M8-T03` | Windows packaging hardening: portable `.zip` (with `seiri.exe` + `seiri-update-helper.exe` + `seiri-tagger-worker.exe` + DirectML/ORT DLLs + `THIRD-PARTY-NOTICES.md`), app icon/manifest, optional installer, and verify the in-app updater (shipped since `v0.1.0-alpha.5`, ADR-007) still upgrades cleanly; evaluate Velopack only if a full installer is wanted | `.github/workflows/release.yml` | `M8-T01` | Tagged release `v0.2.0-beta.1` / `v1.0.0` produces working signed/portable Windows artifact via GitHub Releases |
| `M8-T04` | Final UX polish, keyboard shortcut cheat sheet, accessibility pass, and `v1.0.0` release notes | `CHANGELOG.md` | `M8-T02`, `M8-T03` | All `M0`–`M8` tasks complete, zero open high-severity issues |

### Milestone M9 (Deferred — Post-v1.0): Natural-Language-to-Danbooru-Tags Search (`1.1.0+`)
*Do not begin `M9` until `M0`–`M8` are complete and the user greenlights it.*
- **`M9-T01`:** Build Danbooru wiki + tag-graph dataset pipeline and fine-tune/evaluate a lightweight uncensored NL-to-Danbooru-tags model (emitting structured `MediaQuery` expressions with `OR` groups and category-aware tags).
- **`M9-T02`:** Integrate local inference backend (e.g. `llama.cpp` / ONNX / local worker) into `seiri-nl-search` crate behind a clean `NaturalLanguageTranslator` trait outputting `seiri_core::QueryExpr`.
- **`M9-T03`:** Add NL Search toggle in the search bar that shows the resolved Danbooru tags as editable chips so the user can refine the model's translation before or after filtering.

---

## 6. Versioning, Branching & Release Strategy

- **SemVer Progression:**
  - `0.1.0-alpha.0` → `0.1.0-alpha.5`: Core milestones `M0` through `M5` (gallery, UI, preview, video).
  - `0.2.0-beta.0` → `0.2.0-beta.1`: Feature parity milestones `M6`–`M7` (AI tagging + Android Bridge).
  - `1.0.0`: Production release (`M8`) with Legacy migration, packaging, and 100k+ audit complete.
  - `1.1.0+`: Natural-language search (`M9`).
  - **First testable Windows release: `v0.1.0-alpha.5`** (§1.3), which must already include the in-app auto-updater.
- **Single Source of Truth:** Root `Cargo.toml` `[workspace.package].version`. Bump exclusively via `./scripts/bump-version.sh <ver>` or `.\scripts\bump-version.ps1 <ver>`.
- **Releases:** Pushing a tag `vX.Y.Z` triggers `.github/workflows/release.yml`, which verifies the tag matches `Cargo.toml`, builds on `windows-latest`, packages the portable release zip **plus `SHA256SUMS.txt`**, and publishes a GitHub Release (pre-release when the version contains `-`). Every release from `v0.1.0-alpha.5` onward must ship `SHA256SUMS.txt` and `seiri-update-helper.exe` so in-app updates keep working.
- **In-app updates:** see §1.4 and ADR-007. Never publish a release without `SHA256SUMS.txt`.
