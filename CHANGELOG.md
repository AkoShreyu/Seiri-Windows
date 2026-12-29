# Changelog

All notable changes to Seiri for Windows will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0-beta.4] - 2026-12-29
### Fixed
- **Video playback (`seiri-app`):** AV1 and other files MFPlay can open but not play (`E_NOTIMPL` / `0x80004001` on Play) now fall back once to a temporary H.264/AAC copy made with Seiri's FFmpeg. That copy plays in the same clipped Inspector and lightbox host. The original file is never modified and stays the item shown in the controls. A missing converter, a failed conversion, or any other playback error is still reported.
- **Inspector video controls (`seiri-app`):** Replaced the wide Play, Mute, and Loop pills with 24px icon buttons so the time display fits the narrowest Inspector, including hour-long durations. The row wraps only when the timestamp does not fit.
- **Gallery tab switch (`seiri-app`):** Cached each tab's loaded media and ignored stale queries, so opening or returning to a tab no longer flashes the empty-filter state or zero Inspector counts. Tabs with the same query share one snapshot, and a background refresh does not rebuild the grid when that gallery is already on screen. A genuinely empty library still shows that empty state after loading finishes.
- **Reveal in Explorer (`seiri-media`):** When RustyFiles is the default folder handler, reveal launches it directly with the file selected and does not start Windows Explorer. Other file managers open the containing folder through the shell. Stock Explorer still selects the file. `explorer.exe` exit code 1 is not reported as a failure.

## [0.3.0-beta.3] - 2026-12-28

### Fixed
- **Animated GIF / WebP Playback (`seiri-app`):** Added item-keyed GPUI element IDs (`("preview-anim", item_id)` in [preview_pane.rs](crates/seiri-app/src/preview_pane.rs) and `("lb-anim", item_id)` in [lightbox.rs](crates/seiri-app/src/lightbox.rs)) so GPUI persists multi-frame `RenderImage` animation state smoothly across frames and restarts cleanly when switching items.
- **Glitch-Free Video Overlay Clipping & Ownership (`seiri-app`):**
  - Intersected Inspector/Lightbox video slot bounds with `window.content_mask().bounds` during paint (`video_host::clipped_screen_rects`), applying Win32 `SetWindowRgn` clip rects on partial scroll without squashing aspect ratios and calling `video_host::hide_immediate()` whenever scrolled out of view or minimized.
  - Suppressed the underlying Inspector video canvas whenever Lightbox or an overlay modal/menu is active, cached applied HWND bounds/regions on `seiri-video-sta` to skip redundant `SetWindowPos`/`InvalidateRect`/`UpdateVideo` calls, and filtered `ensure_video_poll` UI notifications to actual playback state/time changes.

### Changed
- **Cohesive Redesign of All 6 Settings Sections (`seiri-core`, `seiri-db`, `seiri-media`, `seiri-app`):**
  - **Library & Cache:** Added `LibraryDb::folder_stats_all` and `folders.last_rescanned_at` tracking (`rescan_roots` / `scan_one`). Rendered watched folders as compact cards with icon-only **Info** (expanding image/video/tagged/disk size/local last-rescan stats), **Rescan**, and **Remove** buttons beside a dashed-outline **Add Folder** card, plus 4 selectable thumbnail cache tier cards (`256 MB`–`2048 MB`) and an icon button opening `thumbs/`.
  - **Quick Actions:** Added `GallerySettings::when_inspector_open` (`InspectorActionBarMode`: Show both / Hide floating bar / Hide inspector bar), wired into `shell.rs` and `preview_pane.rs`, alongside faithful interactive Inspector & Floating bar live previews showing the `⋯` overflow menu visibly open, reorderable/unpinnable pinned chips, and clickable `+` cards for remaining actions.
  - **Tagging & Models:** Flipped `write_sidecar` default to `true`, synced `<stem>.txt` sidecars after manual Inspector tag/rating edits when enabled, made every category collapsible with counts, removed all license text, converted model & runtime cards to uniform specs cards (`Size`, `VRAM`, `Recommended: GPU / CPU`) with icon-only Download/Cancel/Delete/Source-link buttons, and added missing-runtime chip notices when downloading Captioners or Whisper before installing `llama.cpp` / `whisper.cpp`.
  - **Companion Bridge:** Rendered paired devices as compact status cards beside a dashed-outline **Pair New Device** card and a collapsible **Bridge Jobs** history list with local date/time (`format_utc_as_local`) and status badges.
  - **Updates & About:** Refined Updates card controls and redesigned About with a hero header, version pill, build/architecture, GPU/tagger backend, library summary, quick-open data folder button, and GitHub link (no license text).
  - **Appearance:** Replaced the separate Theme/Material grids with a unified **Theme Workspace** featuring a large faithful live UI preview, compact Dark/Light theme swatches with non-destructive preview + **Apply Theme**, inline **Window Backdrop** & **Accent Color**, and **Gallery Appearance** conditional row expansion with visual corner-dot cards (`SelectionIndicatorStyle::Off` added).
- **Tagging Dashboard Redesign & Dismissible Failures (`seiri-db`, `seiri-app`):**
  - Added `media.tag_ignored` (indexed via `ix_media_folder_missing_ignored_tags`) plus `LibraryDb::dismiss_tag_failure`, `dismiss_all_tag_failures`, `undismiss_tag_item`, `rating_distribution`, and `list_tagging_items_filtered` (`All`, `Queued`, `Tagged`, `Failed`, `Ignored`, plus folder and filename/path search filters).
  - Updated `untagged_media_ids` and `collect_untagged_work_items` to exclude `tag_ignored != 0` items so dismissed unreadable/corrupted files stay out of "Tag untagged" until explicitly retried or restored.
  - Redesigned the **Tagging** tab around a centered side-by-side **Current Job** and **Per-Folder Coverage** summary grid, **Needs Attention** icon actions (**Open**, **Reveal in Explorer**, **Retry**, **Dismiss**, plus header **Retry all** / **Dismiss all**), a compact collapsible **Phone Bridge Menu** header/drawer, **Tag Stats** with a segmented **Rating Distribution** bar and proportional horizontal bar charts for **Top Tags** and **Top Characters**, and an intuitive **Queue & Status** list with thumbnails, model chips, segmented filters, folder dropdown, search input, and per-row actions.
