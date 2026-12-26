# STATUS.md — Live Multi-Agent Tracker

> **Last Updated:** 2026-12-26 19:45 IST (14:15 UTC)  
> **Current Version:** `0.1.0-alpha.0`  
> **Current Milestone:** `M0 — Bootstrap & GPUI Windows Toolchain`

---

## Active Claims

*Claim your task here before starting work. Remove your row when you move the task to Completed.*

| Task ID | Agent | Branch | Started (UTC / IST) | Notes |
| --- | --- | --- | --- | --- |
| `M0-T02` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | Pin `rf-gpui` rev `daa13689` and scaffold `seiri-app` MicaAlt window |
| `M0-T03` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | tracing rolling log + panic hook (depends on `M0-T02`) |
| `M0-CI` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | Keep windows-latest CI building the GPUI app; frugal path filters |
| `M1-T01` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | Domain types, Danbooru normalizer, Settings TOML |
| `M1-T02` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | MediaQuery AST, parser, pretty-printer (after `M1-T01`) |
| `M1-T03` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | Natural sort, grouping, Grid/River/Masonry (after `M1-T01`) |
| `M1-T04` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | `seiri-db` SQLite v6, CRUD, v5→v6 migrator (after `M1-T01`) |
| `M1-T05` | Grok Build | main | 2026-12-26 14:21 UTC (19:51 IST) | MediaQuery SQL compiler, autocomplete, CLIP cosine (after `M1-T02`, `M1-T04`) |

---

## Milestone Progress

| Milestone | Name | Status | Progress | Target Version |
| --- | --- | --- | --- | --- |
| **M0** | Bootstrap, Repo & GPUI Windows Toolchain | In Progress | 1 / 3 | `0.1.0-alpha.0` |
| **M1** | Core Domain, Query AST & SQLite v6 Engine | Not Started | 0 / 5 | `0.1.0-alpha.1` |
| **M2** | Media Scanner, Watcher & Thumbnail Pipeline | Not Started | 0 / 4 | `0.1.0-alpha.2` |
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

---

## Ready Next Queue

Tasks whose dependencies are satisfied and can be claimed immediately:

1. **`M0-T02` (Windows GPUI Toolchain Spike):** Pin `gelenmedya/rf-gpui` (rev `daa1368912dd9d7d5db97aeeb258a6f3fcca5f16`) in `Cargo.toml` and verify a minimal `seiri-app` window compiles and launches on Windows 11 with D3D11 + MicaAlt backdrop. *(Best run on a Windows machine or verified via `windows-latest` CI.)*
2. **`M1-T01` (Core Domain Types — Pure Rust, runs on Linux or Windows):** Implement `MediaItem`, `MediaKind`, `Tag`, `TagCategory`, `TagSource` (`Manual` / `Sidecar` / `Model`), canonical Danbooru tag normalization, and settings structs in `crates/seiri-core`.
3. **`M1-T02` (`MediaQuery` AST & Parser — Pure Rust, runs on Linux or Windows):** Implement the structured `MediaQuery` AST (`AND`, `OR` groups, `NOT`, category prefixes, wildcards, `conf>=`, rating/kind/favorite filters) and string parser + unit tests in `crates/seiri-core`.

### Handoff Notes for Next Agent
- Both reference repositories are available locally on the build box:
  - Legacy Seiri (C#/WinUI 3, commit `b1c4894`, v0.6.1): `/workspace/seiri-windows`
  - Rustyfiles (Rust/GPUI, commit `977e45b`, v1.3.5-beta.1, MIT): `/workspace/rustyfiles`
- **In-app auto-update requirement (ADR-007, PLAN.md §1.3–§1.4):** the first testable Windows release is `v0.1.0-alpha.5` and must already include the in-app updater (`M5-T05` release zip + `SHA256SUMS.txt`, `M5-T06` `seiri-updater`, `M5-T07` helper + Updates UI + end-to-end test). Do not tag `v0.1.0-alpha.5` before those pass.
- Note that the Linux build box has system `cargo 1.85.1` / `rustc 1.85.1` without `rustfmt`/`clippy` installed; GitHub Actions `ci.yml` runs full `fmt`, `clippy`, and `test` on `windows-latest`.
