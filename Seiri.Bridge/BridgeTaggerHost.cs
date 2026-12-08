using System.Diagnostics;
using Seiri.Core;
using Seiri.Core.Tagging;
using Seiri.Tagging;

namespace Seiri.Bridge;

/// <summary>
/// Owns the bridge's lazy tagger worker session, cross-process TaggerLease, and idle unload timer.
/// </summary>
public sealed class BridgeTaggerHost : IAsyncDisposable
{
    private const int DefaultLeaseYieldBatch = 200;

    private readonly HomeResolver _home;
    private readonly BridgeSettingsStore _bridgeSettingsStore;
    private readonly BridgeAppSettingsReader _appSettingsReader;
    private readonly string _workerExePath;
    private readonly int _leaseYieldBatch;
    private readonly TaggerSession _session = new();
    private readonly SemaphoreSlim _gate = new(1, 1);

    private TaggerLease? _lease;
    private int _itemsOnCurrentLease;
    private DateTime _lastActivityUtc = DateTime.UtcNow;
    private string? _waitingFor;
    private bool _disposed;

    public BridgeTaggerHost(
        HomeResolver home,
        BridgeSettingsStore bridgeSettingsStore,
        BridgeAppSettingsReader appSettingsReader,
        string? workerExePath = null,
        int leaseYieldBatch = DefaultLeaseYieldBatch)
    {
        _home = home;
        _bridgeSettingsStore = bridgeSettingsStore;
        _appSettingsReader = appSettingsReader;
        _workerExePath = string.IsNullOrWhiteSpace(workerExePath)
            ? TaggerWorkerClient.ResolveExePath()
            : workerExePath;
        _leaseYieldBatch = Math.Max(1, leaseYieldBatch);
    }

    public string? WaitingFor => Volatile.Read(ref _gateWaitingFor) ?? Volatile.Read(ref _waitingFor);
    public bool IsWorkerRunning => _session.IsRunning;

    private string? _gateWaitingFor;
    public void SetGateWaitingFor(string? reason) => Volatile.Write(ref _gateWaitingFor, reason);

    public ResolvedTaggerConfig ResolveCurrentConfig()
    {
        var bridgeSettings = _bridgeSettingsStore.Load();
        var appSettings = bridgeSettings.InheritModelsFromApp
            ? _appSettingsReader.Read()
            : new Core.Models.AppSettings();
        return ModelSignature.Resolve(_home, appSettings, bridgeSettings, _bridgeSettingsStore);
    }

    public async Task<TaggerOk> TagAsync(
        ResolvedTaggerConfig config,
        string imagePath,
        string itemKey,
        CancellationToken ct,
        string? jobId = null)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (config.Models.Count == 0)
        {
            throw new ModelMissingException("No enabled and installed tagger model found.");
        }

        var bridgeSettings = _bridgeSettingsStore.Load();
        var hello = TaggerHelloFactory.Create(
            _home,
            config.AppSettings,
            [.. config.Models.Select(m => m.Entry)],
            config.EffectiveProvider);

        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            if (_lease is null)
            {
                _lease = await TaggerLease.AcquireAsync(
                    _home,
                    "bridge",
                    ct,
                    onContended: () => Volatile.Write(ref _waitingFor, "app")).ConfigureAwait(false);
                Volatile.Write(ref _waitingFor, null);
                _itemsOnCurrentLease = 0;
            }

            if (!_session.IsRunning)
            {
                Volatile.Write(ref _waitingFor, "model");
            }

            try
            {
                await _session.EnsureStartedAsync(hello, _workerExePath, ct, jobId).ConfigureAwait(false);
                if (bridgeSettings.LowPriority && _session.ProcessId > 0)
                {
                    TrySetProcessPriority(_session.ProcessId, ProcessPriorityClass.BelowNormal);
                }
            }
            finally
            {
                if (string.Equals(Volatile.Read(ref _waitingFor), "model", StringComparison.Ordinal))
                {
                    Volatile.Write(ref _waitingFor, null);
                }
            }

            var ok = await _session.TagAsync(imagePath, itemKey, cancellationToken: ct).ConfigureAwait(false);
            _itemsOnCurrentLease++;
            _lastActivityUtc = DateTime.UtcNow;
            return ok;
        }
        finally
        {
            _gate.Release();
        }
    }

    public Task ClearJobRestartsAsync(string? jobId)
    {
        if (_disposed)
        {
            return Task.CompletedTask;
        }

        return _session.ClearJobRestartsAsync(jobId);
    }

    public async Task YieldLeaseIfNeededAsync(bool queueEmpty)
    {
        if (_disposed)
        {
            return;
        }

        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (_lease is null)
            {
                return;
            }

            // Hold the lease for the whole life of the worker process, including the idle
            // warm window. A batch yield stops the worker before the lease is released so
            // the gallery cannot load a second model.
            var workerRunning = _session.IsRunning;
            if (workerRunning && (queueEmpty || _itemsOnCurrentLease < _leaseYieldBatch))
            {
                return;
            }

            if (workerRunning)
            {
                AppLog.Write("Bridge tagger yielding lease; stopping worker.");
                await _session.StopAsync().ConfigureAwait(false);
            }

            await _lease.DisposeAsync().ConfigureAwait(false);
            _lease = null;
            _itemsOnCurrentLease = 0;
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task UnloadIfIdleAsync()
    {
        if (_disposed || !_session.IsRunning)
        {
            return;
        }

        var settings = _bridgeSettingsStore.Load();
        var timeout = TimeSpan.FromMinutes(Math.Max(1, settings.IdleUnloadMinutes));
        if (DateTime.UtcNow - _lastActivityUtc < timeout)
        {
            return;
        }

        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (_session.IsRunning && DateTime.UtcNow - _lastActivityUtc >= timeout)
            {
                AppLog.Write("Bridge tagger idle timeout reached; stopping worker.");
                await _session.StopAsync().ConfigureAwait(false);
                if (_lease is not null)
                {
                    await _lease.DisposeAsync().ConfigureAwait(false);
                    _lease = null;
                    _itemsOnCurrentLease = 0;
                }
            }
        }
        finally
        {
            _gate.Release();
        }
    }

    private static void TrySetProcessPriority(int pid, ProcessPriorityClass priority)
    {
        try
        {
            using var proc = Process.GetProcessById(pid);
            if (!proc.HasExited && proc.PriorityClass != priority)
            {
                proc.PriorityClass = priority;
            }
        }
        catch
        {
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            await _session.DisposeAsync().ConfigureAwait(false);
            if (_lease is not null)
            {
                await _lease.DisposeAsync().ConfigureAwait(false);
                _lease = null;
            }
        }
        finally
        {
            _gate.Release();
            _gate.Dispose();
        }
    }
}