- **Organize Tab Redesign (`seiri-app`):**
  - Replaced rounded sub-tab pills with a desktop underline tab bar (`Exact Duplicates`, `Near-Duplicates`, `Similar`, `Cleanup`, `Smart Albums`).
  - Upgraded **Exact Duplicates** with an `Auto-select best` reset action and responsive 2-column split candidate cards (`Open` + `Keep`/`Recycle` with paired `.txt` and `.seiri.json` Recycle Bin safety), **Near-Duplicates** & **Similar** with responsive 2-column group cards (`Filter similar in Gallery` jump button on CLIP groups), **Cleanup** with a 6-card summary grid displaying per-category counts and reclaimable sizes, and **Smart Albums** with a visual card grid alongside a matching dashed-outline **New Smart Album** card.

## [0.3.0-beta.2] - 2026-12-28

### Added
- **Gallery Appearance Settings, Tile Overlays & Settings Appearance Revamp (`seiri-core`, `seiri-ui`, `seiri-app`):**
  - Added backwards-compatible (`#[serde(default)]`) gallery appearance preferences in `GallerySettings`: `tile_corner_radius` (`None`/`Small`/`Medium`/`Large`), `selection_style` (`Tick`/`Outline`/`Both`), `selection_corner`, `show_favorite_heart` + `favorite_corner`, `show_tag_count` + `tag_count_corner`, and `gallery_topbar_accent`.
  - Added `IconName::HeartFilled` (`icons/heart-filled.svg`) and shared `collect_corner_overlays` / `append_tile_corner_overlays` helpers so gallery tiles clip cleanly to `tile_corner_radius`, render interactive selection tick circles and accent outlines, display `#EF4444` red heart badges on favorites and dark translucent tag-count pills (`tag_count > 0`) stacked cleanly beside video durations without overlapping, and tint the gallery top bar via `gallery_topbar_accent`.
  - Reorganized **Settings → Appearance** into three ordered sections: **Themes** (separated into **Dark** and **Light** subsections plus **Follow System**, rendered as miniature UI preview cards using each theme's resolved `Palette` surfaces), **Window Material** (material pills + inline Accent Color controls), and **Gallery Appearance** (live miniature gallery preview sharing the real tile/overlay rendering logic alongside instant-update controls).
  - Updated all progress bar tracks and inner fills across `shell.rs`, `settings_view.rs`, `tagging_view.rs`, and `organize_view.rs` (matching `preview_pane.rs`) to use pill-rounded ends (`.rounded_full()` + `.overflow_hidden()`).
- **Strict Media-Type Routing, Experimental Captioners & Transcription, `.seiri.json` Sidecars, and Grouped Models UI (`seiri-core`, `seiri-db`, `seiri-media`, `seiri-tagger`, `seiri-tagger-worker`, `seiri-app`):**
  - Added `ModelRole`, `MediaTargets`, and `TagMediaKind` (`Image`, `Gif`, `Video`) across the model catalog, `TagWorkItem`, and worker IPC protocol so image-only models (`WD14`, `PixAI`, `ToriiGate-0.5`, `JoyCaption Beta One`) run strictly on images/GIFs, video-capable taggers/captioners (`JoyTag`, `NudeNet v3`, `Qwen3-VL-8B Abliterated`) route independently via `enabled_video_model_ids`, `Whisper` transcribes video audio (skipping silent videos cleanly without errors), and unsupported items skip without false failures.
  - Added portable atomic `<stem>.seiri.json` metadata sidecars (v1 schema storing per-model `captions` and `transcripts` while preserving other models' entries alongside `<stem>.txt` Danbooru tags) and SQLite schema **v7** (`media_captions` cache + `seiri_mtime` incremental & rebuild sync during folder scans), keeping tag search (`search.rs`) strictly tag-only and pairing `.seiri.json` in `collect_media_and_sidecar_paths` so every Recycle Bin removal moves `.seiri.json` alongside the media file and `.txt` sidecar.
  - Added 1-click installers and runners for **`llama.cpp`** (`%LOCALAPPDATA%\Seiri\bin\llama\` CUDA 12.4 or Vulkan fallback) and **`whisper.cpp`** (`%LOCALAPPDATA%\Seiri\bin\whisper\` CUDA 12.4 or CPU fallback using `ffmpeg` 16 kHz mono WAV extraction), plus 4 optional catalog models (off by default): **ToriiGate-0.5**, **Qwen3-VL-8B Abliterated**, **JoyCaption Beta One**, and **Whisper `large-v3-turbo` (`Q5_0`)**.
  - Reorganized **Settings → Tagging & Models** into scannable **Image Taggers**, **Video Taggers**, **Captioning (Experimental)**, **Audio Transcription**, **Similarity**, **Runtimes**, **Options**, and collapsible **Advanced** cards, and added inline-editable **Captions** and **Transcript** cards (`+ Add`, `Run Captioner` / `Transcribe`, Copy / Edit / Delete, `Ctrl+Enter` save) in the right Inspector pane feeding into the unified bottom activity bar.
- **Live Indexing Progress & Unified Bottom Activity Bar (`seiri-media`, `seiri-app`):**
  - Added `ScanPhase` / `ScanProgress` (`Discovering`, `Indexing`, `Finalizing`) callbacks to `walk_under_with_progress` and `scan_roots_with_progress`, throttled cleanly (~10 Hz) through `rescan_roots_with_progress` and `trigger_rescan`.
  - Replaced the conditional status bar with a unified bottom bar shown across all views (`All Media`, `Favorites`, `Tags`, `Tagging`, `Organize`, `Settings`), displaying item/selection counts on the left and active background jobs (folder indexing, tagging/CLIP embeddings, model downloads, CUDA Runtime & `ffmpeg` installs, Organize scans) with a 3 px progress bar and `+N` multi-job indicator (or dismissible transient notices) on the right.
- **Expandable Sidebar Folder Trees (`seiri-db`, `seiri-app`):**
  - Added `ix_media_folder_missing_rel` covering index, `LibraryDb::folder_directory_tree` (stripping `allocate_rel` collision prefixes cleanly with recursive counts), and `LibraryDb::media_ids_in_subtree` (escaped `LIKE` wildcard matching).
  - Added expandable/collapsible child directories inside the sidebar `FOLDERS` section and `NavSection::Subfolder` gallery filtering with per-folder cached trees rebuilt after scans.

### Fixed
- **Settings Folders Reconciliation & Counts (`seiri-app`):** Reconciled `settings.library.roots` with `db.list_folders()` using `strip_verbatim_str`-normalized paths so **Settings → Library & Cache** displays all watched folders with accurate item counts instead of `0 items` and backfills missing DB roots into settings for `Rescan All`.
- **Collapsed Sidebar Titlebar Alignment (`seiri-app`):** Adjusted collapsed titlebar tabs left padding (`16px`) so the active tab pill left edge aligns vertically (`60px`) with the collapsed main content pane.

## [0.3.0-beta.1] - 2026-12-28

### Fixed
- **AV1 / Fragmented-MP4 Video Support, Thumbnails & Async Codec Error Reporting (`seiri-media`, `seiri-tagger`, `seiri-app`):**
  - Updated `decode_thumbnail_checked` video fallback chain (`Shell` → `ffmpeg` single-frame extract → Media Foundation → synthetic poster) and tagged fallback posters (`is_placeholder = true`) so synthetic slate-blue posters are never written to `ThumbDisk` or `media.thumb_rel`, while auto-invalidating previously cached legacy solid-slate posters on load (`is_legacy_poster`).
  - Added `Clear Cache` (`ThumbDisk::clear` + GPU LRU flush) in **Settings → Library & Cache**.
  - Updated MP4 container probing (`seiri-media::container`) to parse `mvex/mehd`, `sidx`, and `mdhd` durations when `mvhd.duration == 0`, with `ffmpeg` and Media Foundation `MF_PD_DURATION` fallbacks in `probe_file`, fixing `0:00` durations on fragmented MP4s (and re-probing stale `0:00` video rows during Rescan).
  - Implemented `IMFPMediaPlayerCallback` in `video_host.rs` so async Media Foundation codec errors (`MF_E_TOPO_CODEC_NOT_FOUND` for AV1/HEVC) hide the black HWND and surface an actionable message in the Inspector and Lightbox.
  - Added a 1-click **Install ffmpeg** downloader (`seiri-tagger::ffmpeg_runtime`) in **Settings → Tagging & Models** (resolving `GyanD/codexffmpeg`, verifying SHA-256, extracting `ffmpeg.exe` into `%LOCALAPPDATA%\Seiri\bin\ffmpeg.exe`, and automatically clearing stale video caches).
- **Windows Video Playback & Shell/FFmpeg Verbatim Path Handling (`seiri-app`, `seiri-media`):** Stripped Windows `\\?\` / `\\?\UNC\` verbatim path prefixes via `seiri_core::strip_verbatim_path` before calling Media Foundation (`MFPCreateMediaPlayer`, `MFCreateSourceReaderFromURL`), Shell (`SHCreateItemFromParsingName`, `SHParseDisplayName`), WIC, and `ffmpeg -i`, resolving `Cannot open video (HRESULT(0x80070035))` errors for files under canonicalized library roots.

### Added
- **Uncensored Video Tagging — Scene-Change Keyframes, JoyTag & NudeNet v3 (`seiri-core`, `seiri-media`, `seiri-tagger`, `seiri-tagger-worker`, `seiri-app`):**
  - Raised `video_keyframes` range to `1..=16` (default `8`) in `TaggerSettings`, `seiri-tagger`, `seiri-tagger-worker`, and **Settings → Tagging & Models**.
  - Added optional `ffmpeg` scene-change keyframe sampling (`find_ffmpeg_path` checking `%LOCALAPPDATA%\Seiri\bin\ffmpeg.exe` and `PATH`, `select='gt(scene,0.25)'` with evenly spaced frame supplementation on static/short clips), falling back seamlessly to Windows Media Foundation (`extract_video_keyframes_mf`), with a live extraction-mode indicator in **Settings → Tagging & Models**.
  - Added multi-frame video consensus (`merge_video_frame_results`: requires `>= 2` frame appearances when `frames >= 4` to filter 1-frame motion-blur noise) and most-explicit rating escalation across frames and combined models (`Explicit > Questionable > Sensitive > General`), plus full `.txt` sidecar output (`clip.mp4` → `clip.txt`).
  - Added **JoyTag** (`fancyfeast/joytag`, Apache-2.0, `PreprocessKind::JoyTag448`, verified SHA-256, `top_tags.txt` parser, sigmoid logit activation) to the built-in catalog for real photos, video clips, and NSFW Danbooru tagging.
  - Added **NudeNet v3 (`320n` & `640m`)** (`zhangsongbo365/nudenet_onnx`, verified SHA-256, YOLOv8 `[1, 22, N]`/`[1, N, 22]` decoder with NMS and 18-class rating mapping) to the built-in catalog so real-life photos and videos upgrade reliably to `Explicit` / `Questionable` / `Sensitive` ratings alongside JoyTag or other taggers.
- **CUDA GPU Acceleration for Tagging (`seiri-core`, `seiri-tagger-worker`, `seiri-tagger`, `seiri-app`, `seiri-bridge`, `release.yml`):**
  - Added `ExecutionProvider::Cuda` (maintaining backwards compatibility for `"auto"`, `"cuda"`, `"directml"`, `"direct-ml"`, and `"cpu"` in `settings.toml`).
  - Enabled `ort` `"cuda"` alongside `"directml"` in `seiri-tagger-worker` on Windows with `ArenaExtendStrategy::SameAsRequested`, a 4 GiB memory cap for 8 GB GPUs, heuristic cuDNN convolution search, and automatic **CUDA → DirectML → CPU** load-time and runtime inference fallback plus `%LOCALAPPDATA%\Seiri\cuda` DLL search path registration.
  - Replaced `is_directml` with `ActiveProvider` (`CUDA` / `DirectML` / `CPU`) and diagnostic notes on `ReadyModelInfo` so the UI displays the actual active provider (`Active: CUDA` / `DirectML` / `CPU`) and clear CUDA runtime DLL hints when falling back.
  - Exposed **Hardware Acceleration** (`Auto`, `CUDA`, `DirectML`, `CPU`) with the live active provider badge and a **1-Click CUDA Runtime Installer** (`crates/seiri-tagger/src/cuda_runtime.rs`: resolves official NVIDIA CUDA 13 & cuDNN 9 `win_amd64` PyPI wheels, verifies SHA-256 digests, extracts DLLs flat into `%LOCALAPPDATA%\Seiri\cuda\`, tracks progress/cancel, and supports clean removal) directly in **Settings → Tagging & Models**; verified CUDA/shared provider DLL packaging in `.github/workflows/release.yml`.
- **Organize Tab — Similar Images, Cleanup Finders & Smart Albums (`seiri-app`, `seiri-db`, `seiri-media`):**
  - **Similar Images (`Organize → Similar`):** Indexed visual similarity clustering powered by CLIP (`embeddings`) using a parallel 32-dim Cauchy-Schwarz exact cosine clustering pass (`seiri-db::similarity`), coverage status (`x of y images indexed`), inline **Download CLIP** / **Open Tagging & Models** prompt when CLIP is not yet installed, **Compute CLIP Embeddings** trigger + live progress when unindexed items remain, adjustable **Similarity threshold** (`0.82`–`0.98`, default `0.90`, *Strict / Balanced / Broad*), and shared **Best-Pick** / **Side-by-Side Review** / **Ignore** / paired-sidecar **Recycle Bin** flow.
  - **Cleanup Finders (`Organize → Cleanup`):** Background cleanup scanner (`seiri-media::cleanup`, `seiri-app::library::run_cleanup_scan`) with category filter pills & reclaimable sizes for **Tiny / Low-Res** (adjustable edge preset), **Huge Files** (sorted largest first, adjustable MB preset), **Corrupt / Unreadable** (0-byte & verified decode failures), **Screenshots** (clearly labeled smart suggestion), **Orphaned `.txt` sidecars**, and **Empty Folders** (safely recycled via `recycle_empty_directories` / `DeleteMode::Recycle`), with multi-select, **Reveal**, **Open**, and paired-sidecar confirmation modal.
  - **Smart Albums (`Organize → Smart Albums` + Sidebar):** Added `smart_albums` SQLite table/migration and CRUD/live-summary helpers (`seiri-db::smart_albums`), an inline **Create Smart Album** builder with strict Danbooru tag autocomplete (`+ Include`, `~ Any of`, `- Exclude`) + rating/media-type/favorites filters and live matching count, **Saved Smart Albums** cards (preview thumbnail, live count, open in Gallery, inline Rename, Delete), **Suggested Albums** from top Characters/Artists with 1-click Save, and a collapsible **SMART ALBUMS** sidebar section rendered below `FOLDERS` whenever at least one Smart Album is saved.
- **Organize Tab — Exact & Near-Duplicates (`seiri-app`, `seiri-db`, `seiri-media`):**
  - Added the `Organize` sidebar section (`NavSection::Organize`) with segmented sub-tabs (**Exact Duplicates**, **Near-Duplicates**, plus extensible placeholders for **Similar**, **Cleanup**, and **Smart Albums**).
  - **Exact Duplicates:** Groups non-missing items by `media.content_hash` (BLAKE3), shows total duplicate groups, extra files, and reclaimable space, assigns a deterministic **Keep (Best)** badge (resolution → file size / lossless PNG & WebP tie-break → tag count & manual tags → shortest path), supports per-item Keep/Recycle toggles, per-group **Recycle duplicates**, and a top-level **Recycle all non-best duplicates** confirmation modal.
  - **Perceptual Hashing & Near-Duplicates:** Added `perceptual_hash INTEGER` migration + `ix_media_phash` index and `ignored_duplicate_pairs` table in `seiri-db`, 64-bit 9×8 grayscale dHash computation (`seiri-media::phash`, using cached thumbnails, Windows WIC, or `image` decode fallback) with a cancellable background scan + live progress bar, Multi-Index Hashing + Union-Find clustering with an adjustable Hamming-distance threshold slider (`2..=12`, default `6`, excluding exact duplicates and ignored pairs), and a **Side-by-Side Review** screen with high-res comparison, metadata strip, **Keep**, **Move to Recycle Bin**, **Keep Best & Recycle Rest**, **Not duplicates**, and **Prev / Next** navigation.
  - **Safe Sidecar Recycling (`seiri-media`):** Added `collect_media_and_sidecar_paths` and `recycle_media_with_sidecars` so every Organize deletion strictly uses `DeleteMode::Recycle` (Windows Recycle Bin) and automatically moves each item's matching `.txt` sidecar alongside it.
- **Tagging Dashboard (`seiri-app`, `seiri-db`):** Replaced the `Tagging Queue` view with a full `Tagging` Dashboard (`NavSection::Tagging`) featuring **Coverage** (overall and per-folder progress bars with one-click **Tag untagged**), **Current job** (live progress, **ETA**, speed in `items/s`, Pause/Resume/Cancel, or idle quick actions), **Needs attention** (SQLite-persisted `tag_failures` with reason, timestamp, per-item **Retry**, **Retry all**, and automatic clear-on-success), **Older model** detection (prompting to re-tag items whose `source = 'model'` tags came from a different model than `enabled_model_ids`), **Phone Bridge** live status/jobs card, **Tag stats** (**Top Tags** & **Top Characters** category chips that open directly in the Gallery), and a unified filterable **Queue & status** list (`All items`, `Untagged`, `Needs attention`, `Older model`).
- **Tagging Dashboard SQL Queries (`seiri-db`):** Added `tag_failures` schema/migration, covering indexes, and fast queries (`folder_coverage`, `list_tag_failures`, `count_tag_failures`, `count_older_model_media`, `list_older_model_media`, `older_model_media_ids`, `untagged_media_ids`, `top_tags_by_category`, `list_tagging_items`) with unit tests.

### Changed
- **Simplified Settings (`seiri-app`):** Moved model catalog management (download, delete, enable/disable switches), everyday tagging options (**Replace AI tags on retag**, **Save `.txt` tag files next to images**, **Video keyframes** slider, and compact **Confidence thresholds**), and a collapsible **Advanced** section (inference device, **Register Custom ONNX Model**, **Danbooru Tag Graph Sync**, and **Compute CLIP embeddings**) into **Settings → Tagging & Models**, and simplified **Settings → Library & Cache**'s Thumbnail Cache into a Disk + Memory summary with **GPU texture budget** tucked under **Advanced**.

## [0.2.0-beta.6] - 2026-12-27

### Changed
- **Tags Tab Query Staging (`seiri-app`):** Clicking `+`, `~`, or `−` on tags in the Tags tab now stages active query chips directly in the Tags header (`Clear all` + **View in Gallery** button) without immediately leaving the tab, while clicking the tag name still opens the gallery search directly.
- **Inspector Rating Placement & Compact Labels (`seiri-app`):** Moved the **Rating** selector inside the Inspector and Lightbox **Tags** card above the tag chips, showing the full name for the selected rating and single-letter chips (`G` / `S` / `Q` / `E` + `None`) with full-name tooltips for unselected options.
- **Double-Click Opens External Viewer (`seiri-app`):** Changed gallery tile double-click to launch Windows Photos (`QuickAction::Open`) with Prev/Next folder navigation, keeping the in-app Lightbox on quick action, context menu, and `Space` / `Enter`.
- **Titlebar Alignment (`seiri-app`):** Centered the sidebar toggle, tab pills, and `+` new-tab button on the same vertical centerline.

### Fixed
- **Tagger Retag Blocked by Undownloaded Defaults (`seiri-tagger`, `seiri-app`):** Added `resolve_installed_taggers` so tagging jobs run against installed enabled models instead of aborting when another enabled default (such as `wd-swinv2-tagger-v3`) is not downloaded, falling back to any installed tagger on disk, pruning stale undownloaded IDs on job launch or model download, and showing a visible toast notice when no tagger models exist.
- **Overflow `⋯` Menu Overlap (`seiri-app`):** Anchored Inspector `⋯` overflow menus cleanly below the button row and bottom floating selection bar `⋯` menus cleanly above the bar using live painted bounds and estimated menu height.

## [0.2.0-beta.5] - 2026-12-27

### Added
- **Animated media filter (`seiri-core`, `seiri-db`, `seiri-app`):** Added `QueryExpr::Animated` (`type:animated` / `is:animated`) matching animated GIF and WebP images.
- **Display path helper (`seiri-core`):** Added `strip_verbatim_str`, `strip_verbatim_path`, and `display_path` to remove Windows `\\?\` prefixes (normalizing `\\?\UNC\` to `\\`) across UI labels, tooltips, and shell invocations.
- **Customizable Quick Actions (`seiri-core`, `seiri-app`):** Added `QuickAction` configuration (`inspector_actions`, `selection_bar_actions` in `settings.toml`) with visibility toggles, ordering controls, "Reset to defaults" in Settings, and automatic `⋯` overflow menus on both the Inspector action row and the bottom floating selection bar.

### Changed
- **True Windows DWM Backdrops (`seiri-ui`, `seiri-app`):** Synced `DWMWA_USE_IMMERSIVE_DARK_MODE` on the main HWND whenever theme polarity changes, ensured live `set_background_appearance(...)` switching (`Mica`, `Mica Alt`, `Acrylic`, `Solid`), made the window root, titlebar, sidebar, and command bar translucent/transparent under material backdrops (keeping `Solid` opaque), and framed the gallery + command bar + status bar inside a clean rounded inset surface.
- **Clean Inset Bottom Status Bar (`seiri-app`):** Moved the bottom status bar inside the rounded gallery surface showing only comma-formatted item/selection counts (`14,768 items`, `3 of 14,768 selected`) and a subtle scanning indicator while scanning, removing redundant layout, size, theme/backdrop, version, watch-count, and duplicate Bridge status text.
- **Command Toolbar Polish (`seiri-app`):** Increased command bar height to `50px`, widened the search input to ~50% width, removed Favorites and Keyboard Shortcuts toolbar buttons, and replaced the right-side controls with icon-only **Sort** (Sort by + Direction + Group by), **Filter** (Grid/River/Masonry visual layout tiles, Thumbnail Size slider, Tagged status, Rating, File type, plus an active-filter dot indicator), and **Inspector** toggle buttons.
- **Strict Tag-Only Search & Interactive Chips (`seiri-app`):** Restricted gallery search drafts to filtering existing DB tags (with `-` Exclude and `~` Any-of prefixes, highlighted `Up`/`Down`/`Enter` commit, and a "No matching tags" hint when empty), and added an active search chips row underneath the search bar where clicking a chip switches **Include / Exclude (`-`) / Any of (`~`)** and `×` / **Clear all** removes tags immediately.
- **Inspector Sidebar Redesign (`seiri-app`, `seiri-db`):** Added a Gallery/Folder Overview card when idle (view/folder name, total/tagged/untagged/favorite counts, and disk size), a clean Preview → `FORMAT • W×H • SIZE` → icon-only Quick Actions → Rating → Tags hierarchy on single selection with collapsible Details/EXIF, dotless/letterless category-tinted tag chips and an expandable `+ Add tag` control, and a 2–4 thumbnail collage with selection summary and shared common tags (`common_tags_for`) on multi-selection.
- **Compact Floating Selection Bar (`seiri-app`):** Redesigned the bottom floating selection bar to use compact icon-only quick actions driven by settings plus a `⋯` overflow menu.
- **Dense Tags Explorer (`seiri-app`):** Overhauled the Tags tab into a dense, responsive multi-column grid with category-tinted dotless/letterless pills, comma-formatted counts, a `Most used` / `A–Z` sort toggle, and instant `+` (Include), `~` (Any of), and `−` (Exclude) actions that switch directly to the gallery.
- **Sectioned Settings & Fluent Switches (`seiri-app`):** Reorganized Settings into 6 scannable navigation sections (`Appearance`, `Library & Cache`, `Quick Actions`, `Tagging & Models`, `Companion Bridge`, `Updates & About`) with concise labels and Fluent toggle switches (`fluent_switch`) across Settings, Companion Bridge, and Tagging Queue.
- **Tagging Queue & Lightbox Polish (`seiri-app`, `seiri-tagger`):** Simplified built-in model display names and descriptions (`catalog.rs`), made threshold bars clickable to jump alongside `−`/`+` steps, collapsed the Worker Log by default when idle, and updated the Lightbox top bar to compact icon-only controls (`Zoom -`/`+`, `Fit`, `1:1`, `Favorite`, `Copy`, `Open`, `Info drawer`, `Close`) with `FORMAT • W×H • SIZE` metadata in the drawer.

### Fixed
- **Windows Photos Prev/Next Folder Navigation (`seiri-media`, `seiri-app`):** Updated `open_with_default` to strip `\\?\` prefixes and invoke packaged photo/media apps with an Explorer folder-view site (`BackgroundSite` + `IContextMenu::InvokeCommand`) and a `--open-with-folder` WinRT `NeighboringFilesQuery` helper fallback so opening an image in Windows Photos enables Prev/Next navigation across neighboring folder files.
- **Real Image Clipboard Copy (`seiri-media`, `seiri-app`):** Updated Windows clipboard copy (`copy_media_items`) so copying a single image decodes full-resolution BGRA pixels into a bottom-up 32bpp `CF_DIB` bitmap alongside `CF_HDROP` (omitting `CF_UNICODETEXT` path text), while multi-file/video copy puts `CF_HDROP` and **Copy path** explicitly copies clean UTF-16 display paths.

## [0.2.0-beta.4] - 2026-12-27

### Fixed
- **O(1) tag `use_count` delta updates & chunked library scans (`seiri-db`, `seiri-media`):**
  - Replaced `recompute_use_counts`'s `O(N)` per-tag `COUNT(DISTINCT media_id)` scan with `O(1)` per-image `before`/`after` distinct-tag delta updates (`replace_tags_conn`, `batch_add_manual_tag`, `remove_media_tag`, `batch_remove_manual_tag`, `delete_media`) and added a single-pass `recompute_all_use_counts` helper (also invoked by `remove_folder`).
  - Chunked `scan_one` / `apply_walk` into 250-file write transactions, moving file probing and `.txt` sidecar reads outside SQLite write locks (opening zero write transactions on unchanged chunks) and running `reconcile_present` in a final short transaction so `ThumbPool` (`record_thumb`) and UI queries never hit lock starvation and `library.db-wal` stays bounded.

## [0.2.0-beta.2] - 2026-12-27

### Added
- **Keyboard Shortcuts Cheat Sheet, Accessibility & Packaging (`M8-T01`–`M8-T04`):**
  - Added categorized Keyboard Shortcuts modal (`F1`, `?`, `Ctrl+/`, command bar button, and Settings link) covering Navigation & Window, Gallery & Selection, Lightbox (`+`/`=`/`-` zoom keys added), and Search & Manual Tagging.
  - Added additional gallery Sort modes (**Date Modified**, **Resolution**, **Rating**, **Random**) and **File Type** (`Kind`) grouping, persisting active sort key, direction (`↑`/`↓`), and group mode in `settings.toml`.
  - Embedded the official Seiri Windows app icon (`seiri.ico`) and `VS_VERSION_INFO` metadata (`FileVersion`/`ProductVersion` from `CARGO_PKG_VERSION`) into `seiri.exe` alongside `gpui_platform_windows`'s `PerMonitorV2` DPI-aware manifest, and updated `THIRD-PARTY-NOTICES.md` for all bundled components (`rf-gpui`, `ort`, `DirectML`, `SQLite`, `Inal Sans`, `Lucide`).
  - Added a `100k`-item performance & memory audit (`perf_audit`) and full-bundle swap/rollback integration coverage in `seiri-update-helper`.

### Changed
- Replaced `BoundedImageLru`'s per-insert `O(K log K)` sort with a monotonic `BTreeMap` LRU index, accelerating 100k-item scroll eviction by **74×** (`858.61 ms` -> `11.55 ms` in release) while preserving the strict `128 MiB` GPU sprite-atlas cap.
- Improved accessibility across icon-only buttons, dialogs (`Role::Dialog` on Confirm Delete and Keyboard Shortcuts), keyboard focus rings (`focus_visible`), and disabled states; Lightbox info/tags drawer now scrolls cleanly on tag-heavy items.

### Fixed
- **Core Gallery Audit (`M8-T01`):**
  - Fixed date grouping (`Year`/`Month`/`Day`) to fall back to `mtime_utc` when EXIF `taken_at` is absent, order chronological groups newest-first when sorting Descending, and give unrated/undated/unclassified groups explicit headers (`Unrated`, `Undated`, `No Folder`, `No Color`) so headers and collapse work consistently across River, Grid, and Masonry.
  - Fixed `char:`, `series:`, and `fav:`/`favorite:` `MediaQuery` parser parity, `:` quoting in query tag tokens, Tags Explorer `+` click switching directly to the gallery, clicking a tag pill from Lightbox closing Lightbox to reveal filtered results, multi-selection Rating bar state when selected items share or differ in rating, `export_media_sidecar` preserving `media.rating` in `.txt` sidecars, gallery focus restoration across section/tab switches, and modal action guards.

## [0.2.0-beta.1] - 2026-12-27

### Added
- **`seiri-bridge` Android Companion Protocol Parity (`M7-T01`–`M7-T03`):**
  - Added `crates/seiri-bridge` with SQLite `JobStore` (`bridge_meta`, `devices`, `jobs`, `job_items`, `results`, `backup_index`), persistent ECDSA P-256 `CertStore` (Windows DPAPI key protection + SPKI SHA-256 pinning), and `_seiribridge._tcp.local` mDNS LAN advertisement (`BridgeSettings` in `seiri-core`).
  - Implemented the complete `seiri-bridge-contract/1.0` HTTPS REST API (`axum` + `tokio-rustls`: `/v1/info`, `/v1/pair`, `/v1/devices/me`, `/v1/jobs/**`), LAN/Tailscale IP filtering, magic-byte image sniffing, spool quota cleanup, `BackupStore` (`BackupPathSanitizer` + desktop `.txt` sidecar generation), `PairingService` (6-digit code + QR payload/rasterizer), `JobEngine` wired to `seiri-tagger`'s `WorkerSupervisor`, and ported contract integration tests (`tests/contract.rs`).
  - Added the Android Companion Bridge Settings card & live status bar indicator in `seiri-app` (enable toggle, port/Tailscale/backup folder config, 6-digit code + QR display w/ countdown, SPKI fingerprint, paired devices list + revoke/approval controls, live job queue, and graceful shutdown on exit and updater handoff).

### Fixed
- **`.txt` sidecar import on scan & watch (`seiri-media`, `seiri-db`, `seiri-app`):**
  - `scan_roots` and `sync_paths` now parse adjacent Danbooru `.txt` sidecar files with `read_sidecar()`, import non-rating tags (`source = 'sidecar'`, `confidence = 1.0`), update `media.rating` from `rating:` entries, backfill existing libraries where `media_tags` has no `sidecar` rows even when media `mtime` is unchanged, and clear only `source = 'sidecar'` tags when a `.txt` sidecar is removed (preserving `manual` and `model` tags).
  - `LibraryWatcher` / `sync_paths` now handle `.txt` sidecar creation, edits, and deletions alongside existing media files and invalidate Tags Explorer cache on scan/watcher reloads.

## [0.2.0-beta.0] - 2026-12-27

### Added
- **`seiri-tagger` & `seiri-tagger-worker` (`M6-T01`–`M6-T03`):**
  - Added `ModelCatalog` with WD EVA02-Large v3, WD SwinV2 v3, PixAI v0.9, PixAI v1.0, CLIP ViT-B/32, and custom local/HuggingFace ONNX model registration (`TaggerSettings` in `settings.toml`).
  - Added resumable HTTP Range downloader with SHA-256 verification and Danbooru `tag-aliases.json` / implications graph sync into `seiri-db` (`tag_aliases` and `tag_implications`).
  - Added isolated `seiri-tagger-worker.exe` subprocess running `ort` with DirectML EP on Windows (CPU fallback) and `OnnxDmlSanitizer` (`Reshape` `allowzero` attribute removal), model-specific preprocessors (`WdV3`, `PixaiV09`, `PixaiV10`, `Clip224`), and video keyframe sampling (`seiri-media`).
  - Added `WorkerSupervisor` (stdio JSON-lines IPC with automatic crash restart), `TagQueueHandle` batch queue (pause, resume, cancel, priority), Union-Max multi-model tag merging preserving `source = 'manual'` tags, and batch CLIP embedding indexing.
- **Tagging Queue / Model Manager UI & CLIP "Find Similar" (`M6-T04`–`M6-T05`):**
  - Added the Tagging Queue & Model Manager view in `seiri-app` (model download/delete/enable, Danbooru graph sync, per-category threshold sliders, custom ONNX file picker, "Tag Untagged" / "Tag Selection" / "Compute CLIP Embeddings" actions, and live progress/throughput/log panel) with immediate gallery, preview pane, and search refresh.
  - Wired "Find Similar" in both the Preview Pane and gallery context menu to compute missing CLIP ViT-B/32 embeddings via `seiri-tagger-worker` on demand and filter via the removable CLIP similarity chip (`<100 ms` cosine ranking in `seiri-db`).
- **Release Packaging:**
  - Updated `.github/workflows/release.yml` to verify and bundle `seiri-tagger-worker.exe` and dereferenced `DirectML.dll` alongside `seiri.exe` and `seiri-update-helper.exe`.

## [0.1.0-alpha.5] - 2026-12-27

### Added
- Dockable, resizable right Preview Pane (`[gallery].preview_width_px`, EXIF metadata collapsible drawer, high-res preview decode, grouped color-coded Danbooru tags showing `manual`/`sidecar`/`model` source and confidence).
- Inline manual tag & rating editor with live Danbooru prefix autocomplete, multi-selection batch tag add/remove, rating editing, immediate `.txt` sidecar sync, and guaranteed `source = 'manual'` preservation across AI retagging.
- Owned borderless popup HWND video host (`seiri-video-sta` + Media Foundation `MFPlay`) synced tightly to GPUI rects with play/pause, scrub bar, volume, mute, loop, and immediate hiding when menus, modals, or Lightbox overlays open.
- DirectLook-style in-app Lightbox (`Space`/`Enter`/double-click open, `Esc` close, smooth cursor-anchored zoom/pan, fit-to-screen vs 1:1 toggle, next/prev navigation, animated GIF/WebP playback, video overlay, and collapsible inspector drawer).
- Portable release packaging in `.github/workflows/release.yml` bundling `seiri.exe` + `seiri-update-helper.exe` into `Seiri-Windows-v<ver>-x86_64-portable.zip` and generating/verifying `SHA256SUMS.txt`.
- Cross-platform `seiri-updater` crate querying GitHub Releases list endpoint with `User-Agent`, SemVer comparison against `CARGO_PKG_VERSION`, Pre-release vs Stable channel filtering, SHA-256 verification (aborting & deleting mismatched downloads), and zip-slip-safe staging.
- Out-of-process `seiri-update-helper.exe` (PID wait, read-only install detection, `*.old` backup swap with rollback, `%LOCALAPPDATA%\Seiri\logs\seiri-updater.log` logging, relaunch), wired to Settings → Updates, a non-blocking shell banner, and graceful WAL/watcher/video-host shutdown.
- Bounded in-memory GPU `ImageCache` (`BoundedImageLru` calling `cx.drop_image` on every eviction, respecting `[cache].memory_limit_mb` / `disk_limit_mb`) wired to `ThumbPool` with viewport prioritization and generation cancellation.
- Virtualized River, Grid, and Masonry gallery views over 4 px `uniform_list` slices with collapsible group headers, zero-reflow stored SQLite dimensions, video duration & favorite overlays, shared click/Ctrl/Shift/marquee/arrow selection preserving scroll anchor across layouts, and a batch action bar.
- Search bar Danbooru tag autocomplete with category-colored chips and `tag_aliases` hints (`suggest_tags_rich`), inline `MediaQuery` validation, recent searches, removable CLIP "Find Similar" filter chip, and a virtualized Tags Explorer (`browse_tags`) with category filters and one-click include/exclude actions.
- `seiri-ui` Windows-only GPUI component kit (`tokens`, `title_bar`, `input`, `scrollbar`, `selection`, `dialog`, `glass`, `motion`, `tooltip`, `icons`, 283 Lucide SVGs, and `Inal Sans` font) adapted from `rustyfiles/crates/rf-ui`.
- Theme & Accent engine in `seiri-ui` with Windows HKCU `AccentPalette` / dark-mode tracking, 15 built-in themes, `theme.toml` & Zed `.json` custom theme loaders, and live theme/backdrop switching without restart.
- `seiri-app` Fluent shell matching `rustyfiles` proportions (`#101418` rounded title bar with browser tabs, `#0E1518` collapsible sidebar, dockable Inspector pane, bottom status bar), `#192933` accent-tinted command bar (search, Grid/River/Masonry switcher, thumbnail size slider, sort/group/rating menus, quick filters), Fluent context menus wired to `seiri-media` safe ops & `.txt` sidecar export, and TOML-backed Settings view wired to `scan_roots` and `LibraryWatcher::spawn`.
- `seiri-media` scanner, debounced filesystem watcher, thumbnail pool, and safe file operations. Scans write width, height, duration, BLAKE3 hash, EXIF time, and a color bucket into SQLite before any gallery draw. Renames keep the same row (and its tags) when the content hash matches. The disk thumbnail cache defaults to 512 MB and evicts down to 90% of that cap. Delete recycles unless the caller passes an explicit permanent-delete confirmation. Shell, WIC, and Recycle Bin calls stay behind `cfg(windows)`.
- Minimal Windows shell (`seiri`) that opens a dark Windows 11 MicaAlt window titled with `Seiri v{version}` from `CARGO_PKG_VERSION`. GPUI stays Windows-only; `cargo test --workspace` still runs on Linux.
- Rolling structured logs under `%LOCALAPPDATA%\Seiri\logs` (or `$XDG_STATE_HOME/seiri/logs`) and a panic hook that appends `crash.log`.
- `seiri-core` domain types, Danbooru tag normalization, and a TOML `Settings` document including `updates.channel`, `updates.check_on_startup`, `updates.last_checked`, and `updates.skipped_version` for the later in-app updater.
- `MediaQuery` text syntax: AND, OR groups, NOT, category prefixes, wildcards, `conf>=`, `is:fav`, `is:untagged`, `type:`, and `rating:`.
- Natural sort, stable Year/Month/Day/Folder/Rating/Color grouping, and Grid, River, and Masonry layout math.
- SQLite v6 library database with distinct `manual` / `sidecar` / `model` tag sources, alias and implication tables, a non-destructive Legacy v5 migration (backup `library.db.v5.bak`), and a `MediaQuery` SQL compiler with tag autocomplete and CLIP cosine search.

### Fixed
- `seiri-media`: eliminated an $O(N^2)$ hash lookup and repeated `SELECT root_path` / `exists()` calls inside `scan_roots` when many scanned files share identical BLAKE3 hashes (such as duplicate images or synthetic benchmarks).
- `seiri-db`: use `BEGIN IMMEDIATE` transactions and retry cold-start WAL contention in `LibraryDb::open`, preventing immediate `SQLITE_BUSY` (`database is locked`) errors when concurrent startup queries, scans, and thumbnail persistence overlap.
- Windows thumbnail workers bound Shell `IShellItemImageFactory::GetImage` to 3 seconds on a dedicated STA thread. A video the shell does not decode stores the sized poster instead of holding a worker. Two calls that do not return cause later shell requests to be skipped until those calls finish. Video files no longer go through WIC.
- Thumbnail workers create the disk-cache directory before they start, and a concurrent `create_dir_all` on Windows is retried. That race returned "Access is denied" (os error 5) for one of the first thumbnails. In-progress `.tmp` cache files are no longer deleted by a trim running on another worker.

### Changed
- Plan: defined the first testable Windows release as `v0.1.0-alpha.5` and added the in-app auto-updater requirement (ADR-007; tasks `M5-T05`–`M5-T07`) so every later version can be updated in-app.

## [0.1.0-alpha.0] - 2026-12-26

### Added
- Initialized the Rust + GPUI rebuild repository (`AkoShreyu/Seiri-Windows`); archived legacy C#/WinUI 3 codebase at `AkoShreyu/Seiri-Windows-Legacy`.
- Authored comprehensive rebuild plan (`PLAN.md`), multi-agent operating protocol (`AGENTS.md`), live task tracker (`STATUS.md`), and risk/ADR register (`ISSUES.md`).
- Set up Cargo workspace (`edition = "2024"`, `resolver = "2"`) with `seiri-core` skeleton and single-source-of-truth versioning scripts (`scripts/bump-version.sh`, `scripts/bump-version.ps1`).
- Added frugal GitHub Actions CI (`.github/workflows/ci.yml`) with path filters and tag-verified release workflow (`.github/workflows/release.yml`).
