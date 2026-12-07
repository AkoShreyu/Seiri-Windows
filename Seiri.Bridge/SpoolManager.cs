using System.Text.RegularExpressions;

namespace Seiri.Bridge;

/// <summary>
/// Manages safe server-controlled spool paths and cleanup under &lt;spoolRoot&gt;/&lt;jobId&gt;/&lt;itemKey&gt;.png.
/// Client file names are never used to construct server filesystem paths.
/// </summary>
public sealed partial class SpoolManager
{
    public SpoolManager(string spoolRoot)
    {
        if (string.IsNullOrWhiteSpace(spoolRoot))
        {
            throw new ArgumentException("Spool root cannot be empty.", nameof(spoolRoot));
        }

        SpoolRoot = Path.GetFullPath(spoolRoot);
        Directory.CreateDirectory(SpoolRoot);
    }

    public string SpoolRoot { get; }

    public static bool IsValidJobId(string? jobId) =>
        !string.IsNullOrWhiteSpace(jobId) && Guid.TryParse(jobId, out _);

    public static bool IsValidItemKey(string? itemKey) =>
        !string.IsNullOrEmpty(itemKey) && ItemKeyRegex().IsMatch(itemKey);

    public string GetJobDirectory(string jobId)
    {
        if (!Guid.TryParse(jobId, out var parsed))
        {
            throw new ArgumentException($"Invalid jobId '{jobId}'.", nameof(jobId));
        }

        var normalizedId = parsed.ToString("D");
        return EnsureContained(Path.Combine(SpoolRoot, normalizedId));
    }

    public string GetProxyPath(string jobId, string itemKey, string extension = ".png")
    {
        if (!IsValidItemKey(itemKey))
        {
            throw new ArgumentException($"Invalid itemKey '{itemKey}'.", nameof(itemKey));
        }

        var safeExt = NormalizeImageExtension(extension);
        var jobDir = GetJobDirectory(jobId);
        return EnsureContained(Path.Combine(jobDir, $"{itemKey}{safeExt}"));
    }

    public string GetOriginalPartPath(string jobId, string itemKey)
    {
        if (!IsValidItemKey(itemKey))
        {
            throw new ArgumentException($"Invalid itemKey '{itemKey}'.", nameof(itemKey));
        }

        var jobDir = GetJobDirectory(jobId);
        return EnsureContained(Path.Combine(jobDir, $"{itemKey}.orig.part"));
    }

    public string GetPartPath(string finalPath) => EnsureContained(finalPath + ".part");

    public void DeleteSpoolFile(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return;
        }

        try
        {
            var full = Path.GetFullPath(path);
            if (!IsInsideSpool(full))
            {
                return;
            }

            if (File.Exists(full))
            {
                File.Delete(full);
            }

            var part = full + ".part";
            if (File.Exists(part))
            {
                File.Delete(part);
            }

            var parent = Path.GetDirectoryName(full);
            if (!string.IsNullOrEmpty(parent)
                && !string.Equals(parent.TrimEnd('\\', '/'), SpoolRoot.TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase)
                && Directory.Exists(parent)
                && !Directory.EnumerateFileSystemEntries(parent).Any())
            {
                Directory.Delete(parent);
            }
        }
        catch
        {
        }
    }

    public void DeleteJobFolder(string jobId)
    {
        try
        {
            var dir = GetJobDirectory(jobId);
            if (Directory.Exists(dir))
            {
                Directory.Delete(dir, recursive: true);
            }
        }
        catch
        {
        }
    }

    public void SweepOrphans(IReadOnlySet<string> activeJobIds, TimeSpan stalePartAge)
    {
        if (!Directory.Exists(SpoolRoot))
        {
            return;
        }

        var cutoff = DateTime.UtcNow - stalePartAge;
        foreach (var dir in Directory.EnumerateDirectories(SpoolRoot))
        {
            var name = Path.GetFileName(dir);
            if (!activeJobIds.Contains(name))
            {
                try
                {
                    Directory.Delete(dir, recursive: true);
                }
                catch
                {
                }

                continue;
            }

            foreach (var part in Directory.EnumerateFiles(dir, "*.part"))
            {
                try
                {
                    if (File.GetLastWriteTimeUtc(part) < cutoff)
                    {
                        File.Delete(part);
                    }
                }
                catch
                {
                }
            }
        }
    }

    public long GetTotalSpoolBytes()
    {
        if (!Directory.Exists(SpoolRoot))
        {
            return 0;
        }

        var total = 0L;
        foreach (var file in Directory.EnumerateFiles(SpoolRoot, "*", SearchOption.AllDirectories))
        {
            try
            {
                total += new FileInfo(file).Length;
            }
            catch
            {
            }
        }

        return total;
    }

    public bool HasEnoughDiskSpace(long incomingBytes, long minFreeReserveBytes = 2L * 1024 * 1024 * 1024)
    {
        try
        {
            var root = Path.GetPathRoot(SpoolRoot);
            if (string.IsNullOrEmpty(root))
            {
                return true;
            }

            var drive = new DriveInfo(root);
            return drive.AvailableFreeSpace >= incomingBytes + minFreeReserveBytes;
        }
        catch
        {
            return true;
        }
    }

    private string EnsureContained(string candidate)
    {
        var full = Path.GetFullPath(candidate);
        if (!IsInsideSpool(full))
        {
            throw new InvalidOperationException($"Path '{candidate}' escapes spool root.");
        }

        return full;
    }

    private bool IsInsideSpool(string fullPath)
    {
        var rootWithSep = SpoolRoot.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
            + Path.DirectorySeparatorChar;
        return fullPath.StartsWith(rootWithSep, StringComparison.OrdinalIgnoreCase);
    }

    private static string NormalizeImageExtension(string extension)
    {
        if (string.IsNullOrWhiteSpace(extension))
        {
            return ".png";
        }

        var ext = extension.StartsWith('.') ? extension.ToLowerInvariant() : "." + extension.ToLowerInvariant();
        return ext is ".png" or ".jpg" or ".jpeg" or ".webp" or ".gif" or ".bmp" or ".tif" or ".tiff" or ".avif" or ".heic" or ".heif" or ".jxl"
            ? ext
            : ".png";
    }

    [GeneratedRegex("^[0-9a-f]{64}$", RegexOptions.CultureInvariant)]
    private static partial Regex ItemKeyRegex();
}
