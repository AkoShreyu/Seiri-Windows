using System.Text.Json;
using Microsoft.Data.Sqlite;

namespace Seiri.Bridge;

public sealed record BackupUploadItemInfo(
    string JobId,
    string DeviceId,
    string ItemKey,
    string ItemState,
    string Ext,
    string OrigName,
    long OrigBytes,
    string? AlbumPath,
    string? AlbumName,
    string? ModelSig,
    string? BackupState,
    string? OrigSha256,
    string? BackupRelPath);

public sealed record BackupIndexEntry(
    string Sha256Original,
    string RelPath,
    long OrigBytes,
    string DeviceId,
    string CreatedAt);

public sealed partial class JobStore
{
    private async Task EnsureBackupColumnsAsync(CancellationToken ct)
    {
        var existing = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        await using (var pragma = _connection.CreateCommand())
        {
            pragma.CommandText = "PRAGMA table_info(job_items);";
            await using var reader = await pragma.ExecuteReaderAsync(ct).ConfigureAwait(false);
            while (await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                existing.Add(reader.GetString(1));
            }
        }

        (string Col, string Sql)[] defs =
        [
            ("backup_state", "ALTER TABLE job_items ADD COLUMN backup_state TEXT;"),
            ("orig_sha256", "ALTER TABLE job_items ADD COLUMN orig_sha256 TEXT;"),
            ("backup_rel_path", "ALTER TABLE job_items ADD COLUMN backup_rel_path TEXT;")
        ];

        foreach (var (_, sql) in defs.Where(d => !existing.Contains(d.Col)))
        {
            await using var alter = _connection.CreateCommand();
            alter.CommandText = sql;
            await alter.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
    }

    public async Task<BackupUploadItemInfo?> GetBackupUploadItemAsync(
        string jobId,
        string deviceId,
        string itemKey,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                SELECT j.device_id, i.state, i.ext, i.orig_name, i.orig_bytes,
                       j.album_path, j.album_name, j.model_sig,
                       i.backup_state, i.orig_sha256, i.backup_rel_path
                FROM job_items i
                JOIN jobs j ON j.job_id = i.job_id
                WHERE i.job_id = $jobId AND i.item_key = $key AND j.device_id = $dev;
                """;
            cmd.Parameters.AddWithValue("$jobId", jobId);
            cmd.Parameters.AddWithValue("$key", itemKey);
            cmd.Parameters.AddWithValue("$dev", deviceId);
            await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            if (!await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                return null;
            }

            return new BackupUploadItemInfo(
                jobId,
                reader.GetString(0),
                itemKey,
                reader.GetString(1),
                reader.IsDBNull(2) ? "jpg" : reader.GetString(2),
                reader.IsDBNull(3) ? $"{itemKey}.jpg" : reader.GetString(3),
                reader.GetInt64(4),
                reader.IsDBNull(5) ? null : reader.GetString(5),
                reader.IsDBNull(6) ? null : reader.GetString(6),
                reader.IsDBNull(7) ? null : reader.GetString(7),
                reader.IsDBNull(8) ? null : reader.GetString(8),
                reader.IsDBNull(9) ? null : reader.GetString(9),
                reader.IsDBNull(10) ? null : reader.GetString(10));
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<CachedTagResult?> GetCachedTagsForItemAsync(
        string itemKey,
        string? modelSig,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            if (!string.IsNullOrWhiteSpace(modelSig))
            {
                cmd.CommandText = """
                    SELECT json FROM results
                    WHERE item_key = $key AND model_sig = $sig
                    LIMIT 1;
                    """;
                cmd.Parameters.AddWithValue("$sig", modelSig);
            }
            else
            {
                cmd.CommandText = """
                    SELECT json FROM results
                    WHERE item_key = $key
                    ORDER BY created_at DESC
                    LIMIT 1;
                    """;
            }

            cmd.Parameters.AddWithValue("$key", itemKey);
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
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<string?> GetJobPolicyAsync(string jobId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT policy FROM jobs WHERE job_id = $jobId;";
            cmd.Parameters.AddWithValue("$jobId", jobId);
            return await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false) as string;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<IReadOnlyList<BackupIndexEntry>> FindBackupsByHashAsync(string sha256Original, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var entries = new List<BackupIndexEntry>();
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                SELECT sha256_original, rel_path, orig_bytes, device_id, created_at
                FROM backup_index
                WHERE sha256_original = $sha
                ORDER BY created_at ASC;
                """;
            cmd.Parameters.AddWithValue("$sha", sha256Original.ToLowerInvariant());
            await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            while (await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                entries.Add(new BackupIndexEntry(
                    reader.GetString(0),
                    reader.GetString(1),
                    reader.GetInt64(2),
                    reader.GetString(3),
                    reader.GetString(4)));
            }

            return entries;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<string?> FindHashAtRelPathAsync(string relPath, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT sha256_original FROM backup_index WHERE rel_path = $rel LIMIT 1;";
            cmd.Parameters.AddWithValue("$rel", relPath);
            return await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false) as string;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task MarkBackupUploadingAsync(string jobId, string itemKey, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                UPDATE job_items
                SET backup_state = 'uploading', updated_at = $now
                WHERE job_id = $jobId AND item_key = $key AND backup_state IS NULL;
                """;
            cmd.Parameters.AddWithValue("$now", DateTimeOffset.UtcNow.ToString("O"));
            cmd.Parameters.AddWithValue("$jobId", jobId);
            cmd.Parameters.AddWithValue("$key", itemKey);
            await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task RecordBackupStoredAsync(
        string jobId,
        string itemKey,
        string sha256Original,
        string relPath,
        long origBytes,
        string deviceId,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var nowIso = DateTimeOffset.UtcNow.ToString("O");
            var normalizedSha = sha256Original.ToLowerInvariant();
            await using var tx = (SqliteTransaction)await _connection.BeginTransactionAsync(ct).ConfigureAwait(false);

            await using (var ins = _connection.CreateCommand())
            {
                ins.Transaction = tx;
                ins.CommandText = """
                    INSERT OR IGNORE INTO backup_index (sha256_original, rel_path, orig_bytes, device_id, created_at)
                    VALUES ($sha, $rel, $bytes, $dev, $now);
                    """;
                ins.Parameters.AddWithValue("$sha", normalizedSha);
                ins.Parameters.AddWithValue("$rel", relPath);
                ins.Parameters.AddWithValue("$bytes", origBytes);
                ins.Parameters.AddWithValue("$dev", deviceId);
                ins.Parameters.AddWithValue("$now", nowIso);
                await ins.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await using (var upd = _connection.CreateCommand())
            {
                upd.Transaction = tx;
                upd.CommandText = """
                    UPDATE job_items
                    SET backup_state = 'stored', orig_sha256 = $sha, backup_rel_path = $rel, updated_at = $now
                    WHERE job_id = $jobId AND item_key = $key;
                    """;
                upd.Parameters.AddWithValue("$sha", normalizedSha);
                upd.Parameters.AddWithValue("$rel", relPath);
                upd.Parameters.AddWithValue("$now", nowIso);
                upd.Parameters.AddWithValue("$jobId", jobId);
                upd.Parameters.AddWithValue("$key", itemKey);
                await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await tx.CommitAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }
}
