# Third-Party Notices

Seiri for Windows incorporates or adapts code, UI patterns, fonts, and icons from the following open-source projects. Update this file whenever new third-party code or assets are imported.

---

## rustyfiles
- **Source:** https://github.com/gelenmedya/rustyfiles (commit `977e45b`)
- **Copyright:** Copyright (c) 2026 Özer Güzel
- **License:** MIT License
- **Usage:** Reference architecture and adapted UI primitives in `crates/seiri-ui` (`tokens`, `title_bar`, `input`, `scrollbar`, `selection`, `dialog`, `glass`, `motion`, `tooltip`, `icons`, `root`, `look`, `theme`), theme palette/token definitions, justified River row virtualization math (`folder_view/photos.rs` — the 4 px `uniform_list` slice and row-breaking rule reimplemented in `seiri-core`), natural-sort rank weights (`crates/rf-core/src/sort.rs`, reimplemented in `seiri-core`), Windows thumbnail/WIC patterns (`rf-win`), and GPUI Windows fork (`gelenmedya/rf-gpui`, pinned at `daa1368912dd9d7d5db97aeeb258a6f3fcca5f16`).

## Inal Sans (UI Font)
- **Source:** Adapted from Cal Sans UI 1.500 (https://github.com/calcom/sans-ui) via `rustyfiles` (`InalSans-Regular.ttf`, `InalSans-Medium.ttf`, `InalSans-SemiBold.ttf`, `InalSans-Bold.ttf`)
- **Copyright:** Copyright (c) 2025, Mark Davis
- **License:** SIL Open Font License 1.1 (OFL-1.1) — full license text in `crates/seiri-ui/assets/fonts/InalSans-OFL.txt`
- **Usage:** Bundled UI typeface in `crates/seiri-ui/assets/fonts/`, with Windows `Segoe UI Variable Text` fallback.

## Lucide Icons
- **Source:** https://lucide.dev / https://github.com/lucide-icons/lucide
- **License:** ISC License
- **Usage:** 283 SVG UI icons bundled in `crates/seiri-ui/assets/icons/`.
