using System.Globalization;
using System.Security.Cryptography;
using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;

namespace Seiri.Bridge;

public sealed record ResolvedModelInfo(
    ModelCatalogEntry Entry,
    string Sha256,
    float GeneralThreshold,
    float CharacterThreshold);

public sealed record ResolvedTaggerConfig(
    AppSettings AppSettings,
    IReadOnlyList<ResolvedModelInfo> Models,
    string ModelSig,
    string EffectiveProvider,
    int MaxTags);

public static class ModelSignature
{
    public static ResolvedTaggerConfig Resolve(
        HomeResolver home,
        AppSettings appSettings,
        BridgeSettings bridgeSettings,
        BridgeSettingsStore? bridgeSettingsStore = null,
        IReadOnlyList<ModelCatalogEntry>? catalogOverride = null)
    {
        ArgumentNullException.ThrowIfNull(home);
        ArgumentNullException.ThrowIfNull(appSettings);
        ArgumentNullException.ThrowIfNull(bridgeSettings);

        var catalog = catalogOverride ?? ModelCatalog.Load(home.ResolveCatalogPath());
        var enabledIds = new HashSet<string>(
            appSettings.EnabledModelIds ?? [],
            StringComparer.OrdinalIgnoreCase);

        var allModels = catalog.Concat(appSettings.CustomModels ?? []).ToList();
        var active = new List<ResolvedModelInfo>();
        var cacheUpdated = false;

        foreach (var entry in allModels)
        {
            if (entry.Preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }

            if (!enabledIds.Contains(entry.Id))
            {
                continue;
            }

            if (!ModelDownloader.IsInstalled(home, entry))
            {
                continue;
            }

            var preset = appSettings.ModelPresets.TryGetValue(entry.Id, out var p)
                ? p
                : ThresholdPreset.Balanced;
            var (general, character) = entry.Thresholds(preset);
            var sha = ResolveModelSha256(home, entry, bridgeSettings, ref cacheUpdated);
            active.Add(new ResolvedModelInfo(entry, sha, general, character));
        }

        if (cacheUpdated && bridgeSettingsStore is not null)
        {
            bridgeSettingsStore.Save(bridgeSettings);
        }

        var maxTags = Math.Clamp(appSettings.MaxTags, 1, 128);
        var provider = string.IsNullOrWhiteSpace(bridgeSettings.ProviderOverride)
            ? appSettings.ExecutionProvider
            : bridgeSettings.ProviderOverride!;
        var mergeStrategy = string.IsNullOrWhiteSpace(appSettings.MergeStrategy)
            ? "UnionMax"
            : appSettings.MergeStrategy;

        var sig = Compute(active, maxTags, mergeStrategy);
        return new ResolvedTaggerConfig(appSettings, active, sig, provider, maxTags);
    }

    public static string Compute(
        IReadOnlyList<ResolvedModelInfo> models,
        int maxTags,
        string mergeStrategy = "UnionMax")
    {
        if (models.Count == 0)
        {
            return "none";
        }

        var parts = models.Select(m =>
        {
            var shortHash = m.Sha256.Length >= 8 ? m.Sha256[..8] : m.Sha256;
            return string.Create(
                CultureInfo.InvariantCulture,
                $"{m.Entry.Id}@{shortHash.ToLowerInvariant()}:g{m.GeneralThreshold:0.####}:c{m.CharacterThreshold:0.####}");
        });

        var clampedMax = Math.Clamp(maxTags, 1, 128);
        return $"{string.Join('+', parts)}:max{clampedMax}:{mergeStrategy}";
    }

    private static string ResolveModelSha256(
        IAppHome home,
        ModelCatalogEntry entry,
        BridgeSettings bridgeSettings,
        ref bool cacheUpdated)
    {
        var primaryFile = entry.Files.FirstOrDefault(f => f.Name.EndsWith(".onnx", StringComparison.OrdinalIgnoreCase))
            ?? entry.Files.FirstOrDefault();
        if (primaryFile is null)
        {
            return "unknown0";
        }

        if (!string.IsNullOrWhiteSpace(primaryFile.Sha256))
        {
            return primaryFile.Sha256.ToLowerInvariant();
        }

        var filePath = Path.Combine(ModelDownloader.ModelDirectory(home, entry.Id), primaryFile.Name);
        if (!File.Exists(filePath))
        {
            return "missing0";
        }

        var info = new FileInfo(filePath);
        var cacheKey = $"{entry.Id}:{info.Length}:{info.LastWriteTimeUtc.Ticks}";
        if (bridgeSettings.CustomModelShaCache.TryGetValue(cacheKey, out var cached)
            && !string.IsNullOrWhiteSpace(cached))
        {
            return cached.ToLowerInvariant();
        }

        using var stream = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read, 256 * 1024);
        var hash = SHA256.HashData(stream);
        var hex = Convert.ToHexStringLower(hash);
        bridgeSettings.CustomModelShaCache[cacheKey] = hex;
        cacheUpdated = true;
        return hex;
    }
}
