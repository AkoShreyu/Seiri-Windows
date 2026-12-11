# Seiri PC Tagging — "Seiri Bridge" implementation plan

Phone-to-PC, on-demand auto-tagging for Seiri (Android gallery + Windows gallery).
Written against the real code on 2026-12-06, then updated the same day with aura's answers (proxy approved, repo paths, merge/replace as a setting, Collections access). Hand this file to Google Antigravity one phase at a time (see §11).

> **Where this file lives in the repos.** After Phase 0, an identical copy is `docs/SEIRI_BRIDGE_PLAN.md` in both:
> - Desktop project `Seiri`: `C:\Users\Auraolis\Documents\Code\Seiri`
> - Android project `seiri-android`: `C:\Users\Auraolis\Documents\Code\seiri-android`
> Antigravity opens one folder per project, so these are two projects. Each agent implements only the phases it owns (§11). §5 is the shared API contract; both copies must stay in lockstep (`seiri-bridge-contract/1.0`).

> **Code inspected**
> - Desktop `AKindWorld/Seiri` — branches: `master` (`1ffc371`, 2026-11-18) and `fix/stowed-exception-measure-reentrancy` (`d0c0c32`, 2026-11-18). The fix branch is `master` + exactly one commit (WinUI async-measure crash fix: `CrashGuard`, `MainWindow.xaml`, `MediaTile`, `PreviewPane`, `TagsPage`, `TileImageFactory`, plus 2 lines each in `Seiri.App.csproj` and `Seiri.TaggerWorker.csproj`; 9 files). **Base all desktop work on `fix/stowed-exception-measure-reentrancy`** (or on `master` after that branch is merged). There are only those two branches.
> - Android `dragonianshrey/seiri-gallery` — `master` (`1978e89`, 2026-12-05) is newest. `feature/ui-polish-audit` (2026-11-21) has no commits that master lacks. **Base on `master`.**
> - Everything below that says "verified" was read from those commits. Items marked **[assumption]** or **[verify]** were not confirmed from the code.

---

## 0. Decisions in one screen

