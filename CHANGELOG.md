# Changelog

All notable changes to Seiri for Windows will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- Plan: defined the first testable Windows release as `v0.1.0-alpha.5` and added the in-app auto-updater requirement (ADR-007; tasks `M5-T05`–`M5-T07`) so every later version can be updated in-app.

## [0.1.0-alpha.0] - 2026-12-26

### Added
- Initialized the Rust + GPUI rebuild repository (`AkoShreyu/Seiri-Windows`); archived legacy C#/WinUI 3 codebase at `AkoShreyu/Seiri-Windows-Legacy`.
- Authored comprehensive rebuild plan (`PLAN.md`), multi-agent operating protocol (`AGENTS.md`), live task tracker (`STATUS.md`), and risk/ADR register (`ISSUES.md`).
- Set up Cargo workspace (`edition = "2024"`, `resolver = "2"`) with `seiri-core` skeleton and single-source-of-truth versioning scripts (`scripts/bump-version.sh`, `scripts/bump-version.ps1`).
- Added frugal GitHub Actions CI (`.github/workflows/ci.yml`) with path filters and tag-verified release workflow (`.github/workflows/release.yml`).
