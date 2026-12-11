using Seiri.Core;
using Seiri.Core.Tagging;

namespace Seiri.Tagging;

/// <summary>
/// Long-lived tagger worker session for queue consumers (such as Seiri.Bridge).
/// Keeps the worker warm across items. Crashes, retryable failures, and failed starts
/// each count toward <see cref="TaggerWorkerClient.MaxRestartsPerJob"/> for that job id.
/// A job's count survives a clean stop and other jobs. It is dropped when
/// <see cref="ClearJobRestartsAsync"/> runs (that does not wait for an in-flight tag),
/// or when the hello or worker executable changes.
/// </summary>
public sealed class TaggerSession : IAsyncDisposable
{
    private readonly TaggerWorkerClient _client;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private readonly object _restartLock = new();
    private readonly Dictionary<string, int> _restartsByJob = new(StringComparer.Ordinal);
    private TaggerHello? _hello;
    private string? _workerExePath;
    private string _activeJobKey = "";
    private bool _ready;
    private bool _disposed;

    public TaggerSession(TimeSpan? tagTimeout = null)
    {
        _client = new TaggerWorkerClient(tagTimeout);
    }

    public int ProcessId => _client.ProcessId;
    public bool IsRunning => _client.IsRunning;
    public IReadOnlyList<TaggerReadyModel> Models => _client.Models;

    public async Task EnsureStartedAsync(
        TaggerHello hello,
        string? workerExePath = null,
        CancellationToken cancellationToken = default,
        string? jobId = null)
    {
        ArgumentNullException.ThrowIfNull(hello);
        ObjectDisposedException.ThrowIf(_disposed, this);

        await _gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            var exe = string.IsNullOrWhiteSpace(workerExePath)
                ? TaggerWorkerClient.ResolveExePath()
                : workerExePath;
            var jobKey = jobId ?? "";
            var sameConfig = IsSameConfig(hello, exe);
            if (!sameConfig)
            {
                lock (_restartLock)
                {
                    _restartsByJob.Clear();
                }
            }

            _activeJobKey = jobKey;
            if (RestartCount(jobKey) > TaggerWorkerClient.MaxRestartsPerJob)
            {
                throw new TaggerWorkerCrashException(
                    "Tagger worker crashed repeatedly.",
                    restartLimitExceeded: true);
            }

            if (_ready && _client.IsRunning && sameConfig)
            {
                return;
            }

            _hello = hello;
            _workerExePath = exe;
            _ready = false;
            try
            {
                await _client.StartAsync(hello, exe, cancellationToken).ConfigureAwait(false);
                _ready = true;
            }
            catch (Exception ex) when (IsCountedStartFailure(ex, cancellationToken))
            {
                await StopFailedStartAsync().ConfigureAwait(false);
                if (IncrementRestarts(jobKey) > TaggerWorkerClient.MaxRestartsPerJob)
                {
                    throw new TaggerWorkerCrashException(
                        "Tagger worker crashed repeatedly.",
                        restartLimitExceeded: true);
                }

                throw;
            }
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task<TaggerOk> TagAsync(
        string path,
        string id,
        Action<TaggerDecoded>? onDecoded = null,
        CancellationToken cancellationToken = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);

        await _gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            if (_hello is null)
            {
                throw new InvalidOperationException("TaggerSession has not been started.");
            }

            var retried = false;
            while (true)
            {
                try
                {
                    if (RestartCount(_activeJobKey) > TaggerWorkerClient.MaxRestartsPerJob)
                    {
                        throw new TaggerWorkerCrashException(
                            "Tagger worker crashed repeatedly.",
                            restartLimitExceeded: true);
                    }

                    if (!_client.IsRunning || !_ready)
                    {
                        _ready = false;
                        await _client.StartAsync(
                            _hello,
                            _workerExePath ?? TaggerWorkerClient.ResolveExePath(),
                            cancellationToken).ConfigureAwait(false);
                        _ready = true;
                    }

                    var ok = await _client.TagAsync(path, id, onDecoded, cancellationToken).ConfigureAwait(false);
                    return ok;
                }
                catch (OperationCanceledException)
                {
                    throw;
                }
                catch (TaggerWorkerCrashException ex) when (ex.RestartLimitExceeded)
                {
                    throw;
                }
                catch (TaggerWorkerCrashException ex)
                {
                    AppLog.Error($"session worker crash {path}", ex);
                    if (retried)
                    {
                        throw;
                    }
                }
                catch (TaggerFailException ex) when (ex.Retryable)
                {
                    AppLog.Error($"session retryable fail {path}", ex);
                    if (retried)
                    {
                        throw;
                    }
                }

                if (IncrementRestarts(_activeJobKey) > TaggerWorkerClient.MaxRestartsPerJob)
                {
                    throw new TaggerWorkerCrashException(
                        "Tagger worker crashed repeatedly.",
                        restartLimitExceeded: true);
                }

                _ready = false;
                await _client.RestartAsync(cancellationToken).ConfigureAwait(false);
                _ready = true;
                retried = true;
            }
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task StopAsync()
    {
        if (_disposed)
        {
            return;
        }

        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            await _client.StopAsync().ConfigureAwait(false);
            _ready = false;
        }
        finally
        {
            _gate.Release();
        }
    }

    /// <summary>
    /// Drops one job's restart count. Call when that job finishes or is cancelled.
    /// Does not take the tag gate, so cancel and delete stay immediate while a tag is in progress.
    /// </summary>
    public Task ClearJobRestartsAsync(string? jobId)
    {
        if (_disposed || string.IsNullOrEmpty(jobId))
        {
            return Task.CompletedTask;
        }

        lock (_restartLock)
        {
            _restartsByJob.Remove(jobId);
        }

        return Task.CompletedTask;
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        await _client.DisposeAsync().ConfigureAwait(false);
        _gate.Dispose();
    }

    private bool IsSameConfig(TaggerHello hello, string exe) =>
        _hello is not null
        && string.Equals(_workerExePath, exe, StringComparison.OrdinalIgnoreCase)
        && string.Equals(TaggerProtocol.Write(_hello), TaggerProtocol.Write(hello), StringComparison.Ordinal);

    private int RestartCount(string jobKey)
    {
        lock (_restartLock)
        {
            return _restartsByJob.TryGetValue(jobKey, out var count) ? count : 0;
        }
    }

    private int IncrementRestarts(string jobKey)
    {
        lock (_restartLock)
        {
            var count = (_restartsByJob.TryGetValue(jobKey, out var existing) ? existing : 0) + 1;
            _restartsByJob[jobKey] = count;
            return count;
        }
    }

    private static bool IsCountedStartFailure(Exception ex, CancellationToken cancellationToken)
    {
        if (ex is OperationCanceledException)
        {
            // Caller cancel is shutdown. A ready timeout cancels only the linked token.
            return !cancellationToken.IsCancellationRequested;
        }

        return ex is TaggerWorkerCrashException;
    }

    private async Task StopFailedStartAsync()
    {
        try
        {
            await _client.StopAsync().ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLog.Error("session stop after failed start", ex);
        }
    }
}
