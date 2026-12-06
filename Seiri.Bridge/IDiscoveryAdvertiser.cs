namespace Seiri.Bridge;

/// <summary>
/// Abstraction for LAN mDNS / DNS-SD advertisement (_seiribridge._tcp).
/// Phase 3 ships a no-op stub (manual IP is MVP); Phase 5 plugs in Windows DnsServiceRegister.
/// </summary>
public interface IDiscoveryAdvertiser : IAsyncDisposable
{
    Task StartAsync(string bridgeId, string displayName, int port, string shortFingerprint, CancellationToken ct = default);
    Task StopAsync();
}

public sealed class NoOpDiscoveryAdvertiser : IDiscoveryAdvertiser
{
    public Task StartAsync(string bridgeId, string displayName, int port, string shortFingerprint, CancellationToken ct = default) =>
        Task.CompletedTask;

    public Task StopAsync() => Task.CompletedTask;

    public ValueTask DisposeAsync() => ValueTask.CompletedTask;
}
