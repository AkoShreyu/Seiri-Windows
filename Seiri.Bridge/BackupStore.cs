using System.Security.Cryptography;
using Seiri.Core;

namespace Seiri.Bridge;

public sealed record BackupCommitOutcome(
    bool Succeeded,
    int HttpStatus,
    string? ErrorCode,
    string? ErrorMessage,
    long Offset,
    bool Complete,
    string? State,
    bool Deduplicated,
    string? RelPath)
{
    public static BackupCommitOutcome Error(int status, string code, string message, long offset = 0) =>
        new(false, status, code, message, offset, false, null, false, null);

    public static BackupCommitOutcome Stored(long offset, bool deduplicated, string relPath) =>
        new(true, 200, null, null, offset, true, "stored", deduplicated, relPath);
}

/// <summary>
/// Optional PC-side backup of phone originals (§6.7): gates, disk quota, hash dedupe,
/// atomic placement under &lt;BackupRoot&gt;\&lt;DeviceName&gt;\&lt;albumRelPath&gt;\&lt;fileName&gt;, and desktop .txt sidecars.
/// </summary>
public sealed class BackupStore
{
    private readonly BridgeSettingsStore _settingsStore;
    private readonly BridgeAppSettingsReader _appSettingsReader;
    private readonly JobStore _store;
    private readonly SpoolManager _spool;
    private readonly Func<string, long> _getAvailableFreeBytes;

    public BackupStore(
        BridgeSettingsStore settingsStore,
        BridgeAppSettingsReader appSettingsReader,
        JobStore store,
        SpoolManager spool,
        Func<string, long>? getAvailableFreeBytes = null)
    {
        _settingsStore = settingsStore;
        _appSettingsReader = appSettingsReader;
        _store = store;
        _spool = spool;
        _getAvailableFreeBytes = getAvailableFreeBytes ?? QueryDriveAvailableFreeBytes;
    }

    public event Action<string>? LowDiskWarning;

    public (bool Allowed, int HttpStatus, string ErrorCode, string ErrorMessage, string BackupRoot, int MinFreeGb) EvaluateGate(
        DeviceRecord device)
    {
        var settings = _settingsStore.Load();
        if (!settings.BackupEnabled)
        {
            return (false, 403, "backup_unavailable", "Originals backup is disabled on this PC.", string.Empty, settings.BackupMinFreeGb);
        }

        if (!device.AllowBackup)
        {
            return (false, 403, "backup_unavailable", "Originals backup is disabled for this device.", string.Empty, settings.BackupMinFreeGb);
        }

        if (string.IsNullOrWhiteSpace(settings.BackupRoot))
        {
            return (false, 403, "backup_unavailable", "Backup root folder is not configured on this PC.", string.Empty, settings.BackupMinFreeGb);
        }

        return (true, 200, string.Empty, string.Empty, Path.GetFullPath(settings.BackupRoot), Math.Max(1, settings.BackupMinFreeGb));
    }

    public bool HasEnoughDiskSpace(string backupRoot, long incomingBytes, int minFreeGb)
    {
        var reserveBytes = (long)Math.Max(1, minFreeGb) * 1024L * 1024L * 1024L;
        var free = _getAvailableFreeBytes(backupRoot);
        if (free < incomingBytes + reserveBytes)
        {
            var freeGb = free / (1024.0 * 1024.0 * 1024.0);
            var msg = $"Backup paused: {freeGb:F1} GB free on backup drive (minimum {Math.Max(1, minFreeGb)} GB required).";
            AppLog.Write(msg);
            LowDiskWarning?.Invoke(msg);
            return false;
        }

        return true;
    }

    public async Task<BackupCommitOutcome?> TryDeduplicateByHeaderAsync(
        BackupUploadItemInfo item,
        DeviceRecord device,
        string backupRoot,
        string? headerSha256,
        CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(headerSha256))
        {
            return null;
        }

        var normalizedSha = headerSha256.Trim().ToLowerInvariant();
        if (!SpoolManager.IsValidItemKey(normalizedSha))
        {
            return null;
        }

