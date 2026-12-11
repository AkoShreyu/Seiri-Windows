using System.Text.Json;
using Microsoft.Data.Sqlite;
using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Bridge;

/// <summary>
/// SQLite persistence for devices, jobs, job_items, and the content-addressed result cache.
/// </summary>
public sealed partial class JobStore : IAsyncDisposable
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true
    };

    private readonly SqliteConnection _connection;
    private readonly SemaphoreSlim _mutex = new(1, 1);

    public JobStore(string dbPath)
    {
        var full = Path.GetFullPath(dbPath);
        var dir = Path.GetDirectoryName(full);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        _connection = new SqliteConnection(new SqliteConnectionStringBuilder
        {
            DataSource = full,
            Mode = SqliteOpenMode.ReadWriteCreate,
            Pooling = false,
            DefaultTimeout = 5
        }.ToString());
    }

    public async Task InitializeAsync(CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await _connection.OpenAsync(ct).ConfigureAwait(false);
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                PRAGMA journal_mode = WAL;
                PRAGMA busy_timeout = 5000;
                PRAGMA foreign_keys = ON;

                CREATE TABLE IF NOT EXISTS bridge_meta (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS devices (
                    device_id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    platform TEXT NOT NULL,
                    token_hash TEXT,
                    created_at TEXT NOT NULL,
                    last_seen_at TEXT,
                    last_ip TEXT,
                    revoked_at TEXT,
                    allow_backup INTEGER NOT NULL DEFAULT 0,
                    require_approval INTEGER NOT NULL DEFAULT 0
                );

                CREATE TABLE IF NOT EXISTS jobs (
                    job_id TEXT PRIMARY KEY,
                    client_job_id TEXT NOT NULL,
                    device_id TEXT NOT NULL,
                    state TEXT NOT NULL,
                    album_path TEXT,
                    album_name TEXT,
                    profile TEXT NOT NULL,
                    backup INTEGER NOT NULL DEFAULT 0,
                    policy TEXT NOT NULL,
                    model_sig TEXT,
                    last_seq INTEGER NOT NULL DEFAULT 0,
                    message TEXT,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    UNIQUE(device_id, client_job_id)
                );

                CREATE TABLE IF NOT EXISTS job_items (
                    job_id TEXT NOT NULL,
                    item_key TEXT NOT NULL,
                    state TEXT NOT NULL,
                    ext TEXT,
                    orig_name TEXT,
                    orig_bytes INTEGER NOT NULL DEFAULT 0,
                    proxy_bytes INTEGER NOT NULL DEFAULT 0,
                    spool_path TEXT,
                    error TEXT,
                    error_message TEXT,
                    seq INTEGER,
                    result_json TEXT,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY(job_id, item_key),
                    FOREIGN KEY(job_id) REFERENCES jobs(job_id) ON DELETE CASCADE
                );

                CREATE INDEX IF NOT EXISTS idx_job_items_state ON job_items(state, job_id);
                CREATE INDEX IF NOT EXISTS idx_job_items_job_seq ON job_items(job_id, seq);

                CREATE TABLE IF NOT EXISTS results (
                    item_key TEXT NOT NULL,
                    model_sig TEXT NOT NULL,
                    json TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    PRIMARY KEY(item_key, model_sig)
                );

                CREATE TABLE IF NOT EXISTS backup_index (
                    sha256_original TEXT NOT NULL,
                    rel_path TEXT NOT NULL,
                    orig_bytes INTEGER NOT NULL DEFAULT 0,
                    device_id TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    PRIMARY KEY(sha256_original, rel_path)
                );

                CREATE INDEX IF NOT EXISTS idx_backup_index_rel_path ON backup_index(rel_path);
                """;
            await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            await EnsureBackupColumnsAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<IReadOnlySet<string>> RecoverOnStartupAsync(
        int expireJobsAfterDays,
        int resultCacheDays,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var now = DateTimeOffset.UtcNow;
            var nowIso = now.ToString("O");
            var jobCutoff = now.AddDays(-Math.Max(1, expireJobsAfterDays)).ToString("O");
            var cacheCutoff = now.AddDays(-Math.Max(1, resultCacheDays)).ToString("O");

            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            // Requeue tagging interrupted by a crash. A cancelled job already has a
            // skipped/cancelled row for that item; do not put it back on the queue.
            // Its spool is not in the active set below and may be swept.
            await using (var reset = _connection.CreateCommand())
            {
                reset.Transaction = tx;
                reset.CommandText = """
                    UPDATE job_items
                    SET state = $queued, updated_at = $now
                    WHERE state = $tagging
                      AND job_id NOT IN (SELECT job_id FROM jobs WHERE state = $cancelled);
                    """;
                reset.Parameters.AddWithValue("$queued", ItemStates.Queued);
                reset.Parameters.AddWithValue("$tagging", ItemStates.Tagging);
                reset.Parameters.AddWithValue("$cancelled", JobStates.Cancelled);
                reset.Parameters.AddWithValue("$now", nowIso);
                await reset.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            // Purge old jobs and stale cache entries.
            await using (var delJobs = _connection.CreateCommand())
            {
                delJobs.Transaction = tx;
                delJobs.CommandText = "DELETE FROM jobs WHERE updated_at < $cutoff;";
                delJobs.Parameters.AddWithValue("$cutoff", jobCutoff);
                await delJobs.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await using (var delCache = _connection.CreateCommand())
            {
                delCache.Transaction = tx;
                delCache.CommandText = "DELETE FROM results WHERE created_at < $cutoff;";
                delCache.Parameters.AddWithValue("$cutoff", cacheCutoff);
                await delCache.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            // Collect remaining active job IDs for orphan spool sweep.
            var active = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            await using (var listCmd = _connection.CreateCommand())
            {
                listCmd.Transaction = tx;
                listCmd.CommandText = """
                    SELECT job_id FROM jobs
                    WHERE state NOT IN ($completed, $completedWithErrors, $cancelled, $failed, $expired);
                    """;
                listCmd.Parameters.AddWithValue("$completed", JobStates.Completed);
                listCmd.Parameters.AddWithValue("$completedWithErrors", JobStates.CompletedWithErrors);
                listCmd.Parameters.AddWithValue("$cancelled", JobStates.Cancelled);
                listCmd.Parameters.AddWithValue("$failed", JobStates.Failed);
                listCmd.Parameters.AddWithValue("$expired", JobStates.Expired);
                await using var reader = await listCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                while (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    active.Add(reader.GetString(0));
                }
            }

            await tx.CommitAsync(ct).ConfigureAwait(false);
            return active;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<CreateJobOutcome> CreateOrGetJobAsync(
        string deviceId,
        string clientJobId,
        JobSourceSpec source,
        JobOptionsSpec options,
        IReadOnlyList<JobItemInput> items,
        AppSettings sidecarSettings,
        string modelSig,
        int resultCacheDays,
        int uploadChunkBytes,
        bool requireApproval,
        SpoolManager spool,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            // Check idempotency on (device_id, client_job_id).
            await using (var existingCmd = _connection.CreateCommand())
            {
                existingCmd.CommandText = """
                    SELECT job_id, state FROM jobs
                    WHERE device_id = $dev AND client_job_id = $clientJobId;
                    """;
                existingCmd.Parameters.AddWithValue("$dev", deviceId);
                existingCmd.Parameters.AddWithValue("$clientJobId", clientJobId);
                await using var reader = await existingCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                if (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    var existingJobId = reader.GetString(0);
                    var existingState = reader.GetString(1);
                    await reader.DisposeAsync().ConfigureAwait(false);
                    var existingItems = await LoadCreateJobItemResultsAsync(existingJobId, items, ct).ConfigureAwait(false);
                    return new CreateJobOutcome(existingJobId, existingState, uploadChunkBytes, IsExisting: true, existingItems);
                }
            }

            var jobId = Guid.NewGuid().ToString("D");
            var now = DateTimeOffset.UtcNow;
            var nowIso = now.ToString("O");
            var cacheCutoff = now.AddDays(-Math.Max(1, resultCacheDays)).ToString("O");
            var profile = string.Equals(options.Profile, SidecarProfiles.Desktop, StringComparison.OrdinalIgnoreCase)
                ? SidecarProfiles.Desktop
                : SidecarProfiles.Android;

            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            await using (var insJob = _connection.CreateCommand())
            {
                insJob.Transaction = tx;
                insJob.CommandText = """
                    INSERT INTO jobs (job_id, client_job_id, device_id, state, album_path, album_name, profile, backup, policy, model_sig, last_seq, created_at, updated_at)
                    VALUES ($id, $cid, $dev, $state, $ap, $an, $prof, $bk, $pol, $sig, 0, $now, $now);
                    """;
                insJob.Parameters.AddWithValue("$id", jobId);
                insJob.Parameters.AddWithValue("$cid", clientJobId);
                insJob.Parameters.AddWithValue("$dev", deviceId);
                insJob.Parameters.AddWithValue("$state", requireApproval ? JobStates.AwaitingApproval : JobStates.Uploading);
                insJob.Parameters.AddWithValue("$ap", (object?)source.AlbumPath ?? DBNull.Value);
                insJob.Parameters.AddWithValue("$an", (object?)source.AlbumName ?? DBNull.Value);
                insJob.Parameters.AddWithValue("$prof", profile);
                insJob.Parameters.AddWithValue("$bk", options.Backup ? 1 : 0);
                insJob.Parameters.AddWithValue("$pol", string.IsNullOrWhiteSpace(options.Policy) ? "merge" : options.Policy);
                insJob.Parameters.AddWithValue("$sig", modelSig);
                insJob.Parameters.AddWithValue("$now", nowIso);
                await insJob.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            var outcomes = new List<CreateJobItemResult>(items.Count);
            var seenKeys = new Dictionary<string, CreateJobItemResult>(StringComparer.Ordinal);
            var lastSeq = 0;
            var hasQueued = false;
            var hasPendingUpload = false;

            foreach (var item in items)
            {
                if (seenKeys.TryGetValue(item.ItemKey, out var duplicateOutcome))
                {
                    outcomes.Add(duplicateOutcome);
                    continue;
                }

                if (!SpoolManager.IsValidItemKey(item.ItemKey))
                {
                    var rejected = new CreateJobItemResult(item.ItemKey, "rejected", "invalid_item_key");
                    seenKeys[item.ItemKey] = rejected;
                    outcomes.Add(rejected);
                    continue;
                }

                // Check result cache for (itemKey, modelSig) when modelSig != "none".
                CachedTagResult? cached = null;
                if (!string.Equals(modelSig, "none", StringComparison.Ordinal))
                {
                    cached = await LookupCacheInTxAsync(tx, item.ItemKey, modelSig, cacheCutoff, ct).ConfigureAwait(false);
                }

                if (cached is not null)
                {
                    lastSeq++;
                    var sidecar = SidecarProfiles.Format(cached.Tags, sidecarSettings, cached.Rating, profile);
                    var resultDto = new BridgeItemResult
                    {
                        Seq = lastSeq,
                        ItemKey = item.ItemKey,
                        Status = ItemStates.Tagged,
                        Sidecar = sidecar,
                        TagCount = SidecarProfiles.CountTags(sidecar),
                        Rating = cached.Rating,
                        ModelSig = cached.ModelSig
                    };

                    await InsertJobItemInTxAsync(
                        tx,
                        jobId,
                        item,
                        ItemStates.Tagged,
                        spoolPath: null,
                        error: null,
                        errorMessage: null,
                        seq: lastSeq,
                        resultJson: JsonSerializer.Serialize(resultDto, JsonOptions),
                        nowIso,
                        ct).ConfigureAwait(false);

                    var hit = new CreateJobItemResult(item.ItemKey, "haveResult");
                    seenKeys[item.ItemKey] = hit;
                    outcomes.Add(hit);
                    continue;
                }

                // If a valid local source path was provided (headless --selftest / --parity / tests), queue immediately.
                if (!string.IsNullOrWhiteSpace(item.LocalSourcePath) && File.Exists(item.LocalSourcePath))
                {
                    var spoolDest = spool.GetProxyPath(jobId, item.ItemKey, Path.GetExtension(item.LocalSourcePath));
                    Directory.CreateDirectory(Path.GetDirectoryName(spoolDest)!);
                    File.Copy(item.LocalSourcePath, spoolDest, overwrite: true);
                    await InsertJobItemInTxAsync(
                        tx,
                        jobId,
                        item,
                        ItemStates.Queued,
                        spoolDest,
                        error: null,
                        errorMessage: null,
                        seq: null,
                        resultJson: null,
                        nowIso,
                        ct).ConfigureAwait(false);
                    hasQueued = true;
                    var queuedOutcome = new CreateJobItemResult(item.ItemKey, "queued");
                    seenKeys[item.ItemKey] = queuedOutcome;
                    outcomes.Add(queuedOutcome);
                    continue;
                }

                await InsertJobItemInTxAsync(
                    tx,
                    jobId,
                    item,
                    ItemStates.Declared,
                    spoolPath: null,
                    error: null,
                    errorMessage: null,
                    seq: null,
                    resultJson: null,
                    nowIso,
                    ct).ConfigureAwait(false);
                hasPendingUpload = true;
                var needUpload = new CreateJobItemResult(item.ItemKey, "needUpload");
                seenKeys[item.ItemKey] = needUpload;
                outcomes.Add(needUpload);
            }

            var initialState = requireApproval
                ? JobStates.AwaitingApproval
                : ComputeInitialJobState(hasPendingUpload, hasQueued, seenKeys.Count);

            await using (var updJob = _connection.CreateCommand())
            {
                updJob.Transaction = tx;
                updJob.CommandText = "UPDATE jobs SET state = $state, last_seq = $seq WHERE job_id = $id;";
                updJob.Parameters.AddWithValue("$state", initialState);
                updJob.Parameters.AddWithValue("$seq", lastSeq);
                updJob.Parameters.AddWithValue("$id", jobId);
                await updJob.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await tx.CommitAsync(ct).ConfigureAwait(false);
            return new CreateJobOutcome(jobId, initialState, uploadChunkBytes, IsExisting: false, outcomes);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task MarkItemQueuedAsync(string jobId, string itemKey, string spoolPath, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            await using (var cmd = _connection.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = """
                    UPDATE job_items
                    SET state = $queued, spool_path = $spool, updated_at = $now
                    WHERE job_id = $jobId AND item_key = $key AND state IN ($declared, $uploading);
                    """;
                cmd.Parameters.AddWithValue("$queued", ItemStates.Queued);
                cmd.Parameters.AddWithValue("$declared", ItemStates.Declared);
                cmd.Parameters.AddWithValue("$uploading", ItemStates.Uploading);
                cmd.Parameters.AddWithValue("$spool", spoolPath);
                cmd.Parameters.AddWithValue("$now", nowIso);
                cmd.Parameters.AddWithValue("$jobId", jobId);
                cmd.Parameters.AddWithValue("$key", itemKey);
                await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await RefreshJobStateInTxAsync(tx, jobId, nowIso, ct).ConfigureAwait(false);
            await tx.CommitAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<QueuedWorkItem?> TryDequeueNextWorkItemAsync(string? lastDeviceId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            // Find devices with queued work belonging to active, non-paused/non-awaiting jobs.
            var devices = new List<string>();
            await using (var devCmd = _connection.CreateCommand())
            {
                devCmd.CommandText = """
                    SELECT DISTINCT j.device_id
                    FROM job_items i
                    JOIN jobs j ON j.job_id = i.job_id
                    WHERE i.state = $queued
                      AND j.state IN ($uploading, $queuedJob, $running)
                    ORDER BY j.device_id ASC;
                    """;
                devCmd.Parameters.AddWithValue("$queued", ItemStates.Queued);
                devCmd.Parameters.AddWithValue("$uploading", JobStates.Uploading);
                devCmd.Parameters.AddWithValue("$queuedJob", JobStates.Queued);
                devCmd.Parameters.AddWithValue("$running", JobStates.Running);
                await using var reader = await devCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                while (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    devices.Add(reader.GetString(0));
                }
            }

            if (devices.Count == 0)
            {
                return null;
            }

            var targetDevice = devices[0];
            if (!string.IsNullOrEmpty(lastDeviceId))
            {
                var nextIdx = devices.FindIndex(d => string.Compare(d, lastDeviceId, StringComparison.Ordinal) > 0);
                if (nextIdx >= 0)
                {
                    targetDevice = devices[nextIdx];
                }
            }

            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            QueuedWorkItem? picked = null;
            await using (var pickCmd = _connection.CreateCommand())
            {
                pickCmd.Transaction = tx;
                pickCmd.CommandText = """
                    SELECT i.job_id, j.device_id, i.item_key, j.profile, i.spool_path
                    FROM job_items i
                    JOIN jobs j ON j.job_id = i.job_id
                    WHERE j.device_id = $dev
                      AND i.state = $queued
                      AND j.state IN ($uploading, $queuedJob, $running)
                    ORDER BY j.created_at ASC, i.rowid ASC
                    LIMIT 1;
                    """;
                pickCmd.Parameters.AddWithValue("$dev", targetDevice);
                pickCmd.Parameters.AddWithValue("$queued", ItemStates.Queued);
                pickCmd.Parameters.AddWithValue("$uploading", JobStates.Uploading);
                pickCmd.Parameters.AddWithValue("$queuedJob", JobStates.Queued);
                pickCmd.Parameters.AddWithValue("$running", JobStates.Running);
                await using var reader = await pickCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                if (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    picked = new QueuedWorkItem(
                        reader.GetString(0),
                        reader.GetString(1),
                        reader.GetString(2),
                        reader.GetString(3),
                        reader.IsDBNull(4) ? string.Empty : reader.GetString(4));
                }
            }

            if (picked is null)
            {
                await tx.RollbackAsync(ct).ConfigureAwait(false);
                return null;
            }

            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using (var updItem = _connection.CreateCommand())
            {
                updItem.Transaction = tx;
                updItem.CommandText = """
                    UPDATE job_items
                    SET state = $tagging, updated_at = $now
                    WHERE job_id = $jobId AND item_key = $key;
                    """;
                updItem.Parameters.AddWithValue("$tagging", ItemStates.Tagging);
                updItem.Parameters.AddWithValue("$now", nowIso);
                updItem.Parameters.AddWithValue("$jobId", picked.JobId);
                updItem.Parameters.AddWithValue("$key", picked.ItemKey);
                await updItem.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await using (var updJob = _connection.CreateCommand())
            {
                updJob.Transaction = tx;
                updJob.CommandText = """
                    UPDATE jobs
                    SET state = $running, updated_at = $now
                    WHERE job_id = $jobId AND state IN ($uploading, $queuedJob);
                    """;
                updJob.Parameters.AddWithValue("$running", JobStates.Running);
                updJob.Parameters.AddWithValue("$now", nowIso);
                updJob.Parameters.AddWithValue("$jobId", picked.JobId);
                updJob.Parameters.AddWithValue("$uploading", JobStates.Uploading);
                updJob.Parameters.AddWithValue("$queuedJob", JobStates.Queued);
                await updJob.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await tx.CommitAsync(ct).ConfigureAwait(false);
            return picked;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task CompleteItemTaggedAsync(
        QueuedWorkItem workItem,
        TaggerOk ok,
        string modelSig,
        AppSettings sidecarSettings,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);
            if (await LateResultAlreadySettledInTxAsync(tx, workItem.JobId, workItem.ItemKey, ct).ConfigureAwait(false))
            {
                return;
            }

            var sidecar = SidecarProfiles.Format(ok.Tags, sidecarSettings, ok.Rating?.Name, workItem.Profile);
            var cached = new CachedTagResult
            {
                Rating = ok.Rating?.Name,
                Tags = [.. ok.Tags],
                ModelSig = modelSig
            };

            var seq = await AllocateSeqInTxAsync(tx, workItem.JobId, nowIso, ct).ConfigureAwait(false);
            var resultDto = new BridgeItemResult
            {
                Seq = seq,
                ItemKey = workItem.ItemKey,
                Status = ItemStates.Tagged,
                Sidecar = sidecar,
                TagCount = SidecarProfiles.CountTags(sidecar),
                Rating = ok.Rating?.Name,
                ModelSig = modelSig
            };

            await using (var upd = _connection.CreateCommand())
            {
                upd.Transaction = tx;
                upd.CommandText = """
                    UPDATE job_items
                    SET state = $state, seq = $seq, result_json = $json, updated_at = $now
                    WHERE job_id = $jobId AND item_key = $key;
                    """;
                upd.Parameters.AddWithValue("$state", ItemStates.Tagged);
                upd.Parameters.AddWithValue("$seq", seq);
                upd.Parameters.AddWithValue("$json", JsonSerializer.Serialize(resultDto, JsonOptions));
                upd.Parameters.AddWithValue("$now", nowIso);
                upd.Parameters.AddWithValue("$jobId", workItem.JobId);
                upd.Parameters.AddWithValue("$key", workItem.ItemKey);
                await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await using (var cacheCmd = _connection.CreateCommand())
            {
                cacheCmd.Transaction = tx;
                cacheCmd.CommandText = """
                    INSERT OR REPLACE INTO results (item_key, model_sig, json, created_at)
                    VALUES ($key, $sig, $json, $now);
                    """;
                cacheCmd.Parameters.AddWithValue("$key", workItem.ItemKey);
                cacheCmd.Parameters.AddWithValue("$sig", modelSig);
                cacheCmd.Parameters.AddWithValue("$json", JsonSerializer.Serialize(cached, JsonOptions));
                cacheCmd.Parameters.AddWithValue("$now", nowIso);
                await cacheCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await RefreshJobStateInTxAsync(tx, workItem.JobId, nowIso, ct, modelSig).ConfigureAwait(false);
            await tx.CommitAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task CompleteItemFailedAsync(
        QueuedWorkItem workItem,
        string errorCode,
        string message,
        bool retryable,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);
            if (await LateResultAlreadySettledInTxAsync(tx, workItem.JobId, workItem.ItemKey, ct).ConfigureAwait(false))
            {
                return;
            }

            var seq = await AllocateSeqInTxAsync(tx, workItem.JobId, nowIso, ct).ConfigureAwait(false);
            var resultDto = new BridgeItemResult
            {
                Seq = seq,
                ItemKey = workItem.ItemKey,
                Status = ItemStates.Failed,
                Error = errorCode,
                Message = message,
                Retryable = retryable
            };

            await using (var upd = _connection.CreateCommand())
            {
                upd.Transaction = tx;
                upd.CommandText = """
                    UPDATE job_items
                    SET state = $state, error = $err, error_message = $msg, seq = $seq, result_json = $json, updated_at = $now
                    WHERE job_id = $jobId AND item_key = $key;
                    """;
                upd.Parameters.AddWithValue("$state", ItemStates.Failed);
                upd.Parameters.AddWithValue("$err", errorCode);
                upd.Parameters.AddWithValue("$msg", message);
                upd.Parameters.AddWithValue("$seq", seq);
                upd.Parameters.AddWithValue("$json", JsonSerializer.Serialize(resultDto, JsonOptions));
                upd.Parameters.AddWithValue("$now", nowIso);
                upd.Parameters.AddWithValue("$jobId", workItem.JobId);
                upd.Parameters.AddWithValue("$key", workItem.ItemKey);
                await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await RefreshJobStateInTxAsync(tx, workItem.JobId, nowIso, ct).ConfigureAwait(false);
            await tx.CommitAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    /// <summary>
    /// Fails every still-queued or in-progress item on a job with a result row.
    /// The item currently being completed must already have been written.
    /// </summary>
    public async Task<IReadOnlyList<string>> FailRemainingWorkItemsAsync(
        string jobId,
        string errorCode,
        string message,
        bool retryable,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var pending = new List<(string Key, string? Spool)>();
            await using (var sel = _connection.CreateCommand())
            {
                sel.CommandText = """
                    SELECT item_key, spool_path
                    FROM job_items
                    WHERE job_id = $jobId AND state IN ($queued, $tagging);
                    """;
                sel.Parameters.AddWithValue("$jobId", jobId);
                sel.Parameters.AddWithValue("$queued", ItemStates.Queued);
                sel.Parameters.AddWithValue("$tagging", ItemStates.Tagging);
                await using var reader = await sel.ExecuteReaderAsync(ct).ConfigureAwait(false);
                while (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    pending.Add((reader.GetString(0), reader.IsDBNull(1) ? null : reader.GetString(1)));
                }
            }

            if (pending.Count == 0)
            {
                return [];
            }

            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            var spools = new List<string>();
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);
            foreach (var (key, spool) in pending)
            {
                var seq = await AllocateSeqInTxAsync(tx, jobId, nowIso, ct).ConfigureAwait(false);
                var resultDto = new BridgeItemResult
                {
                    Seq = seq,
                    ItemKey = key,
                    Status = ItemStates.Failed,
                    Error = errorCode,
                    Message = message,
                    Retryable = retryable
                };

                await using var upd = _connection.CreateCommand();
                upd.Transaction = tx;
                upd.CommandText = """
                    UPDATE job_items
                    SET state = $state, error = $err, error_message = $msg, seq = $seq, result_json = $json, updated_at = $now
                    WHERE job_id = $jobId AND item_key = $key;
                    """;
                upd.Parameters.AddWithValue("$state", ItemStates.Failed);
                upd.Parameters.AddWithValue("$err", errorCode);
                upd.Parameters.AddWithValue("$msg", message);
                upd.Parameters.AddWithValue("$seq", seq);
                upd.Parameters.AddWithValue("$json", JsonSerializer.Serialize(resultDto, JsonOptions));
                upd.Parameters.AddWithValue("$now", nowIso);
                upd.Parameters.AddWithValue("$jobId", jobId);
                upd.Parameters.AddWithValue("$key", key);
                await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

                if (!string.IsNullOrWhiteSpace(spool))
                {
                    spools.Add(spool);
                }
            }

            await RefreshJobStateInTxAsync(tx, jobId, nowIso, ct).ConfigureAwait(false);
            await tx.CommitAsync(ct).ConfigureAwait(false);
            return spools;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task FailJobAsync(string jobId, string errorCode, string message, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            await using (var cmd = _connection.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = """
                    UPDATE jobs
                    SET state = $failed, message = $msg, updated_at = $now
                    WHERE job_id = $jobId;
                    """;
                cmd.Parameters.AddWithValue("$failed", JobStates.Failed);
                cmd.Parameters.AddWithValue("$msg", $"{errorCode}: {message}");
                cmd.Parameters.AddWithValue("$now", nowIso);
                cmd.Parameters.AddWithValue("$jobId", jobId);
                await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            var affected = await SelectItemKeysInTxAsync(
                tx,
                jobId,
                [ItemStates.Queued, ItemStates.Tagging],
                ct).ConfigureAwait(false);
            foreach (var itemKey in affected)
            {
                await AssignItemResultInTxAsync(
                    tx,
                    jobId,
                    itemKey,
                    ItemStates.Failed,
                    errorCode,
                    message,
                    retryable: true,
                    nowIso,
                    ct).ConfigureAwait(false);
            }

            await tx.CommitAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<(bool TaggingRemains, IReadOnlyList<string> ReleasedSpoolPaths)> CancelJobAsync(
        string jobId,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            await using (var jobCmd = _connection.CreateCommand())
            {
                jobCmd.Transaction = tx;
                jobCmd.CommandText = """
                    UPDATE jobs
                    SET state = $cancelled, updated_at = $now
                    WHERE job_id = $jobId AND state NOT IN ($completed, $completedWithErrors, $failed, $expired);
                    """;
                jobCmd.Parameters.AddWithValue("$cancelled", JobStates.Cancelled);
                jobCmd.Parameters.AddWithValue("$now", nowIso);
                jobCmd.Parameters.AddWithValue("$jobId", jobId);
                jobCmd.Parameters.AddWithValue("$completed", JobStates.Completed);
                jobCmd.Parameters.AddWithValue("$completedWithErrors", JobStates.CompletedWithErrors);
                jobCmd.Parameters.AddWithValue("$failed", JobStates.Failed);
                jobCmd.Parameters.AddWithValue("$expired", JobStates.Expired);
                await jobCmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            // Settle every open item, including the one inside TagAsync. Its spool is not
            // released here; the worker deletes that file when TagAsync returns.
            var taggingRemains = await CountItemsInTxAsync(tx, jobId, [ItemStates.Tagging], ct).ConfigureAwait(false) > 0;
            var released = await SelectSpoolPathsInTxAsync(
                tx,
                jobId,
                [ItemStates.Declared, ItemStates.Uploading, ItemStates.Queued],
                ct).ConfigureAwait(false);
            var cancelled = await SelectItemKeysInTxAsync(
                tx,
                jobId,
                [ItemStates.Declared, ItemStates.Uploading, ItemStates.Queued, ItemStates.Tagging],
                ct).ConfigureAwait(false);
            foreach (var itemKey in cancelled)
            {
                await AssignItemResultInTxAsync(
                    tx,
                    jobId,
                    itemKey,
                    ItemStates.Skipped,
                    "cancelled",
                    "cancelled",
                    retryable: null,
                    nowIso,
                    ct).ConfigureAwait(false);
            }

            await tx.CommitAsync(ct).ConfigureAwait(false);
            return (taggingRemains, released);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<JobStatusInfo?> GetJobStatusAsync(string jobId, string? waitingFor = null, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            string? deviceId = null;
            string? state = null;
            int lastSeq = 0;
            string? modelSig = null;
            string? message = null;
            string? createdAt = null;

            await using (var jobCmd = _connection.CreateCommand())
            {
                jobCmd.CommandText = """
                    SELECT device_id, state, last_seq, model_sig, message, created_at
                    FROM jobs
                    WHERE job_id = $jobId;
                    """;
                jobCmd.Parameters.AddWithValue("$jobId", jobId);
                await using var reader = await jobCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                if (!await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    return null;
                }

                deviceId = reader.GetString(0);
                state = reader.GetString(1);
                lastSeq = reader.GetInt32(2);
                modelSig = reader.IsDBNull(3) ? null : reader.GetString(3);
                message = reader.IsDBNull(4) ? null : reader.GetString(4);
                createdAt = reader.GetString(5);
            }

            var total = 0;
            var uploaded = 0;
            var tagged = 0;
            var failed = 0;
            var skipped = 0;

            await using (var cntCmd = _connection.CreateCommand())
            {
                cntCmd.CommandText = """
                    SELECT state, COUNT(*)
                    FROM job_items
                    WHERE job_id = $jobId
                    GROUP BY state;
                    """;
                cntCmd.Parameters.AddWithValue("$jobId", jobId);
                await using var reader = await cntCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                while (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    var itemState = reader.GetString(0);
                    var count = reader.GetInt32(1);
                    total += count;
                    if (itemState is ItemStates.Queued or ItemStates.Tagging or ItemStates.Tagged or ItemStates.Failed)
                    {
                        uploaded += count;
                    }

                    switch (itemState)
                    {
                        case ItemStates.Tagged:
                            tagged += count;
                            break;
                        case ItemStates.Failed or ItemStates.Rejected:
                            failed += count;
                            break;
                        case ItemStates.Skipped:
                            skipped += count;
                            break;
                    }
                }
            }

            var queuePosition = 0;
            if (state is JobStates.Queued or JobStates.Uploading)
            {
                await using var posCmd = _connection.CreateCommand();
                posCmd.CommandText = """
                    SELECT COUNT(*)
                    FROM jobs other
                    WHERE other.job_id != $jobId
                      AND other.state IN ($uploading, $queued, $running)
                      AND (other.state = $running OR other.created_at < $createdAt)
                      AND EXISTS (
                          SELECT 1
                          FROM job_items qi
                          WHERE qi.job_id = other.job_id
                            AND qi.state IN ($itemQueued, $itemTagging)
                      );
                    """;
                posCmd.Parameters.AddWithValue("$jobId", jobId);
                posCmd.Parameters.AddWithValue("$uploading", JobStates.Uploading);
                posCmd.Parameters.AddWithValue("$queued", JobStates.Queued);
                posCmd.Parameters.AddWithValue("$running", JobStates.Running);
                posCmd.Parameters.AddWithValue("$createdAt", createdAt);
                posCmd.Parameters.AddWithValue("$itemQueued", ItemStates.Queued);
                posCmd.Parameters.AddWithValue("$itemTagging", ItemStates.Tagging);
                queuePosition = Convert.ToInt32(await posCmd.ExecuteScalarAsync(ct).ConfigureAwait(false));
            }

            var effectiveWaiting = state == JobStates.AwaitingApproval ? "approval" : waitingFor;
            return new JobStatusInfo(
                jobId,
                deviceId,
                state,
                new JobCounts(total, uploaded, tagged, failed, skipped),
                new JobQueueInfo(queuePosition, effectiveWaiting),
                lastSeq,
                modelSig,
                message);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<JobResultsPage?> GetResultsAsync(string jobId, int afterSeq, int limit, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            string jobState;
            int jobLastSeq;
            await using (var jobCmd = _connection.CreateCommand())
            {
                jobCmd.CommandText = "SELECT state, last_seq FROM jobs WHERE job_id = $jobId;";
                jobCmd.Parameters.AddWithValue("$jobId", jobId);
                await using var reader = await jobCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                if (!await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    return null;
                }

                jobState = reader.GetString(0);
                jobLastSeq = reader.GetInt32(1);
            }

            var results = new List<BridgeItemResult>();
            var pageLastSeq = afterSeq;
            await using (var resCmd = _connection.CreateCommand())
            {
                resCmd.CommandText = """
                    SELECT seq, result_json
                    FROM job_items
                    WHERE job_id = $jobId AND seq IS NOT NULL AND seq > $afterSeq AND result_json IS NOT NULL
                    ORDER BY seq ASC
                    LIMIT $limit;
                    """;
                resCmd.Parameters.AddWithValue("$jobId", jobId);
                resCmd.Parameters.AddWithValue("$afterSeq", afterSeq);
                resCmd.Parameters.AddWithValue("$limit", Math.Clamp(limit, 1, 500));
                await using var reader = await resCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                while (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    var seq = reader.GetInt32(0);
                    var json = reader.GetString(1);
                    var dto = JsonSerializer.Deserialize<BridgeItemResult>(json, JsonOptions);
                    if (dto is not null)
                    {
                        results.Add(dto);
                    }

                    if (seq > pageLastSeq)
                    {
                        pageLastSeq = seq;
                    }
                }
            }

            var done = JobStates.IsTerminal(jobState) && pageLastSeq >= jobLastSeq;
            return new JobResultsPage(pageLastSeq, done, results);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<int> AckResultsAsync(string jobId, int upToSeq, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                UPDATE job_items
                SET result_json = NULL, updated_at = $now
                WHERE job_id = $jobId AND seq IS NOT NULL AND seq <= $upToSeq AND result_json IS NOT NULL;
                """;
            cmd.Parameters.AddWithValue("$now", nowIso);
            cmd.Parameters.AddWithValue("$jobId", jobId);
            cmd.Parameters.AddWithValue("$upToSeq", upToSeq);
            return await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<bool> DeleteJobAsync(string jobId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "DELETE FROM jobs WHERE job_id = $jobId;";
            cmd.Parameters.AddWithValue("$jobId", jobId);
            var rows = await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            return rows > 0;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<int> CountPendingJobsAsync(CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                SELECT COUNT(*) FROM jobs
                WHERE state NOT IN ($c, $ce, $can, $f, $e);
                """;
            cmd.Parameters.AddWithValue("$c", JobStates.Completed);
            cmd.Parameters.AddWithValue("$ce", JobStates.CompletedWithErrors);
            cmd.Parameters.AddWithValue("$can", JobStates.Cancelled);
            cmd.Parameters.AddWithValue("$f", JobStates.Failed);
            cmd.Parameters.AddWithValue("$e", JobStates.Expired);
            return Convert.ToInt32(await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            _mutex.Release();
        }
    }

    private async Task<List<CreateJobItemResult>> LoadCreateJobItemResultsAsync(
        string jobId,
        IReadOnlyList<JobItemInput> requestedItems,
        CancellationToken ct)
    {
        var map = new Dictionary<string, string>(StringComparer.Ordinal);
        await using (var cmd = _connection.CreateCommand())
        {
            cmd.CommandText = "SELECT item_key, state FROM job_items WHERE job_id = $jobId;";
            cmd.Parameters.AddWithValue("$jobId", jobId);
            await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            while (await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                map[reader.GetString(0)] = reader.GetString(1);
            }
        }

        var results = new List<CreateJobItemResult>(requestedItems.Count);
        foreach (var item in requestedItems)
        {
            if (!map.TryGetValue(item.ItemKey, out var state))
            {
                results.Add(new CreateJobItemResult(item.ItemKey, "rejected", "invalid_item_key"));
            }
            else if (state == ItemStates.Tagged)
            {
                results.Add(new CreateJobItemResult(item.ItemKey, "haveResult"));
            }
            else if (state == ItemStates.Declared || state == ItemStates.Uploading)
            {
                results.Add(new CreateJobItemResult(item.ItemKey, "needUpload"));
            }
            else
            {
                results.Add(new CreateJobItemResult(item.ItemKey, state));
            }
        }

        return results;
    }

    private async Task<CachedTagResult?> LookupCacheInTxAsync(
        SqliteTransaction tx,
        string itemKey,
        string modelSig,
        string cutoffIso,
        CancellationToken ct)
    {
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        cmd.CommandText = """
            SELECT json FROM results
            WHERE item_key = $key AND model_sig = $sig AND created_at >= $cutoff;
            """;
        cmd.Parameters.AddWithValue("$key", itemKey);
        cmd.Parameters.AddWithValue("$sig", modelSig);
        cmd.Parameters.AddWithValue("$cutoff", cutoffIso);
        var json = await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false) as string;
        if (string.IsNullOrWhiteSpace(json))
        {
            return null;
        }

        try
        {
            return JsonSerializer.Deserialize<CachedTagResult>(json, JsonOptions);
        }
        catch
        {
            return null;
        }
    }

    private async Task InsertJobItemInTxAsync(
        SqliteTransaction tx,
        string jobId,
        JobItemInput item,
        string state,
        string? spoolPath,
        string? error,
        string? errorMessage,
        int? seq,
        string? resultJson,
        string nowIso,
        CancellationToken ct)
    {
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        cmd.CommandText = """
            INSERT INTO job_items (job_id, item_key, state, ext, orig_name, orig_bytes, proxy_bytes, spool_path, error, error_message, seq, result_json, created_at, updated_at)
            VALUES ($jobId, $key, $state, $ext, $origName, $origBytes, $proxyBytes, $spool, $err, $errMsg, $seq, $resJson, $now, $now);
            """;
        cmd.Parameters.AddWithValue("$jobId", jobId);
        cmd.Parameters.AddWithValue("$key", item.ItemKey);
        cmd.Parameters.AddWithValue("$state", state);
        cmd.Parameters.AddWithValue("$ext", item.Ext);
        cmd.Parameters.AddWithValue("$origName", item.OrigName);
        cmd.Parameters.AddWithValue("$origBytes", item.OrigBytes);
        cmd.Parameters.AddWithValue("$proxyBytes", item.ProxyBytes);
        cmd.Parameters.AddWithValue("$spool", (object?)spoolPath ?? DBNull.Value);
        cmd.Parameters.AddWithValue("$err", (object?)error ?? DBNull.Value);
        cmd.Parameters.AddWithValue("$errMsg", (object?)errorMessage ?? DBNull.Value);
        cmd.Parameters.AddWithValue("$seq", (object?)seq ?? DBNull.Value);
        cmd.Parameters.AddWithValue("$resJson", (object?)resultJson ?? DBNull.Value);
        cmd.Parameters.AddWithValue("$now", nowIso);
        await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    /// <summary>
    /// True when cancel (or an earlier skipped row) already stored this item's result.
    /// The caller must not allocate another seq or overwrite that row.
    /// </summary>
    private async Task<bool> LateResultAlreadySettledInTxAsync(
        SqliteTransaction tx,
        string jobId,
        string itemKey,
        CancellationToken ct)
    {
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        cmd.CommandText = """
            SELECT j.state, i.state
            FROM jobs j
            LEFT JOIN job_items i ON i.job_id = j.job_id AND i.item_key = $key
            WHERE j.job_id = $jobId;
            """;
        cmd.Parameters.AddWithValue("$jobId", jobId);
        cmd.Parameters.AddWithValue("$key", itemKey);
        await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        if (!await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            return false;
        }

        var jobState = reader.GetString(0);
        var itemState = reader.IsDBNull(1) ? null : reader.GetString(1);
        return jobState == JobStates.Cancelled || itemState == ItemStates.Skipped;
    }

    private async Task<int> CountItemsInTxAsync(
        SqliteTransaction tx,
        string jobId,
        IReadOnlyList<string> states,
        CancellationToken ct)
    {
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        var placeholders = new string[states.Count];
        for (var i = 0; i < states.Count; i++)
        {
            placeholders[i] = "$cst" + i;
            cmd.Parameters.AddWithValue(placeholders[i], states[i]);
        }

        cmd.CommandText = $"""
            SELECT COUNT(*) FROM job_items
            WHERE job_id = $jobId AND state IN ({string.Join(", ", placeholders)});
            """;
        cmd.Parameters.AddWithValue("$jobId", jobId);
        return Convert.ToInt32(await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false));
    }

    private async Task<List<string>> SelectSpoolPathsInTxAsync(
        SqliteTransaction tx,
        string jobId,
        IReadOnlyList<string> states,
        CancellationToken ct)
    {
        var paths = new List<string>();
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        var placeholders = new string[states.Count];
        for (var i = 0; i < states.Count; i++)
        {
            placeholders[i] = "$spt" + i;
            cmd.Parameters.AddWithValue(placeholders[i], states[i]);
        }

        cmd.CommandText = $"""
            SELECT spool_path FROM job_items
            WHERE job_id = $jobId AND spool_path IS NOT NULL AND state IN ({string.Join(", ", placeholders)})
            ORDER BY item_key;
            """;
        cmd.Parameters.AddWithValue("$jobId", jobId);
        await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            if (!reader.IsDBNull(0))
            {
                var path = reader.GetString(0);
                if (!string.IsNullOrWhiteSpace(path))
                {
                    paths.Add(path);
                }
            }
        }

        return paths;
    }

    private async Task<List<string>> SelectItemKeysInTxAsync(
        SqliteTransaction tx,
        string jobId,
        IReadOnlyList<string> states,
        CancellationToken ct)
    {
        var keys = new List<string>();
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        var placeholders = new string[states.Count];
        for (var i = 0; i < states.Count; i++)
        {
            placeholders[i] = "$st" + i;
            cmd.Parameters.AddWithValue(placeholders[i], states[i]);
        }

        cmd.CommandText = $"""
            SELECT item_key FROM job_items
            WHERE job_id = $jobId AND state IN ({string.Join(", ", placeholders)})
            ORDER BY item_key;
            """;
        cmd.Parameters.AddWithValue("$jobId", jobId);
        await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        while (await reader.ReadAsync(ct).ConfigureAwait(false))
        {
            keys.Add(reader.GetString(0));
        }

        return keys;
    }

    private async Task AssignItemResultInTxAsync(
        SqliteTransaction tx,
        string jobId,
        string itemKey,
        string state,
        string errorCode,
        string message,
        bool? retryable,
        string nowIso,
        CancellationToken ct)
    {
        var seq = await AllocateSeqInTxAsync(tx, jobId, nowIso, ct).ConfigureAwait(false);
        var resultDto = new BridgeItemResult
        {
            Seq = seq,
            ItemKey = itemKey,
            Status = state,
            Error = errorCode,
            Message = message,
            Retryable = retryable
        };

        await using var upd = _connection.CreateCommand();
        upd.Transaction = tx;
        upd.CommandText = """
            UPDATE job_items
            SET state = $state, error = $err, error_message = $msg, seq = $seq, result_json = $json, updated_at = $now
            WHERE job_id = $jobId AND item_key = $key;
            """;
        upd.Parameters.AddWithValue("$state", state);
        upd.Parameters.AddWithValue("$err", errorCode);
        upd.Parameters.AddWithValue("$msg", message);
        upd.Parameters.AddWithValue("$seq", seq);
        upd.Parameters.AddWithValue("$json", JsonSerializer.Serialize(resultDto, JsonOptions));
        upd.Parameters.AddWithValue("$now", nowIso);
        upd.Parameters.AddWithValue("$jobId", jobId);
        upd.Parameters.AddWithValue("$key", itemKey);
        await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    private async Task<int> AllocateSeqInTxAsync(SqliteTransaction tx, string jobId, string nowIso, CancellationToken ct)
    {
        await using var cmd = _connection.CreateCommand();
        cmd.Transaction = tx;
        cmd.CommandText = """
            UPDATE jobs
            SET last_seq = last_seq + 1, updated_at = $now
            WHERE job_id = $jobId
            RETURNING last_seq;
            """;
        cmd.Parameters.AddWithValue("$now", nowIso);
        cmd.Parameters.AddWithValue("$jobId", jobId);
        var val = await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false);
        return Convert.ToInt32(val);
    }

    private async Task RefreshJobStateInTxAsync(
        SqliteTransaction tx,
        string jobId,
        string nowIso,
        CancellationToken ct,
        string? modelSig = null)
    {
        string currentState = JobStates.Uploading;
        await using (var stateCmd = _connection.CreateCommand())
        {
            stateCmd.Transaction = tx;
            stateCmd.CommandText = "SELECT state FROM jobs WHERE job_id = $jobId;";
            stateCmd.Parameters.AddWithValue("$jobId", jobId);
            if (await stateCmd.ExecuteScalarAsync(ct).ConfigureAwait(false) is string s)
            {
                currentState = s;
            }
        }

        if (currentState is JobStates.Cancelled or JobStates.Failed or JobStates.Expired or JobStates.AwaitingApproval)
        {
            return;
        }

        var pendingUpload = 0;
        var queuedOrTagging = 0;
        var failed = 0;

        await using (var cntCmd = _connection.CreateCommand())
        {
            cntCmd.Transaction = tx;
            cntCmd.CommandText = "SELECT state, COUNT(*) FROM job_items WHERE job_id = $jobId GROUP BY state;";
            cntCmd.Parameters.AddWithValue("$jobId", jobId);
            await using var reader = await cntCmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            while (await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                var st = reader.GetString(0);
                var count = reader.GetInt32(1);
                if (st is ItemStates.Declared or ItemStates.Uploading)
                {
                    pendingUpload += count;
                }
                else if (st is ItemStates.Queued or ItemStates.Tagging)
                {
                    queuedOrTagging += count;
                }
                else if (st is ItemStates.Failed or ItemStates.Rejected)
                {
                    failed += count;
                }
            }
        }

        string nextState;
        if (pendingUpload > 0)
        {
            nextState = currentState == JobStates.Running ? JobStates.Running : JobStates.Uploading;
        }
        else if (queuedOrTagging > 0)
        {
            nextState = currentState == JobStates.Running ? JobStates.Running : JobStates.Queued;
        }
        else
        {
            nextState = failed > 0 ? JobStates.CompletedWithErrors : JobStates.Completed;
        }

        await using var upd = _connection.CreateCommand();
        upd.Transaction = tx;
        upd.CommandText = modelSig is null
            ? "UPDATE jobs SET state = $state, updated_at = $now WHERE job_id = $jobId;"
            : "UPDATE jobs SET state = $state, model_sig = $sig, updated_at = $now WHERE job_id = $jobId;";
        upd.Parameters.AddWithValue("$state", nextState);
        upd.Parameters.AddWithValue("$now", nowIso);
        upd.Parameters.AddWithValue("$jobId", jobId);
        if (modelSig is not null)
        {
            upd.Parameters.AddWithValue("$sig", modelSig);
        }

        await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    private static string ComputeInitialJobState(bool hasPendingUpload, bool hasQueued, int itemCount)
    {
        if (itemCount == 0)
        {
            return JobStates.Completed;
        }

        if (hasPendingUpload)
        {
            return JobStates.Uploading;
        }

        if (hasQueued)
        {
            return JobStates.Queued;
        }

        return JobStates.Completed;
    }

    public async ValueTask DisposeAsync()
    {
        await _mutex.WaitAsync().ConfigureAwait(false);
        try
        {
            await _connection.DisposeAsync().ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
            _mutex.Dispose();
        }
    }
}