| # | Decision |
|---|---|
| D1 | **Bridge = new project `Seiri.Bridge` in the desktop solution** (tray app, unpackaged, WinForms `NotifyIcon` + Kestrel HTTPS server). It does **not** touch the user's libraries or `seiri.db`. It only receives images, runs the tagger worker, and returns sidecar text. |
| D2 | **Reuse the existing tagger worker unchanged** (`Seiri.TaggerWorker.exe`, NDJSON over stdin/stdout). The *client* for it (`TaggerWorkerClient`) lives inside the WinUI project today, so Phase 1 **moves it to a new shared library `Seiri.Tagging`** that both the app and the bridge reference. |
| D3 | **Phone sends a 448-px proxy, not the original — approved, with a gate.** The PC tagger already downsizes every image to a max edge of 448 px before inference (`CpuImageLoader.LoadScaledAsync(path, 448)`). The proxy is a lossless PNG made by Android's `ImageDecoder` **in memory (or a temp file under the app cache only, for the upload)**. **The MediaStore original is never resized, recompressed, overwritten, or moved** by this feature. Originals are uploaded **only** for the optional backup stage, as a separate, lower-priority step that never blocks tagging. The Phase 2 parity report (tag-set overlap vs the desktop app tagging the same originals) **gates** this: if accuracy is noticeably worse, Phase 4 falls back to sending originals for tagging (more upload) instead of shipping proxy-only. |
| D4 | **Transport:** HTTPS (self-signed ECDSA cert, SPKI-pinned by the phone) + per-device bearer token. Pairing = 6-digit code shown on the PC, bound to the certificate by HMAC (MITM-proof). Plain JSON + resumable `PUT` uploads. No new Android networking library (`HttpsURLConnection`). **No `PATCH`** (HttpURLConnection can't send it). |
| D5 | **Results are inline JSON** (`sidecar` = the exact `.txt` content per image), polled incrementally by sequence number. No zip. Android writes each result as it arrives. |
| D6 | **Sidecar text is generated on the PC by the existing `SidecarFormat.Format`**, with an *Android-compatible profile* (LF line endings, trailing newline, only `rating:` / `character:` / general lines) because Android's parser does not know `copyright:` / `artist:` / `meta:` lines (§1.3). |
| D7 | **Android write-back goes through the existing `SidecarEditor.save` path** (atomic temp+rename, mtime/size conflict check against the Room index, index + badge update). No new tag writer. Add one batched wrapper so 1,300 results don't trigger 1,300 catalog rebuilds. |
| D8 | **"Select untagged" already exists on Android** (`SelectionBar.onSelectUntagged` → `MediaRepository.untaggedIds`). The new work is a **"Tag on PC"** action + confirm sheet, not the selection logic. |
| D9 | **One tagger at a time per PC**, enforced by a cross-process lock **file** (`<home>/tagger.lock`, opened `FileShare.None`; auto-released if a process dies). App and bridge both take it. |
| D10 | **Feature is off by default** on both sides. Android needs the **`ACCESS_LOCAL_NETWORK`** permission (targetSdk is 37 — §1.4); requested only when the user enables the feature. |
| D11 | **MVP = Phases 1–4**: LAN, manual IP + pairing code, tag-only (no backup), no mDNS. Includes the Collections status chrome, merge/replace as a setting (default merge), and the settings surfaces below. Backup, mDNS and QR are later. |
| D12 | **Two Antigravity projects, one plan.** Desktop work (including `Seiri.Tagging` and `Seiri.Bridge`) stays in the existing `Seiri` folder — do **not** start a third blank folder for the bridge. Android work stays in `seiri-android`. Both get this plan at `docs/SEIRI_BRIDGE_PLAN.md`. Desktop phases run first so a real bridge is up before Android integration. |
| D13 | **Settings ownership.** The bridge owns all PC-side phone-tagging settings in `<Seiri home>/bridge.json` (the portable home, i.e. next to `Seiri.exe`, or `SEIRI_HOME`). It does **not** write the app's `settings.json`. Models and thresholds are **inherited read-only** from `settings.json` by default. The tray has the full settings window. The WinUI app gets a "Phone tagging" section that shows status and **opens the bridge settings window** (starts the bridge if needed) — one editor, no second WinUI form. Android settings live in the app (`Settings → Tag on PC`). Re-tag policy is **merge by default**, with **replace** available as a setting on both sides (independent, because write-back happens on the phone and backup writes happen on the PC). |
| D14 | **Android access (when the feature is on).** Collections top bar: a computer/devices `IconButton` immediately **left of** the existing settings icon; while a job runs it shows a small progress ring or badge. Collections also gets a progress bar that reuses the index-bar component, shown only while a job is active, labelled e.g. "Tagging on PC · 340/1300"; tapping the bar or the icon opens the **Tag on PC** status screen. Starting a job stays in the selection menu and the album overflow. The notification shows the same progress and opens the same screen. **When the feature is off, none of this chrome is shown**; the Settings overview still has a "Tag on PC" row so the user can turn it on. |

---

## 1. Ground truth from the code (read this before implementing)

### 1.1 Sidecar format (verified)

| Question | Answer | Source |
|---|---|---|
| File name | **`<stem>.txt`** next to the image: `foo.bar.jpg` → `foo.bar.txt`. **Not** `foo.jpg.txt`. | Desktop `SidecarFormat.SidecarRelative` = `Path.ChangeExtension(rel, ".txt")`; Android `SidecarFiles.fileFor` (strip last extension, add `.txt`) |
| Collision | `a.jpg` and `a.png` in one folder share `a.txt` (on both apps). The bridge/Android must detect this (§8, item 12). | same |
| Encoding | UTF-8. Desktop writes **no BOM** (`File.WriteAllText`) via tmp-file + `File.Move(overwrite)` (`SidecarStore.AtomicWrite`). Android reads UTF-8, strips a BOM, tolerates `\r`. | `SidecarStore.cs`, `SidecarParser.kt` |
| Line endings | Desktop: `Environment.NewLine` → **CRLF on Windows**, no trailing newline. Android writes **LF** with a trailing newline. Both read either. | `SidecarFormat.Format`, `SidecarSerializer.kt` |
| Layout | Line 1 `rating: <general|sensitive|questionable|explicit>` · optional `character: a, b` · then general tags. Desktop can additionally emit `copyright:`, `artist:`, `meta:` lines (order: rating, character, copyright, artist, meta, then general). | `SidecarFormat.PrefixedCategories` |
| Separator | `", "` default (`AppSettings.SidecarFormat = "comma-space"`; alternatives `"comma"` and `"newline"` — general tags only). Prefixed lines always `"prefix: a, b"`. | `JoinNames` |
| Tag names | Canonical form = trim, lowercase, `_`→space (`TagDisplay.ToCanonical`). Desktop `WriteUnderscores` (default false) writes spaces back as `_`. Kaomoji (`^_^`, `0_0`…) keep their underscores on desktop. | `TagDisplay.cs` |
| Tag order | Android contract: file order is preserved; **new tags are appended at the end**. Desktop re-tag with overwrite **replaces the whole file**. | `AGENTS.md`, `ShellViewModel.TagItemsAsync` ("Existing sidecar tags will be replaced") |

Example the bridge must produce for an Android client (LF, trailing newline):

```
rating: general
character: hatsune miku
1girl, solo, long hair, twintails, smile
```

### 1.2 How each app decides "tagged / untagged" (verified — the two differ slightly)

- **Android:** `tag_status:untagged` ⇒ SQL `items.sidecar_path IS NULL` (`SearchSql.kt`). I.e. **no `.txt` file exists**. A `.txt` that exists but parses to 0 tags still counts as *tagged* (badge shows 0). `MediaRepository.untaggedIds(scope)` returns the ids; `ItemSelection.select(ids)` accepts ids that aren't loaded in the grid, so "select 1,300 untagged out of 14,000" already works.
- **Desktop:** DB column `tag_count`; filter "untagged" = `tag_count = 0`. `TaggingService.RunAsync` additionally skips an item when `TagCount == 0 && sidecar file exists && TagError == null` (empty sidecar = deliberately empty).
- Consequence: after PC tagging, **always write a `.txt`, even if the model returns nothing** (write the rating line or an empty file), otherwise the item stays "untagged" and is re-selected forever.

### 1.3 Things that contradict the original assumptions

1. **The tagger worker is not "invoked by the LibraryWatcher".** `LibraryWatcher` only triggers library rescans (and is *paused* while tagging). The worker is a **child process** started per tagging run by `TaggerWorkerClient` (in `Seiri.App/Services/`, i.e. inside the WinUI project — **not reusable by another exe as-is**).
2. `TaggerWorkerClient.ResolveExePath()` hard-codes `AppContext.BaseDirectory + "Seiri.TaggerWorker.exe"`. The App's csproj has two MSBuild targets (`CopyTaggerWorker`, `CopyTaggerWorkerOnPublish`, ~lines 78–117) that copy the worker next to `Seiri.exe`. The bridge needs the same.
3. The worker takes **a file path**, not bytes (`TaggerTag { Id, Path }`), and decodes with GDI+ then WIC fallback. It loads **every enabled model at `hello`** (1.26 GB for EVA02), so cold start is expensive: keep the worker **warm for the whole queue**, not per image. It never writes sidecars or opens `seiri.db`.
4. **Settings are portable**, not in `%APPDATA%`: `PortableAppHome` → `settings.json`, `libraries.json`, `models/`, `logs/` live **next to `Seiri.exe`** (or in `SEIRI_HOME`). The bridge must resolve the same "home" to reuse models and thresholds. `JsonSettingsStore.Save` is a plain non-atomic `File.WriteAllText`, so the bridge must **read-only, with retry** and never write `settings.json`.
5. `AppSettings.TagBatchSize` exists but is **never read anywhere**; `TaggingService` tags **one image at a time** (worker serialises with a gate). Don't promise batch throughput; benchmark on the real PC (§10).
6. **Android sidecar parser does not understand `copyright:` / `artist:` / `meta:` lines.** It treats them as general text, so `copyright: foo, bar` becomes the bogus tags `copyright: foo` and `bar`. Today's WD v3 models probably only emit rating/general/character (**[verify]** against `selected_tags.csv` categories), but PixAI or custom models may emit others. ⇒ Bridge uses an **Android profile** (fold or drop those categories). Optional later fix on Android: teach parser/serializer about them (Phase 7).
7. Kaomoji: desktop keeps `^_^`; Android `TagNormalizer` turns `_` into a space (`^ ^`). Harmless for the bridge, but document it; don't "fix" in this project.
8. **`Seiri.slnx` references `Seiri.Tests/Seiri.Tests.csproj` which is not in the repo** (dangling reference). Phase 0 either removes the reference or Phase 1 creates the project.
9. **Android `targetSdk = 37` (minSdk 35)** ⇒ Android 17 local-network protection applies: *every* LAN TCP/UDP/mDNS/`NsdManager` use needs `ACCESS_LOCAL_NETWORK` (runtime permission), or the NSD system picker. The manifest has neither. **Even a manual IP connection needs it.** Docs: https://developer.android.com/privacy-and-security/local-network-permission .
10. **No HTTP library on Android** (no OkHttp/Ktor in `libs.versions.toml`). `HttpURLConnection` can't send `PATCH`, hence `PUT` for resumable uploads.
11. **Android `AGENTS.md` says "commit to master and push"** and requires `./gradlew assembleRelease assembleDebug testDebugUnitTest lint` before committing, "no dead code / half-connected features". This plan uses a feature branch per phase, merged to master only when the phase is wired end to end. CI exists (`.github/workflows/build.yml`) — keep pushes frugal (the user cares about GitHub Actions usage): develop locally, push once per phase.
12. Android already has WorkManager 2.12 with a working foreground-worker pattern (`FileJobWorker`: channel, `ForegroundInfo` with `FOREGROUND_SERVICE_TYPE_DATA_SYNC`, cancel `PendingIntent`, `WorkerFactory` in `SeiriWorkerFactory`; manifest merges `SystemForegroundService` with `dataSync`; `POST_NOTIFICATIONS` + `FOREGROUND_SERVICE*` already declared). Copy that pattern.
13. Android already holds **`MANAGE_EXTERNAL_STORAGE`** and writes sidecars with plain `java.io.File` into any shared folder (`FileSidecarStore`). So scoped-storage write access to Reddit/Instagram/Download folders is **already solved** as long as the folder is in shared storage (not `Android/data/<pkg>`).
14. Desktop uses a single-instance mutex `Local\Seiri.SingleInstance` for the app only; nothing prevents a second tagger process today (hence D9).

### 1.4 Useful existing building blocks

Desktop (`fix/stowed-exception-measure-reentrancy`):
- `Seiri.Core`: `SidecarFormat` (Format/Parse), `TagDisplay`, `TaggerProtocol` (+`TaggerHello/Tag/Ok/Fail/Ready/Fatal`), `AppSettings`, `ModelCatalogEntry.Thresholds(ThresholdPreset)`, `ModelCatalog.BuiltIn`, `MediaExtensions.Images/Videos` (images: jpg jpeg png webp gif bmp tif tiff jxl avif heic heif), `GeneratedLayout`, `AppLog`, `IAppHome`.
- `Seiri.Infrastructure`: `PortableAppHome`, `JsonSettingsStore`, `SidecarStore.AtomicWrite`, `ModelDownloader` (`IsInstalled(home, entry)`), `ContentHasher` (SHA-256 hex lowercase pattern).
- `Seiri.Onnx`: `CpuImageLoader`, `OnnxTagger`. `Seiri.TaggerWorker/Program.cs`: `--home`, `--provider`; ops `hello`/`tag`/`cancel`/`bye`; replies `ready`/`decoded`/`ok`/`fail`/`fatal`.
- `Seiri.App/Services/TaggingService.cs`: the loop with crash-restart logic (`MaxRestartsPerJob = 5`), hello construction from presets. This is the logic to extract.
- `Directory.Build.targets`: patches `Microsoft.Data.Sqlite.dll` after Build/Publish (unpackaged apps crash on `ApplicationData.Current` otherwise). **Any new project that uses SQLite inherits this repo-wide**; don't remove it.
- Targets: `net10.0-windows10.0.26100.0`, platforms x64 + ARM64, `RuntimeIdentifier` win-x64/win-arm64, `WindowsPackageType=None`.

Android (`master`):
- Modules: `app`, `core:{model,tags,data,ui}`, `feature:{albums,album,viewer,onboarding,settings,search}`.
- `core:tags`: `SidecarFiles`, `SidecarParser`, `SidecarSerializer`/`SidecarDocument` (`add(category, names)` appends unique), `TagNormalizer`.
- `core:data`: `MediaRepository` (`untaggedIds`, `saveSidecar`, `refresh`, `item`, `allIdsInAlbum`, `enqueueRelocate` as WorkManager example), `SidecarEditor.save` (stamp check, atomic write, Room diff), `FileSidecarStore`, `LibraryIndexer` (detects sidecar mtime/size changes ⇒ incremental reindex), `UserPreferences` (DataStore), `db/SeiriDatabase` (Room v3, real migrations, `seiri-index.db`), `FileJobWorker`.
- UI: `core/ui/SelectionBar.kt` (has `onSelectUntagged`), `FileActionHost.kt` + `ItemActionController` / `ActionPrompt` (sealed prompts rendered by the host), `feature/album/AlbumScreen.kt` (`selectUntagged()`), `feature/search/SearchViewModel`, settings screens + routes in `app/.../ui/Routes.kt` + `SeiriNavHost.kt`.

---

## 2. Architecture

```mermaid
flowchart LR
  subgraph Phone["Android Seiri (Kotlin/Compose)"]
    UI["SelectionBar: Tag on PC\nConfirm sheet\nSettings: PC tagging"]
    WM["BridgeJobWorker\n(WorkManager, foreground dataSync)"]
    PX["ProxyEncoder\nImageDecoder -> 448px PNG"]
    API["BridgeApi\nHttpsURLConnection + SPKI pin"]
    WB["SidecarWriteBack\nMediaRepository.saveSidecarsBatch\n(SidecarEditor.save)"]
    DB[("BridgeDatabase\nseiri-bridge.db\njobs, items, PCs")]
    KS[("Keystore-wrapped\ndevice tokens")]
    UI --> WM
    WM --> PX --> API
    API --> WB
    WM <--> DB
    API --- KS
  end

  subgraph PC["Windows PC"]
    subgraph Bridge["Seiri.Bridge.exe (tray)"]
      HTTP["Kestrel HTTPS\n/v1/* + auth + LAN-only filter"]
      PAIR["Pairing + DeviceStore"]
      ENG["JobEngine\nqueue, spool, result cache"]
      GATE["GpuGate\n(fullscreen pause, idle unload,\nkeep-awake)"]
      BK["BackupStore\n(optional)"]
      MDNS["mDNS advertiser\n_seiribridge._tcp"]
      TRAY["Tray UI\npair, devices, queue, settings"]
    end
    LIB["Seiri.Tagging (new shared lib)\nTaggerWorkerClient, TaggerRunner,\nTaggerLease, TaggerHelloFactory"]
    W["Seiri.TaggerWorker.exe\n(ONNX, DirectML/CPU)"]
    APP["Seiri.exe (WinUI app)\n(optional, may be running)"]
    HOME[("Seiri home\nsettings.json, models/, logs/\nbridge/ (bridge.db, cert, spool)")]
    LOCK{{"tagger.lock\n(one tagger at a time)"}}
    HTTP --> PAIR
    HTTP --> ENG
    ENG --> GATE --> LIB --> W
    ENG --> BK
    TRAY --> PAIR
    LIB -. takes .-> LOCK
    APP -. takes .-> LOCK
    APP --> LIB
    W --> HOME
    Bridge --> HOME
  end

  API == "HTTPS on LAN (TLS pinned, bearer token)" ==> HTTP
  MDNS -. "LAN mDNS / manual IP" .-> API
```

### 2.1 Desktop solution layout (target)

```
Seiri.slnx
  Seiri.Core            (existing, net10.0)           + small additions (BridgeSidecarProfile? see §6.4)
  Seiri.Infrastructure  (existing, net10.0)           PortableAppHome, JsonSettingsStore, SidecarStore, ModelDownloader
  Seiri.Onnx            (existing, net10.0-windows)
  Seiri.TaggerWorker    (existing, WinExe)             unchanged
  Seiri.Tagging         (NEW, net10.0)                 TaggerWorkerClient (moved), TaggerHelloFactory, TaggerRunner, TaggerLease
  Seiri.App             (existing, WinUI)              now references Seiri.Tagging; TaggingService uses TaggerRunner + TaggerLease
  Seiri.Bridge          (NEW, net10.0-windows10.0.26100.0, WinExe, UseWindowsForms + FrameworkReference Microsoft.AspNetCore.App)
  Seiri.Bridge.Tests    (NEW, xunit)
  Seiri.Tests           (dangling reference in slnx today: create or remove, Phase 0/1)
```

Why a separate project and not a mode of `Seiri.App`: WinUI 3 has no tray API, the full app is heavy (WindowsAppSDK self-contained), and the user wants the PC side usable **without opening the gallery**. Why WinForms for the tray: smallest dependency surface for an unpackaged `NotifyIcon`; no WinAppSDK needed.

### 2.2 Coexistence rules (app + bridge on the same PC)

1. **Shared home.** Home resolution order for the bridge: `--home` arg → `SEIRI_HOME` env → folder containing `Seiri.exe` next to `Seiri.Bridge.exe` (recommended install: bridge shipped in the same folder as the app, same as the worker) → bridge's own folder (standalone mode, own `models/`, with a "Download model" button using `ModelDownloader`).
2. **Read-only on app files.** Bridge reads `settings.json` (retry 3× on `IOException`/partial JSON), reads `models/`, never writes either. All bridge state lives in `<home>/bridge/` (`bridge.json`, `bridge.db`, `cert.pfx`, `spool/`, `results/`, `logs/`).
3. **One tagger at a time:** `TaggerLease` = exclusive lock file `<home>/tagger.lock` (open `FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None`, write `{pid, owner:"app"|"bridge", since}` for diagnostics; poll every 500 ms with cancellation). Not a named `Mutex` (thread affinity, async-hostile) and not a named `Semaphore` (not released if the process dies). The app takes it in `TaggingService.RunAsync` (UI shows "Seiri Bridge is tagging for *moto g45* — waiting"); the bridge takes it for the duration of one *job slice* (up to N images or until queue empty), then releases so the app can interleave.
4. **Only the bridge's own worker process** runs for bridge jobs (own `TaggerWorkerClient` instance). Two workers never run concurrently (GPU/VRAM + the 1.26 GB model).
5. **Bridge never writes into libraries.** If backup is enabled, backups go to the *backup root* (a normal folder). The user may add that folder as a library in the full app; its `LibraryWatcher` then imports the `.txt` files the bridge wrote (the watcher ignores the app's own `thumbnail` / `seiri-thumbnail` folder; the bridge never walks that).
6. **Single instance:** `Local\Seiri.Bridge.SingleInstance` named mutex; a second launch just opens the tray window of the first (`--show`).

---

## 3. Discovery and pairing

### 3.1 Discovery
- **Always available fallback:** manual `host[:port]` entry (default port `47821`, configurable). Remember last IP.
- **mDNS / DNS-SD:** service type `_seiribridge._tcp`, instance = PC name, TXT: `v=1` (protocol max), `id=<bridgeId GUID>`, `name=<display name>`, `fp=<first 8 hex of SPKI sha256>`.
  - PC side [verify before choosing]: Windows' built-in `DnsServiceRegister`/`DnsServiceDeRegister` (dnsapi.dll, P/Invoke; Windows 10 2004+) avoids an extra dependency; a NuGet mDNS library is the alternative. Make the advertiser an interface (`IDiscoveryAdvertiser`) so it can be swapped.
  - Android side: `NsdManager`. With targetSdk 37 either (a) declare + request `ACCESS_LOCAL_NETWORK` and use plain discovery, or (b) use `DiscoveryRequest.FLAG_SHOW_PICKER` (system picker, no permission; the grant persists per service). **Plan: (a)** because manual-IP and the actual HTTPS calls need the permission anyway; keep (b) in mind as a denial fallback.
  - Match a paired PC to a discovery result by `id` (IP can change with DHCP); fall back to last known IP.
- Tailscale/away-from-home: not in scope; works unchanged if the user types the PC's Tailscale IP and the bridge's LAN filter is told to allow `100.64.0.0/10` (setting, default off).

### 3.2 Pairing flow (6-digit code bound to the TLS certificate)

1. PC tray → **Pair a phone**. Bridge opens a *pairing window* for 120 s, generates a 6-digit code from a CSPRNG, and shows: code (`123-456`), PC name, IPv4 address(es) + port, short fingerprint. (Later: QR with `seiribridge://pair?h=<ip>&p=<port>&c=<code>&fp=<spkiSha256>`; QR scanning on Android is optional, Phase 5, via the Play-services code scanner or by typing the code.)
2. Phone → Settings → PC tagging → **Add PC** → pick discovered PC or type IP → type code. The phone connects over TLS **accepting the unknown cert once**, computes `spki = SHA-256(SubjectPublicKeyInfo of server leaf)`.
3. `POST /v1/pair` body: `{ deviceName, platform:"android", appVersion, clientNonce(16 B b64), proof: b64(HMAC-SHA256(key=UTF8(code), msg="cli"||clientNonce||spki)) }`.
4. PC recomputes with **its own** cert's SPKI and the live code. A MITM presenting its own cert has a different SPKI ⇒ proof mismatch ⇒ rejected, and the attacker never sees the code. 3 wrong attempts close the window (code is single-use anyway).
5. PC replies `{ deviceId, token (32 B random, b64url), bridgeId, bridgeName, protocol:{min,max}, serverProof: b64(HMAC(code, "srv"||clientNonce||spki)) }`. Phone verifies `serverProof`, then **pins `spki`** and stores token in Keystore-wrapped storage. PC stores only `SHA-256(token)`.
6. Optional per-device approval toggle in the tray ("ask me before accepting jobs from this phone"), default off.

### 3.3 Devices, revocation, multiples
- PC `devices` table: `deviceId, name, platform, tokenHash, createdAt, lastSeenAt, lastIp, revokedAt, allowBackup, requireApproval`. Tray → Devices → **Revoke** sets `revokedAt` and deletes the token hash; the next request from that phone gets `401 device_revoked` and the phone UI says "This PC removed this phone" with a *Re-pair* button.
- Phone **Forget PC** → best-effort `DELETE /v1/devices/me`, then deletes local pin/token.
- **Multiple phones → one PC:** jobs are namespaced by `deviceId`; a device can only list/read/cancel its own jobs. One FIFO queue, fair across devices (round-robin by device when several have pending items).
- **One phone → multiple PCs:** phone keeps a list of PCs (`bridge_pc` table: `bridgeId, name, spki, lastHost, lastPort, deviceId, isDefault`; token in Keystore store). "Tag on PC" uses the default PC; if more than one is reachable, the confirm sheet has a PC dropdown.

---

## 4. Security

| Area | Requirement |
|---|---|
| Transport | HTTPS only. Self-signed **ECDSA P-256** cert generated on first run (`CertificateRequest`), 10-year validity, stored as PFX whose random password is protected with DPAPI (`ProtectedData`, CurrentUser) under `<home>/bridge/`. Phone **pins the SPKI SHA-256** (custom `X509TrustManager`; hostname verification off because pinning replaces it). Reissuing the cert with the same key keeps the pin; a new key requires re-pairing. |
| Auth | Every endpoint except `GET /v1/info` (minimal public subset) and `POST /v1/pair` requires `Authorization: Bearer <deviceId>.<token>`. Constant-time hash compare. Failed auth: 401, per-IP limit 10 failures/min then 429 + 60 s backoff. |
| Network exposure | Listen on `IPAddress.Any:47821` **but** a connection middleware drops any remote that isn't loopback, RFC1918 (10/8, 172.16/12, 192.168/16), link-local, or (opt-in) `100.64/10`. IPv6: ULA/link-local only. Windows Firewall rule scoped to **Private profile + LocalSubnet** (§6.8). Detect a *Public* network profile and warn in the tray. |
| Pairing endpoint | Only works while a pairing window is open; attempts rate-limited; code never logged; proof-based (code never sent). |
| Limits | Declared and enforced: proxy ≤ 5 MB; original (backup) ≤ 500 MB (setting); ≤ 2,000 items per job; ≤ 3 open jobs per device; total spool cap (default 4 GB) and **free-disk check** (refuse if `free < incoming + 2 GB`). JSON bodies ≤ 2 MB. Request timeouts and `MinRequestBodyDataRate`. |
| Content checks | Never trust extension/MIME: sniff magic bytes (PNG/JPEG/WebP/GIF/BMP/TIFF/HEIC/AVIF). Proxies must be PNG or JPEG. Verify the declared SHA-256 after upload; mismatch ⇒ `hash_mismatch`, delete part file. Pixel cap (e.g. 100 MP) read from header before handing to the worker; worker crashes are already restarted (≤ 5/job) and the item marked failed. |
| Path safety | **Client names never become server paths.** Spool path = `bridge/spool/<jobId>/<itemKey>.png` where `jobId` is a server GUID and `itemKey` is validated `^[0-9a-f]{64}$`. Backup path (§6.7) is built from sanitized segments: strip `..`, drive letters, `:` (ADS), control chars, trailing dots/spaces, Windows reserved names (CON, NUL, COM1…); then `Path.GetFullPath` and **assert it starts with the backup root** (+ separator); cap total path length. |
| Secrets | Tokens only hashed on PC; Keystore-wrapped on phone (AES-GCM key in Android Keystore, ciphertext in DataStore/file). Never log tokens, codes, or full headers. Never in crash reports. |
| Privacy | Images never leave the LAN; proxy PNGs deleted right after tagging (unless backup). Result cache stores only `sha256 → tags JSON`. Tray shows "nothing leaves your network". |
| Android | `usesCleartextTraffic` stays false (default for target ≥ 28). `ACCESS_LOCAL_NETWORK` requested only when the feature is enabled. Bind sockets to the Wi-Fi `Network` (`ConnectivityManager`) so LAN calls never go over mobile data. |

---

## 5. Protocol / API (v1)

> **Contract ID: `seiri-bridge-contract/1.0`**
>
> This section is the shared contract between the two Antigravity projects. After Phase 0, both repos hold an identical copy of this plan at `docs/SEIRI_BRIDGE_PLAN.md`. **§5 must not drift:** if you add, rename, or remove an endpoint, field, header, or error code, bump this ID (`1.1` for additive changes, `2.0` for breaking ones), update `protocol.max` (and `min` if breaking) as in §5.7, and copy the updated §5 into the other repo's `docs/SEIRI_BRIDGE_PLAN.md` in the same change. Fixtures under `docs/seiri-bridge/fixtures/` are part of the contract and must be copied too.

Base: `https://<host>:47821/v1`. JSON UTF-8, camelCase. Header `X-Seiri-Protocol: 1` on every request. Dates ISO-8601 UTC. IDs: `jobId` = server GUID; `itemKey` = lowercase hex SHA-256 of the **proxy bytes**.

### 5.1 Endpoints

| Method + path | Auth | Purpose |
|---|---|---|
| `GET /info` | optional | Public subset: `{bridgeId, name, protocol:{min,max}, pairingOpen}`. Authenticated: adds `bridgeVersion, tagger:{ready, provider, models:[{id, sha256, preprocess, general, character}], modelSig, maxTags}, limits:{maxItemsPerJob, maxProxyBytes, maxOriginalBytes, tagInputEdge:448, uploadChunkBytes}, lease:{busyWith:null\|"app"\|"bridge"}, queue:{pendingJobs}, backup:{allowed:bool}` |
| `POST /pair` | none (pairing window) | §3.2 |
| `DELETE /devices/me` | yes | Unpair self |
| `POST /jobs` | yes | Create job (idempotent on `clientJobId`) |
| `GET /jobs/{jobId}` | yes | State + counts |
| `PUT /jobs/{jobId}/items/{itemKey}/proxy?offset=N` | yes | Resumable upload of one proxy |
| `HEAD /jobs/{jobId}/items/{itemKey}/proxy` | yes | Returns `Upload-Offset` (bytes already stored) |
| `GET /jobs/{jobId}/results?after=<seq>&limit=500` | yes | Incremental results |
| `POST /jobs/{jobId}/ack` `{upToSeq}` | yes | Phone has written results ≤ seq; PC may purge |
| `POST /jobs/{jobId}/cancel` | yes | Cancel now; open items, including the image in progress, are reported skipped/cancelled; finished results stay fetchable |
| `DELETE /jobs/{jobId}` | yes | Forget the job and all its spool/results |
| `PUT /jobs/{jobId}/items/{itemKey}/original?offset=N` + `HEAD` | yes | **Phase 6 only:** backup stage, same semantics as `proxy`. The first chunk (`offset=0`) requires `X-Content-SHA256`. Hash dedupe matches only files stored for the same device. |

No WebSocket/SSE in v1: polling `GET /jobs/{id}` every ~2 s plus `results?after=` is enough on a LAN and survives process kills. (SSE can be added later without breaking v1.)

### 5.2 Create job

Request:
```json
{
  "clientJobId": "6f1c0e4a-...-uuid",
  "source": { "albumPath": "Pictures/Reddit", "albumName": "Reddit" },
  "options": {
    "profile": "android",
    "backup": false,
    "policy": "merge"
  },
  "items": [
    { "itemKey": "9f86d081...(64 hex)", "ext": "jpg", "origName": "IMG_0001.jpg",
      "origBytes": 3412211, "proxyBytes": 48211, "width": 448, "height": 336 }
  ]
}
```
`options.policy` is `merge` (default) or `replace`. It is the phone's write-back policy, recorded on the job for history; the PC still returns a complete model sidecar in each result. The PC uses the same values when writing a backup `.txt` over an existing file.

Response `201` (or `200` with the existing job when `clientJobId` repeats):
```json
{
  "jobId": "b0b0...guid",
  "state": "uploading",
  "uploadChunkBytes": 1048576,
  "items": [
    { "itemKey": "9f86d081...", "state": "needUpload" },
    { "itemKey": "a1b2c3...",   "state": "haveResult" },
    { "itemKey": "deadbeef...", "state": "rejected", "error": "unsupported_type" }
  ]
}
```
`haveResult` = the PC result cache already has `(itemKey, modelSig)`; no upload needed (idempotency + cross-album/duplicate-file dedupe). Duplicate `itemKey` inside one job is allowed (several files with the same proxy bytes): upload once, results fan out by `itemKey` — the phone maps `itemKey → [mediaId…]`.

### 5.3 Upload
`PUT .../proxy?offset=0` body = bytes from `offset` to end (or a chunk of `uploadChunkBytes` for large files). Headers: `Content-Length`, optional `X-Content-SHA256` (whole file). Responses: `200 {offset, complete:false}`; at completion the server verifies SHA-256 and magic bytes ⇒ `{complete:true}` and the item becomes `queued`. Wrong offset ⇒ `409 {offset: <current>}` (client resumes from that). On resume after a process kill the client first does `HEAD`. Proxies are small so one request per image is the norm; the offset protocol exists for the backup stage and flaky Wi-Fi.
Tagging starts as soon as the first item is complete (pipeline); there is no separate "commit".

### 5.4 Job and item state machines

Job: `created → uploading → queued → running → completed | completedWithErrors | cancelled | failed | expired`
(`awaitingApproval` is inserted after `created` when the device has `requireApproval`.)
Item: `declared → uploading → queued → tagging → tagged | failed | skipped`  (`haveResult` jumps straight to `tagged`).

`GET /jobs/{id}`:
```json
{
  "jobId": "...", "state": "running",
  "counts": { "total": 1300, "uploaded": 1300, "tagged": 412, "failed": 3, "skipped": 0 },
  "queue": { "position": 0, "waitingFor": null },
  "lastSeq": 415,
  "modelSig": "wd-eva02...@9e768793:g0.35:c0.85:max128",
  "message": null
}
```
`queue.waitingFor` ∈ `null | "app" | "fullscreen" | "approval" | "model"` so the phone can say *why* nothing is happening ("Seiri on the PC is tagging", "PC is busy with a fullscreen game").

### 5.5 Results
`GET /jobs/{id}/results?after=412&limit=500`:
```json
{
  "lastSeq": 415,
  "done": false,
  "results": [
    { "seq": 413, "itemKey": "9f86d081...", "status": "tagged",
      "sidecar": "rating: general\ncharacter: hatsune miku\n1girl, solo, long hair, smile\n",
      "tagCount": 4, "rating": "general", "modelSig": "..." },
    { "seq": 414, "itemKey": "deadbeef...", "status": "failed",
      "error": "decode_failed", "message": "Could not decode image", "retryable": false }
  ]
}
```
`sidecar` is the **exact text to write** (profile applied on the PC). `tagCount` lets the phone show the badge without parsing. `modelSig` is stored for provenance (Phase 7) and shown in the job summary.

### 5.6 Errors
`{"error":{"code":"hash_mismatch","message":"...","retryAfterSec":null}}` with HTTP status. Codes: `unauthorized`, `backup_unavailable`, `device_revoked`, `pairing_closed`, `pairing_failed`, `protocol_unsupported`, `busy`, `too_many_jobs`, `too_large`, `unsupported_type`, `hash_mismatch`, `disk_full`, `not_found`, `model_missing`, `decode_failed`, `worker_crashed`, `cancelled`.

### 5.7 Versioning and compatibility
- `GET /info` → `protocol:{min,max}`; the phone sends the version it speaks. Within a major version only **additive** changes (new optional fields, new endpoints); unknown JSON fields are ignored on both sides.
- Phone refuses with a clear message if `bridge.max < app.min` ("update Seiri Bridge") or `app.max < bridge.min` ("update Seiri on this phone").
- Golden JSON fixtures live in `docs/seiri-bridge/fixtures/` in both repos (copied in Phase 0, part of `seiri-bridge-contract/1.0`) and are used by C# and Kotlin contract tests (§10).

---

## 6. PC side — `Seiri.Bridge`

### 6.1 Process model
Tray app, starts hidden (optional "start with Windows" via `HKCU\...\Run`, default off). Kestrel only listens while the tray app is running. When idle the process should be near zero CPU and **must not hold the model**: the tagger worker is started lazily on the first job and stopped after *N* idle minutes (default 2) to free RAM/VRAM.

### 6.2 Job engine
- **Persistence:** SQLite `<home>/bridge/bridge.db` (WAL): `devices`, `jobs`, `job_items(jobId, itemKey, state, spoolPath, error, seq)`, `results(itemKey, modelSig, json, createdAt)` (the **result cache**, keyed by content hash + model signature; default retention 30 days; also lets two phones/albums share work). Use `Microsoft.Data.Sqlite` via `Seiri.Infrastructure` (inherits the repo-wide SQLite probe patch).
- **Queue:** one worker loop; FIFO by job, round-robin by device. Pipeline: items become `queued` as uploads finish. Each tagged item produces a `results` row + increments `jobs.lastSeq`.
- **Recovery:** on start, items in `tagging` go back to `queued`; jobs `uploading` whose spool files exist continue; `HEAD` on the part file gives the offset. Part files older than 24 h without activity are deleted.
- **Spool:** `<home>/bridge/spool/<jobId>/<itemKey>.png` (+ `.part` while uploading). Deleted right after its result is stored (unless backup stage still needs the original, which is a separate file). Job folder deleted on `ack`+complete, `DELETE`, or expiry (7 days). Startup sweep removes orphans.
- **Model signature:** `modelSig` = for each enabled model `id@sha256(model.onnx)[:8]:g<general>:c<character>` + `max<MaxTags>` + merge strategy. SHA-256 comes from `ModelCatalogEntry.Files` for catalog models; for custom models compute once and cache in `bridge.json`.
- **Retry:** per item `Retryable` failures (worker `fail.retryable` or crash) → restart worker and retry once (mirrors `TaggingService`), `MaxRestartsPerJob = 5` per job, then fail the rest with `worker_crashed`.

### 6.3 Tagger configuration (matches the desktop app)
Build the `TaggerHello` the same way `TaggingService.RunAsync` does (lines that map `AppSettings.ModelPresets[entry.Id]` → `entry.Thresholds(preset)`), extracted in Phase 1 to `TaggerHelloFactory.Create(IAppHome, AppSettings, IReadOnlyList<ModelCatalogEntry>)`:
- Models = `ModelCatalog.BuiltIn` + `settings.CustomModels`, filtered to `EnabledModelIds` ∩ installed (`ModelDownloader.IsInstalled`) ∩ `Preprocess != "Clip224"` (same predicate as `ShellViewModel.IsTaggerEnabled`).
- `Provider = settings.ExecutionProvider` (`"Auto"` | `"CPU"` | DirectML variants per `ExecutionProviders.WantsDirectMl`) unless `bridge.json` overrides; `MaxTags = clamp(settings.MaxTags, 1, 128)`.
- Settings are re-read at **job start**, so changing models in the app takes effect for the next job. If no enabled+installed model ⇒ job state `failed`/`model_missing`, tray notification "Download a model in Seiri → Settings → Models".
- Phone-specific override in tray settings: "Use CPU for phone jobs" and "limit rate" (§6.5). Models and thresholds **inherit from the desktop app by default** (`inheritModelsFromApp = true` in `bridge.json`): the bridge re-reads `settings.json` at job start and never writes it. See §6.10.

### 6.4 Sidecar generation (the Android profile)
Produced by the existing `SidecarFormat.Format(IReadOnlyList<TagRecord>, AppSettings, string? rating)`, with a **copy of `AppSettings`** adjusted for the profile:
- `profile = "android"`: `SidecarFormat = "comma-space"`, `WriteUnderscores = false`, then post-process: `copyright`/`artist`/`meta` records are **folded into the general line** (alternative: dropped — default **fold**, because a copyright tag is still a useful search term), normalise line endings to `\n`, ensure a trailing `\n`. Result must byte-match what `SidecarSerializer.serialize` would produce for the same document (golden test in both repos).
- `profile = "desktop"`: use the user's own `AppSettings.SidecarFormat/WriteUnderscores`, CRLF, categories intact — used for **backup** copies.
- Put the profile logic in a tiny, unit-tested `SidecarProfiles` class (in `Seiri.Core` or `Seiri.Bridge`; if in `Seiri.Core` keep it pure). Do **not** change `SidecarFormat.Format` behaviour for the app.
- Empty model output still returns a sidecar (rating line, or empty string) so the phone's item stops being "untagged" (§1.2).

### 6.5 GPU scheduling, power
- **Fullscreen/game pause:** before each image, `SHQueryUserNotificationState`; if `QUNS_RUNNING_D3D_FULL_SCREEN` / `QUNS_BUSY` / `QUNS_PRESENTATION_MODE` and the setting "Pause while a fullscreen app is running" (default **on**) ⇒ wait (`queue.waitingFor = "fullscreen"`), re-check every 2 s. Never interrupt an in-flight image.
- **Priority:** after starting the worker set its process priority to `BelowNormal` (setting, default on). Optional throttle: "max images per minute" (default unlimited) for users who want the PC quiet. These are **settings, not guesses about what is fast** — the user tunes them.
- **Keep awake:** while a job is queued/running call `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` so the PC doesn't sleep mid-job; release when idle. (Display may still turn off.)
- **Lease yield:** `TaggerLease` is released every `K` images (default 200) or when the queue is empty, so the full app can run its own tagging.
- **Idle unload:** stop the worker after idle timeout (default 2 min); first job after that pays the model-load cost (show "Loading models…" via `queue.waitingFor = "model"`).

### 6.6 Tray UI (WinForms)
- Tray icon states: idle / pairing open / tagging (with %) / paused (reason) / error.
- Menu: **Pair a phone**, **Devices…**, **Queue…**, **Settings…**, **Open Seiri**, **Open logs**, **Quit**.
- *Pair a phone* window: code, IP list, port, fingerprint, countdown, (later QR).
- *Devices*: name, platform, last seen, per-device toggles (allow backup, ask before accepting jobs), **Revoke**.
- *Queue*: jobs (device, album, counts, state, waiting reason), cancel/clear, "tagged today".
- *Settings* window: the full list in §6.10, including enable, port, devices/revoke, merge/replace, GPU pause, low priority, keep-awake, backup + root, temp cleanup, and inherited models/thresholds. Also: firewall status + "Fix", "Download model" (standalone mode only), log level, "Open settings folder".
- Toast notifications on: job finished (with counts), model missing, disk low, firewall blocked, public network warning.
- Command line: `--settings` (or a second-instance handshake) brings the settings window to the front. The WinUI app uses this from its "Phone tagging" section (§6.10).

### 6.7 Backup (Phase 6, optional)
- Gate: global "Allow backups from phones" (default **off**) + per-device `allowBackup` + a **backup root** folder (user chosen) + quota (default: stop and warn below 5 GB free). Backup disabled, device not allowed, or a missing/empty backup root returns HTTP 403 `backup_unavailable` (not `unauthorized`). `GET /info` reports `backup.allowed=false` in those cases.
- Layout: `<BackupRoot>\<DeviceName>\<albumRelPath>\<fileName>` where `albumRelPath` = the album's path relative to the phone's shared storage root (e.g. `Pictures\Reddit`, `DCIM\Instagram`, `Download`), **sanitized** per §4. Using the relative path (not just the leaf name) avoids two different albums both called `Download`.
- **Dedupe:** `backup_index(sha256_original, relPath)` in `bridge.db`. If the same hash is already stored **for the same device** ⇒ skip upload (`state:"stored"`) and record the new path as an alias (don't copy twice). A dedupe hit never returns or rewrites another device's file. Same name, different hash ⇒ `name (2).ext` (or `name~<hash8>.ext`). The first chunk (`offset=0`) requires `X-Content-SHA256`.
- The `.txt` next to each backed-up image is written with the **desktop** profile via `SidecarStore.AtomicWrite`, so the copy is a ready-to-open Seiri library. If a `.txt` already exists there, apply the job's stored `options.policy` (**merge**: parse + append unique tags, keep file order; **replace** overwrites). If the job has no policy, fall back to `retagPolicy` in `bridge.json` (default **merge**). The tray offers "Open backup folder"; adding it as a library in the full app is manual (the bridge never edits `libraries.json`).
- Originals are uploaded **after** tagging completes for that item, with lower priority, resumable (`PUT …/original?offset=`), verified by SHA-256, `fsync` + atomic move into place.

### 6.8 Windows Firewall / network
- On first start (and via tray "Fix firewall"): check for rule `Seiri Bridge`; if missing, show one explanatory dialog then run an elevated (`runas`) `netsh advfirewall firewall add rule name="Seiri Bridge" dir=in action=allow program="<full path to Seiri.Bridge.exe>" protocol=TCP localport=<port> profile=private remoteip=localsubnet`. One UAC prompt, once. Keep the rule keyed to the exe path (re-run after the user moves the folder).
- If the active network profile is **Public**, Windows will not accept the traffic: tray warning "Your network is set to Public. Switch it to Private in Windows settings".
- Re-advertise mDNS and re-evaluate bind addresses on `NetworkChange.NetworkAddressChanged`.

### 6.9 Logging
`<home>/bridge/logs/bridge-YYYYMMDD.log`, rolling, no secrets. Reuse `AppLog` patterns; the worker keeps writing its own `<home>/logs/seiri.log` (it already receives `--home`).

### 6.10 PC settings (ownership, file, and the desktop app)

The bridge has to run **without** the full WinUI app, so it owns its settings. They live in **`<Seiri home>/bridge.json`** — the portable home next to `Seiri.exe` (or `SEIRI_HOME`), not in the app's `settings.json`. Device list, tokens and job history stay in `<home>/bridge/bridge.db`. The bridge **never writes** `settings.json` or `libraries.json` (it already retries a read-only load of `settings.json`).

**Why the WinUI app opens the bridge window instead of editing the file itself.** The tray must have a complete settings UI anyway. A second WinUI form that writes the same JSON would be two editors, and `JsonSettingsStore` already shows that plain `File.WriteAllText` is easy to race. One editor keeps this simple. The file is still shared in the sense that it sits next to `Seiri.exe` and the app can *read* it for status.

**WinUI "Phone tagging" section** (add a `SettingsCard` on `Seiri.App/Views/SettingsPage.xaml`, after the existing Models / tagging cards is a natural place):
- Status: bridge installed? running? listening? last job? number of paired phones.
- Buttons: **Open Bridge settings…** (start `Seiri.Bridge.exe --settings` if needed, or signal the running instance), **Start / Stop accepting jobs** (optional shortcut that writes `enabled` only if we can do it safely via the running bridge; otherwise just open settings), **Open Seiri Bridge**.
- If the bridge exe is missing: short text "Install Seiri Bridge next to Seiri.exe" and no broken toggles.
- Do **not** duplicate port, backup path, device revoke, etc. in XAML.

The tray settings window is the place that edits every key below. Defaults are listed; do not invent different ones.

| Key | Default | Notes |
|---|---|---|
| `enabled` | `false` | Accept jobs / listen. Off until the user turns it on (or it turns on when they first click **Pair a phone**). |
| `startWithWindows` | `false` | `HKCU\...\Run`. |
| `port` | `47821` | Restart the listener after a change. |
| `allowTailscale` | `false` | Adds `100.64.0.0/10` to the LAN filter. |
| Devices | (none) | Stored in `bridge.db`. UI: name, platform, last seen, **Revoke**, `requireApproval` (default false), `allowBackup` (default = global backup flag). |
| `retagPolicy` | `"merge"` | `merge` or `replace`. Fallback when a job has no stored `options.policy`. Backup `.txt` files use the job's policy. The phone has its own write-back setting. |
| `pauseOnFullscreen` | `true` | Pause tagging while a fullscreen game/app is running (§6.5). |
| `lowPriority` | `true` | Worker process at `BelowNormal`. |
| `keepAwakeDuringJobs` | `true` | `SetThreadExecutionState` while a job is queued or running. |
| `maxImagesPerMinute` | `0` | `0` = unlimited. |
| `idleUnloadMinutes` | `2` | Stop the worker and free VRAM after this idle period. |
| `backupEnabled` | `false` | Global "allow backups from phones". A job also needs per-device `allowBackup` and a phone-side request. |
| `backupRoot` | unset | Folder picker; required before any backup starts. |
| `backupMinFreeGb` | `5` | Pause and warn when free space falls below this. |
| Per-album backup | — | **Not a PC setting.** The phone decides per album / per job (`options.backup`). |
| `deleteSpoolAfterAck` | `true` | Delete proxy/original spool files once the phone has acked results. |
| `expireJobsAfterDays` | `7` | Sweep leftover jobs, spool and un-acked result files. Startup also removes orphans. |
| `resultCacheDays` | `30` | Retention for the `itemKey + modelSig` result cache. |
| `spoolCapGb` | `4` | Plus the free-disk check in §4. |
| `spoolDirectory` | `<home>/bridge/spool` | Optional override. |
| `inheritModelsFromApp` | `true` | Read enabled models, per-model thresholds (`ModelPresets`), `ExecutionProvider`, and `MaxTags` from the app's `settings.json` at **job start**. |
| `providerOverride` | `null` | When set (e.g. `"CPU"`), overrides inherited `ExecutionProvider` for phone jobs only. "Use CPU for phone jobs" in the tray sets this. |
| `logLevel` | `"info"` | Never log tokens, pairing codes, or Authorization headers. |

If `inheritModelsFromApp` is true and no model is enabled or installed, the job fails with `model_missing` and the tray tells the user to download one in Seiri → Settings → Models (or the standalone "Download model" button).

---

## 7. Android side

### 7.1 New module and wiring
New Android library module **`:core:bridge`** (package `com.akoshreyu.seiri.bridge`), depends on `:core:data` + `:core:tags`. Add to `settings.gradle.kts`, `app/build.gradle.kts`, and `feature/settings` / `feature/album` / `feature/search` as needed. Own Room database `seiri-bridge.db` (**separate from `seiri-index.db`**, so no migration risk to the library index and job state isn't wiped if the index is rebuilt).

Components:
| Class | Role |
|---|---|
| `BridgeProtocol.kt` | `kotlinx-serialization` DTOs (plugin + lib already in the catalog) matching §5; ignore-unknown-keys |
| `BridgeApi` | Thin client over `HttpsURLConnection`: SPKI-pinned `SSLContext`, `Authorization` header, `setFixedLengthStreamingMode` for `PUT`, sockets bound to the Wi-Fi `Network` |
| `PairedPcRepository` | `bridge_pc` table + Keystore-wrapped tokens (AES-GCM key in Android Keystore) |
| `PcDiscovery` | `NsdManager` wrapper (Phase 5); manual IP always works |
| `LocalNetworkPermission` | Manifest `ACCESS_LOCAL_NETWORK`, runtime request flow, status check |
| `ProxyEncoder` | `ImageDecoder` → target size so **longest edge = 448** (never upscale — matches desktop `min(1, 448/max(w,h))`), first frame for animated formats, **flatten alpha onto white** (matches `ImageResize.FlattenBgraToRgb`), encode **lossless PNG** (deterministic ⇒ stable `itemKey`; switchable to JPEG q95 if PNG is measured too large). Output is in memory or `cacheDir/bridge/<jobId>/` only. **The MediaStore original is never resized, recompressed, or overwritten.** |
| `BridgeJobPlanner` | selection → job items: drop videos (count them), drop missing files, **group by (folder, stem)** and keep one per collision (§8-12), snapshot each target sidecar's `mtime/size` + whether it existed |
| `BridgeJobWorker` | `CoroutineWorker`, modelled on `FileJobWorker` (channel `seiri_bridge_jobs`, `ForegroundInfo` type `DATA_SYNC`, cancel `PendingIntent`); registered in `SeiriWorkerFactory` |
| `SidecarWriteBack` | applies results: merge/replace policy, conflict handling, calls `MediaRepository.saveSidecarsBatch` |
| `BridgeDatabase` | `bridge_job(id, clientJobId, pcId, serverJobId, state, albumPath, optionsJson, createdAt, ackedSeq)`, `bridge_job_item(jobId, mediaId, path, itemKey, state, error, sidecarSnapshot…)` |

### 7.2 Access, status chrome, and confirm UX

Grounded in the real Collections and Settings UI (`feature/albums/.../AlbumsHomeScreen.kt`, `feature/settings/.../SettingsScreen.kt`). **When `bridge_enabled` is false, add no extra chrome** — no top-bar icon, no progress bar, no album overflow item, no selection-menu item. The only always-visible entry is the Settings overview row, so the user can turn the feature on.

#### 7.2.1 Collections top bar (icon left of Settings)
`AlbumsHomeContent` today: a `TopAppBar` whose title is `app_display_name` in Lora Bold 24.sp, and whose `actions` contain a single `IconButton` with `Icons.Outlined.Settings` (`onOpenSettings`). The same settings-only actions row is repeated on the "On this device" (`showAll`) top bar.

When the feature is **on**, insert a second `IconButton` **immediately before** the settings button on **both** of those bars (main Collections and "On this device"). Do not add it to album or Photos top bars.
- Icon: `Icons.Outlined.Computer` (or `Icons.Outlined.Devices` if Computer is unavailable in the current icons set). Content description: "Tag on PC".
- While a job is active: overlay a small `CircularProgressIndicator` (stroke ~2.dp, size ~16–20.dp, `primary`) on the icon, or a tiny count badge at the bottom-end. Keep the touch target a standard `IconButton`.
- Tapping it navigates to the **Tag on PC** status screen (`TagOnPcRoute`).

#### 7.2.2 Collections progress bar (reuse the index bar)
`IndexProgressBar` is a *private* composable in `AlbumsHomeScreen.kt`. It is the first `LazyColumn` item (`key = "index_progress"`) on the main Collections list, and it also sits above the "On this device" grid. It uses `AnimatedVisibility(visible = status.showLine)` where `IndexStatus.showLine` is `running && total > 0`. Visuals to match exactly:
- horizontal 16.dp, vertical 6.dp padding; a row with `labelMedium` + `FontWeight.Medium` in `primary` on the left, `labelSmall` in `onSurfaceVariant` on the right; 4.dp between the row and the bar
- `LinearProgressIndicator` height 6.dp, `RoundedCornerShape(3.dp)`, `primary` / `secondaryContainer`, `StrokeCap.Round`
- progress animated with `animateFloatAsState` + `ProgressIndicatorDefaults.ProgressAnimationSpec`

**Extract** a shared `HomeProgressBar(label, countLabel, fraction, visible, onClick, modifier)` into `core:ui` and keep `IndexProgressBar` as a thin wrapper (label stays "Indexing media…", count stays `R.string.index_progress` / `%1$s of %2$s indexed`). Add a sibling `TagOnPcProgressBar` on the Collections list:
- Visible only when the feature is on **and** a job is `preparing|uploading|running|paused` (not for a finished job).
- Label e.g. **"Tagging on PC"** (`labelMedium` / `primary`); count e.g. **"340/1300"** or "Paused · 340/1300".
- Place it **after** the index item (`key = "tag_on_pc_progress"`) so both can show at once if indexing and a job overlap; do not hide the index bar.
- The whole bar is clickable (ripple, no extra button) and opens `TagOnPcRoute`. The index bar stays non-clickable.
- Same extraction is reused on the "On this device" column, stacked under `IndexProgressBar`.

#### 7.2.3 Tag on PC status screen (`TagOnPcRoute`)
A new screen, not a settings page. Add `@Serializable data object TagOnPcRoute` in `app/.../ui/Routes.kt` and a `composable<TagOnPcRoute>` in `SeiriNavHost.kt`. Layout matches other sub-screens: `Scaffold` + `TopAppBar` with back, title "Tag on PC", and a settings `IconButton` in `actions` that navigates to `SettingsBridgeRoute`.

Body, in a `LazyColumn`:
1. **Current job** (or an empty state "No job running" with a one-line hint: "In an album, select photos and choose Tag on PC"). When a job is active: album name, PC name, state (preparing / uploading / tagging / paused / waiting for PC — use `queue.waitingFor` when the PC reports `app` / `fullscreen` / `model`), a linear bar and **340/1300**, counts (tagged / failed / skipped), **Pause** / **Resume**, **Cancel**. Pause is local: it stops the WorkManager worker without cancelling the PC job, so Resume can continue from `ackedSeq` / upload offset. Cancel confirms, then `POST /jobs/{id}/cancel`. A list of errors so far, each with **Retry** (builds a follow-up job of the failed `itemKey`s).
2. **Recent jobs** — finished or cancelled jobs with date, album, tagged/failed/skipped. A row action "Clear finished" (also available in settings). Tapping a finished job shows the same counts and a Retry-failed action if needed.
3. **PC connection** — default PC name, online/offline (last successful `/info` or discovery), last seen, "View PCs…" (jumps to the paired-PCs block in settings, or a small list if several are paired).
4. A `SettingsNavItem`-style row **Settings** as a shortcut to `SettingsBridgeRoute` (in addition to the app-bar gear).

Deep links: the job notification's content `PendingIntent` opens `MainActivity` at `TagOnPcRoute`. App-start reconcile (§7.3) can also land here if a job needs "Resume tagging job?".

#### 7.2.4 Starting a job (selection + album overflow)
These stay the *only* ways to start a job (the status screen does not start one):
1. `SelectionBar` gets `onTagOnPc: (() -> Unit)? = null` — a **"Tag on PC"** item in the existing ⋮ overflow, next to **"Select untagged"** (`R.string.selection_untagged`). Visible only when the feature is on and ≥1 PC is paired. Wire in `AlbumScreen` (+ its ViewModel) and `SearchScreen`/`SearchViewModel`.
2. The 1,300-of-14,000 case is unchanged: open album → long-press one photo → ⋮ → *Select untagged* → ⋮ → *Tag on PC*.
3. Album overflow **"Tag untagged on PC"** (MVP, not deferred): the album `LibraryTopBar` (`AlbumScreen.kt`, when `showBack`) today has `SortGroupMenu` + Search and **no overflow** (`MoreVert` / `DropdownMenu` are imported but unused). Add a `MoreVert` overflow next to Search, visible only when the feature is on and a PC is paired; the item runs `selectUntagged()` then opens the same confirm sheet. Do not put this item inside `SortGroupMenu`.

#### 7.2.5 Confirm sheet
New `ActionPrompt.ConfirmTagOnPc(...)` rendered by `FileActionHost`, same pattern as `AskFolder`: PC name + online status (dropdown if several PCs), **N images**, "M videos skipped", "K already have tags" plus a one-line policy hint ("New tags will be merged with existing ones" / "Existing tags will be replaced") with a one-tap override for this job, total original size and **estimated upload size** (real proxy sizes after prepare, or the median of the first 20), "Wi-Fi only" and "Only while charging" toggles (defaults from settings), "Back up originals to PC" toggle (Phase 6; default from album/global setting), **Start** / Cancel.

The proxy is built only after Start, in memory or under `cacheDir/bridge/<jobId>/`, and is deleted once the PC confirms the upload. **Originals on the device are never resized, recompressed, or overwritten** by this feature (only a sibling `.txt` is written).

#### 7.2.6 Notification
Follow `FileJobWorker`: channel, `ForegroundInfo` with `FOREGROUND_SERVICE_TYPE_DATA_SYNC`, Cancel action, `POST_NOTIFICATIONS`. Title "Tagging on PC", text "340/1300" (and the album name). Tapping the notification opens `TagOnPcRoute`. On completion: a notification with tagged/failed/skipped counts and a "Retry failed" action. Also surface a short in-app message through the existing `jobMessages` flow.

#### 7.2.7 Settings → Tag on PC (`SettingsBridgeRoute`)
Always listed in the Settings overview, even when the feature is off — that is how it gets turned on. Add a `SettingsNavItem` in `SettingsScreen.kt` under the existing **"SYSTEM & APP"** `SettingsCardGroup`, **above Misc** (Misc stays "Permissions, library stats, cache & maintenance"). Title "Tag on PC"; summary "Pair a PC, Wi-Fi only, backup". New route `SettingsBridgeRoute` in `Routes.kt`, composable in `SeiriNavHost.kt`, screen `SettingsBridgeScreen` in `feature/settings` built with the existing `SettingsCardGroup` / `SettingsSwitchItem` / `SettingsNavItem` / `SettingsDivider` from `SettingsComponents.kt`.

Groups and defaults:
- **Enable** — "Tag on PC" master switch, default **off**. Turning it on requests `ACCESS_LOCAL_NETWORK` and `POST_NOTIFICATIONS`; a denial leaves the switch off and explains why.
- **PCs** — paired list (name, online, last seen, set default, forget). **Pair a new PC** (discovered list in Phase 5; manual IP + 6-digit code in MVP).
- **When to run** — Wi-Fi only (default **on**), Only while charging (default **off**), "Open battery settings" shortcut.
- **If photos already have tags** — Merge (default) / Replace. Short copy: merge keeps hand-edited tags and appends new ones; replace overwrites the `.txt`.
- **Backup** (Phase 6) — default off, plus per-album toggles (`bridge_backup_albums`).
- **Jobs** — **Clear finished jobs** (deletes history rows; never deletes `.txt` files or an in-flight job).

Job history itself lives on the status screen, not here, so settings stay a settings page.

### 7.3 Job execution (WorkManager)
1. `enqueueUniqueWork("seiri-bridge-<localJobId>", ExistingWorkPolicy.KEEP, request)` with constraints: `NetworkType.UNMETERED` when Wi-Fi-only, `setRequiresCharging(true)` when chosen. (`UNMETERED` ≈ Wi-Fi; verify the target PC is on the same Wi-Fi by simply reaching it.)
2. Worker phases, each **idempotent and persisted** in `BridgeDatabase` so a kill at any point resumes cleanly:
   a. **Prepare:** for items in state `declared`, decode → proxy PNG into `cacheDir/bridge/<jobId>/<itemKey>.png`, compute SHA-256, mark `prepared`. Parallelism 2 (thermal/battery), `Process.THREAD_PRIORITY_BACKGROUND` like `LibraryIndexer`.
   b. **Create job on PC** (`POST /jobs`, `clientJobId` makes repeats safe) → server marks `needUpload|haveResult|rejected`.
   c. **Upload** needed proxies (`HEAD` for offset on resume; sequential or ≤ 3 parallel). Delete the local proxy once the server confirms.
   d. **Poll** `GET /jobs/{id}` (~2 s) and `GET /results?after=<ackedSeq>`; **write back** results in batches as they arrive (don't wait for the whole job), then `POST /ack`.
   e. Finish: summary notification; delete local proxies and the job's cache folder; keep the job row for the history list.
3. **Process-kill resilience (OnePlus):** WorkManager re-runs the worker; first step is reconcile (`GET /jobs/{id}` by stored `serverJobId`, `HEAD` partial uploads, resume results from `ackedSeq`). Also reconcile on app start (`SeiriApplication`/`MediaRepository.onAppVisible`) and offer "Resume tagging job?" if a job is `uploading|running` and no work is scheduled. Show an "Open battery settings" hint after the first job on a device where the worker was killed (detect via restarts counter). Do **not** auto-request battery-optimisation exemption.
4. **Foreground-service limits [verify]:** `dataSync` foreground services have a time cap on Android 15+ (system calls a timeout callback). Proxy mode keeps jobs short, but the worker must treat "stopped by the system" as a normal pause: state is persisted, re-enqueue and continue. Check WorkManager 2.12's stop-reason API for the timeout case.
5. **Network changes:** if the PC becomes unreachable mid-job, back off (exponential, capped) and keep the job `paused(offline)`; never mark items failed because of connectivity. Surface "PC not reachable" with Retry / Cancel.

### 7.4 Write-back (the important part)
Per result item `r` (mapped from `itemKey` to one or more local `mediaId`s):
1. If `r.status != tagged` → record `failed` with the reason (shown in the summary, retryable via "Retry failed").
2. Re-read current state of the target: media file exists? sidecar exists? Compare with the snapshot taken at prepare time (`existed`, `mtime`, `size`).
3. **Policy** when a sidecar already exists (setting `bridge_retag_policy`, default **merge**; the confirm sheet can override for this job). The usual entry points still target untagged photos, but a selection may include already-tagged ones.
   - *merge:* parse the existing file with `SidecarParser`, then `SidecarDocument.add(...)` the new rating / characters / general (appends unique, **preserves file order** per `AGENTS.md`), serialize. If the existing rating differs, keep the existing rating unless the user picked replace. Warn in the confirm sheet that hand-edited tags are kept.
   - *replace:* write the PC sidecar as-is (desktop-style overwrite). The confirm sheet already showed the warning.
   - If a sidecar **appeared or changed since the snapshot** (the user or another device tagged it during the job) ⇒ `skipped(conflict)`, never overwrite, even in replace mode. The user can retry those items later.
4. Write via **`SidecarEditor.save(itemId, mediaPath, text)`** (through a new `MediaRepository.saveSidecarsBatch(List<SidecarWrite>)`). It refuses if the Room stamp ≠ disk (returns `Conflict` and reloads the index instead of overwriting), writes `<stem>.txt.tmp` → fsync → atomic move, and updates `items`, `tags`, `item_tags`, FTS in one transaction. `Saved` ⇒ done; `Conflict` ⇒ re-evaluate once, then `skipped(conflict)`.
5. **Why a batch wrapper:** `MediaRepository.saveSidecar` (single) also does `searchGeneration.update`, `scope.launch { tagCatalog() }` and a full `untaggedByFolder()` query **per item**. For 1,300 results that is 1,300 catalog rebuilds. `saveSidecarsBatch` loops `editor.save` and publishes badges/untagged counts/`searchGeneration`/`tagCatalog()` **once per ~50 items and at the end**. (Measure first with a 1,300-item test; if it is already fast, keep the simple loop — only fix real problems.)
6. After the batch the album grid and "untagged" counters update through the existing flows (`tagBadges`, `untaggedCounts`). No extra `refresh()` is required; as a safety net, call `repository.refresh()` once at job end only if any `Conflict` happened (the indexer re-stats sidecars by mtime/size — `LibraryIndexer.contentChanged`).
7. **Never write for**: missing media, stem collisions already resolved by the planner, videos.
8. Write `.txt` even when `tagCount == 0` (§1.2).

### 7.5 Storage permissions
Already granted by the app's design (`MANAGE_EXTERNAL_STORAGE`, checked via `Environment.isExternalStorageManager()` in `PermissionsScreen`). Writing `<stem>.txt` next to images in `Pictures/Reddit`, `DCIM/Instagram`, `Download`, etc. works with plain `File` (`FileSidecarStore`). Not covered (and not visible to MediaStore anyway): `Android/data/<pkg>/…`. The planner must check `File.canWrite()` on the parent and report "can't write next to this file" instead of failing the whole job. **Do not use SAF.** MediaStore does not index `.txt`, so the `ContentObserver` won't fire — that's why write-back must publish through the repository (step 4–6), not wait for the observer.

### 7.6 Settings keys (DataStore, in `UserPreferences`)

| Key | Default | Notes |
|---|---|---|
| `bridge_enabled` | `false` | Master feature toggle. Off ⇒ no Collections chrome, no selection/overflow actions. |
| `bridge_wifi_only` | `true` | WorkManager `NetworkType.UNMETERED`. |
| `bridge_charging_only` | `false` | `setRequiresCharging(true)` when on. |
| `bridge_default_pc_id` | unset | Default paired PC. |
| `bridge_retag_policy` | `"merge"` | `merge` or `replace`. Used at write-back; confirm sheet can override per job. |
| `bridge_backup_default` | `false` | Global default for the confirm-sheet backup toggle (Phase 6). |
| `bridge_backup_albums` | empty set | Normalized album paths that opt in (or override) backup. |

Paired-PC records and tokens live in `PairedPcRepository` / Keystore, **not** in DataStore plaintext. "Clear finished jobs" is an action on `BridgeDatabase`, not a persisted key.

---

## 8. Other considerations (checklist the implementer must address)

1. **Videos.** Desktop tagging skips non-images (`item.Kind != MediaKind.Image`); do the same: planner drops videos and the sheet says "M videos skipped". *Later (Phase 7):* optional frame tagging — Android extracts 3 frames (`MediaMetadataRetriever`) → proxies → PC unions tags. Not in v1.
2. **GIF / animated WebP / animated AVIF.** Tag the **first frame** (desktop GDI+ does the same; Android `ImageDecoder` returns the first frame when asked for a `Bitmap`). Mention in UI help.
3. **HEIC / AVIF / WebP / JXL / TIFF.** Proxy-on-phone sidesteps Windows codec gaps (Windows needs optional codec extensions for HEIC/AV1; `CpuImageLoader` falls back from GDI+ to WIC only). If `ImageDecoder` can't decode a format (e.g. JXL on some Android builds **[verify]**), mark `skipped(unsupported)` on the phone — don't send. In the backup stage originals are stored as-is, so no decode needed on the PC.
4. **Very large batches / disk.** 14,000-image albums: the job limit is 2,000 items per job; the planner **chunks** a bigger selection into several jobs processed in sequence (still one notification, one summary). Phone proxies live in `cacheDir` (delete as soon as uploaded; refuse to start if `< 500 MB` free). PC refuses with `disk_full` when `free < incoming + 2 GB`; the spool cap setting protects the system drive.
5. **Battery & thermal.** Prepare step is the heaviest phone work (decode): 2 parallel, background priority, optional "Only while charging". Pause preparation when `PowerManager.currentThermalStatus >= THERMAL_STATUS_MODERATE` (resume when it drops). Foreground notification always visible.
6. **Partial failures.** Per-item states persist; "Retry failed" re-creates a job containing only failed `itemKey`s (retryable ones automatically retried once on the PC). A failed image never blocks the rest. The summary lists reasons (`decode_failed`, `unsupported`, `conflict`, `unwritable`…).
7. **Model/version mismatch between PCs/phones.** Each result carries `modelSig`; phone stores it per job (history) and, in Phase 7, per item in a small Room table (`tag_provenance(itemId, modelSig, taggedAt, source="pc")`) so the user can later "re-tag everything tagged with an older model". Sidecar text stays plain (no metadata inside it — keep the shared format untouched). When a paired PC's `modelSig` differs from the previous job on the same album, show a one-line notice.
8. **Re-tagging already-tagged images.** The usual buttons still target untagged photos (Select untagged / Tag untagged on PC). If the selection includes photos that already have a `.txt`, apply the **merge/replace setting** (default **merge**: append unique tags, keep file order, honours `AGENTS.md`; **replace** overwrites, with a confirm-sheet warning). A sidecar that changed mid-job is always `skipped(conflict)`. Setting lives on the phone for write-back and on the PC for backup sidecars; they are independent.
9. **Privacy.** LAN only; proxies deleted after tagging; result cache holds tags + hash only; backups only when enabled per device and per album; nothing is sent to any cloud; the tray states this. Tokens hashed/wrapped; code not logged.
10. **Scoped storage / other apps' folders.** Solved by `MANAGE_EXTERNAL_STORAGE` (see §7.5). Edge: `Android/data/...` albums can't be written; report per item.
11. **Duplicate file names across albums.** Never use file names as identity. Job identity = `itemKey` (content hash of the proxy) + local `mediaId`. Backup paths include the album's relative path and de-duplicate by original SHA-256 (§6.7). Two albums both named `Download` are distinguished by relative path.
12. **Same-stem collision inside one folder** (`a.jpg` + `a.png` both → `a.txt`; true for both apps): planner groups by `(parentDir, stem)`; keeps the **newest** file for tagging; the rest are `skipped(stem_collision)` and listed in the summary. (Optionally allow it if all colliding proxies produce identical sidecar text.) Same check on the PC for backup `.txt` files.
13. **Full app and bridge both running.** Lock file (§2.2) prevents two taggers; bridge never writes `settings.json` or library files; backup folder is just a folder; the app's watcher imports bridge-written `.txt` normally; atomic temp+rename on both sides. If the app is mid-tagging, the phone sees `waitingFor:"app"`.
14. **Updates / versioning.** Protocol `min/max` negotiation (§5.7); additive-only within v1; bridge shows its version in the tray; phone shows "update the bridge/phone" messages. Distribution: ship the bridge in the same portable folder as `Seiri.exe` (same publish script as the worker), single zip; self-update is out of scope.
15. **Wi-Fi quirks.** Guest/AP-isolation networks block device-to-device traffic (mDNS and TCP both fail) — show "Can't reach PC. Are both on the same Wi-Fi without client isolation?". If the phone has mobile data + Wi-Fi, bind to the Wi-Fi `Network`. VPN apps on the phone can hijack routing — mention in help. PC with several adapters (Ethernet + Wi-Fi + Hyper-V/WSL/VPN virtual adapters): advertise only addresses on private ranges of **up** physical adapters; show all candidates in the pairing window.
16. **PC asleep / off.** The bridge can't answer. Phone shows "PC not reachable" with Retry. **Optional (Phase 7): Wake-on-LAN** — PC reports its MAC(s) at pairing; phone sends the magic packet (UDP broadcast, needs `ACCESS_LOCAL_NETWORK`); works only if WoL is enabled in BIOS/NIC and (usually) the PC is on Ethernet; Wi-Fi WoL is unreliable. While jobs run the bridge keeps the PC awake (§6.5).
17. **Android 17 local-network permission.** `ACCESS_LOCAL_NETWORK` in the manifest + runtime request when the user enables the feature; handle denial (feature stays off, explain why); `NsdManager` picker as a fallback. Test on a real Android 17 device/emulator image **[verify the permission name/behaviour on the actual build]**. Docs: https://developer.android.com/privacy-and-security/local-network-permission
18. **Expectation setting about tag quality.** The catalog itself warns WD/PixAI taggers are trained on Danbooru-style art and "will mis-tag vacation photos". Say so in the confirm sheet help text for non-art albums. Proxy vs full-res differences are small but real; Phase 2/4 includes a parity measurement (§10).
19. **Ratings.** Model rating (`general|sensitive|questionable|explicit`) lands on line 1 exactly like the desktop app; Android's `canonicalRating` accepts the same four names.
20. **Windows SmartScreen / signing.** An unsigned `Seiri.Bridge.exe` triggers SmartScreen on a fresh download; for a personal two-PC setup the "More info → Run anyway" is acceptable. Mention in the README; signing is out of scope.
21. **CI / Actions usage.** Don't add per-commit CI jobs. Android CI already exists; push once per phase. Desktop has no CI — keep it that way (tests run locally).
22. **Dangling `Seiri.Tests`.** `Seiri.slnx` points at a project that isn't in the repo. Phase 0 removes the entry; Phase 1 re-adds a real test project (`Seiri.Tagging.Tests` / `Seiri.Bridge.Tests`).
23. **Clock/mtime.** Conflict detection uses sidecar mtime+size (same as `LibraryIndexer`). Don't use wall-clock comparisons between phone and PC anywhere.
24. **Rate of change of the library on the phone while a job runs.** The user may delete/move files mid-job: write-back re-checks existence; `mediaId` is the identity (MediaStore id), path re-resolved at write time via `MediaRepository.item(id)`.

---

## 9. Implementation roadmap

Legend: **[D]** desktop repo `AKindWorld/Seiri` · **[A]** Android repo `dragonianshrey/seiri-gallery`.
Effort tags are rough relative sizes (S/M/L), **not measured estimates**.

### Phase 0 — Prep and contract  *(both repos, S)*
Tasks
- [D] Create branch `feature/pc-tagging` from `fix/stowed-exception-measure-reentrancy`. Remove the dangling `Seiri.Tests` entry from `Seiri.slnx` (or add an empty xunit project). Confirm `dotnet build Seiri.slnx -p:Platform=x64` and that tagging still works on the dev PC. Record the baseline (`git rev-parse HEAD`).
- [A] Create branch `feature/pc-tagging` from `master`. Run `./gradlew assembleDebug testDebugUnitTest lint` (Windows: `gradlew.bat`) to establish a green baseline.
- [both] Copy this file to **`docs/SEIRI_BRIDGE_PLAN.md`** in each repo (byte-identical). Copy §5 plus `docs/seiri-bridge/fixtures/*.json` (create-job request/response, job status, results incl. a failed item, error body, info, pair request/response). The contract ID at the top of §5 is `seiri-bridge-contract/1.0`. Add a trivial test or script that hashes §5 / the fixtures so the two copies cannot drift unnoticed.
- [D] Record that the dev tree is `C:\Users\Auraolis\Documents\Code\Seiri` and note which models are installed next to `Seiri.exe` (needed for Phase 2 testing).
- [A] Record that the Android tree is `C:\Users\Auraolis\Documents\Code\seiri-android`.
Acceptance: both repos build on `feature/pc-tagging`; `docs/SEIRI_BRIDGE_PLAN.md` and the fixtures exist in both and are byte-identical.

### Phase 1 — Desktop: extract the shared tagging library  *(D, M)*
Goal: the bridge and the app run the *same* tagging code; app behaviour unchanged.
Tasks
- New project `Seiri.Tagging` (`net10.0`, references `Seiri.Core`), add to `Seiri.slnx`.
- **Move** `Seiri.App/Services/TaggerWorkerClient.cs` (+ `TaggerWorkerCrashException`, `TaggerFailException`) to `Seiri.Tagging`; namespace `Seiri.Tagging`. Replace the hard-coded `AppContext.BaseDirectory` with a constructor/`StartAsync` parameter `workerExePath` (default = old behaviour via `ResolveExePath(AppContext.BaseDirectory)`). Keep the Windows Job Object kill-on-close logic.
- Extract `TaggerHelloFactory.Create(IAppHome home, AppSettings settings, IReadOnlyList<ModelCatalogEntry> models)` from `TaggingService.RunAsync` (the preset→threshold mapping, `MaxTags` clamp, provider).
- Extract `TaggerRunner`: owns "start client, loop items, call `TagAsync`, handle `TaggerWorkerCrashException`/`TaggerFailException(Retryable)`, restart up to `MaxRestartsPerJob`, retry once". API sketch:
  ```csharp
  Task<TaggingRunResult> RunAsync(
      TaggerHello hello,
      IReadOnlyList<TagWorkItem> items,            // (Id, Path)
      Func<TagWorkItem, TaggerOk, CancellationToken, Task> onTagged,
      Func<TagWorkItem, string message, bool retryable, CancellationToken, Task> onFailed,
      IProgress<TaggingProgress>? progress, string workerExePath, CancellationToken ct);
  ```
  Also expose a long-lived variant (`TaggerSession`: start once, `TagAsync` many, auto-restart on crash, `DisposeAsync`) for the bridge queue (keep worker warm across jobs).
- `TaggerLease` (lock-file lease, §2.2) with `AcquireAsync(owner, ct)` → `IAsyncDisposable`.
- Refactor `Seiri.App/Services/TaggingService.cs` to use `TaggerRunner` + `TaggerLease`; its callbacks do the existing `LibraryService.ApplyAutoTagsAsync` / `SetTagErrorAsync` work. Update `ShellViewModel` text when waiting for the lease.
- Update `Seiri.App.csproj` (`ProjectReference` to `Seiri.Tagging`). Keep the `CopyTaggerWorker*` targets.
- Create `Seiri.Tagging.Tests` (xunit) with a **fake worker** (a tiny console exe or in-proc stub implementing the NDJSON protocol: hello→ready, tag→decoded+ok/fail, crash on demand) to test restart logic, lease exclusivity, hello factory.
Acceptance: app builds; tagging a folder in the WinUI app works exactly as before (manual check on the dev PC + existing behaviour of progress/cancel/crash restart); unit tests green; no behaviour change to `SidecarFormat`.

### Phase 2 — Desktop: Bridge engine, headless  *(D, M/L)*
Goal: prove tagging + sidecar generation + queue without any network.
Tasks
- Project `Seiri.Bridge` (WinExe, `net10.0-windows10.0.26100.0`, `UseWindowsForms`, `FrameworkReference Microsoft.AspNetCore.App`, x64/ARM64 like the other projects, `RuntimeIdentifier` pattern copied from `Seiri.TaggerWorker.csproj`); references `Seiri.Core`, `Seiri.Infrastructure`, `Seiri.Tagging`, and **copies `Seiri.TaggerWorker.exe` + deps next to itself** using the same two targets as `Seiri.App.csproj` (lines ~78–117).
- `HomeResolver` (§2.2), read-only `BridgeSettingsReader` (retry), `bridge.json` (own settings), `BridgeTaggerHost` (lazy worker, idle unload, lease), `ModelSignature`.
- `JobStore` (SQLite, schema §6.2), `Spool`, `JobEngine` (queue loop, pipeline, recovery), `ResultCache`.
- `SidecarProfiles` (§6.4) + golden tests (CRLF vs LF, fold of copyright/artist/meta, empty result, kaomoji untouched, byte-equality with the Android serializer output for the same tags).
- Dev CLI: `Seiri.Bridge.exe --selftest <folder> [--profile android]` → tags every image in the folder through the engine, writes `<stem>.txt` to an **output** folder; used for the parity measurement (compare tag sets vs the app's own tagging of the same images; also compare original vs 448-px proxy).
- Minimal tray stub (icon + Quit + Open logs) so the process model is real.
Acceptance: `--selftest` on 50+ mixed images (jpg/png/webp/gif/animated) produces correct `.txt`s; killing the bridge mid-run and restarting resumes; app + bridge never tag simultaneously (start both, verify the lease message).
**Parity gate:** produce a report (tag-set overlap and rating agreement) comparing the desktop app tagging the *original* files vs the bridge tagging 448-px proxies of the same images (~200 mixed art + photos). Show it to the user. If accuracy is **noticeably worse**, Phase 4 must send originals for tagging (or offer it as a fallback) instead of shipping proxy-only. If it is on par, stay with proxies. Originals on disk are never modified by `--selftest` (write `.txt`s to a separate output folder).

### Phase 3 — Desktop: server, pairing, security, tray  *(D, L)*
Tasks
- Kestrel host (`BridgeHost`): HTTPS with generated cert (`CertStore`, DPAPI), LAN-only connection filter, auth middleware, rate limits, error format, `X-Seiri-Protocol` handling, request size/time limits.
- `PairingService` (§3.2 incl. HMAC proof), `DeviceStore`, revoke.
- Endpoints per §5 (info, pair, devices/me, jobs, proxy PUT/HEAD, results, ack, cancel, delete). Upload handler: stream to `.part`, append at offset, verify magic bytes + SHA-256, fsync, rename, mark `queued`.
- Firewall helper (§6.8) + network profile check; `IDiscoveryAdvertiser` + mDNS implementation (can land in Phase 5 if it slows this phase; manual IP is enough for MVP).
- Tray UI windows (pair, devices, queue, **settings covering every key in §6.10**), toasts, `GpuGate` (fullscreen pause, low priority, keep-awake, rate limit).
- `--settings` / second-instance handshake so the running tray can show its settings window.
- WinUI **Phone tagging** section on `SettingsPage.xaml` (status + "Open Bridge settings…" / "Open Seiri Bridge"), no duplicated editors.
- `Seiri.Bridge.Tests`: protocol/endpoint tests with `WebApplicationFactory`-style in-proc server + a **C# fake phone client** (`FakePhone`) that pairs, creates a job, uploads proxies, polls results; security tests (no token → 401, revoked → 401, bad proof → 403/400, path traversal in `itemKey`, oversize, wrong hash, non-LAN remote IP filter unit test).
Acceptance: from a second machine/phone browser or `curl`, `GET /v1/info` works over TLS on the LAN; `FakePhone` end-to-end test passes; revoke works; firewall rule creation works with one UAC prompt; tray settings can change port/enable/pause-on-fullscreen and persist in `bridge.json`; the WinUI section opens that window; tray shows live queue.

### Phase 4 — Android MVP: pair, send, tag, write back  *(A, L)*  ← **MVP complete after this**
Start this only after desktop Phases 1–3 have produced a running bridge on the PC (and the Phase 2 parity report has been accepted, or the fallback-to-originals path has been agreed).
Tasks (in this order; each wired end to end)
1. `:core:bridge` module skeleton + `BridgeProtocol` DTOs + **contract tests against `docs/seiri-bridge/fixtures`** (must match `seiri-bridge-contract/1.0`).
2. `BridgeApi` with SPKI pinning; `PairedPcRepository` (Keystore); pairing flow (manual IP + code) incl. HMAC proof; `LocalNetworkPermission` + manifest `ACCESS_LOCAL_NETWORK`.
3. Settings overview row + **Settings → Tag on PC** screen (`SettingsBridgeRoute`: enable, pair/forget/default PC, Wi-Fi only, charging only, merge/replace, clear finished jobs). Toggle default off; turning on requests the local-network and notification permissions.
4. `ProxyEncoder` (+ tests: longest edge 448, no upscale, alpha on white, deterministic bytes, first frame of GIF, **output only in memory/cache, originals untouched**).
5. `BridgeDatabase`, `BridgeJobPlanner` (videos dropped, stem collisions, snapshots, chunking > 2,000), `BridgeJobWorker` (prepare → create → upload → poll → write back → ack), notification (tap opens `TagOnPcRoute`), pause/resume, cancel, resume/reconcile.
6. `MediaRepository.saveSidecarsBatch` + `SidecarWriteBack` (**merge default**, replace, mid-job conflict skip); tests with `JavaPairIo`-style temp dirs + the existing in-memory Room test patterns in `core/data/src/test`.
7. UI chrome (§7.2): extract `HomeProgressBar`; Collections icon left of Settings + job progress bar; `TagOnPcRoute` status screen; `SelectionBar.onTagOnPc` next to Select untagged; album `MoreVert` "Tag untagged on PC"; confirm sheet via `ActionPrompt.ConfirmTagOnPc` + `FileActionHost`; wiring in `AlbumScreen`/`AlbumViewModel` and `SearchScreen`/`SearchViewModel`; `jobMessages`. **When the feature is off, none of this chrome is visible.**
8. **Fake bridge** (JVM test double implementing the same endpoints, §10) for worker tests; plus an instrumented/manual script against the real bridge from the emulator (`10.0.2.2:47821`, grant `ACCESS_LOCAL_NETWORK` with `adb shell pm grant`).
Acceptance (manual, real phone + real PC): pair with a code; open an album with a mix of tagged/untagged photos → Select untagged → Tag on PC → confirm → Collections bar and notification show "Tagging on PC · N/M" → tapping either opens the status screen (pause/cancel work) → `.txt` files appear next to the originals in the **real** folders (Reddit/Instagram/Download) and the originals themselves are unchanged (same size and mtime) → badges and untagged counts update without a restart; merge keeps an existing hand-edited tag; kill the app mid-job (swipe away / OnePlus kill) → job resumes; turn Wi-Fi off mid-job → pauses, no failures; cancel works and keeps finished results; with the feature off, Collections looks exactly as it does today; `lint`, unit tests, `assembleRelease` green.

### Phase 5 — Discovery, multi-device polish, scheduling  *(both, M)*
- [D] mDNS advertiser; QR in the pairing window (e.g. a MIT-licensed QR library — verify license/version); `GpuGate` refinements; device toggles.
- [A] `PcDiscovery` (NSD, match by `bridgeId`), QR scan (optional: Google code scanner or type the code), multiple PCs UI polish (default PC, dropdown in confirm sheet — the settings list already exists in Phase 4), reconcile-on-app-start, thermal pause, "Retry failed" polish if anything was left thin in Phase 4.
Acceptance: phone finds the PC without typing an IP; two phones paired with one PC tag different albums in sequence (round-robin), one phone paired with two PCs works; revoke one phone doesn't affect the other.

### Phase 6 — Optional backup of originals  *(both, M)*
- [D] `BackupStore` + `PUT …/original` endpoint, dedupe index, tray settings (`backupEnabled`, `backupRoot`, `backupMinFreeGb`, per-device `allowBackup`), path sanitiser + tests (traversal, reserved names, long paths), desktop-profile `.txt` beside copies honouring `retagPolicy`.
- [A] Settings: global default + per-album toggle (`bridge_backup_albums`), confirm-sheet toggle, backup stage in `BridgeJobWorker` (after tagging, lower priority, resumable), UI state "backed up".
Acceptance: enabling backup for *Reddit* only → originals appear under `<BackupRoot>\<phone>\Pictures\Reddit\…` with `.txt`; re-running skips by hash; the folder opens as a library in the Seiri desktop app with tags visible; disabling it stops further copies; disk-low pauses cleanly.

### Phase 7 — Later / nice to have
Provenance table (`tag_provenance`) so the user can later re-tag everything tagged with an older model; Wake-on-LAN; video frame tagging; teach Android `SidecarParser/Serializer` about `copyright:/artist:/meta:`; installer polish; batched worker parallelism if benchmarks justify it; SSE for live progress; bridge self-update. (Merge/replace, the WinUI "Phone tagging" shortcut, start-with-Windows, and the Tailscale allowlist toggle are already in earlier phases.)

### MVP cut (what you can use after Phase 4)
LAN only · manual IP + 6-digit code pairing · one or several phones · tag-only (no backup) · merge/replace setting (default merge) · Collections icon + progress bar + Tag on PC status screen · selection menu and album overflow to start a job · notification progress · proxy-based tagging (or originals, if the Phase 2 parity gate failed) · fullscreen pause + keep-awake · tray settings + WinUI shortcut · no mDNS/QR/WoL.

---

## 10. Testing strategy

- **Contract tests:** shared fixtures (`docs/seiri-bridge/fixtures`) deserialised by both C# (`Seiri.Bridge.Tests`) and Kotlin (`:core:bridge` unit tests); fail on missing required fields, ignore unknown fields. The two repos' fixture trees and §5 of `docs/SEIRI_BRIDGE_PLAN.md` must stay byte-identical.
- **Sidecar golden tests:** same set of tag lists → expected text in both repos; assert that the Android profile output equals `SidecarSerializer.serialize(SidecarDocument(...))` byte for byte, and that `SidecarParser.parse(profileOutput)` yields the same tags.
- **Fake bridge (Android unit tests):** an in-JVM double (e.g. `com.sun.net.httpserver.HttpsServer` or a `BridgeApi` interface fake) with scriptable behaviour: slow uploads, 409 offset mismatch, 401 revoked, 5xx, connection drop, partial results, `haveResult`, `rejected`. Drives `BridgeJobWorker` via `TestListenableWorkerBuilder`.
- **Fake phone (desktop tests):** `FakePhone` C# client for the full flow, plus resume (kill mid-upload, `HEAD`, continue), cancel, revoke, duplicate `clientJobId` idempotency, two devices isolation, LAN-filter unit tests, path-traversal and oversize tests.
- **Fake tagger worker:** for engine/lease/restart tests without models.
- **Parity measurement (manual, once; a Phase 2 gate):** pick ~200 images (art + photos); tag with the desktop app at full res vs the bridge tagging 448-px proxies; report tag-set overlap and rating agreement. If accuracy is noticeably worse, Phase 4 sends originals for tagging instead of shipping proxy-only. Originals on disk stay untouched during the measurement.
- **Throughput benchmark (manual):** measure per-image time on the user's PC for the enabled model/provider; show real numbers in the tray ("last job: N images in T"). Don't hard-code speed claims.
- **Emulator → PC:** Android emulator reaches the host at `10.0.2.2`; mDNS does not cross the emulator NAT, so test manual-IP pairing there and NSD on a real phone. Grant local network access with `adb shell pm grant com.akoshreyu.seiri android.permission.ACCESS_LOCAL_NETWORK` **[verify]**.
- **Soak:** 1,300-item job on the real devices: kill app, toggle Wi-Fi, lock screen, OnePlus background kill, PC fullscreen game starts/stops, app-and-bridge contention.
- **Android verification before each merge:** `source ~/.android-env` is the author's Linux setup; on Windows use `gradlew.bat assembleRelease assembleDebug testDebugUnitTest lint`. **Desktop:** `dotnet build Seiri.slnx -p:Platform=x64` and `dotnet test` for the new test projects.

---

## 11. How to drive Antigravity

Antigravity opens **one folder per project**. Do not create a third blank folder for the bridge. The work lives in the two existing trees, as two projects:

| Antigravity project | Folder on aura's PC | What it owns |
|---|---|---|
| **Seiri** (desktop) | `C:\Users\Auraolis\Documents\Code\Seiri` | `Seiri.Tagging`, `Seiri.Bridge`, the WinUI "Phone tagging" section, desktop tests. Phases 0 (desktop half), 1, 2, 3, and the desktop parts of 5–7. |
| **seiri-android** | `C:\Users\Auraolis\Documents\Code\seiri-android` | `:core:bridge`, Collections/Settings UI, WorkManager job, write-back. Phases 0 (Android half), 4, and the Android parts of 5–7. |

Both projects get the **same** plan at `docs/SEIRI_BRIDGE_PLAN.md`. Tell each agent it may implement **only the phases its project owns**, and must not invent files in the other repo. §5 is the shared API contract (`seiri-bridge-contract/1.0`). If a session has to change an endpoint or field, bump the contract ID, update the fixtures, and copy the new §5 + fixtures into the other repo's `docs/` in the same change — do not let the two copies drift.

**Desktop phases first.** Finish Phases 1–3 (and the Phase 2 parity gate) so a running bridge exists on the PC before starting Android Phase 4. Phase 0 can be done in both projects up front (copy the plan, fixtures, branches, baseline builds).

I couldn't verify Antigravity's exact features from here, so adapt wording to what the IDE offers (agent modes, plan/approve steps). Ready-to-paste kickoff prompts for each project are in `ANTIGRAVITY_KICKOFF.md`.

**Ground rules for every session**
- Open only that project's folder. Start a fresh session/chat per phase so context stays small.
- First message: tell it to read `docs/SEIRI_BRIDGE_PLAN.md` §0, §1, then only the sections the phase needs, plus the phase block in §9. Ask it to **write a short step-by-step plan and wait for approval** before editing.
- Commit per task on `feature/pc-tagging`; **do not push to `master`**; push once at the end of the phase. (Android `AGENTS.md` says commit to master — this plan overrides that for the feature branch; merge to `master` when the phase's acceptance criteria pass.)
- Always require the verification commands in §10 and ask for a final report: files changed, commands run + results, and any assumption it could not confirm. For anything marked **[verify]**, it must check the real docs/behaviour, not guess.
- Android constraints (from `AGENTS.md`): features first, only fix real problems, no dead code, no half-connected features, sidecar writes atomic, tag order preserved, UI stays lag-free.
- Never let it modify `SidecarFormat.Format` behaviour for the app, write the app's `settings.json` from the bridge, or change the Room `seiri-index.db` schema.

**Order of sessions**

| # | Project | Session goal | Plan sections to attach |
|---|---|---|---|
| 1a | Seiri | Phase 0 (desktop): branch, baseline build, `docs/SEIRI_BRIDGE_PLAN.md` + fixtures | §5, §9 P0 |
| 1b | seiri-android | Phase 0 (Android): same, independently | §5, §9 P0 |
| 2 | Seiri | Phase 1: `Seiri.Tagging` extraction | §1, §2, §6.2–6.3, §9 P1 |
| 3 | Seiri | Phase 2: bridge engine + `--selftest` + **parity gate** | §1.1–1.3, §6.1–6.5, §9 P2 |
| 4 | Seiri | Phase 3a: Kestrel, TLS, pairing, auth, endpoints, FakePhone tests | §3, §4, §5, §9 P3 |
| 5 | Seiri | Phase 3b: tray UI, §6.10 settings, firewall, GpuGate, WinUI "Phone tagging" shortcut | §6.5–6.10, §9 P3 |
| 6 | seiri-android | Phase 4a: `:core:bridge` DTOs, API, pairing, permission, Settings → Tag on PC | §3, §4, §5, §7.1, §7.2.7, §7.6, §9 P4 steps 1–3 |
| 7 | seiri-android | Phase 4b: proxy encoder, DB, planner, worker, notification | §7.1, §7.3, §8, §9 P4 steps 4–5 |
| 8 | seiri-android | Phase 4c: write-back, Collections chrome, Tag on PC screen, selection/overflow, fake bridge tests | §7.2, §7.4, §7.5, §9 P4 steps 6–8 |
| 9 | You | MVP acceptance on real devices (checklist in §9 P4) | — |
| 10+ | the owning project | Phases 5, 6, 7 as above | |

**Prompt template (paste per session; fill the brackets)**
```
Project: [Seiri | seiri-android] at [C:\Users\Auraolis\Documents\Code\...].
Branch: feature/pc-tagging (create from [base] if missing).
Read docs/SEIRI_BRIDGE_PLAN.md sections [list]. Implement ONLY Phase [N] tasks [list].
This project owns only the phases listed for it in §11. Do not create files for the other repo.
Before coding: reply with a numbered plan (files to add/change, tests to write) and wait for my OK.
While coding: follow the repo's conventions (see AGENTS.md if present), keep each commit focused,
do not touch anything outside the phase, no dead code, no TODO stubs left wired to UI.
If you change §5 or the fixtures, bump seiri-bridge-contract and say so — the other repo must be updated to match.
Finish: run [commands]. Report files changed, test results, anything unverified or assumed.
```

**Manual work you'll do between sessions:** run the verification commands on the PC; for Android phases install the debug APK on a real phone; for Phase 2 pick the ~200 parity images and decide the proxy gate before Phase 4; grant UAC once for the firewall rule; revoke/re-pair to test.

---

## 12. Decided, and remaining risks

These were open; aura answered them and the plan now treats them as decided:
1. **448-px proxy** — approved, provided tags stay accurate and **real images are never shrunk or compressed**. The proxy is memory/cache only. The Phase 2 parity report is the gate; if accuracy is noticeably worse, fall back to sending originals for tagging.
2. **Paths / Antigravity layout** — `C:\Users\Auraolis\Documents\Code\Seiri` and `C:\Users\Auraolis\Documents\Code\seiri-android`. Two projects, same plan, no third folder for the bridge. Desktop phases first.
3. **Re-tag** — merge by default, replace available as a setting on both sides (§6.10, §7.2.7, §7.4).
4. **Android access** — Collections icon left of Settings, job progress bar reusing the index bar, Tag on PC status screen, settings in `Settings → Tag on PC`. No extra chrome when the feature is off.

No further product question is blocking implementation. The Phase 2 parity report is a **measurement gate**, not an open design question.

Risks / things to watch
- Android 17 local-network permission behaviour is new; verify on the real device (§8-17).
- `dataSync` foreground service time cap on Android 15+ (§7.3-4).
- mDNS on Windows/Android can be flaky on some routers; manual IP is the guaranteed path.
- Desktop repo has no CI and a dangling test project; keep builds local.
- Throughput is unmeasured; Phase 2 benchmark decides defaults for rate limiting.
- `bridge.json` and `settings.json` sit in the same folder: the bridge must keep treating `settings.json` as read-only.

---

## Appendix A — Byte-exact examples

Android profile output (LF, trailing newline):
```
rating: sensitive\n
character: frieren, fern\n
1girl, 2girls, long hair, smile, staff\n
```
Desktop profile (Windows, default settings; for backup copies) — CRLF, no trailing newline, may contain extra categories:
```
rating: sensitive\r\n
character: frieren, fern\r\n
copyright: sousou no frieren\r\n
1girl, 2girls, long hair, smile, staff
```
Android parse of the second example today yields a bogus general tag `copyright: sousou no frieren` — which is why the Android profile folds it into the general line.

## Appendix B — Real symbols to start from

Desktop: `Seiri.Core/SidecarFormat.cs` (`Format`, `ParseRecords`, `SidecarRelative`), `Seiri.Core/Tagging/TaggerProtocol.cs`, `Seiri.TaggerWorker/Program.cs` (`HelloAsync`, `TagOneAsync`), `Seiri.App/Services/TaggerWorkerClient.cs`, `Seiri.App/Services/TaggingService.cs`, `Seiri.App/ViewModels/ShellViewModel.cs` (`TagItemsAsync`, `IsTaggerEnabled`), `Seiri.Infrastructure/PortableAppHome.cs`, `JsonStores.cs`, `SidecarStore.cs`, `ModelDownloader.cs`, `Seiri.Onnx/CpuImageLoader.cs`, `Seiri.Core/Tagging/WdV3Preprocess.cs` + `ImageResize.cs`, `Seiri.App/Seiri.App.csproj` (worker copy targets), `Directory.Build.targets`.

Android: `core/tags/.../SidecarFiles.kt`, `SidecarParser.kt`, `SidecarSerializer.kt`; `core/data/.../MediaRepository.kt` (`untaggedIds`, `saveSidecar`, `enqueueRelocate`, `jobMessages`), `SidecarEditor.kt` (`save`), `FileSidecarStore.kt`, `LibraryIndexer.kt`, `FileJobWorker.kt`, `ItemActionController.kt`/`ActionPrompt`, `UserPreferences.kt`; `core/ui/.../SelectionBar.kt`, `FileActionHost.kt`; `feature/albums/.../AlbumsHomeScreen.kt` (`IndexProgressBar`, Collections `TopAppBar` actions with the settings icon); `core/model/.../IndexStatus.kt` (`showLine`); `feature/album/.../AlbumScreen.kt` (`selectUntagged`, `LibraryTopBar`); `feature/search/.../SearchViewModel.kt`; `app/.../di/SeiriWorkerFactory.kt`, `AppContainer.kt`; `app/.../ui/Routes.kt`, `SeiriNavHost.kt`; `feature/settings/.../SettingsScreen.kt` (SYSTEM & APP group), `SettingsComponents.kt` (`SettingsCardGroup`, `SettingsNavItem`, `SettingsSwitchItem`); `core/data/.../db/SeiriDatabase.kt` (leave alone); `app/src/main/AndroidManifest.xml`.

Desktop settings: `Seiri.App/Views/SettingsPage.xaml` (existing `SettingsCard`s and the Models section — add the "Phone tagging" card here). Settings file for the bridge: `<Seiri home>/bridge.json` next to `Seiri.exe` at `C:\Users\Auraolis\Documents\Code\Seiri` (portable home).
