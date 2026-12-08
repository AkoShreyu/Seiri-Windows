using Seiri.Core;
using Seiri.Tagging;

namespace Seiri.Bridge;

/// <summary>
/// Headless job processing engine: FIFO per device, round-robin across devices,
/// pipeline execution as uploads finish, crash recovery, and result caching.
/// </summary>
public sealed class JobEngine : IAsyncDisposable
{
    private readonly HomeResolver _home;
    private readonly BridgeSettingsStore _bridgeSettingsStore;
    private readonly JobStore _store;
    private readonly SpoolManager _spool;
    private readonly BridgeTaggerHost _taggerHost;
    private readonly GpuGate _gpuGate;
    private readonly SemaphoreSlim _signal = new(0);
    private readonly CancellationTokenSource _cts = new();

    private Task? _workerLoop;
    private string? _lastDeviceId;
    private bool _disposed;

    public JobEngine(
        HomeResolver home,
        BridgeSettingsStore bridgeSettingsStore,
        JobStore store,
        SpoolManager spool,
        BridgeTaggerHost taggerHost,
        GpuGate? gpuGate = null)
    {
        _home = home;
        _bridgeSettingsStore = bridgeSettingsStore;
        _store = store;
        _spool = spool;
        _taggerHost = taggerHost;
        _gpuGate = gpuGate ?? new GpuGate(bridgeSettingsStore);
    }

    public BridgeTaggerHost TaggerHost => _taggerHost;
    public GpuGate GpuGate => _gpuGate;
    public event Action? StateChanged;
    public event Action<JobStatusInfo>? JobFinished;
    public event Action<QueuedWorkItem>? ItemTagged;
    public event Action<string>? ModelMissing;

    public async Task StartAsync(CancellationToken ct = default)
    {
        await _store.InitializeAsync(ct).ConfigureAwait(false);
        var settings = _bridgeSettingsStore.Load();
        var activeJobs = await _store.RecoverOnStartupAsync(
            settings.ExpireJobsAfterDays,
            settings.ResultCacheDays,
            ct).ConfigureAwait(false);
        _spool.SweepOrphans(activeJobs, TimeSpan.FromHours(24));

        _workerLoop = Task.Run(() => RunLoopAsync(_cts.Token), CancellationToken.None);
        NotifyWorkAvailable();
    }

    public void NotifyWorkAvailable()
    {
        try
        {
            _signal.Release();
        }
        catch (SemaphoreFullException)
        {
        }
        catch (ObjectDisposedException)
        {
        }
    }

    public async Task<CreateJobOutcome> CreateJobAsync(
        string deviceId,
        string clientJobId,
        JobSourceSpec source,
        JobOptionsSpec options,
        IReadOnlyList<JobItemInput> items,
        int uploadChunkBytes = 1_048_576,
        bool requireApproval = false,
        CancellationToken ct = default)
    {
        var bridgeSettings = _bridgeSettingsStore.Load();
        var config = _taggerHost.ResolveCurrentConfig();

        var outcome = await _store.CreateOrGetJobAsync(
            deviceId,
            clientJobId,
            source,
            options,
            items,
            config.AppSettings,
            config.ModelSig,
            bridgeSettings.ResultCacheDays,
            uploadChunkBytes,
            requireApproval,
            _spool,
            ct).ConfigureAwait(false);

        if (outcome.Items.Any(i => i.State == "queued"))
        {
            NotifyWorkAvailable();
        }

        return outcome;
    }

    public async Task MarkItemUploadedAsync(string jobId, string itemKey, string spoolPath, CancellationToken ct = default)
    {
        await _store.MarkItemQueuedAsync(jobId, itemKey, spoolPath, ct).ConfigureAwait(false);
        NotifyWorkAvailable();
    }

    public Task<JobStatusInfo?> GetJobStatusAsync(string jobId, CancellationToken ct = default) =>
        _store.GetJobStatusAsync(jobId, _taggerHost.WaitingFor, ct);

    public Task<JobResultsPage?> GetResultsAsync(string jobId, int afterSeq, int limit, CancellationToken ct = default) =>
        _store.GetResultsAsync(jobId, afterSeq, limit, ct);

