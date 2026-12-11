using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Bridge.Tests;

public class JsonSettingsStoreTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-settings-{Guid.NewGuid():N}");

    public JsonSettingsStoreTests()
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

    private sealed class StubHome(string root) : IAppHome
    {
        public string Root { get; } = root;
        public string SettingsPath => Path.Combine(Root, "settings.json");
        public string LibrariesPath => Path.Combine(Root, "libraries.json");
        public string ModelsDirectory => Path.Combine(Root, "models");
        public string LogsDirectory => Path.Combine(Root, "logs");
        public void EnsureCreated() { }
    }

    [Fact]
    public void Save_roundtrips_through_atomic_replace()
    {
        var home = new StubHome(Path.Combine(_tempDir, "roundtrip"));
        Directory.CreateDirectory(home.Root);
        var store = new JsonSettingsStore(home);
        var settings = store.Load();
        settings.Theme = "Dark";
        settings.EnabledModelIds = ["wd-eva02-large-tagger-v3"];
        settings.MaxTags = 64;

        store.Save(settings);

        Assert.False(File.Exists(home.SettingsPath + ".tmp"));
        var loaded = new JsonSettingsStore(home).Load();
        Assert.Equal("Dark", loaded.Theme);
        Assert.Equal(["wd-eva02-large-tagger-v3"], loaded.EnabledModelIds);
        Assert.Equal(64, loaded.MaxTags);
    }

    [Fact]
    public void Save_after_failed_load_keeps_the_unreadable_file_then_saves()
    {
        var home = new StubHome(Path.Combine(_tempDir, "corrupt"));
        Directory.CreateDirectory(home.Root);
        var path = home.SettingsPath;
        File.WriteAllText(path, "{\"theme\":\"Dark\",\"enabledModelIds\":[\"wd-eva02-large-tagger-v3\"], \"broken\"");
        var original = File.ReadAllBytes(path);

        var store = new JsonSettingsStore(home);
        var loaded = store.Load();
        Assert.Equal("System", loaded.Theme);

        loaded.Theme = "Light";
        store.Save(loaded);

        var backups = Directory.GetFiles(home.Root, "settings.json.unreadable-*");
        Assert.Single(backups);
        Assert.Equal(original, File.ReadAllBytes(backups[0]));
        Assert.Equal("Light", new JsonSettingsStore(home).Load().Theme);
        Assert.False(File.Exists(path + ".tmp"));

        // Only the first save after a failed load makes a backup.
        loaded.MaxTags = 16;
        store.Save(loaded);
        Assert.Single(Directory.GetFiles(home.Root, "settings.json.unreadable-*"));
    }

    [Fact]
    public void Save_after_null_json_keeps_a_copy_of_the_old_file()
    {
        var home = new StubHome(Path.Combine(_tempDir, "null-json"));
        Directory.CreateDirectory(home.Root);
        File.WriteAllText(home.SettingsPath, "null");
        var store = new JsonSettingsStore(home);
        var loaded = store.Load();
        loaded.Theme = "Dark";
        store.Save(loaded);
        var backup = Assert.Single(Directory.GetFiles(home.Root, "settings.json.unreadable-*"));
        Assert.Equal("null", File.ReadAllText(backup));
        Assert.Equal("Dark", new JsonSettingsStore(home).Load().Theme);
    }
}
