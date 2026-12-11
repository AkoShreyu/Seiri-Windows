# Seiri

Local-first desktop photo gallery and AI tagger for Windows, with an optional LAN tray companion (`Seiri Bridge`) for phone tagging and backup.

## Requirements

- 64-bit Windows 10 (version 1903 or later) or Windows 11
- No separate .NET or Windows App SDK installation is required for the portable release build

## Download & Run (Portable Release)

1. Download `Seiri-<version>-win-x64.zip` from [GitHub Releases](https://github.com/AkoShreyu/Seiri-Windows/releases).
2. Unzip the entire `Seiri` folder to a writable location (for example `Documents\Seiri` or `Desktop\Seiri` — avoid `Program Files`, since settings, logs, and models are stored next to `Seiri.exe`).
3. Double-click `Seiri.exe`.
   - Because releases are currently unsigned, Windows SmartScreen may appear on first launch: click **More info** → **Run anyway**.
4. Add your photo folders with **Add folders**, and download tagging models from **Settings → Models**.

## Build from Source

Requires the [.NET 10 SDK](https://dotnet.microsoft.com/download) on Windows:

```powershell
dotnet build Seiri.slnx -p:Platform=x64
dotnet test Seiri.slnx -p:Platform=x64
```

To build a self-contained portable folder at `dist\Seiri`:

```powershell
.\PublishPortable.ps1 -Arch x64
```

## Versioning & Releases

Desktop (`Seiri` and `Seiri.Bridge`) uses `vX.Y.Z` release tags (and optional `vX.Y.Z-beta.N` pre-releases). See [CHANGELOG.md](CHANGELOG.md) for release notes.
