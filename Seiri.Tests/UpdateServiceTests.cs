using System.IO.Compression;
using System.Net;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Seiri.Core;
using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Tests;

public class UpdateServiceTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-updater-{Guid.NewGuid():N}");

    public UpdateServiceTests()
    {
        Directory.CreateDirectory(_tempDir);
    }

    public void Dispose()
    {
        try
        {
            if (Directory.Exists(_tempDir))
            {
                Directory.Delete(_tempDir, recursive: true);
            }
        }
        catch
        {
        }
    }

    private sealed class FakeTimeProvider(DateTimeOffset initial) : TimeProvider
    {
        public DateTimeOffset UtcNow { get; set; } = initial;
        public override DateTimeOffset GetUtcNow() => UtcNow;
    }

    private sealed class FakeHome(string root) : IAppHome
    {
        public string Root => root;
        public string SettingsPath => Path.Combine(root, "settings.json");
        public string LibrariesPath => Path.Combine(root, "libraries.json");
        public string ModelsDirectory => Path.Combine(root, "models");
        public string LogsDirectory => Path.Combine(root, "logs");
        public void EnsureCreated() => Directory.CreateDirectory(root);
    }

    private sealed class StubHttpHandler(Func<HttpRequestMessage, HttpResponseMessage> handler) : HttpMessageHandler
    {
        public List<HttpRequestMessage> Requests { get; } = [];

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Requests.Add(request);
            return Task.FromResult(handler(request));
        }
    }

    [Fact]
    public void SemVer_parses_and_orders_prereleases_and_build_metadata()
    {
        Assert.True(SemVer.TryParse("v0.6.0-beta.1+84ac131", out var beta1));
        Assert.True(SemVer.TryParse("0.6.0-beta.2", out var beta2));
        Assert.True(SemVer.TryParse("v0.6.0-beta.10", out var beta10));
        Assert.True(SemVer.TryParse("0.6.0+abc123", out var stable));
        Assert.True(SemVer.TryParse("v0.6.1", out var next));

        Assert.Equal("0.6.0-beta.1", beta1.ToString());
        Assert.Equal("0.6.0", stable.ToString());

        Assert.True(beta1 < beta2);
        Assert.True(beta2 < beta10);
        Assert.True(beta10 < stable);
        Assert.True(stable < next);
        Assert.False(SemVer.TryParse("v1.0", out _));
        Assert.False(SemVer.TryParse("0.6.0-", out _));
    }

    [Fact]
    public void Release_json_parsing_selects_arch_assets_and_newest_prerelease()
    {
        const string latestJson = """
        {
          "tag_name": "v0.6.1",
          "prerelease": false,
          "draft": false,
          "body": "Bug fixes and speedups.",
          "assets": [
            { "name": "Seiri-0.6.1-win-x64.zip", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-x64.zip" },
            { "name": "Seiri-0.6.1-win-x64.zip.sha256", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-x64.zip.sha256" },
            { "name": "Seiri-0.6.1-win-arm64.zip", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-arm64.zip" },
            { "name": "Seiri-0.6.1-win-arm64.zip.sha256", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-arm64.zip.sha256" }
          ]
        }
        """;

        var x64 = UpdateService.ParseReleaseFromJson(latestJson, Architecture.X64);
        Assert.NotNull(x64);
        Assert.Equal("0.6.1", x64!.Version.ToString());
        Assert.Equal("Seiri-0.6.1-win-x64.zip", x64.ZipAssetName);
        Assert.Equal("Bug fixes and speedups.", x64.ReleaseNotes);

        var arm64 = UpdateService.ParseReleaseFromJson(latestJson, Architecture.Arm64);
        Assert.NotNull(arm64);
        Assert.Equal("Seiri-0.6.1-win-arm64.zip", arm64!.ZipAssetName);

        const string listJson = """
        [
          {
            "tag_name": "v0.6.2-beta.1",
            "prerelease": true,
            "draft": true,
            "body": "Draft",
            "assets": [
              { "name": "Seiri-0.6.2-beta.1-win-x64.zip", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.2-beta.1/Seiri-0.6.2-beta.1-win-x64.zip" },
              { "name": "Seiri-0.6.2-beta.1-win-x64.zip.sha256", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.2-beta.1/Seiri-0.6.2-beta.1-win-x64.zip.sha256" }
            ]
          },
          {
            "tag_name": "v0.6.1-beta.2",
            "prerelease": true,
            "draft": false,
            "body": "Beta 2",
            "assets": [
              { "name": "Seiri-0.6.1-beta.2-win-x64.zip", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1-beta.2/Seiri-0.6.1-beta.2-win-x64.zip" },
              { "name": "Seiri-0.6.1-beta.2-win-x64.zip.sha256", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1-beta.2/Seiri-0.6.1-beta.2-win-x64.zip.sha256" }
            ]
          },
          {
            "tag_name": "v0.6.0",
            "prerelease": false,
            "draft": false,
            "body": "Stable",
            "assets": [
              { "name": "Seiri-0.6.0-win-x64.zip", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.0/Seiri-0.6.0-win-x64.zip" },
              { "name": "Seiri-0.6.0-win-x64.zip.sha256", "browser_download_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.0/Seiri-0.6.0-win-x64.zip.sha256" }
            ]
          }
        ]
        """;

        var newest = UpdateService.ParseNewestReleaseFromArray(listJson, Architecture.X64);
        Assert.NotNull(newest);
        Assert.Equal("0.6.1-beta.2", newest!.Version.ToString());
        Assert.True(newest.IsPreRelease);
    }

    [Fact]
    public async Task Throttle_etag_and_rate_limit_behavior()
    {
        var clock = new FakeTimeProvider(new DateTimeOffset(2026, 12, 9, 12, 0, 0, TimeSpan.Zero));
        var calls = 0;
        var handler = new StubHttpHandler(req =>
        {
            calls++;
            if (calls == 1)
            {
                var resp = new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent("""{"tag_name":"v0.6.0","prerelease":false,"draft":false,"body":"","assets":[]}""", Encoding.UTF8, "application/json")
                };
                resp.Headers.ETag = new System.Net.Http.Headers.EntityTagHeaderValue("\"etag-1\"");
                return resp;
            }

            if (calls == 2)
            {
                Assert.True(req.Headers.TryGetValues("If-None-Match", out var vals));
                Assert.Contains("\"etag-1\"", vals);
                return new HttpResponseMessage(HttpStatusCode.NotModified);
            }

            return new HttpResponseMessage((HttpStatusCode)429);
        });

        using var http = new HttpClient(handler);
        using var svc = new UpdateService(http, clock, Path.Combine(_tempDir, "updates"), _tempDir, Architecture.X64);
        var settings = new AppSettings();
        var current = new SemVer(0, 6, 0);

        // 1st auto-check hits network, stores ETag & timestamp.
        var r1 = await svc.CheckForUpdatesAsync(current, settings, forceCheck: false);
        Assert.Equal(UpdateCheckStatus.UpToDate, r1.Status);
        Assert.Equal("\"etag-1\"", settings.UpdateEtag);
        Assert.Equal(1, calls);

        // Within 24h, auto-check is throttled (no network call).
        clock.UtcNow = clock.UtcNow.AddHours(12);
        var rThrottled = await svc.CheckForUpdatesAsync(current, settings, forceCheck: false);
        Assert.Equal(UpdateCheckStatus.Throttled, rThrottled.Status);
        Assert.Equal(1, calls);

        // After 24h, auto-check sends If-None-Match and handles 304.
        clock.UtcNow = clock.UtcNow.AddHours(13);
        var r2 = await svc.CheckForUpdatesAsync(current, settings, forceCheck: false);
        Assert.Equal(UpdateCheckStatus.UpToDate, r2.Status);
        Assert.Equal(2, calls);

        // Manual check hitting 429 returns CouldNotCheck cleanly without throwing.
        var r3 = await svc.CheckForUpdatesAsync(current, settings, forceCheck: true);
        Assert.Equal(UpdateCheckStatus.CouldNotCheck, r3.Status);
        Assert.NotNull(r3.Message);
    }

    [Fact]
    public async Task Download_refuses_sha256_mismatch_and_disallowed_redirects()
    {
        var zipBytes = CreateValidUpdateZipBytes("0.6.1");
        var wrongHash = new string('0', 64);

        var mismatchHandler = new StubHttpHandler(req =>
        {
            if (req.RequestUri!.AbsoluteUri.EndsWith(".sha256", StringComparison.Ordinal))
            {
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent($"{wrongHash}  Seiri-0.6.1-win-x64.zip", Encoding.ASCII)
                };
            }

            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(zipBytes)
            };
        });

        var release = new ReleaseInfo(
            new SemVer(0, 6, 1),
            "v0.6.1",
            "notes",
            false,
            new Uri("https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-x64.zip"),
            "Seiri-0.6.1-win-x64.zip",
            new Uri("https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-x64.zip.sha256"),
            "Seiri-0.6.1-win-x64.zip.sha256");

        var appDir = Path.Combine(_tempDir, "app");
        Directory.CreateDirectory(appDir);

        using (var http = new HttpClient(mismatchHandler))
        using (var svc = new UpdateService(http, null, Path.Combine(_tempDir, "updates"), appDir, Architecture.X64))
        {
            await Assert.ThrowsAsync<InvalidDataException>(() => svc.DownloadAndStageAsync(release, new SemVer(0, 6, 0)));
            Assert.False(Directory.Exists(Path.Combine(_tempDir, "updates", "0.6.1", "extracted")));
        }

        var redirectHandler = new StubHttpHandler(_ =>
        {
            var r = new HttpResponseMessage(HttpStatusCode.Found);
            r.Headers.Location = new Uri("https://evil.example.com/payload.sha256");
            return r;
        });

        using (var http = new HttpClient(redirectHandler))
        using (var svc = new UpdateService(http, null, Path.Combine(_tempDir, "updates2"), appDir, Architecture.X64))
        {
            await Assert.ThrowsAsync<InvalidOperationException>(() => svc.DownloadAndStageAsync(release, new SemVer(0, 6, 0)));
        }
    }

    [Fact]
    public async Task Download_succeeds_on_allowed_redirect_and_rejects_zip_slip()
    {
        var zipBytes = CreateValidUpdateZipBytes("0.6.1");
        var goodHash = Convert.ToHexStringLower(SHA256.HashData(zipBytes));

        var okHandler = new StubHttpHandler(req =>
        {
            if (req.RequestUri!.Host.Equals("github.com", StringComparison.OrdinalIgnoreCase)
                && !req.RequestUri.AbsoluteUri.EndsWith(".sha256", StringComparison.Ordinal))
            {
                var redir = new HttpResponseMessage(HttpStatusCode.Found);
                redir.Headers.Location = new Uri("https://objects.githubusercontent.com/release/Seiri-0.6.1-win-x64.zip");
                return redir;
            }

            if (req.RequestUri.AbsoluteUri.EndsWith(".sha256", StringComparison.Ordinal))
            {
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent($"{goodHash}  Seiri-0.6.1-win-x64.zip", Encoding.ASCII)
                };
            }

            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(zipBytes)
            };
        });

        var release = new ReleaseInfo(
            new SemVer(0, 6, 1),
            "v0.6.1",
            "notes",
            false,
            new Uri("https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-x64.zip"),
            "Seiri-0.6.1-win-x64.zip",
            new Uri("https://github.com/AkoShreyu/Seiri-Windows/releases/download/v0.6.1/Seiri-0.6.1-win-x64.zip.sha256"),
            "Seiri-0.6.1-win-x64.zip.sha256");

        var appDir = Path.Combine(_tempDir, "app-ok");
        Directory.CreateDirectory(appDir);

        using var http = new HttpClient(okHandler);
        using var svc = new UpdateService(http, null, Path.Combine(_tempDir, "updates-ok"), appDir, Architecture.X64);
        var staged = await svc.DownloadAndStageAsync(release, new SemVer(0, 6, 0));
        Assert.True(File.Exists(Path.Combine(staged.StagedSeiriDirectory, "Seiri.exe")));

        // Zip-slip rejection test
        var maliciousZip = Path.Combine(_tempDir, "slip.zip");
        using (var archive = ZipFile.Open(maliciousZip, ZipArchiveMode.Create))
        {
            var entry = archive.CreateEntry("../../escaped.txt");
            using var w = new StreamWriter(entry.Open());
            w.Write("bad");
        }

        var extractDir = Path.Combine(_tempDir, "extract-target");
        Assert.Throws<InvalidDataException>(() => UpdateService.ExtractZipSafely(maliciousZip, extractDir));
        Assert.False(File.Exists(Path.Combine(_tempDir, "escaped.txt")));
    }

    [Fact]
    public void Robocopy_preserve_list_and_apply_script_honour_user_data()
    {
        var swapArgs = UpdateService.BuildSwapRobocopyArgs(@"C:\Temp\staging\Seiri", @"C:\Apps\Seiri");
        var joined = string.Join(" ", swapArgs);
        Assert.Contains("/XF settings.json libraries.json", joined);
        Assert.Contains("/XD models logs updates", joined);

        var backupArgs = string.Join(" ", UpdateService.BuildBackupRobocopyArgs(@"C:\Apps\Seiri", @"C:\Temp\staging\backup"));
        Assert.Contains("/XD updates logs models backup", backupArgs);

        var script = UpdateService.BuildApplyScript(1234, @"C:\Apps\Seiri", @"C:\Temp\staging", @"C:\Temp\staging\Seiri", @"C:\Apps\Seiri");
        Assert.Contains("Seiri.Bridge", script);
        Assert.Contains("Seiri.TaggerWorker", script);
        Assert.Contains("$LASTEXITCODE -ge 8", script);
        Assert.Contains("/XF 'settings.json' 'libraries.json'", script);
        Assert.Contains("/XD 'models' 'logs' 'updates'", script);
    }

    [Fact]
    public void Existing_settings_json_without_update_fields_loads_defaults()
    {
        var homeDir = Path.Combine(_tempDir, "home");
        var home = new FakeHome(homeDir);
        home.EnsureCreated();
        File.WriteAllText(home.SettingsPath, """
        {
          "theme": "Dark",
          "maxTags": 42
        }
        """);

        var store = new JsonSettingsStore(home);
        var loaded = store.Load();
        Assert.Equal("Dark", loaded.Theme);
        Assert.Equal(42, loaded.MaxTags);
        Assert.False(loaded.IncludePrereleases);
        Assert.Null(loaded.LastUpdateCheckUtc);
        Assert.Null(loaded.UpdateEtag);
        Assert.Null(loaded.PendingUpdatedVersion);
    }

    private static byte[] CreateValidUpdateZipBytes(string version)
    {
        using var ms = new MemoryStream();
        using (var archive = new ZipArchive(ms, ZipArchiveMode.Create, leaveOpen: true))
        {
            var exe = archive.CreateEntry("Seiri/Seiri.exe");
            using (var w = new StreamWriter(exe.Open()))
            {
                w.Write($"fake-exe-{version}");
            }
        }

        return ms.ToArray();
    }
}