        var existingEntries = await _store.FindBackupsByHashAsync(normalizedSha, ct).ConfigureAwait(false);
        var physicalEntry = FindFirstExistingOnDisk(backupRoot, existingEntries, device.DeviceId);
        if (physicalEntry is null)
        {
            return null;
        }

        var (_, aliasRelUnix) = await ResolveTargetPathAsync(
            backupRoot,
            device.Name,
            item.AlbumPath,
            item.AlbumName,
            item.OrigName,
            item.Ext,
            normalizedSha,
            ct).ConfigureAwait(false);

        await _store.RecordBackupStoredAsync(
            item.JobId,
            item.ItemKey,
            normalizedSha,
            aliasRelUnix,
            item.OrigBytes,
            device.DeviceId,
            ct).ConfigureAwait(false);

        var physicalFullPath = ToFullPath(backupRoot, physicalEntry.RelPath);
        await WriteSidecarIfTagsExistAsync(item.JobId, item.ItemKey, item.ModelSig, physicalFullPath, ct).ConfigureAwait(false);

        var partPath = _spool.GetOriginalPartPath(item.JobId, item.ItemKey);
        TryDeleteFile(partPath);
        AppLog.Write($"Backup dedupe hit for item={item.ItemKey[..8]} sha={normalizedSha[..8]} alias={aliasRelUnix}");
        return BackupCommitOutcome.Stored(item.OrigBytes, deduplicated: true, physicalEntry.RelPath);
    }

    public async Task<BackupCommitOutcome> CommitUploadedOriginalAsync(
        BackupUploadItemInfo item,
        DeviceRecord device,
        string backupRoot,
        int minFreeGb,
        string partPath,
        string? declaredHeaderSha,
        CancellationToken ct = default)
    {
        string actualSha;
        await using (var readFs = new FileStream(partPath, FileMode.Open, FileAccess.Read, FileShare.Read, 65536, useAsync: true))
        {
            var hash = await SHA256.HashDataAsync(readFs, ct).ConfigureAwait(false);
            actualSha = Convert.ToHexStringLower(hash);
        }

        var headerSha = (declaredHeaderSha ?? string.Empty).Trim().ToLowerInvariant();
        if (!string.IsNullOrEmpty(headerSha) && !string.Equals(actualSha, headerSha, StringComparison.Ordinal))
        {
            TryDeleteFile(partPath);
            return BackupCommitOutcome.Error(400, "hash_mismatch", "Uploaded original SHA-256 did not match X-Content-SHA256.");
        }

        if (!ImageSniffer.TryValidateOriginal(partPath, out var sniffedExt, out var sniffError) || string.IsNullOrEmpty(sniffedExt))
        {
            TryDeleteFile(partPath);
            return BackupCommitOutcome.Error(400, "unsupported_type", sniffError);
        }

        // Dedupe before writing to BackupRoot.
        var existingEntries = await _store.FindBackupsByHashAsync(actualSha, ct).ConfigureAwait(false);
        var physicalEntry = FindFirstExistingOnDisk(backupRoot, existingEntries, device.DeviceId);
        if (physicalEntry is not null)
        {
            var (_, aliasRelUnix) = await ResolveTargetPathAsync(
                backupRoot,
                device.Name,
                item.AlbumPath,
                item.AlbumName,
                item.OrigName,
                sniffedExt,
                actualSha,
                ct).ConfigureAwait(false);

            await _store.RecordBackupStoredAsync(
                item.JobId,
                item.ItemKey,
                actualSha,
                aliasRelUnix,
                item.OrigBytes,
                device.DeviceId,
                ct).ConfigureAwait(false);

            var existingFullPath = ToFullPath(backupRoot, physicalEntry.RelPath);
            await WriteSidecarIfTagsExistAsync(item.JobId, item.ItemKey, item.ModelSig, existingFullPath, ct).ConfigureAwait(false);
            TryDeleteFile(partPath);
            return BackupCommitOutcome.Stored(item.OrigBytes, deduplicated: true, physicalEntry.RelPath);
        }

        if (!HasEnoughDiskSpace(backupRoot, item.OrigBytes, minFreeGb))
        {
            return BackupCommitOutcome.Error(507, "disk_full", "Insufficient free disk space on backup drive.");
        }

        var (destFullPath, relUnixPath) = await ResolveTargetPathAsync(
            backupRoot,
            device.Name,
            item.AlbumPath,
            item.AlbumName,
            item.OrigName,
            sniffedExt,
            actualSha,
            ct).ConfigureAwait(false);

        var destDir = Path.GetDirectoryName(destFullPath)!;
        Directory.CreateDirectory(destDir);

        var tempDest = Path.Combine(destDir, $".~seiri-{Guid.NewGuid():N}.tmp");
        try
        {
            await using (var src = new FileStream(partPath, FileMode.Open, FileAccess.Read, FileShare.Read, 65536, useAsync: true))
            await using (var dst = new FileStream(tempDest, FileMode.CreateNew, FileAccess.Write, FileShare.None, 65536, useAsync: true))
            {
                await src.CopyToAsync(dst, ct).ConfigureAwait(false);
                await dst.FlushAsync(ct).ConfigureAwait(false);
                dst.Flush(flushToDisk: true);
            }

            File.Move(tempDest, destFullPath, overwrite: false);
        }
        catch
        {
            TryDeleteFile(tempDest);
            throw;
        }

        TryDeleteFile(partPath);

        await _store.RecordBackupStoredAsync(
            item.JobId,
            item.ItemKey,
            actualSha,
            relUnixPath,
            item.OrigBytes,
            device.DeviceId,
            ct).ConfigureAwait(false);

        await WriteSidecarIfTagsExistAsync(item.JobId, item.ItemKey, item.ModelSig, destFullPath, ct).ConfigureAwait(false);
        AppLog.Write($"Backed up original sha={actualSha[..8]} -> {relUnixPath}");
        return BackupCommitOutcome.Stored(item.OrigBytes, deduplicated: false, relUnixPath);
    }

    public async Task SyncSidecarAfterTaggingAsync(
        string jobId,
        string deviceId,
        string itemKey,
        CancellationToken ct = default)
    {
        var settings = _settingsStore.Load();
        if (!settings.BackupEnabled || string.IsNullOrWhiteSpace(settings.BackupRoot))
        {
            return;
        }

        var item = await _store.GetBackupUploadItemAsync(jobId, deviceId, itemKey, ct).ConfigureAwait(false);
        if (item is null || item.BackupState != "stored" || string.IsNullOrWhiteSpace(item.OrigSha256))
        {
            return;
        }

        var backupRoot = Path.GetFullPath(settings.BackupRoot);
        var byHash = await _store.FindBackupsByHashAsync(item.OrigSha256, ct).ConfigureAwait(false);
        var physical = FindFirstExistingOnDisk(backupRoot, byHash, deviceId);
        if (physical is null)
        {
            return;
        }

        await WriteSidecarIfTagsExistAsync(jobId, itemKey, item.ModelSig, ToFullPath(backupRoot, physical.RelPath), ct)
            .ConfigureAwait(false);
    }

    private async Task WriteSidecarIfTagsExistAsync(
        string jobId,
        string itemKey,
        string? modelSig,
        string imageFullPath,
        CancellationToken ct)
    {
        var cached = await _store.GetCachedTagsForItemAsync(itemKey, modelSig, ct).ConfigureAwait(false);
        if (cached is null)
        {
            return;
        }

        var bridgeSettings = _settingsStore.Load();
        var storedPolicy = await _store.GetJobPolicyAsync(jobId, ct).ConfigureAwait(false);
        var policy = string.IsNullOrWhiteSpace(storedPolicy)
            ? bridgeSettings.RetagPolicy
            : storedPolicy.Trim();
        var desktopSettings = _appSettingsReader.Read();
        var records = cached.Tags
            .Select(t => new Seiri.Core.Models.TagRecord
            {
                Name = t.Name,
                Category = string.IsNullOrWhiteSpace(t.Category) ? "general" : t.Category
            })
            .ToList();
        BackupSidecarWriter.WriteSidecarNextToImage(
            imageFullPath,
            records,
            cached.Rating,
            desktopSettings,
            policy);
    }

    private async Task<(string FullPath, string RelUnixPath)> ResolveTargetPathAsync(
        string backupRoot,
        string deviceName,
        string? albumPath,
        string? albumName,
        string? origName,
        string ext,
        string sha256Hex,
        CancellationToken ct)
    {
        // Pre-query likely base relative path and collisions cleanly without blocking on sync-over-async inside sanitizer.
        var knownMap = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var probe = BackupPathSanitizer.ResolveTargetPath(
            backupRoot,
            deviceName,
            albumPath,
            albumName,
            origName,
            ext,
            sha256Hex,
            existingHashAtRelPath: null,
            fileExists: _ => false);

        var hashAtBase = await _store.FindHashAtRelPathAsync(probe.RelativeUnixPath, ct).ConfigureAwait(false);
        if (!string.IsNullOrEmpty(hashAtBase))
        {
            knownMap[probe.RelativeUnixPath] = hashAtBase;
        }

        // If collision exists on the base path, pre-load up to first free numbered slot asynchronously.
        if (knownMap.Count > 0 || File.Exists(probe.FullPath))
        {
            var dirRel = Path.GetDirectoryName(probe.RelativeUnixPath)?.Replace('\\', '/') ?? string.Empty;
            var baseNameNoExt = Path.GetFileNameWithoutExtension(probe.RelativeUnixPath);
            var extWithDot = Path.GetExtension(probe.RelativeUnixPath);
            for (var n = 2; n <= 16; n++)
            {
                var altRel = string.IsNullOrEmpty(dirRel)
                    ? $"{baseNameNoExt} ({n}){extWithDot}"
                    : $"{dirRel}/{baseNameNoExt} ({n}){extWithDot}";
                var altHash = await _store.FindHashAtRelPathAsync(altRel, ct).ConfigureAwait(false);
                if (!string.IsNullOrEmpty(altHash))
                {
                    knownMap[altRel] = altHash;
                }
                else if (!File.Exists(ToFullPath(backupRoot, altRel)))
                {
                    break;
                }
            }
        }

        return BackupPathSanitizer.ResolveTargetPath(
            backupRoot,
            deviceName,
            albumPath,
            albumName,
            origName,
            ext,
            sha256Hex,
            existingHashAtRelPath: rel => knownMap.TryGetValue(rel, out var h) ? h : null,
            fileExists: File.Exists);
    }

    private static BackupIndexEntry? FindFirstExistingOnDisk(
        string backupRoot,
        IReadOnlyList<BackupIndexEntry> entries,
        string deviceId)
    {
        foreach (var entry in entries)
        {
            if (!string.Equals(entry.DeviceId, deviceId, StringComparison.Ordinal))
            {
                continue;
            }

            try
            {
                var full = ToFullPath(backupRoot, entry.RelPath);
                if (File.Exists(full))
                {
                    return entry;
                }
            }
            catch
            {
            }
        }

        return null;
    }

    private static string ToFullPath(string backupRoot, string relUnixPath)
    {
        var rootFull = Path.GetFullPath(backupRoot);
        var rootWithSep = rootFull.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
            + Path.DirectorySeparatorChar;
        var candidate = Path.GetFullPath(Path.Combine(rootFull, relUnixPath.Replace('/', Path.DirectorySeparatorChar)));
        BackupPathSanitizer.AssertContained(candidate, rootWithSep);
        return candidate;
    }

    private static long QueryDriveAvailableFreeBytes(string path)
    {
        try
        {
            var root = Path.GetPathRoot(Path.GetFullPath(path));
            if (string.IsNullOrEmpty(root))
            {
                return long.MaxValue;
            }

            return new DriveInfo(root).AvailableFreeSpace;
        }
        catch
        {
            return long.MaxValue;
        }
    }

    private static void TryDeleteFile(string path)
    {
        try
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
        catch
        {
        }
    }
}
