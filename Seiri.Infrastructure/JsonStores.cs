using System.Text.Json;
using Seiri.Core;
using Seiri.Core.Contracts;
using Seiri.Core.Models;

namespace Seiri.Infrastructure;

internal static class JsonUtil
{
    public static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase
    };
}

public sealed class JsonLibraryRegistry(IAppHome appHome) : ILibraryRegistry
{
    public IReadOnlyList<string> GetRoots()
    {
        try
        {
            if (!File.Exists(appHome.LibrariesPath))
            {
                return [];
            }

            var json = File.ReadAllText(appHome.LibrariesPath);
            var file = JsonSerializer.Deserialize<LibrariesFile>(json, JsonUtil.Options) ?? new LibrariesFile();
            return file.Roots;
        }
        catch (Exception ex)
        {
            AppLog.Error("libraries.json", ex);
            return [];
        }
    }

    public void Save(IEnumerable<string> roots)
    {
        try
        {
            var file = new LibrariesFile { Roots = [.. roots] };
            File.WriteAllText(appHome.LibrariesPath, JsonSerializer.Serialize(file, JsonUtil.Options));
        }
        catch (Exception ex)
        {
            AppLog.Error("save libraries.json", ex);
            throw;
        }
    }
}

public sealed class JsonSettingsStore(IAppHome appHome) : ISettingsStore
{
    private volatile bool _loadFailed;

    public AppSettings Load()
    {
        try
        {
            if (!File.Exists(appHome.SettingsPath))
            {
                _loadFailed = false;
                return new AppSettings();
            }

            var json = File.ReadAllText(appHome.SettingsPath);
            var settings = JsonSerializer.Deserialize<AppSettings>(json, JsonUtil.Options);
            if (settings is null)
            {
                _loadFailed = true;
                AppLog.Error("settings.json", new InvalidDataException("settings.json did not contain a settings object."));
                return new AppSettings();
            }

            _loadFailed = false;
            return settings;
        }
        catch (Exception ex)
        {
            _loadFailed = true;
            AppLog.Error("settings.json", ex);
            return new AppSettings();
        }
    }

    public void Save(AppSettings settings)
    {
        try
        {
            if (_loadFailed && File.Exists(appHome.SettingsPath))
            {
                // Keep the unreadable file instead of silently replacing the user's settings with defaults.
                var backup = $"{appHome.SettingsPath}.unreadable-{DateTime.Now:yyyyMMdd-HHmmss}";
                File.Copy(appHome.SettingsPath, backup, overwrite: false);
                AppLog.Error("save settings.json", new InvalidDataException($"Unreadable settings.json kept as {backup}."));
            }

            _loadFailed = false;
            SidecarStore.AtomicWrite(appHome.SettingsPath, JsonSerializer.Serialize(settings, JsonUtil.Options));
        }
        catch (Exception ex)
        {
            AppLog.Error("save settings.json", ex);
            throw;
        }
    }
}