    public async Task<int> AckResultsAsync(string jobId, int upToSeq, CancellationToken ct = default)
    {
        var acked = await _store.AckResultsAsync(jobId, upToSeq, ct).ConfigureAwait(false);
        var settings = _bridgeSettingsStore.Load();
        if (settings.DeleteSpoolAfterAck)
        {
            var status = await _store.GetJobStatusAsync(jobId, ct: ct).ConfigureAwait(false);
            if (status is not null
                && JobStates.IsTerminal(status.State)
                && upToSeq >= status.LastSeq
                && !await _store.HasTaggingItemAsync(jobId, ct).ConfigureAwait(false))
            {
                _spool.DeleteJobFolder(jobId);
            }
        }

        return acked;
    }

    public async Task ApproveJobAsync(string jobId, CancellationToken ct = default)
    {
        await _store.ApproveJobAsync(jobId, ct).ConfigureAwait(false);
        NotifyWorkAvailable();
        StateChanged?.Invoke();
    }

    public async Task CancelJobAsync(string jobId, CancellationToken ct = default)
    {
        var (taggingRemains, releasedSpoolPaths) = await _store.CancelJobAsync(jobId, ct).ConfigureAwait(false);
        if (taggingRemains)
        {
            foreach (var path in releasedSpoolPaths)
            {
                _spool.DeleteSpoolFile(path);
            }
        }
        else
        {
            _spool.DeleteJobFolder(jobId);
        }

        await _taggerHost.ClearJobRestartsAsync(jobId).ConfigureAwait(false);
        StateChanged?.Invoke();
    }

    public async Task<bool> DeleteJobAsync(string jobId, CancellationToken ct = default)
    {
        var deleted = await _store.DeleteJobAsync(jobId, ct).ConfigureAwait(false);
        _spool.DeleteJobFolder(jobId);
        if (deleted)
        {
            await _taggerHost.ClearJobRestartsAsync(jobId).ConfigureAwait(false);
        }

        return deleted;
    }

    public async Task<JobStatusInfo> WaitForJobAsync(string jobId, CancellationToken ct = default)
    {
        while (true)
        {
            ct.ThrowIfCancellationRequested();
            var status = await GetJobStatusAsync(jobId, ct).ConfigureAwait(false)
                ?? throw new InvalidOperationException($"Job '{jobId}' not found.");
            if (JobStates.IsTerminal(status.State))
            {
                return status;
            }

            await Task.Delay(50, ct).ConfigureAwait(false);
        }
    }

