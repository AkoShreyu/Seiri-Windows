using System.Diagnostics;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Tagging.Tests;

public class TaggerRunnerTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-runner-{Guid.NewGuid():N}");

    public TaggerRunnerTests()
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
        Assert.True(File.Exists(path), $"Fake worker exe missing at {path}");
        return path;
    }

    private TaggerHello CreateHello(string provider = "CPU") => new()
    {
        AppHome = _tempDir,
        Provider = provider,
        MaxTags = 32,
        Models = [new TaggerHelloModel { Id = "fake-model", Preprocess = "WdV3", General = 0.35f, Character = 0.85f }]
    };

    [Fact]
    public async Task RunAsync_tags_skips_and_handles_non_retryable_failure_without_restart()
    {
        var runner = new TaggerRunner();
        var items = new List<TagWorkItem>
        {
            new("1", @"C:\fake\ok-1.png"),
            new("2", @"C:\fake\skip-me.mp4"),
            new("3", @"C:\fake\fail-perm.png"),
            new("4", @"C:\fake\ok-2.jpg")
        };

        var tagged = new List<string>();
        var failed = new List<(string Id, bool Retryable)>();
        var readyPids = new List<int>();
        var phases = new List<string>();
        var progress = new SyncProgress<TaggingProgress>(p => phases.Add(p.Phase));

        var result = await runner.RunAsync(
            CreateHello(),
            items,
            onTagged: (item, ok, _) =>
            {
                tagged.Add(item.Id);
                Assert.Equal("general", ok.Rating?.Name);
                return Task.CompletedTask;
            },
            onFailed: (item, _, retryable, _) =>
            {
                failed.Add((item.Id, retryable));
                return Task.CompletedTask;
            },
            progress,
            FakeWorkerPath(),
            CancellationToken.None,
            shouldSkip: item => item.Id == "2",
            onReady: ready => readyPids.Add(ready.Pid));

        Assert.Equal(2, result.Tagged);
        Assert.Equal(1, result.Failed);
        Assert.Equal(1, result.Skipped);
        Assert.Equal(4, result.Total);
        Assert.Equal(["1", "4"], tagged);
        Assert.Equal([("3", false)], failed);
        Assert.Single(readyPids);
        Assert.Contains("loading", phases);
        Assert.Contains("tagging", phases);
        Assert.Equal("done", phases[^1]);
    }

    [Fact]
    public async Task RunAsync_restarts_worker_and_retries_once_on_crash_and_retryable_fail()
    {
        var runner = new TaggerRunner();
        var items = new List<TagWorkItem>
        {
            new("c1", @"C:\fake\crash-once-a.png"),
            new("r1", @"C:\fake\retryable-once-b.png"),
            new("r2", @"C:\fake\retryable-always-c.png"),
            new("ok", @"C:\fake\normal-d.png")
        };

        var tagged = new List<string>();
        var failed = new List<string>();
        var readyPids = new List<int>();

        var result = await runner.RunAsync(
            CreateHello(),
            items,
            onTagged: (item, _, _) =>
            {
                tagged.Add(item.Id);
                return Task.CompletedTask;
            },
            onFailed: (item, _, _, _) =>
            {
                failed.Add(item.Id);
                return Task.CompletedTask;
            },
            progress: null,
            FakeWorkerPath(),
            CancellationToken.None,
            onReady: ready => readyPids.Add(ready.Pid));

        Assert.Equal(3, result.Tagged);
        Assert.Equal(1, result.Failed);
        Assert.Equal(["c1", "r1", "ok"], tagged);
        Assert.Equal(["r2"], failed);
        // Initial start + c1 crash restart + r1 retryable restart + r2 retry restart + r2 post-failure restart
        Assert.Equal(5, readyPids.Count);
    }

    [Fact]
    public async Task RunAsync_throws_when_restarts_exceed_max_restarts_per_job()
    {
        var runner = new TaggerRunner();
        var items = Enumerable.Range(1, TaggerWorkerClient.MaxRestartsPerJob + 2)
            .Select(i => new TagWorkItem(i.ToString(), $@"C:\fake\crash-always-{i}.png"))
            .ToList();

        var failed = new List<string>();

        await Assert.ThrowsAsync<InvalidOperationException>(() => runner.RunAsync(
            CreateHello(),
            items,
            onTagged: (_, _, _) => Task.CompletedTask,
            onFailed: (item, _, _, _) =>
            {
                failed.Add(item.Id);
                return Task.CompletedTask;
            },
            progress: null,
            FakeWorkerPath(),
            CancellationToken.None));

        Assert.NotEmpty(failed);
    }

    [Fact(Timeout = 20000)]
    public async Task RunAsync_timeout_kills_hung_worker_and_continues()
    {
        var runner = new TaggerRunner(TimeSpan.FromMilliseconds(400));
        var items = new List<TagWorkItem>
        {
            new("h", @"C:\fake\hang.png"),
            new("ok", @"C:\fake\after-hang.png")
        };

        var tagged = new List<string>();
        var failed = new List<(string Id, bool Retryable)>();

        var result = await runner.RunAsync(
            CreateHello(),
            items,
            onTagged: (item, _, _) =>
            {
                tagged.Add(item.Id);
                return Task.CompletedTask;
            },
            onFailed: (item, _, retryable, _) =>
            {
                failed.Add((item.Id, retryable));
                return Task.CompletedTask;
            },
            progress: null,
            FakeWorkerPath(),
            CancellationToken.None);

        Assert.Equal(1, result.Tagged);
        Assert.Equal(1, result.Failed);
        Assert.Equal(["ok"], tagged);
        Assert.Equal([("h", true)], failed);
    }

    [Fact(Timeout = 15000)]
    public async Task TagAsync_timeout_stops_the_worker_and_caller_cancel_does_not()
    {
        await using (var client = new TaggerWorkerClient(TimeSpan.FromMilliseconds(400)))
        {
            await client.StartAsync(CreateHello(), FakeWorkerPath(), CancellationToken.None);
            var ex = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
                client.TagAsync(@"C:\fake\hang.png", "h", null, CancellationToken.None));
            Assert.Contains("timed out", ex.Message, StringComparison.OrdinalIgnoreCase);
            Assert.False(client.IsRunning);
        }

        await using var cancelClient = new TaggerWorkerClient(TimeSpan.FromSeconds(30));
        await cancelClient.StartAsync(CreateHello(), FakeWorkerPath(), CancellationToken.None);
        using var cts = new CancellationTokenSource(TimeSpan.FromMilliseconds(200));
        var started = Stopwatch.StartNew();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            cancelClient.TagAsync(@"C:\fake\hang.png", "cancel", null, cts.Token));
        Assert.True(started.Elapsed < TimeSpan.FromSeconds(5), $"cancel took {started.Elapsed}");
    }

    [Fact(Timeout = 15000)]
    public async Task Tag_timeout_does_not_apply_to_model_load()
    {
        await using var client = new TaggerWorkerClient(TimeSpan.FromMilliseconds(250));
        await client.StartAsync(CreateHello("SlowHello"), FakeWorkerPath(), CancellationToken.None);
        var ok = await client.TagAsync(@"C:\fake\ok.png", "ok", null, CancellationToken.None);
        Assert.Equal("general", ok.Rating?.Name);
    }

    [Fact(Timeout = 20000)]
    public async Task TaggerSession_timeout_restarts_then_next_tag_succeeds()
    {
        await using var session = new TaggerSession(TimeSpan.FromMilliseconds(400));
        await session.EnsureStartedAsync(CreateHello(), FakeWorkerPath());

        var ex = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.TagAsync(@"C:\fake\hang.png", "h"));
        Assert.Contains("timed out", ex.Message, StringComparison.OrdinalIgnoreCase);

        var ok = await session.TagAsync(@"C:\fake\after-timeout.png", "ok");
        Assert.Equal("general", ok.Rating?.Name);
        Assert.True(session.IsRunning);
    }

    [Fact]
    public async Task TaggerSession_stays_warm_restarts_on_crash_and_stops()
    {
        await using var session = new TaggerSession();
        var hello = CreateHello();

        await session.EnsureStartedAsync(hello, FakeWorkerPath());
        Assert.True(session.IsRunning);
        var pid1 = session.ProcessId;

        var ok1 = await session.TagAsync(@"C:\fake\a.png", "a");
        Assert.Equal("general", ok1.Rating?.Name);

        // Calling EnsureStartedAsync with identical hello keeps the same process warm.
        await session.EnsureStartedAsync(hello, FakeWorkerPath());
        Assert.Equal(pid1, session.ProcessId);

        // Crash once recovers automatically and succeeds.
        var ok2 = await session.TagAsync(@"C:\fake\crash-once-b.png", "b");
        Assert.Equal("general", ok2.Rating?.Name);
        Assert.NotEqual(pid1, session.ProcessId);

        await session.StopAsync();
        Assert.False(session.IsRunning);
    }

    [Fact(Timeout = 60000)]
    public async Task TaggerSession_caps_restarts_per_job_across_items()
    {
        await using var session = new TaggerSession();
        var hello = CreateHello();
        var normal = 0;
        var limited = 0;

        for (var i = 1; i <= TaggerWorkerClient.MaxRestartsPerJob + 3; i++)
        {
            try
            {
                await session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1");
                await session.TagAsync($@"C:\fake\crash-always-{i}.png", i.ToString());
                Assert.Fail($"crash-always-{i} should not succeed");
            }
            catch (TaggerWorkerCrashException ex)
            {
                if (ex.RestartLimitExceeded)
                {
                    limited++;
                }
                else
                {
                    normal++;
                }
            }
        }

        Assert.Equal(TaggerWorkerClient.MaxRestartsPerJob, normal);
        Assert.Equal(3, limited);
        Assert.False(session.IsRunning);

        var pid = session.ProcessId;
        var again = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1"));
        Assert.True(again.RestartLimitExceeded);
        Assert.Equal(pid, session.ProcessId);

        await session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-2");
        Assert.True(session.IsRunning);
        var secondJob = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.TagAsync(@"C:\fake\crash-always-next.png", "next"));
        Assert.False(secondJob.RestartLimitExceeded);
    }

    [Fact(Timeout = 90000)]
    public async Task TaggerSession_keeps_per_job_restart_counts_across_switches_and_stops()
    {
        await using var session = new TaggerSession();
        var hello = CreateHello();

        Assert.False(await CrashLimitedAsync(session, hello, "job-1", 1));
        Assert.False(await CrashLimitedAsync(session, hello, "job-1", 2));
        Assert.False(await CrashLimitedAsync(session, hello, "job-2", 1));
        Assert.False(await CrashLimitedAsync(session, hello, "job-1", 3));

        await session.StopAsync();
        Assert.False(session.IsRunning);

        Assert.False(await CrashLimitedAsync(session, hello, "job-1", 4));
        Assert.False(await CrashLimitedAsync(session, hello, "job-1", 5));
        Assert.True(await CrashLimitedAsync(session, hello, "job-1", 6));
        Assert.True(await CrashLimitedAsync(session, hello, "job-1", 7));
        Assert.False(await CrashLimitedAsync(session, hello, "job-2", 2));

        await session.ClearJobRestartsAsync("job-1");
        Assert.False(await CrashLimitedAsync(session, hello, "job-1", 8));
        Assert.False(await CrashLimitedAsync(session, hello, "job-2", 3));
    }

    [Fact(Timeout = 20000)]
    public async Task ClearJobRestarts_returns_while_a_tag_is_in_progress()
    {
        await using var session = new TaggerSession();
        var hello = CreateHello();
        await session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1");

        using var cts = new CancellationTokenSource();
        var hanging = session.TagAsync(@"C:\fake\hang.png", "h", cancellationToken: cts.Token);
        await Task.Delay(1000);
        Assert.False(hanging.IsCompleted, "Hang tag finished before the gate was held.");

        // A second tag blocks on the same gate, so the hang is inside TagAsync.
        var blocked = session.TagAsync(@"C:\fake\after-clear.png", "ok");
        await Task.Delay(500);
        Assert.False(blocked.IsCompleted, "Second tag ran; the hang tag is not holding the gate.");

        var started = Stopwatch.StartNew();
        var clear = session.ClearJobRestartsAsync("job-1");
        var winner = await Task.WhenAny(clear, Task.Delay(TimeSpan.FromSeconds(2)));
        Assert.Same(clear, winner);
        await clear;
        Assert.True(started.Elapsed < TimeSpan.FromSeconds(1), $"clear took {started.Elapsed}");
        Assert.False(hanging.IsCompleted);
        Assert.False(blocked.IsCompleted);

        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => hanging);
        var ok = await blocked;
        Assert.Equal("general", ok.Rating?.Name);
    }

    [Fact(Timeout = 30000)]
    public async Task TaggerSession_counts_failed_starts_per_job_and_does_not_start_once_capped()
    {
        await using var session = new TaggerSession();
        var hello = CreateHello("FatalOnHello");
        var log = Path.Combine(_tempDir, "fatal-hello-starts.log");
        var normal = 0;
        var limited = 0;

        for (var i = 0; i < TaggerWorkerClient.MaxRestartsPerJob + 2; i++)
        {
            var ex = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
                session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1"));
            if (ex.RestartLimitExceeded)
            {
                limited++;
                Assert.Contains("crashed repeatedly", ex.Message, StringComparison.OrdinalIgnoreCase);
            }
            else
            {
                normal++;
                Assert.Contains("Simulated hello failure", ex.Message, StringComparison.Ordinal);
            }
        }

        Assert.Equal(TaggerWorkerClient.MaxRestartsPerJob, normal);
        Assert.Equal(2, limited);
        var startsAtCap = CountStartLog(log);
        Assert.Equal(TaggerWorkerClient.MaxRestartsPerJob + 1, startsAtCap);

        var again = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1"));
        Assert.True(again.RestartLimitExceeded);
        Assert.Equal(startsAtCap, CountStartLog(log));

        await session.StopAsync();
        var afterStop = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1"));
        Assert.True(afterStop.RestartLimitExceeded);
        Assert.Equal(startsAtCap, CountStartLog(log));

        var other = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-2"));
        Assert.False(other.RestartLimitExceeded);
        Assert.Contains("Simulated hello failure", other.Message, StringComparison.Ordinal);
        Assert.Equal(startsAtCap + 1, CountStartLog(log));
    }

    [Fact(Timeout = 30000)]
    public async Task TaggerSession_config_change_drops_restart_counts()
    {
        await using var session = new TaggerSession();
        var fatal = CreateHello("FatalOnHello");
        for (var i = 0; i < TaggerWorkerClient.MaxRestartsPerJob + 1; i++)
        {
            await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
                session.EnsureStartedAsync(fatal, FakeWorkerPath(), jobId: "job-1"));
        }

        var blocked = await Assert.ThrowsAsync<TaggerWorkerCrashException>(() =>
            session.EnsureStartedAsync(fatal, FakeWorkerPath(), jobId: "job-1"));
        Assert.True(blocked.RestartLimitExceeded);

        var hello = CreateHello();
        await session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: "job-1");
        var ok = await session.TagAsync(@"C:\fake\after-config.png", "ok");
        Assert.Equal("general", ok.Rating?.Name);
        Assert.True(session.IsRunning);
    }

    private async Task<bool> CrashLimitedAsync(TaggerSession session, TaggerHello hello, string jobId, int i)
    {
        try
        {
            await session.EnsureStartedAsync(hello, FakeWorkerPath(), jobId: jobId);
            await session.TagAsync($@"C:\fake\crash-always-{jobId}-{i}.png", $"{jobId}-{i}");
            Assert.Fail($"crash-always-{jobId}-{i} should not succeed");
            return false;
        }
        catch (TaggerWorkerCrashException ex)
        {
            return ex.RestartLimitExceeded;
        }
    }

    private static int CountStartLog(string path) =>
        File.Exists(path) ? File.ReadAllLines(path).Length : 0;

    private sealed class SyncProgress<T>(Action<T> handler) : IProgress<T>
    {
        public void Report(T value) => handler(value);
    }
}
