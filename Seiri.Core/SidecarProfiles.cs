using Seiri.Core.Models;

namespace Seiri.Core;

/// <summary>
/// Formats sidecar text for target profiles ("desktop" or "android") using <see cref="SidecarFormat.Format"/>.
/// </summary>
public static class SidecarProfiles
{
    public const string Desktop = "desktop";
    public const string Android = "android";

    public static string Format(
        IReadOnlyList<ScoredTag> tags,
        AppSettings settings,
        string? rating = null,
        string profile = Desktop)
    {
        ArgumentNullException.ThrowIfNull(tags);
        var records = tags
            .Select(t => new TagRecord
            {
                Name = t.Name,
                Category = string.IsNullOrWhiteSpace(t.Category) ? "general" : t.Category
            })
            .ToList();
        return Format(records, settings, rating, profile);
    }

    public static string Format(
        IReadOnlyList<TagRecord> tags,
        AppSettings settings,
        string? rating = null,
        string profile = Desktop)
    {
        ArgumentNullException.ThrowIfNull(tags);
        ArgumentNullException.ThrowIfNull(settings);

        if (string.Equals(profile, Desktop, StringComparison.OrdinalIgnoreCase))
        {
            return SidecarFormat.Format(tags, settings, rating);
        }

        if (!string.Equals(profile, Android, StringComparison.OrdinalIgnoreCase))
        {
            throw new ArgumentException($"Unknown sidecar profile '{profile}'.", nameof(profile));
        }

        // Android's SidecarParser does not recognize copyright/artist/meta prefixes, so fold them into general.
        var folded = tags
            .Select(t =>
            {
                var category = string.IsNullOrWhiteSpace(t.Category)
                    ? "general"
                    : t.Category.Trim().ToLowerInvariant();
                if (category is not ("rating" or "character"))
                {
                    category = "general";
                }

                return new TagRecord { Name = t.Name, Category = category };
            })
            .ToList();

        var androidSettings = new AppSettings
        {
            SidecarFormat = "comma-space",
            WriteUnderscores = false
        };

        var formatted = SidecarFormat.Format(folded, androidSettings, rating);
        if (formatted.Length == 0)
        {
            return string.Empty;
        }

        var lf = formatted.Replace("\r\n", "\n").Replace('\r', '\n');
        return lf.EndsWith('\n') ? lf : lf + "\n";
    }

    public static int CountTags(string sidecarText) =>
        SidecarFormat.ParseRecords(sidecarText)
            .Count(r => !string.Equals(r.Category, "rating", StringComparison.OrdinalIgnoreCase));
}
