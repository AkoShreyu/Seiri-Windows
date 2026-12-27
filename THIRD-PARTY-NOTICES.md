# Third-Party Notices

Seiri for Windows incorporates or adapts code, UI patterns, fonts, and icons from the following open-source projects. Update this file whenever new third-party code or assets are imported.

---

## rustyfiles
- **Source:** https://github.com/gelenmedya/rustyfiles (commit `977e45b`)
- **Copyright:** Copyright (c) 2026 Özer Güzel
- **License:** MIT License
- **Usage:** Reference architecture and adapted UI primitives in `crates/seiri-ui` (`tokens`, `title_bar`, `input`, `scrollbar`, `selection`, `dialog`, `glass`, `motion`, `tooltip`, `icons`, `root`, `look`, `theme`), theme palette/token definitions, justified River row virtualization math (`folder_view/photos.rs` — the 4 px `uniform_list` slice and row-breaking rule reimplemented in `seiri-core`), natural-sort rank weights (`crates/rf-core/src/sort.rs`, reimplemented in `seiri-core`), and Windows thumbnail/WIC/overlay video and packaged-app folder navigation (`ctxmenu.rs`, `neighbours.rs`) patterns (`rf-win`, `preview_host.rs`).

## rf-gpui / GPUI
- **Source:** https://github.com/gelenmedya/rf-gpui (pinned rev `daa1368912dd9d7d5db97aeeb258a6f3fcca5f16`), forked from Zed Industries' GPUI
- **Copyright:** Copyright (c) Zed Industries, Inc. and contributors; Windows D3D11/AccessKit patches by `gelenmedya`
- **License:** Apache License 2.0 (`LICENSE-APACHE`)
- **Usage:** GPU-accelerated desktop UI framework (`gpui`, `gpui_platform`, `gpui_platform_windows`, `gpui_renderer_d3d11`) linked into `seiri.exe`.

## Inal Sans (UI Font)
- **Source:** Adapted from Cal Sans UI 1.500 (https://github.com/calcom/sans-ui) via `rustyfiles` (`InalSans-Regular.ttf`, `InalSans-Medium.ttf`, `InalSans-SemiBold.ttf`, `InalSans-Bold.ttf`)
- **Copyright:** Copyright (c) 2025, Mark Davis
- **License:** SIL Open Font License 1.1 (OFL-1.1) — full license text in `crates/seiri-ui/assets/fonts/InalSans-OFL.txt`
- **Usage:** Bundled UI typeface in `crates/seiri-ui/assets/fonts/`, with Windows `Segoe UI Variable Text` fallback.

## Lucide Icons
- **Source:** https://lucide.dev / https://github.com/lucide-icons/lucide
- **License:** ISC License
- **Usage:** 283 SVG UI icons bundled in `crates/seiri-ui/assets/icons/`.

## ONNX Runtime (`ort`)
- **Source:** https://github.com/microsoft/onnxruntime / https://github.com/pykeio/ort (`ort` `2.0.0-rc.15`)
- **Copyright:** Copyright (c) Microsoft Corporation
- **License:** MIT License
- **Usage:** Statically linked into `seiri-tagger-worker.exe` on Windows for isolated ONNX model execution (WD Tagger v3, PixAI, CLIP ViT-B/32, and custom user models).

## Microsoft DirectML (`DirectML.dll`)
- **Source:** Microsoft DirectML Redistributable (distributed via `ort-sys` / Microsoft.AI.DirectML)
- **Copyright:** Copyright (c) Microsoft Corporation
- **License:** Microsoft Software License Terms (DirectML Redistributable)
- **Usage:** Shipped alongside `seiri-tagger-worker.exe` as `DirectML.dll` to accelerate ONNX inference on DirectX 12 GPUs on Windows (with automatic CPU fallback).

## SQLite
- **Source:** https://www.sqlite.org/ (statically bundled via `rusqlite` `bundled`)
- **License:** Public Domain
- **Usage:** Local library catalog (`library.db`) and Android Companion Bridge store (`bridge.db`) in `seiri-db` and `seiri-bridge`.

## Supporting Rust Crates
- **Ecosystem dependencies:** `windows` (MIT / Apache-2.0), `axum` (MIT), `tokio` (MIT), `rustls` / `tokio-rustls` (Apache-2.0 / ISC / MIT), `rcgen` (MIT / Apache-2.0), `mdns-sd` (MIT / Apache-2.0), `image` (MIT / Apache-2.0), `blake3` (CC0-1.0 / Apache-2.0), `qrcode` (MIT / Apache-2.0), `notify` (CC0-1.0 / Artistic-2.0), `kamadak-exif` (BSD-2-Clause), `zip` (MIT), `ureq` (MIT / Apache-2.0), `sha2` (MIT / Apache-2.0), `serde` / `toml` (MIT / Apache-2.0), `tracing` (MIT).
