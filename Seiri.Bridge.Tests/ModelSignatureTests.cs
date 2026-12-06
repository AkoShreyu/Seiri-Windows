using Seiri.Core.Models;

namespace Seiri.Bridge.Tests;

public class ModelSignatureTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-modelsig-{Guid.NewGuid():N}");

    public ModelSignatureTests()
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
    public void Resolve_filters_installed_non_clip_enabled_models_and_caches_custom_sha256()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();

        // Install a built-in model + a CLIP model + a custom model.
        var evaDir = Path.Combine(home.ModelsDirectory, "wd-eva02-large-tagger-v3");
        Directory.CreateDirectory(evaDir);
        File.WriteAllBytes(Path.Combine(evaDir, "model.onnx"), [1, 2, 3, 4]);
        File.WriteAllText(Path.Combine(evaDir, "selected_tags.csv"), "tag_id,name,category,count\n1,1girl,0,100\n");

        var clipDir = Path.Combine(home.ModelsDirectory, "clip-vit-b32-openai", "onnx");
        Directory.CreateDirectory(clipDir);
        File.WriteAllBytes(Path.Combine(clipDir, "vision_model_quantized.onnx"), [9, 9]);

        var customDir = Path.Combine(home.ModelsDirectory, "my-custom");
        Directory.CreateDirectory(customDir);
        File.WriteAllBytes(Path.Combine(customDir, "model.onnx"), [5, 6, 7, 8]);
        File.WriteAllText(Path.Combine(customDir, "selected_tags.csv"), "tag_id,name,category,count\n1,solo,0,100\n");

        var appSettings = new AppSettings
        {
            ExecutionProvider = "Auto",
            MaxTags = 96,
            EnabledModelIds = ["wd-eva02-large-tagger-v3", "clip-vit-b32-openai", "my-custom", "wd-swinv2-tagger-v3"],
            ModelPresets = new Dictionary<string, ThresholdPreset>
            {
                ["wd-eva02-large-tagger-v3"] = ThresholdPreset.Precise
            },
            CustomModels =
            [
                new ModelCatalogEntry
                {
                    Id = "my-custom",
                    Preprocess = "WdV3",
                    Files = [new ModelFile { Name = "model.onnx" }, new ModelFile { Name = "selected_tags.csv" }],
                    BalancedGeneral = 0.40f,
                    BalancedCharacter = 0.80f
                }
            ]
        };

        var bridgeStore = new BridgeSettingsStore(home);
        var bridgeSettings = new BridgeSettings { ProviderOverride = "CPU" };

        var resolved = ModelSignature.Resolve(home, appSettings, bridgeSettings, bridgeStore);
        Assert.Equal("CPU", resolved.EffectiveProvider);
        Assert.Equal(2, resolved.Models.Count);
        Assert.Equal("wd-eva02-large-tagger-v3", resolved.Models[0].Entry.Id);
        Assert.Equal("my-custom", resolved.Models[1].Entry.Id);
        Assert.Contains("wd-eva02-large-tagger-v3@9e768793:g0.5296:c0.85", resolved.ModelSig);
        Assert.Contains("my-custom@", resolved.ModelSig);
        Assert.Contains(":max96:UnionMax", resolved.ModelSig);
        Assert.NotEmpty(bridgeSettings.CustomModelShaCache);
    }

    [Fact]
    public void SpoolManager_validates_itemKey_and_rejects_traversal()
    {
        var spool = new SpoolManager(Path.Combine(_tempDir, "spool"));
        var jobId = Guid.NewGuid().ToString("D");
        var validKey = new string('a', 64);

        var path = spool.GetProxyPath(jobId, validKey, ".png");
        Assert.StartsWith(spool.SpoolRoot, path, StringComparison.OrdinalIgnoreCase);

        Assert.Throws<ArgumentException>(() => spool.GetProxyPath(jobId, "../evil", ".png"));
        Assert.Throws<ArgumentException>(() => spool.GetProxyPath(jobId, new string('A', 64), ".png"));
        Assert.Throws<ArgumentException>(() => spool.GetProxyPath("not-a-guid", validKey, ".png"));
    }
}
