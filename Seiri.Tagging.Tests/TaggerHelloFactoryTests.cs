using Seiri.Core.Contracts;
using Seiri.Core.Models;

namespace Seiri.Tagging.Tests;

public class TaggerHelloFactoryTests
{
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
    public void Create_maps_presets_clamps_max_tags_and_honors_provider_override()
    {
        var home = new StubHome(@"C:\SeiriHome");
        var settings = new AppSettings
        {
            ExecutionProvider = "DirectML",
            MaxTags = 500,
            ModelPresets = new Dictionary<string, ThresholdPreset>
            {
                ["m-precise"] = ThresholdPreset.Precise,
                ["m-recall"] = ThresholdPreset.Recall
            }
        };

        var models = new List<ModelCatalogEntry>
        {
            new()
            {
                Id = "m-precise",
                Preprocess = "WdV3",
                BalancedGeneral = 0.35f,
                BalancedCharacter = 0.85f,
                PreciseGeneral = 0.55f,
                PreciseCharacter = 0.90f,
                RecallGeneral = 0.20f,
                RecallCharacter = 0.65f
            },
            new()
            {
                Id = "m-default",
                Preprocess = "PixaiV09",
                BalancedGeneral = 0.30f,
                BalancedCharacter = 0.75f
            }
        };

        var hello = TaggerHelloFactory.Create(home, settings, models);
        Assert.Equal(@"C:\SeiriHome", hello.AppHome);
        Assert.Equal("DirectML", hello.Provider);
        Assert.Equal(128, hello.MaxTags);
        Assert.Equal(2, hello.Models.Count);
        Assert.Equal(0.55f, hello.Models[0].General);
        Assert.Equal(0.90f, hello.Models[0].Character);
        Assert.Equal(0.30f, hello.Models[1].General);
        Assert.Equal(0.75f, hello.Models[1].Character);

        var overridden = TaggerHelloFactory.Create(home, new AppSettings { MaxTags = 0 }, models, providerOverride: "CPU");
        Assert.Equal("CPU", overridden.Provider);
        Assert.Equal(1, overridden.MaxTags);
    }
}
