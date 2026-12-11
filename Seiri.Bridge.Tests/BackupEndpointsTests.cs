using System.Drawing;
using System.Drawing.Imaging;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text.Json;
using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Bridge.Tests;

public class BackupEndpointsTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-bkapitest-{Guid.NewGuid():N}");

    public BackupEndpointsTests()
    {
        Directory.CreateDirectory(_tempDir);
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_tempDir, recursive: true);
        }
        catch
        {
        }
    }

    private static string FakeWorkerPath()
    {
        var path = Path.Combine(AppContext.BaseDirectory, "Seiri.Tagging.FakeWorker.exe");
        Assert.True(File.Exists(path), $"Fake worker missing at {path}");
        return path;
    }

    private static byte[] MakeValidPng(int width, int height, Color color)
    {
        using var bmp = new Bitmap(width, height, PixelFormat.Format24bppRgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.Clear(color);
        }

        using var ms = new MemoryStream();
        bmp.Save(ms, ImageFormat.Png);
        return ms.ToArray();
    }

    private sealed class BackupTestFixture : IAsyncDisposable
    {
        public HomeResolver Home { get; }
        public BridgeSettingsStore SettingsStore { get; }
        public CertStore Cert { get; }
        public JobStore Store { get; }
        public SpoolManager Spool { get; }
        public BridgeTaggerHost TaggerHost { get; }
        public JobEngine Engine { get; }
        public BackupStore BackupStore { get; }
        public PairingService Pairing { get; }
        public BridgeHost Host { get; }
        public string BackupRoot { get; }
        public long SimulatedFreeBytes { get; set; } = 50L * 1024 * 1024 * 1024;
        public List<string> LowDiskWarnings { get; } = [];

        private BackupTestFixture(string root, string workerExe)
        {
            Home = new HomeResolver(root);
            Home.EnsureCreated();
            BackupRoot = Path.Combine(root, "PhoneBackup");

            var modelDir = Path.Combine(Home.ModelsDirectory, "wd-eva02-large-tagger-v3");
            Directory.CreateDirectory(modelDir);
            File.WriteAllBytes(Path.Combine(modelDir, "model.onnx"), [1, 2, 3]);
            File.WriteAllText(Path.Combine(modelDir, "selected_tags.csv"), "tag_id,name,category,count\n1,1girl,0,1\n");

            var appSettings = new AppSettings
            {
                ExecutionProvider = "CPU",
                EnabledModelIds = ["wd-eva02-large-tagger-v3"],
                MaxTags = 32
            };
            File.WriteAllText(
                Home.SettingsPath,
                JsonSerializer.Serialize(appSettings, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase }));

            SettingsStore = new BridgeSettingsStore(Home);
            var settings = SettingsStore.Load();
            settings.Enabled = true;
            settings.PauseOnFullscreen = false;
            settings.BackupEnabled = true;
            settings.BackupRoot = BackupRoot;
            settings.BackupMinFreeGb = 5;
            SettingsStore.Save(settings);

            var reader = new BridgeAppSettingsReader(Home);
            Cert = CertStore.LoadOrCreate(Home);
            Store = new JobStore(Home.BridgeDbPath);
            Spool = new SpoolManager(Home.ResolveSpoolDirectory(settings));
            TaggerHost = new BridgeTaggerHost(Home, SettingsStore, reader, workerExe);
            Engine = new JobEngine(Home, SettingsStore, Store, Spool, TaggerHost);
            BackupStore = new BackupStore(SettingsStore, reader, Store, Spool, _ => SimulatedFreeBytes);
            BackupStore.LowDiskWarning += msg => LowDiskWarnings.Add(msg);
            Pairing = new PairingService(Cert, Store, SettingsStore);
            Host = new BridgeHost(Home, SettingsStore, Cert, Store, Spool, Engine, Pairing, BackupStore);
        }

        public static async Task<BackupTestFixture> StartAsync(string root, string workerExe)
        {
            var f = new BackupTestFixture(root, workerExe);
            await f.Engine.StartAsync();
            await f.Host.StartAsync(portOverride: 0);
            return f;
        }

        public HttpClient CreatePinnedClient()
        {
            var expectedSpki = Cert.SpkiSha256;
            var handler = new SocketsHttpHandler
            {
                SslOptions = new System.Net.Security.SslClientAuthenticationOptions
                {
                    RemoteCertificateValidationCallback = (_, certObj, _, _) =>
                    {
                        if (certObj is not X509Certificate2 leaf)
                        {
                            return false;
                        }

                        var actual = SHA256.HashData(leaf.PublicKey.ExportSubjectPublicKeyInfo());
                        return CryptographicOperations.FixedTimeEquals(actual, expectedSpki);
                    }
                }
            };

            var client = new HttpClient(handler)
            {
                BaseAddress = new Uri($"https://127.0.0.1:{Host.ActualPort}")
            };
            client.DefaultRequestHeaders.Add("X-Seiri-Protocol", "1");
            return client;
        }

        public async ValueTask DisposeAsync()
        {
            await Host.DisposeAsync();
            await Engine.DisposeAsync();
            Cert.Dispose();
        }
    }

    private static async Task<PairResponseDto> PairPhoneAsync(BackupTestFixture fx, HttpClient client, string name)
    {
        var win = fx.Pairing.StartPairingWindow();
        var nonce = RandomNumberGenerator.GetBytes(16);
        var req = new PairRequestDto
        {
            DeviceName = name,
            Platform = "android",
            AppVersion = "1.0.0",
            ClientNonce = Convert.ToBase64String(nonce),
            Proof = Convert.ToBase64String(PairingService.ComputeProof(win.Code, "cli", nonce, fx.Cert.SpkiSha256))
        };

        var resp = await client.PostAsJsonAsync("/v1/pair", req, BridgeJson.Options);
        resp.EnsureSuccessStatusCode();
        return (await resp.Content.ReadFromJsonAsync<PairResponseDto>(BridgeJson.Options))!;
    }

    [Fact]
    public async Task Original_backup_enforces_global_and_device_gates()
    {
        await using var fx = await BackupTestFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client = fx.CreatePinnedClient();

        var pair = await PairPhoneAsync(fx, client, "Pixel8");
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        var proxy = MakeValidPng(64, 64, Color.Red);
        var key = Convert.ToHexStringLower(SHA256.HashData(proxy));
        var orig = MakeValidPng(160, 120, Color.Red);

        var createResp = await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Reddit", AlbumName = "Reddit" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key, Ext = "png", OrigName = "IMG_1.png", OrigBytes = orig.Length, ProxyBytes = proxy.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options);
        createResp.EnsureSuccessStatusCode();
        var job = (await createResp.Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options))!;

        // Explicitly turn off per-device backup while global BackupEnabled is true -> 403 backup_unavailable.
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: false, requireApproval: false);
        var infoDisabled = await client.GetFromJsonAsync<BridgeInfoResponseDto>("/v1/info", BridgeJson.Options);
        Assert.False(infoDisabled!.Backup!.Allowed);

        using var deniedReq = new ByteArrayContent(orig);
        var deniedResp = await client.PutAsync($"/v1/jobs/{job.JobId}/items/{key}/original?offset=0", deniedReq);
        Assert.Equal(HttpStatusCode.Forbidden, deniedResp.StatusCode);
        var deniedErr = await deniedResp.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
        Assert.Equal("backup_unavailable", deniedErr!.Error.Code);

        // Enable per-device backup, then disable global backup -> still 403 backup_unavailable.
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: true, requireApproval: false);
        var settings = fx.SettingsStore.Load();
        settings.BackupEnabled = false;
        fx.SettingsStore.Save(settings);

        using var globalOffReq = new ByteArrayContent(orig);
        var globalOffResp = await client.PutAsync($"/v1/jobs/{job.JobId}/items/{key}/original?offset=0", globalOffReq);
        Assert.Equal(HttpStatusCode.Forbidden, globalOffResp.StatusCode);
        var globalOffErr = await globalOffResp.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
        Assert.Equal("backup_unavailable", globalOffErr!.Error.Code);

        // Empty backup root is not "allowed", even when backup is otherwise enabled.
        settings.BackupEnabled = true;
        settings.BackupRoot = "";
        fx.SettingsStore.Save(settings);
        var infoEmptyRoot = await client.GetFromJsonAsync<BridgeInfoResponseDto>("/v1/info", BridgeJson.Options);
        Assert.False(infoEmptyRoot!.Backup!.Allowed);
        using var emptyRootReq = new ByteArrayContent(orig);
        var emptyRootResp = await client.PutAsync($"/v1/jobs/{job.JobId}/items/{key}/original?offset=0", emptyRootReq);
        Assert.Equal(HttpStatusCode.Forbidden, emptyRootResp.StatusCode);
        var emptyRootErr = await emptyRootResp.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
        Assert.Equal("backup_unavailable", emptyRootErr!.Error.Code);
    }

    [Fact]
    public async Task Original_backup_resumes_dedupes_disambiguates_and_writes_desktop_sidecar()
    {
        await using var fx = await BackupTestFixture.StartAsync(_tempDir, FakeWorkerPath());
        await fx.Store.SetDeviceFlagsAsync((await PairPhoneAsync(fx, fx.CreatePinnedClient(), "TempPhone")).DeviceId, false, false);

        using var client = fx.CreatePinnedClient();
        var pair = await PairPhoneAsync(fx, client, "MyPhone");
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: true, requireApproval: false);
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        var info = await client.GetFromJsonAsync<BridgeInfoResponseDto>("/v1/info", BridgeJson.Options);
        Assert.True(info!.Backup!.Allowed);

        var proxy1 = MakeValidPng(64, 64, Color.Blue);
        var key1 = Convert.ToHexStringLower(SHA256.HashData(proxy1));
        var orig1 = MakeValidPng(160, 120, Color.Blue);
        var orig1Sha = Convert.ToHexStringLower(SHA256.HashData(orig1));

        // 1. Create job & upload + tag proxy first.
        var job1 = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Reddit", AlbumName = "Reddit" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key1, Ext = "png", OrigName = "IMG_0001.png", OrigBytes = orig1.Length, ProxyBytes = proxy1.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        using (var pContent = new ByteArrayContent(proxy1))
        {
            var up = await client.PutAsync($"/v1/jobs/{job1!.JobId}/items/{key1}/proxy?offset=0", pContent);
            up.EnsureSuccessStatusCode();
        }
        await fx.Engine.WaitForJobAsync(job1.JobId);

        // 2. Upload original in 2 chunks with 409 check + HEAD check.
        var split = orig1.Length / 2;
        using (var c1 = new ByteArrayContent(orig1[..split]))
        {
            c1.Headers.Add("X-Content-SHA256", orig1Sha);
            var r1 = await client.PutAsync($"/v1/jobs/{job1.JobId}/items/{key1}/original?offset=0", c1);
            r1.EnsureSuccessStatusCode();
            var d1 = await r1.Content.ReadFromJsonAsync<UploadProgressResponseDto>(BridgeJson.Options);
            Assert.False(d1!.Complete);
            Assert.Equal(split, d1.Offset);
        }

        // Wrong offset -> 409 returning current offset.
        using (var badOffset = new ByteArrayContent(orig1[split..]))
        {
            var conflict = await client.PutAsync($"/v1/jobs/{job1.JobId}/items/{key1}/original?offset=0", badOffset);
            Assert.Equal(HttpStatusCode.Conflict, conflict.StatusCode);
            var conflictDto = await conflict.Content.ReadFromJsonAsync<UploadConflictResponseDto>(BridgeJson.Options);
            Assert.Equal(split, conflictDto!.Offset);
        }

        // HEAD returns Upload-Offset == split.
        var headResp = await client.SendAsync(new HttpRequestMessage(HttpMethod.Head, $"/v1/jobs/{job1.JobId}/items/{key1}/original"));
        headResp.EnsureSuccessStatusCode();
        Assert.Equal(split.ToString(), headResp.Headers.GetValues("Upload-Offset").Single());

        // Second chunk completes original upload.
        using (var c2 = new ByteArrayContent(orig1[split..]))
        {
            c2.Headers.Add("X-Content-SHA256", orig1Sha);
            var r2 = await client.PutAsync($"/v1/jobs/{job1.JobId}/items/{key1}/original?offset={split}", c2);
            r2.EnsureSuccessStatusCode();
            var d2 = await r2.Content.ReadFromJsonAsync<UploadProgressResponseDto>(BridgeJson.Options);
            Assert.True(d2!.Complete);
            Assert.Equal("stored", d2.State);
            Assert.False(d2.Deduplicated);
        }

        var expectedImage = Path.Combine(fx.BackupRoot, "MyPhone", "Pictures", "Reddit", "IMG_0001.png");
        var expectedTxt = Path.Combine(fx.BackupRoot, "MyPhone", "Pictures", "Reddit", "IMG_0001.txt");
        Assert.True(File.Exists(expectedImage));
        Assert.True(File.Exists(expectedTxt));
        Assert.Equal(orig1, await File.ReadAllBytesAsync(expectedImage));

        var parsed = SidecarFormat.ParseRecords(await File.ReadAllTextAsync(expectedTxt));
        Assert.Contains(parsed, t => t.Category == "rating");
        Assert.Contains(parsed, t => t.Name == "1girl");

        // 3. Re-running with same original SHA in another album dedupes without writing a second image file.
        var job2 = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Download", AlbumName = "Download" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key1, Ext = "png", OrigName = "IMG_0001.png", OrigBytes = orig1.Length, ProxyBytes = proxy1.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        using (var probeReq = new ByteArrayContent([]))
        {
            probeReq.Headers.Add("X-Content-SHA256", orig1Sha);
            var dedupeResp = await client.PutAsync($"/v1/jobs/{job2!.JobId}/items/{key1}/original?offset=0", probeReq);
            dedupeResp.EnsureSuccessStatusCode();
            var dedupeDto = await dedupeResp.Content.ReadFromJsonAsync<UploadProgressResponseDto>(BridgeJson.Options);
            Assert.True(dedupeDto!.Complete);
            Assert.Equal("stored", dedupeDto.State);
            Assert.True(dedupeDto.Deduplicated);
        }

        Assert.False(File.Exists(Path.Combine(fx.BackupRoot, "MyPhone", "Download", "IMG_0001.png")));
        var indexed = await fx.Store.FindBackupsByHashAsync(orig1Sha);
        Assert.Equal(2, indexed.Count);

        // 4. Same filename, different hash creates "IMG_0001 (2).png".
        var orig2 = MakeValidPng(200, 150, Color.Green);
        var proxy2 = MakeValidPng(64, 64, Color.Green);
        var key2 = Convert.ToHexStringLower(SHA256.HashData(proxy2));

        var job3 = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Reddit", AlbumName = "Reddit" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key2, Ext = "png", OrigName = "IMG_0001.png", OrigBytes = orig2.Length, ProxyBytes = proxy2.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        using (var p2 = new ByteArrayContent(proxy2))
        {
            (await client.PutAsync($"/v1/jobs/{job3!.JobId}/items/{key2}/proxy?offset=0", p2)).EnsureSuccessStatusCode();
        }
        await fx.Engine.WaitForJobAsync(job3.JobId);

        using (var o2 = new ByteArrayContent(orig2))
        {
            o2.Headers.Add("X-Content-SHA256", Convert.ToHexStringLower(SHA256.HashData(orig2)));
            var r = await client.PutAsync($"/v1/jobs/{job3.JobId}/items/{key2}/original?offset=0", o2);
            r.EnsureSuccessStatusCode();
        }

        Assert.True(File.Exists(Path.Combine(fx.BackupRoot, "MyPhone", "Pictures", "Reddit", "IMG_0001 (2).png")));
        Assert.True(File.Exists(Path.Combine(fx.BackupRoot, "MyPhone", "Pictures", "Reddit", "IMG_0001 (2).txt")));
    }

    [Fact]
    public async Task Original_backup_returns_disk_full_507_and_raises_warning_when_below_min_free_gb()
    {
        await using var fx = await BackupTestFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client = fx.CreatePinnedClient();
        var pair = await PairPhoneAsync(fx, client, "LowDiskPhone");
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: true, requireApproval: false);
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        var orig = MakeValidPng(100, 100, Color.Yellow);
        var proxy = MakeValidPng(64, 64, Color.Yellow);
        var key = Convert.ToHexStringLower(SHA256.HashData(proxy));

        var job = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "DCIM/Camera", AlbumName = "Camera" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key, Ext = "png", OrigName = "low.png", OrigBytes = orig.Length, ProxyBytes = proxy.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        // Simulate 2 GB free (< 5 GB setting).
        fx.SimulatedFreeBytes = 2L * 1024 * 1024 * 1024;
        using var content = new ByteArrayContent(orig);
        content.Headers.Add("X-Content-SHA256", Convert.ToHexStringLower(SHA256.HashData(orig)));
        var resp = await client.PutAsync($"/v1/jobs/{job!.JobId}/items/{key}/original?offset=0", content);

        Assert.Equal(HttpStatusCode.InsufficientStorage, resp.StatusCode);
        var err = await resp.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
        Assert.Equal("disk_full", err!.Error.Code);
        Assert.NotEmpty(fx.LowDiskWarnings);
    }

    [Fact]
    public async Task Original_backup_accepts_over_5mb_original_and_rejects_hash_mismatch()
    {
        await using var fx = await BackupTestFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client = fx.CreatePinnedClient();
        var pair = await PairPhoneAsync(fx, client, "BigFilePhone");
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: true, requireApproval: false);
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        // 6 MB valid BMP magic payload (larger than 5 MB proxy limit).
        var bigBmp = new byte[6 * 1024 * 1024];
        bigBmp[0] = (byte)'B';
        bigBmp[1] = (byte)'M';
        var bigSha = Convert.ToHexStringLower(SHA256.HashData(bigBmp));

        var proxy = MakeValidPng(64, 64, Color.Purple);
        var key = Convert.ToHexStringLower(SHA256.HashData(proxy));

        var job = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Large", AlbumName = "Large" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key, Ext = "bmp", OrigName = "big.bmp", OrigBytes = bigBmp.Length, ProxyBytes = proxy.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        // First send with wrong X-Content-SHA256 -> 400 hash_mismatch.
        using (var badReq = new ByteArrayContent(bigBmp))
        {
            badReq.Headers.Add("X-Content-SHA256", new string('0', 64));
            var badResp = await client.PutAsync($"/v1/jobs/{job!.JobId}/items/{key}/original?offset=0", badReq);
            Assert.Equal(HttpStatusCode.BadRequest, badResp.StatusCode);
            var err = await badResp.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
            Assert.Equal("hash_mismatch", err!.Error.Code);
        }

        // Resend with correct X-Content-SHA256 -> succeeds over 5 MB proxy body limit.
        using (var okReq = new ByteArrayContent(bigBmp))
        {
            okReq.Headers.Add("X-Content-SHA256", bigSha);
            var okResp = await client.PutAsync($"/v1/jobs/{job.JobId}/items/{key}/original?offset=0", okReq);
            okResp.EnsureSuccessStatusCode();
            var dto = await okResp.Content.ReadFromJsonAsync<UploadProgressResponseDto>(BridgeJson.Options);
            Assert.True(dto!.Complete);
            Assert.Equal("stored", dto.State);
        }

        Assert.True(File.Exists(Path.Combine(fx.BackupRoot, "BigFilePhone", "Pictures", "Large", "big.bmp")));
    }

    [Fact]
    public async Task Original_backup_applies_retag_policy_merge_and_replace_to_existing_desktop_sidecars()
    {
        await using var fx = await BackupTestFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client = fx.CreatePinnedClient();
        var pair = await PairPhoneAsync(fx, client, "PolicyPhone");
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: true, requireApproval: false);
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        var orig = MakeValidPng(90, 90, Color.Cyan);
        var proxy = MakeValidPng(64, 64, Color.Cyan);
        var key = Convert.ToHexStringLower(SHA256.HashData(proxy));

        var targetDir = Path.Combine(fx.BackupRoot, "PolicyPhone", "Pictures", "Existing");
        Directory.CreateDirectory(targetDir);
        var existingTxtPath = Path.Combine(targetDir, "merge_test.txt");
        await File.WriteAllTextAsync(existingTxtPath, "custom_tag, existing_tag");

        // Bridge RetagPolicy is replace, but the job asked for merge. The job policy wins.
        var settings = fx.SettingsStore.Load();
        settings.RetagPolicy = "replace";
        fx.SettingsStore.Save(settings);

        var job = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Existing", AlbumName = "Existing" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key, Ext = "png", OrigName = "merge_test.png", OrigBytes = orig.Length, ProxyBytes = proxy.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        using (var p = new ByteArrayContent(proxy))
        {
            (await client.PutAsync($"/v1/jobs/{job!.JobId}/items/{key}/proxy?offset=0", p)).EnsureSuccessStatusCode();
        }
        await fx.Engine.WaitForJobAsync(job.JobId);

        // Job policy "merge" keeps existing tags even though bridge.json says replace.
        using (var o = new ByteArrayContent(orig))
        {
            o.Headers.Add("X-Content-SHA256", Convert.ToHexStringLower(SHA256.HashData(orig)));
            (await client.PutAsync($"/v1/jobs/{job.JobId}/items/{key}/original?offset=0", o)).EnsureSuccessStatusCode();
        }

        var mergedText = await File.ReadAllTextAsync(existingTxtPath);
        Assert.Contains("custom tag", mergedText);
        Assert.Contains("existing tag", mergedText);
        Assert.Contains("1girl", mergedText);

        // Job policy "replace" overwrites, even when bridge.json is back to merge.
        settings = fx.SettingsStore.Load();
        settings.RetagPolicy = "merge";
        fx.SettingsStore.Save(settings);

        var origReplace = MakeValidPng(95, 95, Color.Magenta);
        var proxyReplace = MakeValidPng(64, 64, Color.Magenta);
        var keyReplace = Convert.ToHexStringLower(SHA256.HashData(proxyReplace));
        var replaceTxtPath = Path.Combine(targetDir, "replace_test.txt");
        await File.WriteAllTextAsync(replaceTxtPath, "stale_tag");

        var jobReplace = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Existing", AlbumName = "Existing" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "replace" },
            Items = [new() { ItemKey = keyReplace, Ext = "png", OrigName = "replace_test.png", OrigBytes = origReplace.Length, ProxyBytes = proxyReplace.Length, Width = 64, Height = 64 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        using (var p2 = new ByteArrayContent(proxyReplace))
        {
            (await client.PutAsync($"/v1/jobs/{jobReplace!.JobId}/items/{keyReplace}/proxy?offset=0", p2)).EnsureSuccessStatusCode();
        }
        await fx.Engine.WaitForJobAsync(jobReplace.JobId);

        using (var o2 = new ByteArrayContent(origReplace))
        {
            o2.Headers.Add("X-Content-SHA256", Convert.ToHexStringLower(SHA256.HashData(origReplace)));
            (await client.PutAsync($"/v1/jobs/{jobReplace.JobId}/items/{keyReplace}/original?offset=0", o2)).EnsureSuccessStatusCode();
        }

        var replacedText = await File.ReadAllTextAsync(replaceTxtPath);
        Assert.DoesNotContain("stale", replacedText);
        Assert.Contains("1girl", replacedText);
    }

    [Fact]
    public async Task Original_backup_requires_content_sha256_on_the_first_chunk()
    {
        await using var fx = await BackupTestFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client = fx.CreatePinnedClient();
        var pair = await PairPhoneAsync(fx, client, "HashPhone");
        await fx.Store.SetDeviceFlagsAsync(pair.DeviceId, allowBackup: true, requireApproval: false);
        client.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        var orig = MakeValidPng(48, 48, Color.Orange);
        var proxy = MakeValidPng(32, 32, Color.Orange);
        var key = Convert.ToHexStringLower(SHA256.HashData(proxy));
        var job = await (await client.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Hash", AlbumName = "Hash" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = true, Policy = "merge" },
            Items = [new() { ItemKey = key, Ext = "png", OrigName = "need-hash.png", OrigBytes = orig.Length, ProxyBytes = proxy.Length, Width = 32, Height = 32 }]
        }, BridgeJson.Options)).Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        using var missing = new ByteArrayContent(orig);
        var resp = await client.PutAsync($"/v1/jobs/{job!.JobId}/items/{key}/original?offset=0", missing);
        Assert.Equal(HttpStatusCode.BadRequest, resp.StatusCode);
        var err = await resp.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
        Assert.Equal("hash_mismatch", err!.Error.Code);
        Assert.False(File.Exists(Path.Combine(fx.BackupRoot, "HashPhone", "Pictures", "Hash", "need-hash.png")));
    }
}
