# Seiri for Windows (Rust + GPUI)

Local-first photo & video gallery for Windows with AI Danbooru tagging, fast virtualized River/Masonry/Grid layouts, hardware-accelerated video preview, and LAN companion sync with Seiri Android.

> **Rebuild Notice:** This repository is the Rust + GPUI rebuild of Seiri for Windows. The previous C# / WinUI 3 implementation is archived at [AkoShreyu/Seiri-Windows-Legacy](https://github.com/AkoShreyu/Seiri-Windows-Legacy).

## Project Goals

1. **Immediate Rebuild Scope (`M0`–`M8`):**
   - Windows 11 Fluent / MicaAlt desktop shell built with **GPUI** (`gelenmedya/rf-gpui` Windows fork) and a reusable `seiri-ui` kit adapted from [gelenmedya/rustyfiles](https://github.com/gelenmedya/rustyfiles) (MIT).
   - High-throughput SQLite-backed gallery supporting 100k+ items with virtualized **Grid**, **River**, and **Masonry** layouts, off-thread sorting/grouping, Windows Shell/WIC thumbnailing, and LRU texture eviction (`cx.drop_image`).
   - Dockable preview pane with hardware-accelerated video playback (owned popup HWND overlay via Media Foundation / D3D11 Video) and grouped Danbooru tag inspection/editing.
   - Local ONNX Runtime + DirectML AI tagging pipeline (WD EVA02-Large v3, WD SwinV2 v3, PixAI v0.9/v1.0, CLIP ViT-B/32 similarity, custom models, Union-Max merge, isolated worker process).
   - Full `seiri-bridge-contract/1.0` HTTPS REST + mDNS parity for Seiri Android.
2. **Deferred Post-v1.0 Goal (`M9`):**
   - **Natural-language-to-Danbooru-tags search** (e.g. *"a girl with her fingers on her lips wearing a black top"* → structured Danbooru tag query) powered by a lightweight self-trained uncensored model + Danbooru wiki. All data model and query-engine foundations (`OR` groups, wildcards, implications, distinct manual/sidecar/model tag sources) are built in during `M1`–`M8` so `M9` drops in cleanly without rewrites.

## Documentation & Multi-Agent Tracking

This repository is developed collaboratively by **Grok Build** and **Antigravity** across multiple machines and sessions. Every contributor (human or AI) follows the handoff protocol in `AGENTS.md`:

- **[PLAN.md](./PLAN.md)** — Full architecture, crate DAG, SQLite v6 schema, reference file mappings, and milestone/task breakdown (`M0`–`M8`, `M9` deferred).
- **[AGENTS.md](./AGENTS.md)** — Mandatory session start/end handoff protocol, task claiming rules, architectural guardrails, and versioning rules for Grok Build and Antigravity.
- **[STATUS.md](./STATUS.md)** — Live task claims, milestone progress, completed commits, and the next unblocked task queue.
- **[ISSUES.md](./ISSUES.md)** — Active blockers, known architectural risks, and Architecture Decision Records (ADRs).
- **[CHANGELOG.md](./CHANGELOG.md)** — Release history following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
- **[THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)** — Attribution for MIT/OFL/ISC code and assets adapted from `rustyfiles`, `Inal Sans`, and `Lucide`.

## Quickstart

```bash
# Run tests
cargo test --workspace

# Format & lint
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings

# Bump workspace version (single source of truth in root Cargo.toml)
./scripts/bump-version.sh 0.1.0-alpha.1
# or on Windows PowerShell:
.\scripts\bump-version.ps1 0.1.0-alpha.1
```

## Credits & License

- UI component patterns, theme tokens, and Windows GPUI reference adapted from [gelenmedya/rustyfiles](https://github.com/gelenmedya/rustyfiles) (MIT License, Copyright © 2026 Özer Güzel). See [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md).
- Licensed under the [MIT License](./LICENSE).
