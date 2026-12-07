using System.Security.Cryptography;
using System.Text;

namespace Seiri.Bridge;

/// <summary>
/// Builds safe backup paths under &lt;BackupRoot&gt;\&lt;DeviceName&gt;\&lt;albumRelPath&gt;\&lt;fileName&gt; (§4, §6.7).
/// Prevents traversal, drive prefixes, ADS colons, control chars, reserved device names, and overlong paths.
/// </summary>
public static class BackupPathSanitizer
{
    public const int MaxFullPathLength = 248;

    private static readonly HashSet<char> InvalidFileChars =
    [
        .. Path.GetInvalidFileNameChars(),
        '<', '>', ':', '"', '/', '\\', '|', '?', '*'
    ];

    private static readonly HashSet<string> ReservedDeviceNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
    };

    public static string SanitizeSegment(string? raw, string fallback, bool allowDotsOnlySkip = true)
    {
        if (string.IsNullOrWhiteSpace(raw))
        {
            return fallback;
        }

        var trimmed = raw.Trim();
        if (allowDotsOnlySkip && trimmed is "." or "..")
        {
            return fallback;
        }

        // Strip bare Windows drive prefixes like "C:".
        if (trimmed.Length == 2 && char.IsAsciiLetter(trimmed[0]) && trimmed[1] == ':')
        {
            return fallback;
        }

        var sb = new StringBuilder(trimmed.Length);
        foreach (var ch in trimmed)
        {
            if (ch < 0x20 || ch == 0x7F || InvalidFileChars.Contains(ch))
            {
                sb.Append('_');
            }
            else
            {
                sb.Append(ch);
            }
        }

        var cleaned = sb.ToString().Trim().TrimEnd('.', ' ');
        while (cleaned.Contains("..", StringComparison.Ordinal))
        {
            cleaned = cleaned.Replace("..", ".", StringComparison.Ordinal);
        }

        cleaned = cleaned.TrimEnd('.', ' ');
        if (string.IsNullOrWhiteSpace(cleaned) || cleaned is "." or "..")
        {
            return fallback;
        }

        if (IsReservedWindowsName(cleaned))
        {
            cleaned = "_" + cleaned;
        }

        return cleaned;
    }

    public static IReadOnlyList<string> SanitizeAlbumSegments(string? albumRelPath, string? albumName = null)
    {
        var source = !string.IsNullOrWhiteSpace(albumRelPath) ? albumRelPath : albumName;
        if (string.IsNullOrWhiteSpace(source))
        {
            return ["Unsorted"];
        }

        var rawParts = source.Split(['/', '\\'], StringSplitOptions.RemoveEmptyEntries);
        var result = new List<string>(rawParts.Length);
        foreach (var part in rawParts)
        {
            var t = part.Trim();
            if (t.Length == 0 || t is "." or "..")
            {
                continue;
            }

            if (t.Length == 2 && char.IsAsciiLetter(t[0]) && t[1] == ':')
            {
                continue;
            }

            var clean = SanitizeSegment(t, string.Empty, allowDotsOnlySkip: true);
            if (!string.IsNullOrEmpty(clean))
            {
                result.Add(clean);
            }
        }

        return result.Count > 0 ? result : ["Unsorted"];
    }

    public static (string Stem, string Extension) SanitizeFileName(string? origName, string? fallbackExt, string sha256Hex)
    {
        var shortHash = string.IsNullOrEmpty(sha256Hex)
            ? "00000000"
            : sha256Hex[..Math.Min(8, sha256Hex.Length)].ToLowerInvariant();

        var leaf = string.Empty;
        if (!string.IsNullOrWhiteSpace(origName))
        {
            var parts = origName.Split(['/', '\\'], StringSplitOptions.RemoveEmptyEntries);
            for (var i = parts.Length - 1; i >= 0; i--)
            {
                var p = parts[i].Trim();
                if (p.Length > 0 && p is not "." and not ".." && !(p.Length == 2 && char.IsAsciiLetter(p[0]) && p[1] == ':'))
                {
                    leaf = p;
                    break;
                }
            }
        }

        // Remove any ADS colon suffix by replacing invalid chars before extension split.
        var cleanLeaf = SanitizeSegment(leaf, string.Empty);
        string rawStem;
        string ext;
        if (string.IsNullOrEmpty(cleanLeaf))
        {
            rawStem = $"item_{shortHash}";
            ext = NormalizeExtension(fallbackExt);
        }
        else
        {
            var rawExt = Path.GetExtension(cleanLeaf);
            ext = string.IsNullOrWhiteSpace(rawExt) ? NormalizeExtension(fallbackExt) : NormalizeExtension(rawExt);
            rawStem = Path.GetFileNameWithoutExtension(cleanLeaf).Trim().TrimEnd('.', ' ');
            if (string.IsNullOrWhiteSpace(rawStem))
            {
                rawStem = $"item_{shortHash}";
            }
            else if (IsReservedWindowsName(rawStem))
            {
                rawStem = "_" + rawStem;
            }
        }

        return (rawStem, ext);
    }

    public static (string FullPath, string RelativeUnixPath) ResolveTargetPath(
        string backupRoot,
        string deviceName,
        string? albumRelPath,
        string? albumName,
        string? origName,
        string? fallbackExt,
        string sha256Hex,
        Func<string, string?>? existingHashAtRelPath = null,
        Func<string, bool>? fileExists = null)
    {
        if (string.IsNullOrWhiteSpace(backupRoot))
        {
            throw new ArgumentException("Backup root cannot be empty.", nameof(backupRoot));
        }

        var rootFull = Path.GetFullPath(backupRoot);
        var rootWithSep = rootFull.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
            + Path.DirectorySeparatorChar;

        var safeDevice = SanitizeSegment(deviceName, "Phone");
        if (safeDevice.Length > 40)
        {
            safeDevice = safeDevice[..40].TrimEnd('.', ' ');
        }

        var albumSegments = SanitizeAlbumSegments(albumRelPath, albumName).ToList();
        var (stem, ext) = SanitizeFileName(origName, fallbackExt, sha256Hex);

        // Enforce MaxFullPathLength budget across root + device + album + file + collision suffix headroom (~12 chars).
        const int suffixHeadroom = 12;
        var baseLength = rootWithSep.Length + safeDevice.Length + 1;
        var maxAlbumAndFileBudget = MaxFullPathLength - baseLength - suffixHeadroom;
        if (maxAlbumAndFileBudget < 24)
        {
            throw new InvalidOperationException("Backup root path is too long to safely store files.");
        }

        var joinedAlbum = string.Join(Path.DirectorySeparatorChar, albumSegments);
        var maxAlbumChars = Math.Max(12, maxAlbumAndFileBudget - Math.Min(stem.Length + ext.Length, 48));
        if (joinedAlbum.Length > maxAlbumChars)
        {
            var albumHash = Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(joinedAlbum)))[..8];
            var lastSeg = albumSegments[^1];
            var room = Math.Max(4, maxAlbumChars - 9);
            if (lastSeg.Length > room)
            {
                lastSeg = lastSeg[..room].TrimEnd('.', ' ');
            }

            albumSegments = [$"{lastSeg}_{albumHash}"];
            joinedAlbum = albumSegments[0];
        }

        var dirFull = Path.Combine(rootFull, safeDevice, joinedAlbum);
        var maxStemLen = Math.Max(8, MaxFullPathLength - dirFull.Length - 1 - ext.Length - suffixHeadroom);
        if (stem.Length > maxStemLen)
        {
            var shortHash = sha256Hex[..Math.Min(6, sha256Hex.Length)].ToLowerInvariant();
            var keep = Math.Max(1, maxStemLen - shortHash.Length - 1);
            stem = $"{stem[..keep].TrimEnd('.', ' ')}_{shortHash}";
        }

        fileExists ??= File.Exists;
        string CandidateFile(string candidateStem)
        {
            var relParts = new List<string>(2 + albumSegments.Count) { safeDevice };
            relParts.AddRange(albumSegments);
            relParts.Add(candidateStem + ext);
            return string.Join('/', relParts);
        }

        // First candidate: base name; on collision (existing different hash or untracked file on disk), append (2), (3)...
        for (var n = 1; n <= 100; n++)
        {
            var candidateStem = n == 1 ? stem : $"{stem} ({n})";
            var relUnix = CandidateFile(candidateStem);
            var full = Path.GetFullPath(Path.Combine(rootFull, relUnix.Replace('/', Path.DirectorySeparatorChar)));
            AssertContained(full, rootWithSep);

            var trackedHash = existingHashAtRelPath?.Invoke(relUnix);
            if (!string.IsNullOrEmpty(trackedHash))
            {
                if (string.Equals(trackedHash, sha256Hex, StringComparison.OrdinalIgnoreCase))
                {
                    return (full, relUnix);
                }

                continue;
            }

            if (fileExists(full))
            {
                continue;
            }

            return (full, relUnix);
        }

        var hashFallbackStem = $"{stem}~{sha256Hex[..Math.Min(8, sha256Hex.Length)].ToLowerInvariant()}";
        var finalRel = CandidateFile(hashFallbackStem);
        var finalFull = Path.GetFullPath(Path.Combine(rootFull, finalRel.Replace('/', Path.DirectorySeparatorChar)));
        AssertContained(finalFull, rootWithSep);
        return (finalFull, finalRel);
    }

    public static void AssertContained(string fullPath, string rootWithSeparator)
    {
        if (!fullPath.StartsWith(rootWithSeparator, StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidOperationException($"Backup path '{fullPath}' escapes backup root.");
        }
    }

    private static bool IsReservedWindowsName(string segment)
    {
        if (ReservedDeviceNames.Contains(segment))
        {
            return true;
        }

        var dotIdx = segment.IndexOf('.');
        if (dotIdx > 0 && ReservedDeviceNames.Contains(segment[..dotIdx]))
        {
            return true;
        }

        return false;
    }

    private static string NormalizeExtension(string? ext)
    {
        if (string.IsNullOrWhiteSpace(ext))
        {
            return ".jpg";
        }

        var cleaned = new string(ext.Trim().Where(ch => char.IsAsciiLetterOrDigit(ch) || ch == '.').ToArray());
        if (string.IsNullOrEmpty(cleaned))
        {
            return ".jpg";
        }

        if (!cleaned.StartsWith('.'))
        {
            cleaned = "." + cleaned;
        }

        return cleaned.Length <= 10 ? cleaned.ToLowerInvariant() : cleaned[..10].ToLowerInvariant();
    }
}
