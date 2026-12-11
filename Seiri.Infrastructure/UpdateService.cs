using System.Diagnostics;
using System.IO.Compression;
using System.Net;
using System.Net.Http.Headers;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Infrastructure;

public enum UpdateCheckStatus
{
    UpToDate,
    UpdateAvailable,
    Throttled,
    CouldNotCheck
}

public sealed record ReleaseInfo(
    SemVer Version,
    string TagName,
    string ReleaseNotes,
    bool IsPreRelease,
    Uri ZipUrl,
    string ZipAssetName,
    Uri Sha256Url,
    string Sha256AssetName);

public sealed record UpdateCheckResult(
    UpdateCheckStatus Status,
    ReleaseInfo? Release = null,
    string? Message = null);

public sealed record UpdateDownloadProgress(long BytesReceived, long? TotalBytes)
{
    public double Percent => TotalBytes is > 0
        ? Math.Clamp(BytesReceived * 100.0 / TotalBytes.Value, 0, 100)
        : 0;
}

public sealed record StagedUpdate(
    ReleaseInfo Release,
    string StagingDirectory,
    string StagedSeiriDirectory);

public sealed class UpdateService : IDisposable
{
    public const string RepoOwner = "AkoShreyu";
    public const string RepoName = "Seiri-Windows";
    public static readonly TimeSpan AutoCheckInterval = TimeSpan.FromHours(24);
    private const int MaxRedirects = 5;

    private readonly HttpClient _http;
    private readonly bool _ownsHttp;
    private readonly TimeProvider _time;
    private readonly string _updatesRoot;
    private readonly string _appDirectory;
    private readonly Architecture _arch;

