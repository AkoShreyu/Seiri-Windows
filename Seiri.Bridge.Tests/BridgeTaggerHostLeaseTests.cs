using System.Text.Json;
using Seiri.Core.Models;
using Seiri.Tagging;

namespace Seiri.Bridge.Tests;

public class BridgeTaggerHostLeaseTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-lease-host-{Guid.NewGuid():N}");

    public BridgeTaggerHostLeaseTests()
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

    private HomeResolver SetupHome(string name)
    {
        var home = new HomeResolver(Path.Combine(_tempDir, name));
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

    private static async Task<BridgeTaggerHost> TagOnceAsync(HomeResolver home, int leaseYieldBatch)
    {
        var bridgeStore = new BridgeSettingsStore(home);
        var settings = bridgeStore.Load();
        settings.LowPriority = false;
        bridgeStore.Save(settings);
        var host = new BridgeTaggerHost(home, bridgeStore, new BridgeAppSettingsReader(home), FakeWorkerPath(), leaseYieldBatch);
        try
        {
            var image = Path.Combine(home.Root, "ok.png");
            File.WriteAllText(image, "ok-image");
            var config = host.ResolveCurrentConfig();
            Assert.NotEmpty(config.Models);
            await host.TagAsync(config, image, "item-1", CancellationToken.None);
            Assert.True(host.IsWorkerRunning);
            return host;
        }
        catch
        {
            await host.DisposeAsync();
            throw;
        }
    }

    [Fact(Timeout = 30000)]
    public async Task Queue_empty_keeps_the_lease_while_the_worker_is_alive()
    {
        var home = SetupHome("warm");
        await using var host = await TagOnceAsync(home, leaseYieldBatch: 200);

        await host.YieldLeaseIfNeededAsync(queueEmpty: true);

        Assert.True(host.IsWorkerRunning);
        using var cts = new CancellationTokenSource(TimeSpan.FromMilliseconds(500));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            TaggerLease.AcquireAsync(home, "app", cts.Token));
    }

    [Fact(Timeout = 30000)]
    public async Task Batch_yield_stops_the_worker_before_releasing_the_lease()
    {
        var home = SetupHome("batch");
        await using var host = await TagOnceAsync(home, leaseYieldBatch: 1);

        await host.YieldLeaseIfNeededAsync(queueEmpty: false);

        Assert.False(host.IsWorkerRunning);
        await using var appLease = await TaggerLease.AcquireAsync(home, "app").WaitAsync(TimeSpan.FromSeconds(3));
        Assert.NotNull(appLease);
    }
}
