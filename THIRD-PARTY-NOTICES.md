# Third-Party Notices

Seiri for Windows incorporates or adapts code, UI patterns, fonts, and icons from the following open-source projects. Update this file whenever new third-party code or assets are imported.

---

## rustyfiles
- **Source:** https://github.com/gelenmedya/rustyfiles
- **Copyright:** Copyright (c) 2026 Özer Güzel
- **License:** MIT License
- **Usage:** Reference architecture and adapted UI primitives (`crates/rf-ui`), theme palette/token definitions (`theme.rs`, `themes.rs`), justified River row virtualization math (`folder_view/photos.rs`), Windows thumbnail/WIC patterns (`rf-win`), and GPUI Windows fork (`gelenmedya/rf-gpui`).

## Inal Sans (UI Font)
- **License:** SIL Open Font License 1.1 (OFL-1.1)
- **Usage:** Bundled UI typeface (imported in `M3` alongside `seiri-ui`, with Windows Segoe UI Variable fallback).

## Lucide Icons
- **Source:** https://lucide.dev / https://github.com/lucide-icons/lucide
- **License:** ISC License
- **Usage:** SVG UI icons bundled in `crates/seiri-ui/assets/icons` (imported in `M3`).
