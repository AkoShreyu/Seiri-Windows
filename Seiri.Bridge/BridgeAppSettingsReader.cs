using System.Text.Json;
using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Bridge;

/// <summary>
/// Strictly read-only loader for the desktop app's settings.json with retry on partial/locked reads.
/// Never writes settings.json.
/// </summary>
public sealed class BridgeAppSettingsReader(HomeResolver home)
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true
    };

    public AppSettings Read()
    {
        if (!File.Exists(home.SettingsPath))
        {
            return new AppSettings();
        }

        Exception? last = null;
        for (var attempt = 0; attempt < 3; attempt++)
        {
            try
            {
                using var stream = new FileStream(
                    home.SettingsPath,
                    FileMode.Open,
                    FileAccess.Read,
                    FileShare.ReadWrite | FileShare.Delete);
                using var reader = new StreamReader(stream);
                var json = reader.ReadToEnd();
                if (string.IsNullOrWhiteSpace(json))
                {
                    throw new JsonException("settings.json was empty.");
                }

                var settings = JsonSerializer.Deserialize<AppSettings>(json, JsonOptions) ?? new AppSettings();
                settings.EnabledModelIds ??= [];
                settings.CustomModels ??= [];
                settings.ModelPresets ??= new Dictionary<string, ThresholdPreset>(StringComparer.OrdinalIgnoreCase);
                return settings;
            }
            catch (Exception ex) when (ex is IOException or JsonException)
            {
                last = ex;
                if (attempt < 2)
                {
                    Thread.Sleep(50);
                }
            }
            catch (Exception ex)
            {
                AppLog.Error("read settings.json", ex);
                return new AppSettings();
            }
        }

        if (last is not null)
        {
            AppLog.Error("read settings.json after retries", last);
        }

        return new AppSettings();
    }
}
