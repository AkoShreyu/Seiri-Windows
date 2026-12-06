using System.Text.Json;
using Seiri.Core.Models;

namespace Seiri.Bridge.Tests;

public class BridgeSettingsTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-bridge-settings-{Guid.NewGuid():N}");

    public BridgeSettingsTests()
    {
        Directory.CreateDirectory(_tempDir);
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_tempDir, recursive: true);
        }
        catch
        {
        }
    }

    [Fact]
    public void HomeResolver_prefers_arg_then_env_then_baseDir()
    {
        var argHome = HomeResolver.Resolve(["--home", _tempDir], envOverride: @"C:\EnvHome", baseDirOverride: @"C:\BaseHome");
        Assert.Equal(_tempDir, argHome.Root);

        var envHome = HomeResolver.Resolve([], envOverride: _tempDir, baseDirOverride: @"C:\BaseHome");
        Assert.Equal(_tempDir, envHome.Root);

        var baseHome = HomeResolver.Resolve([], envOverride: "", baseDirOverride: _tempDir);
        Assert.Equal(_tempDir, baseHome.Root);
        Assert.Equal(Path.Combine(_tempDir, "bridge.json"), baseHome.BridgeSettingsPath);
        Assert.Equal(Path.Combine(_tempDir, "bridge", "bridge.db"), baseHome.BridgeDbPath);
    }

    [Fact]
    public void BridgeSettingsStore_has_expected_defaults_and_roundtrips()
    {
        var home = new HomeResolver(_tempDir);
        var store = new BridgeSettingsStore(home);

        var defaults = store.Load();
        Assert.False(defaults.Enabled);
        Assert.Equal(47821, defaults.Port);
        Assert.Equal("merge", defaults.RetagPolicy);
        Assert.True(defaults.PauseOnFullscreen);
        Assert.True(defaults.LowPriority);
        Assert.True(defaults.KeepAwakeDuringJobs);
        Assert.Equal(2, defaults.IdleUnloadMinutes);
        Assert.False(defaults.BackupEnabled);
        Assert.Equal(5, defaults.BackupMinFreeGb);
        Assert.True(defaults.DeleteSpoolAfterAck);
        Assert.Equal(7, defaults.ExpireJobsAfterDays);
        Assert.Equal(30, defaults.ResultCacheDays);
        Assert.Equal(4, defaults.SpoolCapGb);
        Assert.True(defaults.InheritModelsFromApp);

        defaults.Enabled = true;
        defaults.Port = 48000;
        defaults.ProviderOverride = "CPU";
        store.Save(defaults);

        var reloaded = store.Load();
        Assert.True(reloaded.Enabled);
        Assert.Equal(48000, reloaded.Port);
        Assert.Equal("CPU", reloaded.ProviderOverride);
    }

    [Fact]
    public void BridgeAppSettingsReader_reads_readonly_with_retry_and_never_creates_or_modifies_settings_json()
    {
        var home = new HomeResolver(_tempDir);
        var reader = new BridgeAppSettingsReader(home);

        var missing = reader.Read();
        Assert.Empty(missing.EnabledModelIds);
        Assert.False(File.Exists(home.SettingsPath));

        var expected = new AppSettings
        {
            ExecutionProvider = "DirectML",
            MaxTags = 64,
            EnabledModelIds = ["wd-eva02-large-tagger-v3"],
            ModelPresets = new Dictionary<string, ThresholdPreset> { ["wd-eva02-large-tagger-v3"] = ThresholdPreset.Precise }
        };
        var json = JsonSerializer.Serialize(expected, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase });
        File.WriteAllText(home.SettingsPath, json);
        var beforeWriteTime = File.GetLastWriteTimeUtc(home.SettingsPath);

        var loaded = reader.Read();
        Assert.Equal("DirectML", loaded.ExecutionProvider);
        Assert.Equal(64, loaded.MaxTags);
        Assert.Equal(["wd-eva02-large-tagger-v3"], loaded.EnabledModelIds);
        Assert.Equal(ThresholdPreset.Precise, loaded.ModelPresets["wd-eva02-large-tagger-v3"]);
        Assert.Equal(beforeWriteTime, File.GetLastWriteTimeUtc(home.SettingsPath));
    }
}
