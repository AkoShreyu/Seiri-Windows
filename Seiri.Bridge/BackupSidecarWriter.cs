using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;

namespace Seiri.Bridge;

/// <summary>
/// Writes desktop-profile &lt;stem&gt;.txt sidecars beside backed-up originals via SidecarStore.AtomicWrite.
/// The policy argument is the job's stored policy ("merge" keeps existing tags; "replace" overwrites).
/// Callers fall back to bridge.json RetagPolicy only when the job has no policy.
/// </summary>
public static class BackupSidecarWriter
{
    public static string BuildDesktopSidecar(
        IReadOnlyList<TagRecord> newTags,
        string? newRating,
        AppSettings desktopSettings,
        string? existingSidecarText,
        string retagPolicy)
    {
        ArgumentNullException.ThrowIfNull(newTags);
        ArgumentNullException.ThrowIfNull(desktopSettings);

        var useMerge = !string.Equals(retagPolicy, "replace", StringComparison.OrdinalIgnoreCase);
        if (!useMerge || string.IsNullOrWhiteSpace(existingSidecarText))
        {
            return SidecarFormat.Format(newTags, desktopSettings, newRating);
        }

        var existingRecords = SidecarFormat.ParseRecords(existingSidecarText);
        var mergedTags = new List<TagRecord>(existingRecords.Count + newTags.Count);
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        string? effectiveRating = null;

        foreach (var rec in existingRecords)
        {
            var canonical = TagDisplay.ToCanonical(rec.Name);
            if (string.IsNullOrEmpty(canonical))
            {
                continue;
            }

            var cat = string.IsNullOrWhiteSpace(rec.Category) ? "general" : rec.Category.Trim().ToLowerInvariant();
            if (cat == "rating")
            {
                effectiveRating ??= canonical;
                continue;
            }

            if (seen.Add(canonical))
            {
                mergedTags.Add(new TagRecord { Name = canonical, Category = cat });
            }
        }

        if (string.IsNullOrEmpty(effectiveRating) && !string.IsNullOrWhiteSpace(newRating))
        {
            effectiveRating = TagDisplay.ToCanonical(newRating);
        }

        foreach (var rec in newTags)
        {
            var canonical = TagDisplay.ToCanonical(rec.Name);
            if (string.IsNullOrEmpty(canonical))
            {
                continue;
            }

            var cat = string.IsNullOrWhiteSpace(rec.Category) ? "general" : rec.Category.Trim().ToLowerInvariant();
            if (cat == "rating")
            {
                effectiveRating ??= canonical;
                continue;
            }

            if (seen.Add(canonical))
            {
                mergedTags.Add(new TagRecord { Name = canonical, Category = cat });
            }
        }

        return SidecarFormat.Format(mergedTags, desktopSettings, effectiveRating);
    }

    public static void WriteSidecarNextToImage(
        string imageFullPath,
        IReadOnlyList<TagRecord> newTags,
        string? newRating,
        AppSettings desktopSettings,
        string retagPolicy)
    {
        var sidecarPath = Path.ChangeExtension(imageFullPath, ".txt");
        if (string.IsNullOrEmpty(sidecarPath))
        {
            return;
        }

        var dir = Path.GetDirectoryName(sidecarPath);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        string? existing = File.Exists(sidecarPath) ? File.ReadAllText(sidecarPath) : null;
        var body = BuildDesktopSidecar(newTags, newRating, desktopSettings, existing, retagPolicy);
        SidecarStore.AtomicWrite(sidecarPath, body);
    }
}
