# Changelog

All notable changes to Seiri Desktop (WinUI app and Seiri.Bridge) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] — TBD
### Changed
- App icon and tray icon: two-heart mark (teal front, rose back). Unplated small sizes use a simplified glyph; tiles and splash screen use the `#EDFFFD` mint plate.
- Product version set to `0.6.0` (assembly and MSIX `0.6.0.0`). `Seiri.Bridge` shares this version, and Settings → About displays it.

---

### Release tag convention
- Tags follow `vX.Y.Z` (e.g., `v0.6.0`) on the commit that ships that version.
- Optional pre-releases use `vX.Y.Z-beta.N` (e.g., `v0.6.0-beta.1`).
- Desktop and Android are versioned independently; a tag in this repo covers both the WinUI app and `Seiri.Bridge`.
- The LAN protocol contract (`seiri-bridge-contract/1.0`) is independent of the app version.
