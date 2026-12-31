# AGENTS.md — Multi-Agent Operating Protocol (Grok Build & Antigravity)

This repository is built iteratively by **Grok Build** and **Antigravity** (plus human contributors) working alternately from different machines and sessions. Follow this protocol strictly so no context is lost, no two agents edit the same task concurrently, and versioning/CI stay clean from day one.

---

## 1. Mandatory Session Start Protocol

Before writing a single line of code in any session:

1. **Sync with remote:**
   ```bash
   git fetch origin
   git status
   git pull --rebase origin main
   ```
2. **Read current state (in this order):**
   - `STATUS.md` — Check **Active Claims**, **Current Milestone**, **Completed Tasks**, and **Ready Next Queue**.
   - `ISSUES.md` — Check **Active Blockers** and **ADRs** so you do not reverse an established decision or hit a known pitfall.
   - `PLAN.md` — Read the active milestone section and the exact acceptance criteria for your target task ID (e.g. `M1-T02`).
3. **Check recent history:**
   ```bash
   git log -n 10 --oneline
   ```
4. **Never assume memory over files.** `STATUS.md`, `ISSUES.md`, and `git log` are the source of truth.

---

## 2. Task Claiming & Branching Protocol

1. **Pick one atomic task** (or at most one tightly coupled pair within the same milestone) from the **Ready Next Queue** in `STATUS.md` whose dependencies are all complete.
2. **Claim it immediately** in `STATUS.md` under **Active Claims** before starting substantial work:
   - Columns: `Task ID | Agent (Grok Build / Antigravity) | Branch | Started (UTC / IST) | Notes`
   - Example: `M1-T01 | Grok Build | feat/M1-T01-core-domain-types | 2026-12-27 09:00 UTC (14:30 IST) | Implementing MediaItem, Tag, TagCategory`
   - Commit and push the claim on `main` (or open the feature branch immediately and push it) if another agent may start concurrently.
3. **Branch naming:**
   - Feature / milestone task: `feat/<TASK-ID>-<short-slug>` (e.g. `feat/M1-T02-media-query-ast`)
   - Bug fix: `fix/<ISSUE-ID-or-slug>`
   - Docs / planning only: `docs/<short-slug>`
   - Small, self-contained `M0`–`M1` tasks may be fast-forward merged to `main` once verified; larger tasks should merge cleanly via PR or fast-forward after passing checks.
4. **Do not leave half-connected features.** If a session runs out of time or hits a blocker, either finish a clean, compiling, tested slice and record the remainder as a sub-note in `STATUS.md`, or push the WIP branch and log the blocker in `ISSUES.md`—never merge broken or stubbed code to `main`.

---

## 3. Mandatory Session End / Handoff Protocol

Before ending a session or handing off to the next agent:

1. **Run local verification:**
   ```bash
   cargo fmt --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
   *(If running on Linux for pure-Rust crates while Windows-only crates exist, run targeted crate checks like `cargo test -p seiri-core -p seiri-db` and explicitly note in `STATUS.md` that Windows compilation was verified via GitHub Actions CI or a Windows machine.)*
2. **Update `STATUS.md`:**
   - Remove the task from **Active Claims**.
   - Add a row to **Completed Tasks** with: Task ID, Agent, Commit SHA, Date (UTC/IST), and exact verification command(s) passed.
   - Update **Milestone Progress** counts.
   - Update **Ready Next Queue** with the newly unblocked task IDs and any concrete handoff notes/caveats for the next agent.
3. **Update `ISSUES.md`** if you discovered a bug, platform quirk, or made an architectural decision (add a numbered ADR).
4. **Update `CHANGELOG.md`** under `## [Unreleased]` for any user-visible or schema/protocol change.
5. **Commit using Conventional Commits:**
   - `feat(seiri-core): implement MediaQuery AST and parser (M1-T02)`
   - `fix(seiri-ui): drop evicted textures from GPUI sprite atlas`
   - `docs(status): hand off M1-T02 and unblock M1-T03`
   - `chore(release): bump version to 0.1.0-alpha.1`
6. **Push cleanly** and confirm `git status` is clean.

