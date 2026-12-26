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
