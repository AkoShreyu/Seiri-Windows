using System.Text.Json;
using Seiri.Core;
using Seiri.Infrastructure;

namespace Seiri.Bridge;

public sealed class BridgeSettings
{
    public bool Enabled { get; set; }
    public bool StartWithWindows { get; set; }
    public int Port { get; set; } = 47821;
    public bool AllowTailscale { get; set; }
    public string RetagPolicy { get; set; } = "merge";
    public bool PauseOnFullscreen { get; set; } = true;
    public bool LowPriority { get; set; } = true;
    public bool KeepAwakeDuringJobs { get; set; } = true;
    public int MaxImagesPerMinute { get; set; }
    public int IdleUnloadMinutes { get; set; } = 2;
    public bool BackupEnabled { get; set; }
    public string BackupRoot { get; set; } = string.Empty;
    public int BackupMinFreeGb { get; set; } = 5;
    public bool DeleteSpoolAfterAck { get; set; } = true;
    public int ExpireJobsAfterDays { get; set; } = 7;
    public int ResultCacheDays { get; set; } = 30;
    public int SpoolCapGb { get; set; } = 4;
    public string SpoolDirectory { get; set; } = string.Empty;
    public bool InheritModelsFromApp { get; set; } = true;
    public string? ProviderOverride { get; set; }
    public string LogLevel { get; set; } = "info";
    public Dictionary<string, string> CustomModelShaCache { get; set; } = new(StringComparer.OrdinalIgnoreCase);
}

public sealed class BridgeSettingsStore(HomeResolver home)
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true,
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true
    };

    public BridgeSettings Load()
    {
        if (!File.Exists(home.BridgeSettingsPath))
        {
            return new BridgeSettings();
        }

        for (var attempt = 0; attempt < 3; attempt++)
        {
            try
            {
                var json = File.ReadAllText(home.BridgeSettingsPath);
                var settings = JsonSerializer.Deserialize<BridgeSettings>(json, JsonOptions) ?? new BridgeSettings();
                settings.CustomModelShaCache ??= new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                return settings;
            }
            catch (Exception ex) when (ex is IOException or JsonException && attempt < 2)
            {
                Thread.Sleep(40);
            }
            catch (Exception ex)
            {
                AppLog.Error("bridge.json", ex);
                return new BridgeSettings();
            }
        }

        return new BridgeSettings();
    }

    public void Save(BridgeSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        var dir = Path.GetDirectoryName(home.BridgeSettingsPath);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        var json = JsonSerializer.Serialize(settings, JsonOptions);
        SidecarStore.AtomicWrite(home.BridgeSettingsPath, json);
    }
}
