using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.Data.Sqlite;
using Seiri.Core.Models;
using Seiri.Tagging;

namespace Seiri.Bridge.Tests;

public class JobEngineTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-engine-{Guid.NewGuid():N}");

    public JobEngineTests()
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

    private HomeResolver SetupHomeWithInstalledModel()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();

        var modelDir = Path.Combine(home.ModelsDirectory, "wd-eva02-large-tagger-v3");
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
            home.SettingsPath,
            JsonSerializer.Serialize(appSettings, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase }));
        return home;
    }

    private static string CreateTestImage(string dir, string fileName, string content)
    {
        Directory.CreateDirectory(dir);
        var path = Path.Combine(dir, fileName);
        File.WriteAllText(path, content);
        return path;
    }

    private static string Sha256Hex(string filePath) =>
        Convert.ToHexStringLower(SHA256.HashData(File.ReadAllBytes(filePath)));

    [Fact]
    public async Task Engine_tags_dedupes_via_result_cache_handles_failure_and_cleans_spool()
    {
        var home = SetupHomeWithInstalledModel();
        var bridgeStore = new BridgeSettingsStore(home);
        var appReader = new BridgeAppSettingsReader(home);
        var settings = bridgeStore.Load();
        settings.PauseOnFullscreen = false;
        bridgeStore.Save(settings);
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader, FakeWorkerPath());

        await using var engine = new JobEngine(home, bridgeStore, jobStore, spool, host);
        await engine.StartAsync();

        var srcDir = Path.Combine(_tempDir, "src");
        var ok1 = CreateTestImage(srcDir, "img1.png", "ok-1");
        var crashOnce = CreateTestImage(srcDir, "crash-once-2.png", "crash-once-2");
        var permFail = CreateTestImage(srcDir, "fail-perm-3.png", "fail-perm-3");

        var k1 = Sha256Hex(ok1);
        var k2 = Sha256Hex(crashOnce);
        var k3 = Sha256Hex(permFail);

        var create = await engine.CreateJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Test", "Test"),
            new JobOptionsSpec("android", false, "merge"),
            [
                new JobItemInput(k1, "png", "img1.png", 10, 10, 448, 336, ok1),
                new JobItemInput(k2, "png", "crash-once-2.png", 10, 10, 448, 336, crashOnce),
                new JobItemInput(k3, "png", "fail-perm-3.png", 10, 10, 448, 336, permFail)
            ]);

        var status = await engine.WaitForJobAsync(create.JobId);
        Assert.Equal(JobStates.CompletedWithErrors, status.State);
        Assert.Equal(3, status.Counts.Total);
        Assert.Equal(2, status.Counts.Tagged);
        Assert.Equal(1, status.Counts.Failed);
        Assert.Equal(3, status.LastSeq);

        var page = await engine.GetResultsAsync(create.JobId, 0, 500);
        Assert.NotNull(page);
        Assert.True(page.Done);
        Assert.Equal(3, page.Results.Count);
        Assert.Contains(page.Results, r => r.ItemKey == k1 && r.Status == ItemStates.Tagged && r.Sidecar!.EndsWith('\n'));
        Assert.Contains(page.Results, r => r.ItemKey == k2 && r.Status == ItemStates.Tagged);
        Assert.Contains(page.Results, r => r.ItemKey == k3 && r.Status == ItemStates.Failed && r.Error == "decode_failed");

        // Ack deletes spool folder.
        await engine.AckResultsAsync(create.JobId, page.LastSeq);
        Assert.False(Directory.Exists(spool.GetJobDirectory(create.JobId)));

        // Creating a second job with k1 hits the result cache immediately (haveResult).
        var second = await engine.CreateJobAsync(
            "dev-2",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Test", "Test"),
            new JobOptionsSpec("android", false, "merge"),
            [new JobItemInput(k1, "png", "img1.png", 10, 10, 448, 336)]);

        Assert.Equal(JobStates.Completed, second.State);
        Assert.Single(second.Items);
        Assert.Equal("haveResult", second.Items[0].State);
    }

    [Fact]
    public async Task Engine_recovers_interrupted_tagging_items_on_restart()
    {
        var home = SetupHomeWithInstalledModel();
        var bridgeStore = new BridgeSettingsStore(home);
        var appReader = new BridgeAppSettingsReader(home);
        var settings = bridgeStore.Load();
        settings.PauseOnFullscreen = false;
        bridgeStore.Save(settings);
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));

        var srcDir = Path.Combine(_tempDir, "src");
        var imgPath = CreateTestImage(srcDir, "recover.png", "recover-payload");
        var key = Sha256Hex(imgPath);
        var jobId = Guid.NewGuid().ToString("D");
        var spoolPath = spool.GetProxyPath(jobId, key, ".png");
        Directory.CreateDirectory(Path.GetDirectoryName(spoolPath)!);
        File.Copy(imgPath, spoolPath);

        // Simulate a mid-run crash where job_items was stuck in 'tagging'.
        await using (var preStore = new JobStore(home.BridgeDbPath))
        {
            await preStore.InitializeAsync();
            await using var conn = new SqliteConnection($"Data Source={home.BridgeDbPath};Pooling=False");
            await conn.OpenAsync();
            await using var cmd = conn.CreateCommand();
            var now = DateTimeOffset.UtcNow.ToString("O");
            cmd.CommandText = """
                INSERT INTO jobs (job_id, client_job_id, device_id, state, profile, backup, policy, last_seq, created_at, updated_at)
                VALUES ($jid, $cid, 'dev-1', 'running', 'android', 0, 'merge', 0, $now, $now);
                INSERT INTO job_items (job_id, item_key, state, ext, orig_name, orig_bytes, proxy_bytes, spool_path, created_at, updated_at)
                VALUES ($jid, $key, 'tagging', 'png', 'recover.png', 10, 10, $spool, $now, $now);
                """;
            cmd.Parameters.AddWithValue("$jid", jobId);
            cmd.Parameters.AddWithValue("$cid", Guid.NewGuid().ToString("D"));
            cmd.Parameters.AddWithValue("$key", key);
            cmd.Parameters.AddWithValue("$spool", spoolPath);
            cmd.Parameters.AddWithValue("$now", now);
            await cmd.ExecuteNonQueryAsync();
        }

        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader, FakeWorkerPath());
        await using var engine = new JobEngine(home, bridgeStore, jobStore, spool, host);
        await engine.StartAsync();

        var status = await engine.WaitForJobAsync(jobId);
        Assert.Equal(JobStates.Completed, status.State);
        Assert.Equal(1, status.Counts.Tagged);
    }

    [Fact]
    public async Task Engine_waits_for_TaggerLease_when_app_holds_lock()
    {
        var home = SetupHomeWithInstalledModel();
        var bridgeStore = new BridgeSettingsStore(home);
        var appReader = new BridgeAppSettingsReader(home);
        var settings = bridgeStore.Load();
        settings.PauseOnFullscreen = false;
        bridgeStore.Save(settings);
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader, FakeWorkerPath());

        var srcDir = Path.Combine(_tempDir, "src");
        var img = CreateTestImage(srcDir, "leased.png", "leased");
        var key = Sha256Hex(img);

        await using var appLease = await TaggerLease.AcquireAsync(home, "app");
        await using var engine = new JobEngine(home, bridgeStore, jobStore, spool, host);
        await engine.StartAsync();

        var created = await engine.CreateJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Test", "Test"),
            new JobOptionsSpec("android", false, "merge"),
            [new JobItemInput(key, "png", "leased.png", 10, 10, 448, 336, img)]);

        // Poll briefly while app holds lease -> bridge must report waitingFor = "app" and not complete.
        string? observedWaiting = null;
        for (var i = 0; i < 20; i++)
        {
            var mid = await engine.GetJobStatusAsync(created.JobId);
            if (mid?.Queue.WaitingFor == "app")
            {
                observedWaiting = "app";
                break;
            }

            await Task.Delay(50);
        }

        Assert.Equal("app", observedWaiting);
        var midStatus = await engine.GetJobStatusAsync(created.JobId);
        Assert.False(JobStates.IsTerminal(midStatus!.State));

        await appLease.DisposeAsync();

        var final = await engine.WaitForJobAsync(created.JobId);
        Assert.Equal(JobStates.Completed, final.State);
        Assert.Equal(1, final.Counts.Tagged);
    }

    [Fact]
    public async Task JobStore_dequeues_round_robin_across_devices()
    {
        var home = SetupHomeWithInstalledModel();
        var bridgeStore = new BridgeSettingsStore(home);
        var settings = bridgeStore.Load();
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        await using var store = new JobStore(home.BridgeDbPath);
        await store.InitializeAsync();

        var srcDir = Path.Combine(_tempDir, "src");
        var a1 = CreateTestImage(srcDir, "a1.png", "a1");
        var a2 = CreateTestImage(srcDir, "a2.png", "a2");
        var b1 = CreateTestImage(srcDir, "b1.png", "b1");

        await store.CreateOrGetJobAsync(
            "dev-a",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("A", "A"),
            new JobOptionsSpec(),
            [
                new JobItemInput(Sha256Hex(a1), "png", "a1.png", 2, 2, 448, 448, a1),
                new JobItemInput(Sha256Hex(a2), "png", "a2.png", 2, 2, 448, 448, a2)
            ],
            new AppSettings(),
            "sig",
            30,
            1024,
            false,
            spool);

        await store.CreateOrGetJobAsync(
            "dev-b",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("B", "B"),
            new JobOptionsSpec(),
            [new JobItemInput(Sha256Hex(b1), "png", "b1.png", 2, 2, 448, 448, b1)],
            new AppSettings(),
            "sig",
            30,
            1024,
            false,
            spool);

        var first = await store.TryDequeueNextWorkItemAsync(lastDeviceId: null);
        Assert.NotNull(first);
        Assert.Equal("dev-a", first.DeviceId);

        var second = await store.TryDequeueNextWorkItemAsync(lastDeviceId: first.DeviceId);
        Assert.NotNull(second);
        Assert.Equal("dev-b", second.DeviceId);

        var third = await store.TryDequeueNextWorkItemAsync(lastDeviceId: second.DeviceId);
        Assert.NotNull(third);
        Assert.Equal("dev-a", third.DeviceId);
    }
}