---

## 4. Architectural Guardrails & Non-Negotiables

Every agent MUST uphold these rules unless the user explicitly overrides them (and an ADR is added to `ISSUES.md`):

### 4.1 UI, GPUI & Theme (`seiri-ui`, `seiri-app`)
- **GPUI Fork:** Use `gelenmedya/rf-gpui` (GPUI `0.3.0` + Windows D3D11/accesskit patches) pinned to a specific commit rev in root `Cargo.toml`. Document any fork bumps in `ISSUES.md`.
- **Visual Direction:** Match `rustyfiles`'s Windows 11 Fluent / MicaAlt dark aesthetic (`#101418` rounded title bar with browser-style tabs, `#0E1518` collapsible left sidebar, accent-tinted `#192933` command bar, ~4 px River gaps, dockable right preview pane, bottom status bar).
- **Reusable Kit:** Adapt `rustyfiles/crates/rf-ui` (MIT) into `crates/seiri-ui` with `Palette`, `theme.toml` + Zed theme support, `Inal Sans` font (Segoe UI Variable fallback), and Lucide SVG icons.
- **Attribution:** Whenever MIT/OFL/ISC code or assets are adapted from `rustyfiles` or another project, update `THIRD-PARTY-NOTICES.md` in the same commit.

### 4.2 Gallery & Performance (`seiri-core`, `seiri-media`, `seiri-app`)
- **No Layout Reflows:** Always use stored `width`/`height` from SQLite for River and Masonry row math. Never assume square aspect ratios until thumbnails load.
- **No GPUI Texture Leaks:** The in-memory thumbnail LRU cache MUST call `cx.drop_image(...)` on every eviction (following `rustyfiles`'s `image_cache.rs` pattern) so GPUI's sprite atlas does not leak VRAM.
- **Keep UI Thread Free:** Directory scanning, debounced filesystem watching, natural sorting, grouping, SQLite queries, and thumbnail generation MUST run off the UI thread.
- **No Speculative Micro-Optimizations:** Do not add complex caching or unsafe code unless backed by a real, measured problem.

### 4.3 Tagging & Future Natural-Language Search Readiness (`seiri-core`, `seiri-db`, `seiri-tagger`)
- **Canonical Tags:** All tags are stored as canonical lowercase, space-separated Danbooru names with categories: `general`, `artist`, `franchise` (renamed from Danbooru `"copyright"` — translate model `"copyright"` / CSV code `3` strictly at the `seiri-tagger` boundary in `labels.rs`), `character`, `meta`, `rating`. PixAI v1.0 `"style"` tags always map to `artist`.
- **Unified `.seiri.json` Sidecars:** `<stem>.seiri.json` is the single portable metadata sidecar (no `.txt` tag sidecar read/write fallback and no per-file `version` field). Model tags live in per-category maps (`rating`, `character`, `artist`, `meta`, `franchise`, `general`) storing `Option<f32>` confidences (rounded to 4 decimals when `save_tag_confidences` is ON, default `true`), alongside `last_tagged_at`, `models_used`, `captions`, `transcripts`, and `manual_tags` (category arrays plus optional `manual_tags.rating`). Manual rating overrides remove top-level model `rating` and are preserved across AI retagging. `library.db` remains strictly a rebuildable index.
- **Distinct Tag Sources:** `media_tags.source` MUST distinguish `'manual'`, `'sidecar'`, and `'model'`. Automated retagging (`source = 'model'`) MUST NEVER delete or overwrite `source = 'manual'` tags.
- **Aliases & Implications:** Store and apply BOTH `tag_aliases` AND `tag_implications` in SQLite so searching a canonical/parent tag matches aliased and implied tags accurately.
- **Decoupled Query AST:** `MediaQuery` MUST be a structured AST supporting `AND`, `OR` groups, `NOT` (`-exclude`), category prefixes (`character:`, `artist:`, `franchise:`, `rating:`, etc.), wildcards (`*`), and minimum-confidence filters (`conf>=0.6`). Keep raw text parsing strictly separate from AST compilation so future `M9` natural-language-to-tags search outputs a `MediaQuery` directly without rewriting DB or UI code.
- **Worker Isolation:** ONNX Runtime + DirectML inference runs in a dedicated `seiri-tagger-worker` process (with CPU fallback and `Reshape` `allowzero` sanitization) so GPU driver faults never crash the gallery UI.

### 4.4 Video Playback
- **Overlay HWND Only:** Video in the preview pane and lightbox uses an owned Win32 popup HWND positioned over the GPUI rect (Media Foundation `MFPlay` and/or D3D11 Video via `rustyfiles`'s pattern). **Never embed WebView2.**

### 4.5 Android Companion Bridge (`seiri-bridge`)
- **Exact Contract Parity:** Preserve `seiri-bridge-contract/1.0` HTTPS REST endpoints (`/v1/info`, `/v1/pair`, `/v1/devices/me`, `/v1/jobs/**`), ECDSA self-signed TLS cert pinning, mDNS discovery, and pairing flow from `AkoShreyu/Seiri-Windows-Legacy` so Seiri Android works without breaking changes.

### 4.6 Versioning & Releases
- **Single Source of Truth:** Root `Cargo.toml` `[workspace.package].version` is the ONLY place the app version is defined. Every crate inherits `version.workspace = true` and reads `env!("CARGO_PKG_VERSION")`. Never hardcode version strings in source code.
- **Bump Scripts:** Use `./scripts/bump-version.sh <ver>` or `.\scripts\bump-version.ps1 <ver>` to bump versions and verify consistency.
- **Git Tags:** Release tags are `vX.Y.Z` (or `vX.Y.Z-alpha.N`, `vX.Y.Z-beta.N`) and MUST exactly match `Cargo.toml`'s workspace version (enforced by `.github/workflows/release.yml`).

### 4.7 GitHub Actions Frugality
- Keep CI fast and economical: use `paths` filters so doc-only commits (`*.md`) spend **zero** Actions minutes, always enable `concurrency: cancel-in-progress: true`, cache Cargo/target with `Swatinem/rust-cache`, and keep artifact retention short (7–14 days).

### 4.8 In-App Auto-Update (ADR-007)
- **First testable release:** `v0.1.0-alpha.5` (PLAN.md §1.3). It MUST ship the in-app updater; `M5-T05`–`M5-T07` are release blockers for it.
- **Every release** from `v0.1.0-alpha.5` onward MUST publish `Seiri-Windows-v<ver>-x86_64-portable.zip` **and** `SHA256SUMS.txt`, and include `seiri-update-helper.exe` in the zip. Never rename these assets without updating `seiri-updater` in the same change.
- Keep update asset names, the GitHub Releases list endpoint, and SemVer/channel rules stable so older installed versions can always find and install newer ones.
- Any change touching updater code requires the Windows end-to-end update test (older build → newer release) before tagging.

---

## 5. Recommended Agent Skills (GPUI & Rust)

Install these skills before writing GPUI or Rust code for Seiri. They are guidance only: if a skill conflicts with this file, `PLAN.md`, or an ADR in `ISSUES.md`, the repository docs win. In particular, Seiri's UI kit is adapted from `rustyfiles/crates/rf-ui`, **not** Longbridge `gpui-component`, so do not introduce `gpui-component` APIs just because a skill mentions them.

| Skill | Source | Why Seiri needs it |
| --- | --- | --- |
| `gpui` | [AprilNEA/gpui-skills](https://github.com/AprilNEA/gpui-skills) (MIT) | GPUI entity/context model, `Render` vs `RenderOnce`, `cx.notify()`, actions/focus, task lifecycle, `background_spawn`, and anti-patterns (dropped tasks/subscriptions, missing notify). Use for `seiri-ui` and `seiri-app`. |
| `rust-best-practices` | [morganlinton/BeautifulRust](https://github.com/morganlinton/BeautifulRust) (`skills/rust-best-practices`, MIT) | Idiomatic Rust for writing and reviewing: ownership, error handling, clippy/`#[expect]`, testing, unsafe/FFI boundaries. Distilled from the Google Rust Style Guide, Rust API Guidelines, Effective Rust, and Microsoft Pragmatic Rust Guidelines. |
| `rust-skills` | [leonardomso/rust-skills](https://github.com/leonardomso/rust-skills) (MIT) | Rule catalog current for the Rust 2024 edition (Seiri's edition), including 2024 `unsafe extern` / `#[unsafe(...)]` rules relevant to `windows` crate FFI, plus async, performance, and API guidelines. |

Not installed, on purpose:
- `gpui-component` from the same AprilNEA repo — Longbridge component-library conventions that do not match the `rf-ui` kit Seiri is adapting.
- Windows-specific and SQLite/`rusqlite` skills found during the lookup — either Win32-desktop oriented rather than GPUI/`windows`-rs, bundled helper scripts, or too thin to be worth the extra context. Revisit only if a maintained, GPUI-relevant one appears.

### Where each agent loads skills

| Agent | User (global) | Project (repo) |
| --- | --- | --- |
| Grok Build | `~/.agents/skills/<skill>/` and `~/.grok/skills/<skill>/` | `.agents/skills/<skill>/` or `.grok/skills/<skill>/` |
| Antigravity | `~/.gemini/config/skills/<skill>/` (also reads `~/.agents/skills/`) | `.agents/skills/<skill>/` |

`npx skills add ... --agent grok` installs Grok Build skills into `~/.agents/skills/` globally. Confirm Grok sees them with `grok inspect` (they appear under **Skills** as `user`). A Grok Build session that was already running before the install may not pick them up until the next session.

### Install commands

**Grok Build** (global, this machine or any other):

```bash
npx --yes skills add AprilNEA/gpui-skills --skill gpui -g --agent grok --copy -y
npx --yes skills add morganlinton/BeautifulRust --skill rust-best-practices -g --agent grok --copy -y
npx --yes skills add leonardomso/rust-skills --skill rust-skills -g --agent grok --copy -y
grok inspect   # expect gpui, rust-best-practices, rust-skills
```

**Antigravity** (global):

```bash
npx --yes skills add AprilNEA/gpui-skills --skill gpui -g --agent antigravity --copy -y
npx --yes skills add morganlinton/BeautifulRust --skill rust-best-practices -g --agent antigravity --copy -y
npx --yes skills add leonardomso/rust-skills --skill rust-skills -g --agent antigravity --copy -y
```

**Project-level install** (lands in `<repo>/.agents/skills/`, which both Grok Build and Antigravity read). Do this only if the skills should travel with the repo; do not commit them unless the user asks:

```bash
npx --yes skills add AprilNEA/gpui-skills --skill gpui -p --agent grok --agent antigravity --copy -y
npx --yes skills add morganlinton/BeautifulRust --skill rust-best-practices -p --agent grok --agent antigravity --copy -y
npx --yes skills add leonardomso/rust-skills --skill rust-skills -p --agent grok --agent antigravity --copy -y
```

**Manual fallback** (copy the skill folder, which must contain `SKILL.md` plus its `rules/` or `references/`):

```bash
git clone --depth 1 https://github.com/AprilNEA/gpui-skills.git /tmp/gpui-skills
git clone --depth 1 https://github.com/morganlinton/BeautifulRust.git /tmp/BeautifulRust
git clone --depth 1 https://github.com/leonardomso/rust-skills.git /tmp/rust-skills

# Grok Build
mkdir -p ~/.agents/skills
cp -a /tmp/gpui-skills/gpui ~/.agents/skills/gpui
cp -a /tmp/BeautifulRust/skills/rust-best-practices ~/.agents/skills/rust-best-practices
mkdir -p ~/.agents/skills/rust-skills
cp -a /tmp/rust-skills/SKILL.md /tmp/rust-skills/rules /tmp/rust-skills/references ~/.agents/skills/rust-skills/

# Antigravity global
mkdir -p ~/.gemini/config/skills
cp -a ~/.agents/skills/gpui ~/.agents/skills/rust-best-practices ~/.agents/skills/rust-skills ~/.gemini/config/skills/
```

Inspect a skill's `SKILL.md` before installing it from anywhere else. Prefer these pinned sources over skills.sh "trending" copies.
