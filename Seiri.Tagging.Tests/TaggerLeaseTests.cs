namespace Seiri.Tagging.Tests;

public class TaggerLeaseTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-lease-{Guid.NewGuid():N}");

    public TaggerLeaseTests()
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

    [Fact]
    public async Task AcquireAsync_blocks_until_previous_lease_is_disposed()
    {
        var lockPath = Path.Combine(_tempDir, "tagger.lock");
        var lease1 = await TaggerLease.AcquireAsync(lockPath, "app");

        var contended = false;
        var acquireTask = TaggerLease.AcquireAsync(
            lockPath,
            "bridge",
            CancellationToken.None,
            onContended: () => contended = true);

        await Task.Delay(150);
        Assert.False(acquireTask.IsCompleted);
        Assert.True(contended);

        await lease1.DisposeAsync();
        await using var lease2 = await acquireTask.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.True(File.Exists(lockPath));
    }

    [Fact]
    public async Task AcquireAsync_honors_cancellation_when_contended()
    {
        var lockPath = Path.Combine(_tempDir, "tagger.lock");
        await using var lease1 = await TaggerLease.AcquireAsync(lockPath, "bridge");

        using var cts = new CancellationTokenSource(200);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => TaggerLease.AcquireAsync(lockPath, "app", cts.Token));
    }
}
