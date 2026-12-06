using System.Security.Cryptography;
using System.Text;
using Microsoft.Data.Sqlite;

namespace Seiri.Bridge;

public sealed partial class JobStore
{
    public async Task<string> GetOrCreateBridgeIdAsync(CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using (var sel = _connection.CreateCommand())
            {
                sel.CommandText = "SELECT value FROM bridge_meta WHERE key = 'bridge_id';";
                var existing = await sel.ExecuteScalarAsync(ct).ConfigureAwait(false) as string;
                if (!string.IsNullOrWhiteSpace(existing))
                {
                    return existing;
                }
            }

            var id = Guid.NewGuid().ToString("D");
            await using (var ins = _connection.CreateCommand())
            {
                ins.CommandText = "INSERT OR IGNORE INTO bridge_meta (key, value) VALUES ('bridge_id', $id);";
                ins.Parameters.AddWithValue("$id", id);
                await ins.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            await using (var reRead = _connection.CreateCommand())
            {
                reRead.CommandText = "SELECT value FROM bridge_meta WHERE key = 'bridge_id';";
                return (await reRead.ExecuteScalarAsync(ct).ConfigureAwait(false) as string) ?? id;
            }
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<(DeviceRecord Device, string PlainToken)> RegisterDeviceAsync(
        string name,
        string platform,
        string? remoteIp,
        bool allowBackup,
        CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var deviceId = Guid.NewGuid().ToString("D");
            var tokenBytes = RandomNumberGenerator.GetBytes(32);
            var plainToken = Base64UrlEncode(tokenBytes);
            var tokenHash = HashTokenHex(plainToken);
            var now = DateTimeOffset.UtcNow;
            var nowIso = now.ToString("O");

            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                INSERT INTO devices (device_id, name, platform, token_hash, created_at, last_seen_at, last_ip, revoked_at, allow_backup, require_approval)
                VALUES ($id, $name, $plat, $hash, $now, $now, $ip, NULL, $bk, 0);
                """;
            cmd.Parameters.AddWithValue("$id", deviceId);
            cmd.Parameters.AddWithValue("$name", name);
            cmd.Parameters.AddWithValue("$plat", platform);
            cmd.Parameters.AddWithValue("$hash", tokenHash);
            cmd.Parameters.AddWithValue("$now", nowIso);
            cmd.Parameters.AddWithValue("$ip", (object?)remoteIp ?? DBNull.Value);
            cmd.Parameters.AddWithValue("$bk", allowBackup ? 1 : 0);
            await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);

            var record = new DeviceRecord(deviceId, name, platform, now, now, remoteIp, null, allowBackup, false);
            return (record, plainToken);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<AuthResult> AuthenticateDeviceAsync(
        string? authorizationHeader,
        string? remoteIp,
        CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(authorizationHeader)
            || !authorizationHeader.StartsWith("Bearer ", StringComparison.OrdinalIgnoreCase))
        {
            return new AuthResult(false, AuthFailureKind.MissingOrMalformed, null);
        }

        var bearer = authorizationHeader["Bearer ".Length..].Trim();
        var dot = bearer.IndexOf('.');
        if (dot <= 0 || dot >= bearer.Length - 1)
        {
            return new AuthResult(false, AuthFailureKind.InvalidCredentials, null);
        }

        var deviceId = bearer[..dot];
        var plainToken = bearer[(dot + 1)..];
        var incomingHash = SHA256.HashData(Encoding.UTF8.GetBytes(plainToken));

        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            DeviceRecord? device = null;
            string? storedHashHex = null;

            await using (var cmd = _connection.CreateCommand())
            {
                cmd.CommandText = """
                    SELECT device_id, name, platform, token_hash, created_at, last_seen_at, last_ip, revoked_at, allow_backup, require_approval
                    FROM devices
                    WHERE device_id = $id;
                    """;
                cmd.Parameters.AddWithValue("$id", deviceId);
                await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
                if (await reader.ReadAsync(ct).ConfigureAwait(false))
                {
                    storedHashHex = reader.IsDBNull(3) ? null : reader.GetString(3);
                    device = ReadDevice(reader);
                }
            }

            if (device is null)
            {
                return new AuthResult(false, AuthFailureKind.InvalidCredentials, null);
            }

            if (device.RevokedAt is not null || string.IsNullOrEmpty(storedHashHex))
            {
                return new AuthResult(false, AuthFailureKind.DeviceRevoked, null);
            }

            byte[] expectedHash;
            try
            {
                expectedHash = Convert.FromHexString(storedHashHex);
            }
            catch
            {
                return new AuthResult(false, AuthFailureKind.InvalidCredentials, null);
            }

            if (!CryptographicOperations.FixedTimeEquals(incomingHash, expectedHash))
            {
                return new AuthResult(false, AuthFailureKind.InvalidCredentials, null);
            }

            var now = DateTimeOffset.UtcNow;
            await using (var upd = _connection.CreateCommand())
            {
                upd.CommandText = "UPDATE devices SET last_seen_at = $now, last_ip = $ip WHERE device_id = $id;";
                upd.Parameters.AddWithValue("$now", now.ToString("O"));
                upd.Parameters.AddWithValue("$ip", (object?)remoteIp ?? DBNull.Value);
                upd.Parameters.AddWithValue("$id", deviceId);
                await upd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
            }

            return new AuthResult(true, AuthFailureKind.None, device with { LastSeenAt = now, LastIp = remoteIp });
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<IReadOnlyList<DeviceRecord>> ListDevicesAsync(CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var list = new List<DeviceRecord>();
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                SELECT device_id, name, platform, token_hash, created_at, last_seen_at, last_ip, revoked_at, allow_backup, require_approval
                FROM devices
                ORDER BY created_at DESC;
                """;
            await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            while (await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                list.Add(ReadDevice(reader));
            }

            return list;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task SetDeviceFlagsAsync(string deviceId, bool allowBackup, bool requireApproval, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "UPDATE devices SET allow_backup = $bk, require_approval = $app WHERE device_id = $id;";
            cmd.Parameters.AddWithValue("$bk", allowBackup ? 1 : 0);
            cmd.Parameters.AddWithValue("$app", requireApproval ? 1 : 0);
            cmd.Parameters.AddWithValue("$id", deviceId);
            await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<bool> RevokeDeviceAsync(string deviceId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "UPDATE devices SET revoked_at = $now, token_hash = NULL WHERE device_id = $id;";
            cmd.Parameters.AddWithValue("$now", DateTimeOffset.UtcNow.ToString("O"));
            cmd.Parameters.AddWithValue("$id", deviceId);
            return await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false) > 0;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<int> CountOpenJobsForDeviceAsync(string deviceId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                SELECT COUNT(*) FROM jobs
                WHERE device_id = $dev AND state NOT IN ($c, $ce, $can, $f, $e);
                """;
            cmd.Parameters.AddWithValue("$dev", deviceId);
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

    public async Task<string?> FindJobIdByClientJobIdAsync(string deviceId, string clientJobId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT job_id FROM jobs WHERE device_id = $dev AND client_job_id = $cid;";
            cmd.Parameters.AddWithValue("$dev", deviceId);
            cmd.Parameters.AddWithValue("$cid", clientJobId);
            return await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false) as string;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<string?> GetJobOwnerAsync(string jobId, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT device_id FROM jobs WHERE job_id = $id;";
            cmd.Parameters.AddWithValue("$id", jobId);
            return await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false) as string;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<UploadItemInfo?> GetUploadItemAsync(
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
                SELECT j.device_id, i.state, i.ext, i.proxy_bytes, i.spool_path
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

            return new UploadItemInfo(
                jobId,
                reader.GetString(0),
                reader.GetString(1),
                reader.IsDBNull(2) ? "png" : reader.GetString(2),
                reader.GetInt64(3),
                reader.IsDBNull(4) ? null : reader.GetString(4));
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task MarkItemUploadingAsync(string jobId, string itemKey, string spoolPath, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                UPDATE job_items
                SET state = $uploading, spool_path = $spool, updated_at = $now
                WHERE job_id = $jobId AND item_key = $key AND state = $declared;
                """;
            cmd.Parameters.AddWithValue("$uploading", ItemStates.Uploading);
            cmd.Parameters.AddWithValue("$spool", spoolPath);
            cmd.Parameters.AddWithValue("$now", DateTimeOffset.UtcNow.ToString("O"));
            cmd.Parameters.AddWithValue("$jobId", jobId);
            cmd.Parameters.AddWithValue("$key", itemKey);
            cmd.Parameters.AddWithValue("$declared", ItemStates.Declared);
            await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task ApproveJobAsync(string jobId, CancellationToken ct = default)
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
                    SET state = $uploading, updated_at = $now
                    WHERE job_id = $id AND state = $awaiting;
                    """;
                cmd.Parameters.AddWithValue("$uploading", JobStates.Uploading);
                cmd.Parameters.AddWithValue("$now", nowIso);
                cmd.Parameters.AddWithValue("$id", jobId);
                cmd.Parameters.AddWithValue("$awaiting", JobStates.AwaitingApproval);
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

    public async Task<IReadOnlyList<JobSummaryRow>> ListJobsAsync(int limit = 100, CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var list = new List<JobSummaryRow>();
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                SELECT j.job_id,
                       j.device_id,
                       COALESCE(d.name, j.device_id) AS device_name,
                       COALESCE(j.album_name, j.album_path, '') AS album_name,
                       j.state,
                       COUNT(i.item_key) AS total,
                       SUM(CASE WHEN i.state = 'tagged' THEN 1 ELSE 0 END) AS tagged,
                       SUM(CASE WHEN i.state IN ('failed', 'rejected') THEN 1 ELSE 0 END) AS failed,
                       SUM(CASE WHEN i.state = 'skipped' THEN 1 ELSE 0 END) AS skipped,
                       j.created_at,
                       j.updated_at,
                       j.message
                FROM jobs j
                LEFT JOIN devices d ON d.device_id = j.device_id
                LEFT JOIN job_items i ON i.job_id = j.job_id
                GROUP BY j.job_id
                ORDER BY j.created_at DESC
                LIMIT $limit;
                """;
            cmd.Parameters.AddWithValue("$limit", Math.Clamp(limit, 1, 500));
            await using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
            while (await reader.ReadAsync(ct).ConfigureAwait(false))
            {
                list.Add(new JobSummaryRow(
                    reader.GetString(0),
                    reader.GetString(1),
                    reader.GetString(2),
                    reader.GetString(3),
                    reader.GetString(4),
                    reader.GetInt32(5),
                    reader.GetInt32(6),
                    reader.GetInt32(7),
                    reader.GetInt32(8),
                    DateTimeOffset.Parse(reader.GetString(9)),
                    DateTimeOffset.Parse(reader.GetString(10)),
                    reader.IsDBNull(11) ? null : reader.GetString(11)));
            }

            return list;
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<int> ClearFinishedJobsAsync(CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = """
                DELETE FROM jobs
                WHERE state IN ($c, $ce, $can, $f, $e);
                """;
            cmd.Parameters.AddWithValue("$c", JobStates.Completed);
            cmd.Parameters.AddWithValue("$ce", JobStates.CompletedWithErrors);
            cmd.Parameters.AddWithValue("$can", JobStates.Cancelled);
            cmd.Parameters.AddWithValue("$f", JobStates.Failed);
            cmd.Parameters.AddWithValue("$e", JobStates.Expired);
            return await cmd.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _mutex.Release();
        }
    }

    public async Task<int> CountTaggedTodayAsync(CancellationToken ct = default)
    {
        await _mutex.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var localMidnightUtc = new DateTimeOffset(DateTime.Today, TimeZoneInfo.Local.GetUtcOffset(DateTime.Today)).ToUniversalTime();
            await using var cmd = _connection.CreateCommand();
            cmd.CommandText = "SELECT COUNT(*) FROM job_items WHERE state = 'tagged' AND updated_at >= $since;";
            cmd.Parameters.AddWithValue("$since", localMidnightUtc.ToString("O"));
            return Convert.ToInt32(await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false));
        }
        finally
        {
            _mutex.Release();
        }
    }

    private static DeviceRecord ReadDevice(SqliteDataReader reader) =>
        new(
            reader.GetString(0),
            reader.GetString(1),
            reader.GetString(2),
            DateTimeOffset.Parse(reader.GetString(4)),
            reader.IsDBNull(5) ? null : DateTimeOffset.Parse(reader.GetString(5)),
            reader.IsDBNull(6) ? null : reader.GetString(6),
            reader.IsDBNull(7) ? null : DateTimeOffset.Parse(reader.GetString(7)),
            reader.GetInt32(8) != 0,
            reader.GetInt32(9) != 0);

    private static string HashTokenHex(string plainToken) =>
        Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(plainToken)));

    private static string Base64UrlEncode(byte[] bytes) =>
        Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');
}