    private async Task RunLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try
            {
                var item = await _store.TryDequeueNextWorkItemAsync(_lastDeviceId, ct).ConfigureAwait(false);
                if (item is null)
                {
                    var pending = await _store.CountPendingJobsAsync(ct).ConfigureAwait(false);
                    _gpuGate.SetKeepAwake(pending > 0);
                    await _taggerHost.YieldLeaseIfNeededAsync(queueEmpty: true).ConfigureAwait(false);
                    await _taggerHost.UnloadIfIdleAsync().ConfigureAwait(false);
                    await WaitForSignalOrIdleCheckAsync(ct).ConfigureAwait(false);
                    continue;
                }

                _gpuGate.SetKeepAwake(true);
                _lastDeviceId = item.DeviceId;
                await _gpuGate.WaitBeforeItemAsync(reason =>
                {
                    _taggerHost.SetGateWaitingFor(reason);
                    StateChanged?.Invoke();
                }, ct).ConfigureAwait(false);
                await ProcessItemAsync(item, ct).ConfigureAwait(false);
                await _taggerHost.YieldLeaseIfNeededAsync(queueEmpty: false).ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested)
            {
                break;
            }
            catch (Exception ex)
            {
                AppLog.Error("JobEngine loop", ex);
                try
                {
                    await Task.Delay(500, ct).ConfigureAwait(false);
                }
                catch (OperationCanceledException)
                {
                    break;
                }
            }
        }
    }

    private async Task ProcessItemAsync(QueuedWorkItem item, CancellationToken ct)
    {
        // Delete the spool only after the item is tagged or failed. A shutdown
        // cancellation leaves the file so startup can requeue the still-tagging item.
        var deleteSpool = false;
        try
        {
            var config = _taggerHost.ResolveCurrentConfig();
            if (config.Models.Count == 0)
            {
                await _store.FailJobAsync(
                    item.JobId,
                    "model_missing",
                    "Download and enable a model in Seiri → Settings → Models.",
                    ct).ConfigureAwait(false);
                deleteSpool = true;
                ModelMissing?.Invoke("Download a model in Seiri → Settings → Models.");
                StateChanged?.Invoke();
                return;
            }

            if (string.IsNullOrWhiteSpace(item.SpoolPath) || !File.Exists(item.SpoolPath))
            {
                await _store.CompleteItemFailedAsync(
                    item,
                    "not_found",
                    "Spool image is missing.",
                    retryable: false,
                    ct).ConfigureAwait(false);
                deleteSpool = true;
                return;
            }

            var ok = await _taggerHost.TagAsync(config, item.SpoolPath, item.ItemKey, ct, item.JobId).ConfigureAwait(false);
            await _store.CompleteItemTaggedAsync(item, ok, config.ModelSig, config.AppSettings, ct).ConfigureAwait(false);
            deleteSpool = true;
            ItemTagged?.Invoke(item);
        }
        catch (Exception) when (ct.IsCancellationRequested)
        {
            // Shutdown: leave the item in 'tagging' and keep the spool for restart.
            throw;
        }
        catch (ModelMissingException ex)
        {
            await _store.FailJobAsync(item.JobId, "model_missing", ex.Message, ct).ConfigureAwait(false);
            deleteSpool = true;
            ModelMissing?.Invoke(ex.Message);
        }
        catch (TaggerFailException ex)
        {
            var code = ex.Message.Contains("decode", StringComparison.OrdinalIgnoreCase)
                ? "decode_failed"
                : "worker_crashed";
            await _store.CompleteItemFailedAsync(item, code, ex.Message, ex.Retryable, ct).ConfigureAwait(false);
            deleteSpool = true;
        }
        catch (TaggerWorkerCrashException ex) when (ex.RestartLimitExceeded)
        {
            await _store.CompleteItemFailedAsync(item, "worker_crashed", ex.Message, retryable: false, ct).ConfigureAwait(false);
            var spools = await _store.FailRemainingWorkItemsAsync(
                item.JobId,
                "worker_crashed",
                ex.Message,
                retryable: false,
                ct).ConfigureAwait(false);
            foreach (var spool in spools)
            {
                _spool.DeleteSpoolFile(spool);
            }

            deleteSpool = true;
        }
        catch (TaggerWorkerCrashException ex)
        {
            await _store.CompleteItemFailedAsync(item, "worker_crashed", ex.Message, retryable: true, ct).ConfigureAwait(false);
            deleteSpool = true;
        }
        catch (Exception ex)
        {
            AppLog.Error($"tag item {item.ItemKey}", ex);
            await _store.CompleteItemFailedAsync(item, "worker_crashed", ex.Message, retryable: false, ct).ConfigureAwait(false);
            deleteSpool = true;
        }
        finally
        {
            if (deleteSpool)
            {
                _spool.DeleteSpoolFile(item.SpoolPath);
            }

            var status = await _store.GetJobStatusAsync(item.JobId, ct: CancellationToken.None).ConfigureAwait(false);
            if (status is not null && JobStates.IsTerminal(status.State))
            {
                await _taggerHost.ClearJobRestartsAsync(item.JobId).ConfigureAwait(false);
                JobFinished?.Invoke(status);
            }

            StateChanged?.Invoke();
        }
    }

    private async Task WaitForSignalOrIdleCheckAsync(CancellationToken ct)
    {
        try
        {
            await _signal.WaitAsync(TimeSpan.FromSeconds(15), ct).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            throw;
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        await _cts.CancelAsync().ConfigureAwait(false);
        if (_workerLoop is not null)
        {
            try
            {
                await _workerLoop.ConfigureAwait(false);
            }
            catch
            {
            }
        }

        await _taggerHost.DisposeAsync().ConfigureAwait(false);
        _gpuGate.Dispose();
        await _store.DisposeAsync().ConfigureAwait(false);
        _cts.Dispose();
        _signal.Dispose();
    }
}