    public UpdateService(
        HttpClient? httpClient = null,
        TimeProvider? timeProvider = null,
        string? updatesRoot = null,
        string? appDirectory = null,
        Architecture? architecture = null)
    {
        if (httpClient is not null)
        {
            _http = httpClient;
            _ownsHttp = false;
        }
        else
        {
            _http = new HttpClient(new SocketsHttpHandler { AllowAutoRedirect = false })
            {
                Timeout = TimeSpan.FromSeconds(30)
            };
            _ownsHttp = true;
        }

        _time = timeProvider ?? TimeProvider.System;
        _updatesRoot = updatesRoot ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Seiri",
            "updates");
        _appDirectory = appDirectory ?? AppContext.BaseDirectory;
        _arch = architecture ?? RuntimeInformation.ProcessArchitecture;
    }

    public string UpdatesRoot => _updatesRoot;
    public string AppDirectory => _appDirectory;

    public async Task<UpdateCheckResult> CheckForUpdatesAsync(
        SemVer currentVersion,
        AppSettings settings,
        bool forceCheck,
        CancellationToken cancellationToken = default)
    {
        var now = _time.GetUtcNow();
        if (!forceCheck
            && settings.LastUpdateCheckUtc is { } lastCheck
            && now - lastCheck < AutoCheckInterval)
        {
            return new UpdateCheckResult(UpdateCheckStatus.Throttled);
        }

        var endpoint = settings.IncludePrereleases
            ? $"https://api.github.com/repos/{RepoOwner}/{RepoName}/releases?per_page=5"
            : $"https://api.github.com/repos/{RepoOwner}/{RepoName}/releases/latest";

        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Get, endpoint);
            request.Headers.UserAgent.ParseAdd($"Seiri/{currentVersion}");
            request.Headers.Accept.ParseAdd("application/vnd.github+json");
            if (!forceCheck && !settings.IncludePrereleases && !string.IsNullOrWhiteSpace(settings.UpdateEtag))
            {
                request.Headers.TryAddWithoutValidation("If-None-Match", settings.UpdateEtag);
            }

            using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, cancellationToken)
                .ConfigureAwait(false);

            if (response.StatusCode == HttpStatusCode.NotModified)
            {
                settings.LastUpdateCheckUtc = now;
                return new UpdateCheckResult(UpdateCheckStatus.UpToDate);
            }

            if (response.StatusCode is HttpStatusCode.Forbidden or HttpStatusCode.TooManyRequests)
            {
                return new UpdateCheckResult(
                    UpdateCheckStatus.CouldNotCheck,
                    Message: "Couldn't check for updates right now (GitHub rate limit reached).");
            }

            if (response.StatusCode == HttpStatusCode.NotFound)
            {
                settings.LastUpdateCheckUtc = now;
                return new UpdateCheckResult(UpdateCheckStatus.UpToDate);
            }

            if (!response.IsSuccessStatusCode)
            {
                return new UpdateCheckResult(
                    UpdateCheckStatus.CouldNotCheck,
                    Message: $"Couldn't check for updates (HTTP {(int)response.StatusCode}).");
            }

            settings.LastUpdateCheckUtc = now;
            if (!settings.IncludePrereleases && response.Headers.ETag is { } etag)
            {
                settings.UpdateEtag = etag.ToString();
            }

            var json = await response.Content.ReadAsStringAsync(cancellationToken).ConfigureAwait(false);
            var release = settings.IncludePrereleases
                ? ParseNewestReleaseFromArray(json, _arch)
                : ParseReleaseFromJson(json, _arch);

            if (release is null || release.Version <= currentVersion)
            {
                return new UpdateCheckResult(UpdateCheckStatus.UpToDate);
            }

            return new UpdateCheckResult(UpdateCheckStatus.UpdateAvailable, Release: release);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw;
        }
        catch (Exception ex) when (ex is HttpRequestException or TaskCanceledException or JsonException)
        {
            AppLog.Error("CheckForUpdatesAsync", ex);
            return new UpdateCheckResult(
                UpdateCheckStatus.CouldNotCheck,
                Message: "Couldn't check for updates (network or response error).");
        }
    }

    public static ReleaseInfo? ParseReleaseFromJson(string json, Architecture arch)
    {
        using var doc = JsonDocument.Parse(json);
        if (doc.RootElement.ValueKind != JsonValueKind.Object)
        {
            return null;
        }

        return ParseReleaseElement(doc.RootElement, arch);
    }

    public static ReleaseInfo? ParseNewestReleaseFromArray(string json, Architecture arch)
    {
        using var doc = JsonDocument.Parse(json);
        if (doc.RootElement.ValueKind != JsonValueKind.Array)
        {
            return null;
        }

        ReleaseInfo? best = null;
        foreach (var element in doc.RootElement.EnumerateArray())
        {
            var candidate = ParseReleaseElement(element, arch);
            if (candidate is null)
            {
                continue;
            }

            if (best is null || candidate.Version > best.Version)
            {
                best = candidate;
            }
        }

        return best;
    }

    private static ReleaseInfo? ParseReleaseElement(JsonElement el, Architecture arch)
    {
        if (el.TryGetProperty("draft", out var draftProp) && draftProp.ValueKind == JsonValueKind.True)
        {
            return null;
        }

        if (!el.TryGetProperty("tag_name", out var tagProp) || tagProp.ValueKind != JsonValueKind.String)
        {
            return null;
        }

        var tag = tagProp.GetString();
        if (!SemVer.TryParse(tag, out var version))
        {
            return null;
        }

        var isPre = (el.TryGetProperty("prerelease", out var preProp) && preProp.ValueKind == JsonValueKind.True)
            || version.IsPreRelease;
        var body = el.TryGetProperty("body", out var bodyProp) && bodyProp.ValueKind == JsonValueKind.String
            ? bodyProp.GetString() ?? string.Empty
            : string.Empty;

        var archSlug = arch == Architecture.Arm64 ? "arm64" : "x64";
        var expectedZip = $"Seiri-{version}-win-{archSlug}.zip";
        var expectedSha = expectedZip + ".sha256";

        Uri? zipUrl = null;
        Uri? shaUrl = null;

        if (el.TryGetProperty("assets", out var assets) && assets.ValueKind == JsonValueKind.Array)
        {
            foreach (var asset in assets.EnumerateArray())
            {
                var name = asset.TryGetProperty("name", out var nameProp) ? nameProp.GetString() : null;
                var urlStr = asset.TryGetProperty("browser_download_url", out var urlProp) ? urlProp.GetString() : null;
                if (string.IsNullOrWhiteSpace(name) || string.IsNullOrWhiteSpace(urlStr))
                {
                    continue;
                }

                if (!Uri.TryCreate(urlStr, UriKind.Absolute, out var uri) || !IsAllowedDownloadUri(uri))
                {
                    continue;
                }

                if (name.Equals(expectedZip, StringComparison.OrdinalIgnoreCase))
                {
                    zipUrl = uri;
                }
                else if (name.Equals(expectedSha, StringComparison.OrdinalIgnoreCase))
                {
                    shaUrl = uri;
                }
            }
        }

        if (zipUrl is null || shaUrl is null)
        {
            return null;
        }

        return new ReleaseInfo(version, tag!, body.Trim(), isPre, zipUrl, expectedZip, shaUrl, expectedSha);
    }

    public static bool IsAllowedDownloadUri(Uri uri)
    {
        if (!uri.IsAbsoluteUri || !uri.Scheme.Equals(Uri.UriSchemeHttps, StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        var host = uri.Host;
        return host.Equals("github.com", StringComparison.OrdinalIgnoreCase)
            || host.EndsWith(".githubusercontent.com", StringComparison.OrdinalIgnoreCase);
    }

    public static bool IsDirectoryWritable(string directory)
    {
        try
        {
            Directory.CreateDirectory(directory);
            var probe = Path.Combine(directory, $".seiri-update-probe-{Guid.NewGuid():N}");
            File.WriteAllText(probe, "ok");
            File.Delete(probe);
            return true;
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or IOException)
        {
            return false;
        }
    }

    public async Task<StagedUpdate> DownloadAndStageAsync(
        ReleaseInfo release,
        SemVer currentVersion,
        IProgress<UpdateDownloadProgress>? progress = null,
        CancellationToken cancellationToken = default)
    {
        if (!IsDirectoryWritable(_appDirectory))
        {
            throw new InvalidOperationException(
                "This Seiri folder is not writable. Move Seiri to a writable folder (such as Documents or Desktop) to update.");
        }

        var stagingDir = Path.Combine(_updatesRoot, release.Version.ToString());
        if (Directory.Exists(stagingDir))
        {
            Directory.Delete(stagingDir, recursive: true);
        }

        Directory.CreateDirectory(stagingDir);

        var shaText = await DownloadStringWithRedirectCheckAsync(release.Sha256Url, currentVersion, cancellationToken)
            .ConfigureAwait(false);
        var expectedHash = ParseSha256Text(shaText, release.ZipAssetName)
            ?? throw new InvalidDataException($"Could not read a valid SHA-256 checksum from {release.Sha256AssetName}.");

        var zipPath = Path.Combine(stagingDir, release.ZipAssetName);
        await DownloadFileWithRedirectCheckAsync(release.ZipUrl, zipPath, currentVersion, progress, cancellationToken)
            .ConfigureAwait(false);

        var actualHash = await ComputeFileSha256Async(zipPath, cancellationToken).ConfigureAwait(false);
        if (!actualHash.Equals(expectedHash, StringComparison.OrdinalIgnoreCase))
        {
            TryDeleteFile(zipPath);
            throw new InvalidDataException(
                $"SHA-256 verification failed for {release.ZipAssetName}. Expected {expectedHash}, got {actualHash}.");
        }

        var extractRoot = Path.Combine(stagingDir, "extracted");
        ExtractZipSafely(zipPath, extractRoot);
        TryDeleteFile(zipPath);

        var stagedSeiriDir = Path.Combine(extractRoot, "Seiri");
        if (!Directory.Exists(stagedSeiriDir) || !File.Exists(Path.Combine(stagedSeiriDir, "Seiri.exe")))
        {
            throw new InvalidDataException("Downloaded update archive does not contain a Seiri\\Seiri.exe folder.");
        }

        return new StagedUpdate(release, stagingDir, stagedSeiriDir);
    }

    public static string? ParseSha256Text(string content, string? expectedFileName = null)
    {
        foreach (var rawLine in content.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries))
        {
            var line = rawLine.Trim();
            if (string.IsNullOrEmpty(line))
            {
                continue;
            }

            var match = Regex.Match(line, @"^([0-9a-fA-F]{64})(?:\s+\*?(.+))?$");
            if (!match.Success)
            {
                continue;
            }

            if (expectedFileName is not null && match.Groups[2].Success)
            {
                var file = Path.GetFileName(match.Groups[2].Value.Trim());
                if (!file.Equals(expectedFileName, StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }
            }

            return match.Groups[1].Value.ToLowerInvariant();
        }

        return null;
    }

    public static void ExtractZipSafely(string zipPath, string destinationDirectory)
    {
        Directory.CreateDirectory(destinationDirectory);
        var fullDestRoot = Path.GetFullPath(destinationDirectory);
        var rootWithSep = fullDestRoot.EndsWith(Path.DirectorySeparatorChar)
            ? fullDestRoot
            : fullDestRoot + Path.DirectorySeparatorChar;

        using var archive = ZipFile.OpenRead(zipPath);
        foreach (var entry in archive.Entries)
        {
            var targetPath = Path.GetFullPath(Path.Combine(rootWithSep, entry.FullName));
            var isRootDir = targetPath.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
                .Equals(fullDestRoot.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar), StringComparison.OrdinalIgnoreCase);

            if (!isRootDir && !targetPath.StartsWith(rootWithSep, StringComparison.OrdinalIgnoreCase))
            {
                throw new InvalidDataException($"Zip entry escapes staging directory: {entry.FullName}");
            }

            if (string.IsNullOrEmpty(entry.Name))
            {
                Directory.CreateDirectory(targetPath);
                continue;
            }

            var parent = Path.GetDirectoryName(targetPath);
            if (!string.IsNullOrEmpty(parent))
            {
                Directory.CreateDirectory(parent);
            }

            entry.ExtractToFile(targetPath, overwrite: true);
        }
    }

    public static IReadOnlyList<string> BuildBackupRobocopyArgs(string appDirectory, string backupDirectory) =>
    [
        appDirectory.TrimEnd('\\', '/'),
        backupDirectory.TrimEnd('\\', '/'),
        "/E",
        "/XD", "updates", "logs", "models", "backup",
        "/R:2",
        "/W:1"
    ];

    public static IReadOnlyList<string> BuildSwapRobocopyArgs(string stagedSeiriDirectory, string appDirectory) =>
    [
        stagedSeiriDirectory.TrimEnd('\\', '/'),
        appDirectory.TrimEnd('\\', '/'),
        "/E",
        "/XF", "settings.json", "libraries.json",
        "/XD", "models", "logs", "updates",
        "/R:5",
        "/W:1"
    ];

    public static string BuildApplyScript(
        int seiriPid,
        string appDirectory,
        string stagingDirectory,
        string stagedSeiriDirectory,
        string? appHomeRoot = null)
    {
        var appDir = Path.GetFullPath(appDirectory).TrimEnd('\\', '/');
        var stagingDir = Path.GetFullPath(stagingDirectory).TrimEnd('\\', '/');
        var stagedDir = Path.GetFullPath(stagedSeiriDirectory).TrimEnd('\\', '/');
        var backupDir = Path.Combine(stagingDir, "backup");
        var homeRoot = string.IsNullOrWhiteSpace(appHomeRoot) ? appDir : Path.GetFullPath(appHomeRoot).TrimEnd('\\', '/');

        static string PsQuote(string s) => "'" + s.Replace("'", "''") + "'";
        static string FormatRoboArgs(IReadOnlyList<string> args) =>
            string.Join(" ", args.Select(a => a.StartsWith('/') ? a : PsQuote(a)));

        var backupArgs = FormatRoboArgs(BuildBackupRobocopyArgs(appDir, backupDir));
        var swapArgs = FormatRoboArgs(BuildSwapRobocopyArgs(stagedDir, appDir));
        var rollbackArgs = FormatRoboArgs(BuildSwapRobocopyArgs(backupDir, appDir));

        var sb = new StringBuilder();
        sb.AppendLine("$ErrorActionPreference = 'Continue'");
        sb.AppendLine($"$seiriPid = {seiriPid}");
        sb.AppendLine($"$appDir = {PsQuote(appDir)}");
        sb.AppendLine($"$stagedDir = {PsQuote(stagedDir)}");
        sb.AppendLine($"$backupDir = {PsQuote(backupDir)}");
        sb.AppendLine($"$homeRoot = {PsQuote(homeRoot)}");
        sb.AppendLine("$appPrefix = ([System.IO.Path]::GetFullPath($appDir).TrimEnd('\\') + '\\')");
        sb.AppendLine();
        sb.AppendLine("# 1. Wait up to 60s for Seiri.exe to exit");
        sb.AppendLine("$deadline = (Get-Date).AddSeconds(60)");
        sb.AppendLine("while ((Get-Date) -lt $deadline) {");
        sb.AppendLine("    if (-not (Get-Process -Id $seiriPid -ErrorAction SilentlyContinue)) { break }");
        sb.AppendLine("    Start-Sleep -Milliseconds 250");
        sb.AppendLine("}");
        sb.AppendLine();
        sb.AppendLine("function Get-AppScopedProcesses([string]$name) {");
        sb.AppendLine("    $matches = @()");
        sb.AppendLine("    foreach ($p in (Get-Process -Name $name -ErrorAction SilentlyContinue)) {");
        sb.AppendLine("        $exe = $null");
        sb.AppendLine("        try { $exe = $p.Path } catch { }");
        sb.AppendLine("        if ($exe -and $exe.StartsWith($appPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {");
        sb.AppendLine("            $matches += $p");
        sb.AppendLine("        }");
        sb.AppendLine("    }");
        sb.AppendLine("    return ,$matches");
        sb.AppendLine("}");
        sb.AppendLine();
        sb.AppendLine("function Stop-AppScopedProcesses([object[]]$procs) {");
        sb.AppendLine("    foreach ($p in $procs) {");
        sb.AppendLine("        try {");
        sb.AppendLine("            if ($p.MainWindowHandle -ne [IntPtr]::Zero) {");
        sb.AppendLine("                $null = $p.CloseMainWindow()");
        sb.AppendLine("            }");
        sb.AppendLine("        } catch { }");
        sb.AppendLine("    }");
        sb.AppendLine("    $waitUntil = (Get-Date).AddSeconds(3)");
        sb.AppendLine("    while ((Get-Date) -lt $waitUntil) {");
        sb.AppendLine("        $alive = @($procs | Where-Object { -not $_.HasExited })");
        sb.AppendLine("        if ($alive.Count -eq 0) { return }");
        sb.AppendLine("        Start-Sleep -Milliseconds 150");
        sb.AppendLine("    }");
        sb.AppendLine("    foreach ($p in $procs) {");
        sb.AppendLine("        try {");
        sb.AppendLine("            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }");
        sb.AppendLine("        } catch { }");
        sb.AppendLine("    }");
        sb.AppendLine("    Start-Sleep -Milliseconds 300");
        sb.AppendLine("}");
        sb.AppendLine();
        sb.AppendLine("$bridgeProcs = Get-AppScopedProcesses 'Seiri.Bridge'");
        sb.AppendLine("$bridgeWasRunning = ($bridgeProcs.Count -gt 0)");
        sb.AppendLine("if ($bridgeWasRunning) { Stop-AppScopedProcesses $bridgeProcs }");
        sb.AppendLine("$workerProcs = Get-AppScopedProcesses 'Seiri.TaggerWorker'");
        sb.AppendLine("if ($workerProcs.Count -gt 0) { Stop-AppScopedProcesses $workerProcs }");
        sb.AppendLine();
        sb.AppendLine("# 2. Backup current app folder");
        sb.AppendLine("if (Test-Path $backupDir) { Remove-Item $backupDir -Recurse -Force -ErrorAction SilentlyContinue }");
        sb.AppendLine($"robocopy {backupArgs} | Out-Null");
        sb.AppendLine("if ($LASTEXITCODE -ge 8) {");
        sb.AppendLine("    $exe = Join-Path $appDir 'Seiri.exe'");
        sb.AppendLine("    if (Test-Path $exe) { Start-Process -FilePath $exe -WorkingDirectory $appDir }");
        sb.AppendLine("    exit 1");
        sb.AppendLine("}");
        sb.AppendLine();
        sb.AppendLine("# 3. Swap staged folder into app folder (preserving settings, libraries, models, logs)");
        sb.AppendLine($"robocopy {swapArgs} | Out-Null");
        sb.AppendLine("if ($LASTEXITCODE -ge 8) {");
        sb.AppendLine($"    robocopy {rollbackArgs} | Out-Null");
        sb.AppendLine("    $exe = Join-Path $appDir 'Seiri.exe'");
        sb.AppendLine("    if (Test-Path $exe) { Start-Process -FilePath $exe -WorkingDirectory $appDir }");
        sb.AppendLine("    if ($bridgeWasRunning) {");
        sb.AppendLine("        $bridgeExe = Join-Path $appDir 'Seiri.Bridge.exe'");
        sb.AppendLine("        if (Test-Path $bridgeExe) { Start-Process -FilePath $bridgeExe -ArgumentList @('--home', $homeRoot) -WorkingDirectory $appDir }");
        sb.AppendLine("    }");
        sb.AppendLine("    exit 1");
        sb.AppendLine("}");
        sb.AppendLine();
        sb.AppendLine("# 4. Relaunch Seiri (and Bridge tray if it was running)");
        sb.AppendLine("$seiriExe = Join-Path $appDir 'Seiri.exe'");
        sb.AppendLine("if (Test-Path $seiriExe) { Start-Process -FilePath $seiriExe -WorkingDirectory $appDir }");
        sb.AppendLine("if ($bridgeWasRunning) {");
        sb.AppendLine("    $bridgeExe = Join-Path $appDir 'Seiri.Bridge.exe'");
        sb.AppendLine("    if (Test-Path $bridgeExe) { Start-Process -FilePath $bridgeExe -ArgumentList @('--home', $homeRoot) -WorkingDirectory $appDir }");
        sb.AppendLine("}");
        return sb.ToString();
    }

    public string WriteAndLaunchApplyScript(StagedUpdate staged, string? appHomeRoot = null)
    {
        var scriptPath = Path.Combine(staged.StagingDirectory, "apply-update.ps1");
        var script = BuildApplyScript(
            Environment.ProcessId,
            _appDirectory,
            staged.StagingDirectory,
            staged.StagedSeiriDirectory,
            appHomeRoot);
        File.WriteAllText(scriptPath, script, Encoding.UTF8);

        var psi = new ProcessStartInfo
        {
            FileName = "powershell.exe",
            WorkingDirectory = staged.StagingDirectory,
            UseShellExecute = true,
            WindowStyle = ProcessWindowStyle.Hidden
        };
        psi.ArgumentList.Add("-NoProfile");
        psi.ArgumentList.Add("-ExecutionPolicy");
        psi.ArgumentList.Add("Bypass");
        psi.ArgumentList.Add("-File");
        psi.ArgumentList.Add(scriptPath);
        Process.Start(psi);
        return scriptPath;
    }

    public void CleanupOldUpdates()
    {
        try
        {
            if (!Directory.Exists(_updatesRoot))
            {
                return;
            }

            foreach (var dir in Directory.GetDirectories(_updatesRoot))
            {
                try
                {
                    Directory.Delete(dir, recursive: true);
                }
                catch
                {
                }
            }
        }
        catch
        {
        }
    }

    private async Task<string> DownloadStringWithRedirectCheckAsync(
        Uri url,
        SemVer currentVersion,
        CancellationToken cancellationToken)
    {
        using var response = await SendWithRedirectCheckAsync(url, currentVersion, cancellationToken)
            .ConfigureAwait(false);
        return await response.Content.ReadAsStringAsync(cancellationToken).ConfigureAwait(false);
    }

    private async Task DownloadFileWithRedirectCheckAsync(
        Uri url,
        string destinationPath,
        SemVer currentVersion,
        IProgress<UpdateDownloadProgress>? progress,
        CancellationToken cancellationToken)
    {
        using var response = await SendWithRedirectCheckAsync(url, currentVersion, cancellationToken)
            .ConfigureAwait(false);

        var total = response.Content.Headers.ContentLength;
        await using var input = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
        await using var output = new FileStream(
            destinationPath,
            FileMode.Create,
            FileAccess.Write,
            FileShare.None,
            128 * 1024,
            useAsync: true);

        var buffer = new byte[128 * 1024];
        long received = 0;
        int read;
        while ((read = await input.ReadAsync(buffer.AsMemory(0, buffer.Length), cancellationToken).ConfigureAwait(false)) > 0)
        {
            await output.WriteAsync(buffer.AsMemory(0, read), cancellationToken).ConfigureAwait(false);
            received += read;
            progress?.Report(new UpdateDownloadProgress(received, total));
        }
    }

    private async Task<HttpResponseMessage> SendWithRedirectCheckAsync(
        Uri initialUri,
        SemVer currentVersion,
        CancellationToken cancellationToken)
    {
        var current = initialUri;
        for (var hop = 0; hop <= MaxRedirects; hop++)
        {
            if (!IsAllowedDownloadUri(current))
            {
                throw new InvalidOperationException($"Blocked update download redirect to untrusted host: {current.Host}");
            }

            using var request = new HttpRequestMessage(HttpMethod.Get, current);
            request.Headers.UserAgent.ParseAdd($"Seiri/{currentVersion}");
            var response = await _http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, cancellationToken)
                .ConfigureAwait(false);

            var status = (int)response.StatusCode;
            if (status is >= 300 and < 400 && response.Headers.Location is { } location)
            {
                var next = location.IsAbsoluteUri ? location : new Uri(current, location);
                response.Dispose();
                current = next;
                continue;
            }

            if (!response.IsSuccessStatusCode)
            {
                var code = response.StatusCode;
                response.Dispose();
                throw new HttpRequestException($"Update download failed with HTTP {(int)code} ({code}).");
            }

            return response;
        }

        throw new HttpRequestException("Too many redirects while downloading update.");
    }

    private static async Task<string> ComputeFileSha256Async(string path, CancellationToken cancellationToken)
    {
        await using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, 128 * 1024, useAsync: true);
        var hash = await SHA256.HashDataAsync(stream, cancellationToken).ConfigureAwait(false);
        return Convert.ToHexStringLower(hash);
    }

    private static void TryDeleteFile(string path)
    {
        try
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
        catch
        {
        }
    }

    public void Dispose()
    {
        if (_ownsHttp)
        {
            _http.Dispose();
        }
    }
}
