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

    private sealed class SyncProgress<T>(Action<T> handler) : IProgress<T>
    {
        public void Report(T value) => handler(value);
    }
}
