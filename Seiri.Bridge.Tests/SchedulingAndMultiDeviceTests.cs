using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Seiri.Core.Models;

namespace Seiri.Bridge.Tests;

public class SchedulingAndMultiDeviceTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-sched-{Guid.NewGuid():N}");

    public SchedulingAndMultiDeviceTests()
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

    private static string HexKey(string seed) =>
        Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(seed)));

    private HomeResolver SetupHomeWithModel()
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

    [Fact]
    public async Task GpuGate_waits_for_fullscreen_then_clears_and_respects_live_setting_toggle()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();
        var settingsStore = new BridgeSettingsStore(home);
        var s = settingsStore.Load();
        s.PauseOnFullscreen = true;
        settingsStore.Save(s);

        var fullscreenChecks = 0;
        var fullscreenActive = true;
        var reasons = new List<string?>();
        var delays = new List<TimeSpan>();

        using var gate = new GpuGate(
            settingsStore,
            isFullscreen: () =>
            {
                fullscreenChecks++;
                if (fullscreenChecks >= 3)
                {
                    fullscreenActive = false;
                }

                return fullscreenActive;
            },
            delayAsync: (ts, _) =>
            {
                delays.Add(ts);
                return Task.CompletedTask;
            },
            pollInterval: TimeSpan.FromMilliseconds(50));

        await gate.WaitBeforeItemAsync(r => reasons.Add(r), CancellationToken.None);

        Assert.Contains("fullscreen", reasons);
        Assert.Null(reasons[^1]);
        Assert.Equal(2, delays.Count);

        // Live toggle off unblocks even while fullscreen reports true.
        fullscreenActive = true;
        reasons.Clear();
        delays.Clear();
        using var liveGate = new GpuGate(
            settingsStore,
            isFullscreen: () => true,
            delayAsync: (ts, _) =>
            {
                delays.Add(ts);
                var updated = settingsStore.Load();
                updated.PauseOnFullscreen = false;
                settingsStore.Save(updated);
                return Task.CompletedTask;
            },
            pollInterval: TimeSpan.FromMilliseconds(50));

        await liveGate.WaitBeforeItemAsync(r => reasons.Add(r), CancellationToken.None);

        Assert.Contains("fullscreen", reasons);
        Assert.Null(reasons[^1]);
        Assert.Single(delays);
    }

    [Fact]
    public async Task GpuGate_throttles_according_to_MaxImagesPerMinute()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();
        var settingsStore = new BridgeSettingsStore(home);
        var s = settingsStore.Load();
        s.PauseOnFullscreen = false;
        s.MaxImagesPerMinute = 30; // 1 image per 2 seconds
        settingsStore.Save(s);

        var now = new DateTimeOffset(2026, 12, 7, 10, 0, 0, TimeSpan.Zero);
        var slept = TimeSpan.Zero;

        using var gate = new GpuGate(
            settingsStore,
            isFullscreen: () => false,
            utcNow: () => now,
            delayAsync: (ts, _) =>
            {
                slept += ts;
                now += ts;
                return Task.CompletedTask;
            },
            pollInterval: TimeSpan.FromSeconds(1));

        await gate.WaitBeforeItemAsync(_ => { }, CancellationToken.None);
        Assert.Equal(TimeSpan.Zero, slept);

        // Advance only 500ms before requesting second image -> should wait remaining 1500ms.
        now += TimeSpan.FromMilliseconds(500);
        await gate.WaitBeforeItemAsync(_ => { }, CancellationToken.None);
        Assert.Equal(TimeSpan.FromMilliseconds(1500), slept);
    }

    [Fact]
    public async Task JobStore_dequeues_round_robin_across_devices_and_reports_queue_position()
    {
        var dbPath = Path.Combine(_tempDir, "bridge.db");
        await using var store = new JobStore(dbPath);
        await store.InitializeAsync();

        var spool = new SpoolManager(Path.Combine(_tempDir, "spool"));
        var (devA, _) = await store.RegisterDeviceAsync("Phone A", "android", "192.168.1.10", false);
        var (devB, _) = await store.RegisterDeviceAsync("Phone B", "android", "192.168.1.11", false);

        var appSettings = new AppSettings { ExecutionProvider = "CPU", EnabledModelIds = ["wd-eva02-large-tagger-v3"] };
        var sourceA = new JobSourceSpec("Pictures/AlbumA", "Album A");
        var sourceB = new JobSourceSpec("Pictures/AlbumB", "Album B");
        var opts = new JobOptionsSpec();

        var a1 = HexKey("a1");
        var a2 = HexKey("a2");
        var b1 = HexKey("b1");
        var b2 = HexKey("b2");

        var jobA = await store.CreateOrGetJobAsync(
            devA.DeviceId, "job-a", sourceA, opts,
            [new(a1, "png", "a1.png", 10, 10, 64, 64), new(a2, "png", "a2.png", 10, 10, 64, 64)],
            appSettings, "sig1", 30, 1024 * 1024, false, spool);

        var jobB = await store.CreateOrGetJobAsync(
            devB.DeviceId, "job-b", sourceB, opts,
            [new(b1, "png", "b1.png", 10, 10, 64, 64), new(b2, "png", "b2.png", 10, 10, 64, 64)],
            appSettings, "sig1", 30, 1024 * 1024, false, spool);

        foreach (var (jid, keys) in new[] { (jobA.JobId, new[] { a1, a2 }), (jobB.JobId, new[] { b1, b2 }) })
        {
            foreach (var k in keys)
            {
                await store.MarkItemQueuedAsync(jid, k, Path.Combine(_tempDir, $"{k}.png"));
            }
        }

        // Before dequeue: jobA was created first (pos 0), jobB is behind jobA (pos 1).
        var sA0 = await store.GetJobStatusAsync(jobA.JobId);
        var sB0 = await store.GetJobStatusAsync(jobB.JobId);
        Assert.NotNull(sA0);
        Assert.NotNull(sB0);
        Assert.Equal(0, sA0.Queue.Position);
        Assert.Equal(1, sB0.Queue.Position);

        var order = new List<(string DeviceId, string ItemKey)>();
        string? lastDev = null;
        while (await store.TryDequeueNextWorkItemAsync(lastDev) is { } next)
        {
            order.Add((next.DeviceId, next.ItemKey));
            lastDev = next.DeviceId;
        }

        // Dequeued alternating devices cleanly while preserving per-device FIFO order.
        Assert.Equal(4, order.Count);
        Assert.NotEqual(order[0].DeviceId, order[1].DeviceId);
        Assert.Equal(order[0].DeviceId, order[2].DeviceId);
        Assert.Equal(order[1].DeviceId, order[3].DeviceId);
        Assert.Equal([a1, a2], order.Where(x => x.DeviceId == devA.DeviceId).Select(x => x.ItemKey).ToArray());
        Assert.Equal([b1, b2], order.Where(x => x.DeviceId == devB.DeviceId).Select(x => x.ItemKey).ToArray());
    }

    [Fact]
    public async Task Engine_runs_two_devices_and_revoking_one_does_not_affect_the_other()
    {
        var home = SetupHomeWithModel();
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

        var (devA, _) = await jobStore.RegisterDeviceAsync("Phone A", "android", "192.168.1.10", false);
        var (devB, _) = await jobStore.RegisterDeviceAsync("Phone B", "android", "192.168.1.11", false);

        var imgA = Path.Combine(_tempDir, "a.png");
        var imgB = Path.Combine(_tempDir, "b.png");
        await File.WriteAllTextAsync(imgA, "ok-a");
        await File.WriteAllTextAsync(imgB, "ok-b");

        var keyA = HexKey("keyA");
        var keyB = HexKey("keyB");

        var jobA = await engine.CreateJobAsync(
            devA.DeviceId, "c-a", new("Pictures/A", "A"), new(),
            [new(keyA, "png", "a.png", 4, 4, 64, 64)]);
        var jobB = await engine.CreateJobAsync(
            devB.DeviceId, "c-b", new("Pictures/B", "B"), new(),
            [new(keyB, "png", "b.png", 4, 4, 64, 64)]);

        await engine.MarkItemUploadedAsync(jobA.JobId, keyA, imgA);
        await engine.MarkItemUploadedAsync(jobB.JobId, keyB, imgB);

        // Revoke Phone A while/after work is submitted; Phone B stays intact and finishes normally.
        await jobStore.RevokeDeviceAsync(devA.DeviceId);

        var statusB = await engine.WaitForJobAsync(jobB.JobId);
        Assert.Equal(JobStates.Completed, statusB.State);
        Assert.Equal(1, statusB.Counts.Tagged);

        var devices = await jobStore.ListDevicesAsync();
        var fetchedA = devices.Single(d => d.DeviceId == devA.DeviceId);
        var fetchedB = devices.Single(d => d.DeviceId == devB.DeviceId);
        Assert.Null(fetchedB.RevokedAt);
        Assert.NotNull(fetchedA.RevokedAt);
    }
}
