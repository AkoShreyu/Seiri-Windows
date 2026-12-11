using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.Data.Sqlite;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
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

    [Fact]
    public async Task CancelJob_writes_a_skipped_cancelled_result_for_each_open_item()
    {
        var home = SetupHomeWithInstalledModel();
        var bridgeStore = new BridgeSettingsStore(home);
        var settings = bridgeStore.Load();
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        await using var store = new JobStore(home.BridgeDbPath);
        await store.InitializeAsync();

        var srcDir = Path.Combine(_tempDir, "cancel-src");
        var taggedPath = CreateTestImage(srcDir, "tagged.png", "tagged-body");
        var openPath = CreateTestImage(srcDir, "open.png", "open-body");
        var taggedKey = Sha256Hex(taggedPath);
        var openKey = Sha256Hex(openPath);
        var declaredKey = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes("declared-only")));

        var created = await store.CreateOrGetJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Cancel", "Cancel"),
            new JobOptionsSpec("android", false, "merge"),
            [
                new JobItemInput(taggedKey, "png", "tagged.png", 4, 4, 8, 8, taggedPath),
                new JobItemInput(openKey, "png", "open.png", 4, 4, 8, 8, openPath),
                new JobItemInput(declaredKey, "png", "declared.png", 4, 4, 8, 8)
            ],
            new AppSettings(),
            "sig",
            30,
            1024,
            false,
            spool);

        await store.CompleteItemTaggedAsync(
            new QueuedWorkItem(created.JobId, "dev-1", taggedKey, "android", string.Empty),
            new TaggerOk
            {
                Id = taggedKey,
                Tags = [new ScoredTag { Name = "1girl", Category = "general", Score = 0.9f, ModelId = "t" }]
            },
            "sig",
            new AppSettings());

        await store.CancelJobAsync(created.JobId);

        var status = await store.GetJobStatusAsync(created.JobId);
        Assert.NotNull(status);
        Assert.Equal(JobStates.Cancelled, status.State);
        Assert.Equal(1, status.Counts.Tagged);
        Assert.Equal(2, status.Counts.Skipped);
        Assert.Equal(3, status.LastSeq);

        var page = await store.GetResultsAsync(created.JobId, 0, 50);
        Assert.NotNull(page);
        Assert.True(page.Done);
        Assert.Equal(3, page.Results.Count);
        Assert.Contains(page.Results, r => r.ItemKey == taggedKey && r.Status == ItemStates.Tagged && r.Error is null);
        Assert.Contains(page.Results, r =>
            r.ItemKey == openKey && r.Status == ItemStates.Skipped && r.Error == "cancelled");
        Assert.Contains(page.Results, r =>
            r.ItemKey == declaredKey && r.Status == ItemStates.Skipped && r.Error == "cancelled");
    }

    [Fact]
    public async Task Cancel_settles_the_tagging_item_and_ignores_a_late_tag_result()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();
        var bridgeStore = new BridgeSettingsStore(home);
        var settings = bridgeStore.Load();
        settings.PauseOnFullscreen = false;
        settings.DeleteSpoolAfterAck = true;
        bridgeStore.Save(settings);
        var appReader = new BridgeAppSettingsReader(home);
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader, "unused-worker.exe");
        await using var engine = new JobEngine(home, bridgeStore, jobStore, spool, host);
        await jobStore.InitializeAsync();

        var srcDir = Path.Combine(_tempDir, "cancel-inflight");
        var taggingPath = CreateTestImage(srcDir, "inflight.png", "inflight-body");
        var queuedPath = CreateTestImage(srcDir, "waiting.png", "waiting-body");
        var taggingKey = Sha256Hex(taggingPath);
        var queuedKey = Sha256Hex(queuedPath);
        var declaredKey = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes("declared-only")));

        var created = await jobStore.CreateOrGetJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Cancel", "Cancel"),
            new JobOptionsSpec("android", false, "merge"),
            [
                new JobItemInput(taggingKey, "png", "inflight.png", 4, 4, 8, 8, taggingPath),
                new JobItemInput(queuedKey, "png", "waiting.png", 4, 4, 8, 8, queuedPath),
                new JobItemInput(declaredKey, "png", "declared.png", 4, 4, 8, 8)
            ],
            new AppSettings(),
            "sig",
            30,
            1024,
            false,
            spool);

        var inflight = await jobStore.TryDequeueNextWorkItemAsync(lastDeviceId: null);
        Assert.NotNull(inflight);
        Assert.Equal(taggingKey, inflight.ItemKey);
        var taggingSpool = spool.GetProxyPath(created.JobId, taggingKey, ".png");
        var queuedSpool = spool.GetProxyPath(created.JobId, queuedKey, ".png");
        Assert.True(File.Exists(taggingSpool));
        Assert.True(File.Exists(queuedSpool));

        await engine.CancelJobAsync(created.JobId);

        // The in-flight file stays until TagAsync returns. The others are released now.
        Assert.True(File.Exists(taggingSpool));
        Assert.False(File.Exists(queuedSpool));

        var status = await engine.GetJobStatusAsync(created.JobId);
        Assert.NotNull(status);
        Assert.Equal(JobStates.Cancelled, status.State);
        Assert.Equal(3, status.Counts.Skipped);
        Assert.Equal(0, status.Counts.Tagged);
        Assert.Equal(3, status.LastSeq);

        var mid = await engine.GetResultsAsync(created.JobId, 0, 50);
        Assert.NotNull(mid);
        Assert.True(mid.Done);
        Assert.Equal(3, mid.LastSeq);
        Assert.Equal(3, mid.Results.Count);
        Assert.Contains(mid.Results, r =>
            r.ItemKey == taggingKey && r.Status == ItemStates.Skipped && r.Error == "cancelled");
        Assert.Contains(mid.Results, r =>
            r.ItemKey == queuedKey && r.Status == ItemStates.Skipped && r.Error == "cancelled");
        Assert.Contains(mid.Results, r =>
            r.ItemKey == declaredKey && r.Status == ItemStates.Skipped && r.Error == "cancelled");
        var taggingSeq = mid.Results.Single(r => r.ItemKey == taggingKey).Seq;

        var poll = await engine.GetResultsAsync(created.JobId, mid.LastSeq, 50);
        Assert.NotNull(poll);
        Assert.Empty(poll.Results);
        Assert.True(poll.Done);

        await jobStore.CompleteItemTaggedAsync(
            inflight,
            new TaggerOk
            {
                Id = taggingKey,
                Tags = [new ScoredTag { Name = "1girl", Category = "general", Score = 0.9f }]
            },
            "sig",
            new AppSettings());
        await jobStore.CompleteItemFailedAsync(inflight, "worker_crashed", "late failure", retryable: false);

        var after = await engine.GetResultsAsync(created.JobId, 0, 50);
        Assert.NotNull(after);
        Assert.True(after.Done);
        Assert.Equal(3, after.LastSeq);
        Assert.Equal(3, after.Results.Count);
        Assert.Contains(after.Results, r =>
            r.ItemKey == taggingKey && r.Seq == taggingSeq && r.Status == ItemStates.Skipped && r.Error == "cancelled");
        Assert.Equal(ItemStates.Skipped, await ReadItemStateForKeyAsync(home.BridgeDbPath, created.JobId, taggingKey));

        var afterStatus = await engine.GetJobStatusAsync(created.JobId);
        Assert.NotNull(afterStatus);
        Assert.Equal(JobStates.Cancelled, afterStatus.State);
        Assert.Equal(3, afterStatus.LastSeq);
        Assert.Equal(3, afterStatus.Counts.Skipped);
        Assert.Equal(0, afterStatus.Counts.Tagged);
        Assert.Equal(0, afterStatus.Counts.Failed);
    }

    [Fact]
    public async Task Restart_after_cancel_does_not_requeue_tagging_rows()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();
        var bridgeStore = new BridgeSettingsStore(home);
        var settings = bridgeStore.Load();
        settings.PauseOnFullscreen = false;
        bridgeStore.Save(settings);
        var appReader = new BridgeAppSettingsReader(home);
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader, "unused-worker.exe");
        await using var engine = new JobEngine(home, bridgeStore, jobStore, spool, host);
        await jobStore.InitializeAsync();

        var srcDir = Path.Combine(_tempDir, "cancel-restart");
        var taggingPath = CreateTestImage(srcDir, "inflight.png", "inflight-body");
        var queuedPath = CreateTestImage(srcDir, "waiting.png", "waiting-body");
        var taggingKey = Sha256Hex(taggingPath);
        var queuedKey = Sha256Hex(queuedPath);
        var declaredKey = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes("declared-only")));

        var created = await jobStore.CreateOrGetJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Cancel", "Cancel"),
            new JobOptionsSpec("android", false, "merge"),
            [
                new JobItemInput(taggingKey, "png", "inflight.png", 4, 4, 8, 8, taggingPath),
                new JobItemInput(queuedKey, "png", "waiting.png", 4, 4, 8, 8, queuedPath),
                new JobItemInput(declaredKey, "png", "declared.png", 4, 4, 8, 8)
            ],
            new AppSettings(),
            "sig",
            30,
            1024,
            false,
            spool);

        var inflight = await jobStore.TryDequeueNextWorkItemAsync(lastDeviceId: null);
        Assert.NotNull(inflight);
        Assert.Equal(taggingKey, inflight.ItemKey);
        var taggingSpool = spool.GetProxyPath(created.JobId, taggingKey, ".png");
        Assert.True(File.Exists(taggingSpool));

        await engine.CancelJobAsync(created.JobId);
        Assert.Equal(ItemStates.Skipped, await ReadItemStateForKeyAsync(home.BridgeDbPath, created.JobId, taggingKey));

        var runningPath = CreateTestImage(srcDir, "still-running.png", "still-running");
        var runningKey = Sha256Hex(runningPath);
        var running = await jobStore.CreateOrGetJobAsync(
            "dev-2",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Live", "Live"),
            new JobOptionsSpec("android", false, "merge"),
            [new JobItemInput(runningKey, "png", "still-running.png", 4, 4, 8, 8, runningPath)],
            new AppSettings(),
            "sig",
            30,
            1024,
            false,
            spool);
        var runningItem = await jobStore.TryDequeueNextWorkItemAsync(lastDeviceId: null);
        Assert.NotNull(runningItem);
        Assert.Equal(running.JobId, runningItem.JobId);
        var runningSpool = spool.GetProxyPath(running.JobId, runningKey, ".png");
        Assert.True(File.Exists(runningSpool));

        await engine.DisposeAsync();

        var leftoverJobId = Guid.NewGuid().ToString("D");
        var leftoverKey = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes("leftover-tagging")));
        var leftoverSpool = spool.GetProxyPath(leftoverJobId, leftoverKey, ".png");
        Directory.CreateDirectory(Path.GetDirectoryName(leftoverSpool)!);
        await File.WriteAllTextAsync(leftoverSpool, "leftover");
        var now = DateTimeOffset.UtcNow.ToString("O");
        var skippedJson =
            "{\"seq\":1,\"itemKey\":\"" + leftoverKey + "\",\"status\":\"skipped\",\"error\":\"cancelled\",\"message\":\"cancelled\"}";
        await using (var conn = new SqliteConnection($"Data Source={home.BridgeDbPath};Pooling=False"))
        {
            await conn.OpenAsync();
            await using (var pragma = conn.CreateCommand())
            {
                pragma.CommandText = "PRAGMA busy_timeout = 5000;";
                await pragma.ExecuteNonQueryAsync();
            }

            await using var cmd = conn.CreateCommand();
            cmd.CommandText = """
                INSERT INTO jobs (job_id, client_job_id, device_id, state, profile, backup, policy, last_seq, created_at, updated_at)
                VALUES ($jid, $cid, 'dev-3', 'cancelled', 'android', 0, 'merge', 1, $now, $now);
                INSERT INTO job_items (
                    job_id, item_key, state, ext, orig_name, orig_bytes, proxy_bytes, spool_path,
                    error, error_message, seq, result_json, created_at, updated_at)
                VALUES (
                    $jid, $key, 'tagging', 'png', 'leftover.png', 4, 4, $spool,
                    'cancelled', 'cancelled', 1, $json, $now, $now);
                """;
            cmd.Parameters.AddWithValue("$jid", leftoverJobId);
            cmd.Parameters.AddWithValue("$cid", Guid.NewGuid().ToString("D"));
            cmd.Parameters.AddWithValue("$key", leftoverKey);
            cmd.Parameters.AddWithValue("$spool", leftoverSpool);
            cmd.Parameters.AddWithValue("$json", skippedJson);
            cmd.Parameters.AddWithValue("$now", now);
            await cmd.ExecuteNonQueryAsync();
        }

        await using var restarted = new JobStore(home.BridgeDbPath);
        await restarted.InitializeAsync();
        var active = await restarted.RecoverOnStartupAsync(30, 30);
        Assert.DoesNotContain(created.JobId, active);
        Assert.DoesNotContain(leftoverJobId, active);
        Assert.Contains(running.JobId, active);

        var cancelled = await restarted.GetJobStatusAsync(created.JobId);
        Assert.NotNull(cancelled);
        Assert.Equal(JobStates.Cancelled, cancelled.State);
        Assert.Equal(3, cancelled.Counts.Skipped);
        Assert.Equal(0, cancelled.Counts.Uploaded);
        Assert.Equal(ItemStates.Skipped, await ReadItemStateForKeyAsync(home.BridgeDbPath, created.JobId, taggingKey));
        Assert.Equal(ItemStates.Skipped, await ReadItemStateForKeyAsync(home.BridgeDbPath, created.JobId, queuedKey));
        Assert.Equal(ItemStates.Tagging, await ReadItemStateForKeyAsync(home.BridgeDbPath, leftoverJobId, leftoverKey));
        Assert.Equal(ItemStates.Queued, await ReadItemStateForKeyAsync(home.BridgeDbPath, running.JobId, runningKey));

        var page = await restarted.GetResultsAsync(created.JobId, 0, 50);
        Assert.NotNull(page);
        Assert.True(page.Done);
        Assert.Equal(3, page.Results.Count);

        var next = await restarted.TryDequeueNextWorkItemAsync(lastDeviceId: null);
        Assert.NotNull(next);
        Assert.Equal(running.JobId, next.JobId);
        Assert.Equal(runningKey, next.ItemKey);
        Assert.Null(await restarted.TryDequeueNextWorkItemAsync(next.DeviceId));

        spool.SweepOrphans(active, TimeSpan.FromHours(24));
        Assert.False(File.Exists(taggingSpool));
        Assert.False(File.Exists(leftoverSpool));
        Assert.True(File.Exists(runningSpool));
    }

    [Fact]
    public async Task Engine_model_missing_fails_the_job_and_writes_retryable_result_rows()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();
        File.WriteAllText(
            home.SettingsPath,
            JsonSerializer.Serialize(
                new AppSettings { ExecutionProvider = "CPU", EnabledModelIds = [], MaxTags = 32 },
                new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase }));

        var bridgeStore = new BridgeSettingsStore(home);
        var settings = bridgeStore.Load();
        settings.PauseOnFullscreen = false;
        bridgeStore.Save(settings);
        var appReader = new BridgeAppSettingsReader(home);
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader, "unused-worker.exe");
        await using var engine = new JobEngine(home, bridgeStore, jobStore, spool, host);
        await engine.StartAsync();

        var srcDir = Path.Combine(_tempDir, "nomodel");
        var a = CreateTestImage(srcDir, "a.png", "a");
        var b = CreateTestImage(srcDir, "b.png", "b");
        var keyA = Sha256Hex(a);
        var keyB = Sha256Hex(b);
        var declaredKey = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes("not-uploaded")));

        var created = await engine.CreateJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/NoModel", "NoModel"),
            new JobOptionsSpec("android", false, "merge"),
            [
                new JobItemInput(keyA, "png", "a.png", 4, 4, 8, 8, a),
                new JobItemInput(keyB, "png", "b.png", 4, 4, 8, 8, b),
                new JobItemInput(declaredKey, "png", "c.png", 4, 4, 8, 8)
            ]);

        var status = await engine.WaitForJobAsync(created.JobId);
        Assert.Equal(JobStates.Failed, status.State);
        Assert.Contains("model_missing", status.Message, StringComparison.Ordinal);
        Assert.Equal(2, status.Counts.Failed);
        Assert.Equal(2, status.LastSeq);

        var page = await engine.GetResultsAsync(created.JobId, 0, 50);
        Assert.NotNull(page);
        Assert.True(page.Done);
        Assert.Equal(2, page.Results.Count);
        Assert.Contains(page.Results, r =>
            r.ItemKey == keyA && r.Status == ItemStates.Failed && r.Error == "model_missing" && r.Retryable == true);
        Assert.Contains(page.Results, r =>
            r.ItemKey == keyB && r.Status == ItemStates.Failed && r.Error == "model_missing" && r.Retryable == true);
        Assert.DoesNotContain(page.Results, r => r.ItemKey == declaredKey);
    }

    [Fact(Timeout = 60000)]
    public async Task Engine_keeps_spool_file_when_shutdown_cancels_an_in_flight_item()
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

        var srcDir = Path.Combine(_tempDir, "shutdown");
        var img = CreateTestImage(srcDir, "hang.png", "hang");
        var key = Sha256Hex(img);
        var created = await engine.CreateJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Shutdown", "Shutdown"),
            new JobOptionsSpec("android", false, "merge"),
            [new JobItemInput(key, "png", "hang.png", 4, 4, 8, 8, img)]);

        var spoolPath = spool.GetProxyPath(created.JobId, key, ".png");
        var sawTagging = false;
        for (var i = 0; i < 100; i++)
        {
            if (await ReadItemStateAsync(home.BridgeDbPath, created.JobId) == ItemStates.Tagging)
            {
                sawTagging = true;
                break;
            }

            await Task.Delay(50);
        }

        Assert.True(sawTagging, "Item never reached tagging.");
        await Task.Delay(200);
        await engine.DisposeAsync();

        Assert.True(File.Exists(spoolPath));
        Assert.Equal(ItemStates.Tagging, await ReadItemStateAsync(home.BridgeDbPath, created.JobId));

        await File.WriteAllTextAsync(spoolPath, "ready-image");
        var jobStore2 = new JobStore(home.BridgeDbPath);
        var host2 = new BridgeTaggerHost(home, bridgeStore, appReader, FakeWorkerPath());
        await using var engine2 = new JobEngine(home, bridgeStore, jobStore2, spool, host2);
        await engine2.StartAsync();

        var status = await engine2.WaitForJobAsync(created.JobId);
        Assert.Equal(JobStates.Completed, status.State);
        Assert.Equal(1, status.Counts.Tagged);
        var spoolDeleted = false;
        for (var i = 0; i < 50 && !spoolDeleted; i++)
        {
            spoolDeleted = !File.Exists(spoolPath);
            if (!spoolDeleted)
            {
                await Task.Delay(20);
            }
        }

        Assert.True(spoolDeleted);
    }

    private static async Task<string?> ReadItemStateAsync(string dbPath, string jobId)
    {
        await using var conn = new SqliteConnection($"Data Source={dbPath};Pooling=False");
        await conn.OpenAsync();
        await using (var pragma = conn.CreateCommand())
        {
            pragma.CommandText = "PRAGMA busy_timeout = 5000;";
            await pragma.ExecuteNonQueryAsync();
        }

        await using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT state FROM job_items WHERE job_id = $id;";
        cmd.Parameters.AddWithValue("$id", jobId);
        return await cmd.ExecuteScalarAsync() as string;
    }

    private static async Task<string?> ReadItemStateForKeyAsync(string dbPath, string jobId, string itemKey)
    {
        await using var conn = new SqliteConnection($"Data Source={dbPath};Pooling=False");
        await conn.OpenAsync();
        await using (var pragma = conn.CreateCommand())
        {
            pragma.CommandText = "PRAGMA busy_timeout = 5000;";
            await pragma.ExecuteNonQueryAsync();
        }

        await using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT state FROM job_items WHERE job_id = $id AND item_key = $key;";
        cmd.Parameters.AddWithValue("$id", jobId);
        cmd.Parameters.AddWithValue("$key", itemKey);
        return await cmd.ExecuteScalarAsync() as string;
    }

    [Fact(Timeout = 120000)]
    public async Task Engine_stops_job_after_worker_restart_cap_and_writes_result_rows()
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

        var srcDir = Path.Combine(_tempDir, "crash-src");
        var count = TaggerWorkerClient.MaxRestartsPerJob + 2;
        var inputs = new List<JobItemInput>();
        for (var i = 1; i <= count; i++)
        {
            var path = CreateTestImage(srcDir, $"crash-always-{i}.png", $"crash-always-{i}");
            inputs.Add(new JobItemInput(Sha256Hex(path), "png", $"crash-always-{i}.png", 10, 10, 448, 336, path));
        }

        var create = await engine.CreateJobAsync(
            "dev-1",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec("Pictures/Test", "Test"),
            new JobOptionsSpec("android", false, "merge"),
            inputs);

        var status = await engine.WaitForJobAsync(create.JobId);
        Assert.Equal(JobStates.CompletedWithErrors, status.State);
        Assert.Equal(count, status.Counts.Total);
        Assert.Equal(0, status.Counts.Tagged);
        Assert.Equal(count, status.Counts.Failed);
        Assert.Equal(count, status.LastSeq);

        var page = await engine.GetResultsAsync(create.JobId, 0, 500);
        Assert.NotNull(page);
        Assert.True(page.Done);
        Assert.Equal(count, page.Results.Count);
        Assert.All(page.Results, r => Assert.Equal("worker_crashed", r.Error));
        Assert.Equal(2, page.Results.Count(r =>
            r.Message != null && r.Message.Contains("crashed repeatedly", StringComparison.OrdinalIgnoreCase)));
        Assert.All(
            page.Results.Where(r => r.Message != null && r.Message.Contains("crashed repeatedly", StringComparison.OrdinalIgnoreCase)),
            r => Assert.False(r.Retryable));
    }
}
