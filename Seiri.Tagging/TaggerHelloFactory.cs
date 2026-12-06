using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Tagging;

/// <summary>
/// Builds a <see cref="TaggerHello"/> payload from application settings and enabled models.
/// </summary>
public static class TaggerHelloFactory
{
    public static TaggerHello Create(
        IAppHome home,
        AppSettings settings,
        IReadOnlyList<ModelCatalogEntry> models,
        string? providerOverride = null)
    {
        ArgumentNullException.ThrowIfNull(home);
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(models);

        var provider = string.IsNullOrWhiteSpace(providerOverride)
            ? settings.ExecutionProvider
            : providerOverride;

        return new TaggerHello
        {
            AppHome = home.Root,
            Provider = provider,
            MaxTags = Math.Clamp(settings.MaxTags, 1, 128),
            Models =
            [
                .. models.Select(entry =>
                {
                    var preset = settings.ModelPresets.TryGetValue(entry.Id, out var p)
                        ? p
                        : ThresholdPreset.Balanced;
                    var (general, character) = entry.Thresholds(preset);
                    return new TaggerHelloModel
                    {
                        Id = entry.Id,
                        Preprocess = entry.Preprocess,
                        General = general,
                        Character = character
                    };
                })
            ]
        };
    }
}
