using Seiri.Core;
using Seiri.Core.Tagging;

namespace Seiri.Tagging;

/// <summary>
/// Long-lived tagger worker session for queue consumers (such as Seiri.Bridge).
/// Keeps the worker warm across items. Each crash or retryable failure counts toward
/// <see cref="TaggerWorkerClient.MaxRestartsPerJob"/> for the current job id.
/// </summary>
public sealed class TaggerSession : IAsyncDisposable
{
    private readonly TaggerWorkerClient _client;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private TaggerHello? _hello;
    private string? _workerExePath;
    private string? _restartJobId;
    private int _consecutiveRestarts;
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

            if (!string.Equals(_restartJobId, jobId, StringComparison.Ordinal))
            {
                _restartJobId = jobId;
                _consecutiveRestarts = 0;
            }

            var sameConfig = _hello is not null
                && string.Equals(_workerExePath, exe, StringComparison.OrdinalIgnoreCase)
                && string.Equals(TaggerProtocol.Write(_hello), TaggerProtocol.Write(hello), StringComparison.Ordinal);
            if (!sameConfig)
            {
                _consecutiveRestarts = 0;
            }

            if (_consecutiveRestarts > TaggerWorkerClient.MaxRestartsPerJob)
            {
                throw new TaggerWorkerCrashException(
                    "Tagger worker crashed repeatedly.",
                    restartLimitExceeded: true);
            }

            if (_client.IsRunning && sameConfig)
            {
                return;
            }

            _hello = hello;
            _workerExePath = exe;
            await _client.StartAsync(hello, exe, cancellationToken).ConfigureAwait(false);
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
                    if (_consecutiveRestarts > TaggerWorkerClient.MaxRestartsPerJob)
                    {
                        throw new TaggerWorkerCrashException(
                            "Tagger worker crashed repeatedly.",
                            restartLimitExceeded: true);
                    }

                    if (!_client.IsRunning)
                    {
                        await _client.StartAsync(
                            _hello,
                            _workerExePath ?? TaggerWorkerClient.ResolveExePath(),
                            cancellationToken).ConfigureAwait(false);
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

                _consecutiveRestarts++;
                if (_consecutiveRestarts > TaggerWorkerClient.MaxRestartsPerJob)
                {
                    throw new TaggerWorkerCrashException(
                        "Tagger worker crashed repeatedly.",
                        restartLimitExceeded: true);
                }

                await _client.RestartAsync(cancellationToken).ConfigureAwait(false);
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
            _consecutiveRestarts = 0;
        }
        finally
        {
            _gate.Release();
        }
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
}
