using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Tests;

public class Wave4Tests
{
    [Fact]
    public void Parse_last_wins_include_exclude()
    {
        var q = QueryParser.Parse("tag:1girl -tag:1girl");
        Assert.Single(q.Tags);
        Assert.True(q.Tags[0].Exclude);
        Assert.Equal("1girl", q.Tags[0].Name);

        q = QueryParser.Parse("-tag:1girl tag:1girl");
        Assert.Single(q.Tags);
        Assert.False(q.Tags[0].Exclude);
    }

    [Fact]
    public void Parse_orientation_ratio_color()
    {
        var q = QueryParser.Parse("orientation:portrait ratio:16:9 color:blue");
        Assert.Contains("portrait", q.Orientations);
        Assert.Contains("16:9", q.Aspects);
        Assert.Contains("blue", q.Colors);
    }

    [Fact]
    public void ColorBucket_classifies_red()
    {
        var bgra = new byte[] { 0, 0, 255, 255 };
        Assert.Equal("red", ColorBucket.FromBgra(bgra, 1, 1));
    }

    [Fact]
    public void ColorBucket_classifies_black_and_white()
    {
        Assert.Equal("black", ColorBucket.FromBgra([10, 10, 10, 255], 1, 1));
        Assert.Equal("white", ColorBucket.FromBgra([250, 250, 250, 255], 1, 1));
    }

    [Fact]
    public void Alias_expand_includes_canonical_and_siblings()
    {
        var catalog = new TagAliasCatalog();
        catalog.AddAlias("teto", "kasane teto");
        catalog.AddAlias("teto kasane", "kasane teto");
        var names = catalog.Expand("teto");
        Assert.Contains("kasane teto", names);
        Assert.Contains("teto kasane", names);
        Assert.DoesNotContain("teto", names);
    }

    [Fact]
    public void Alias_expand_query_adds_aliases_without_rewriting_name()
    {
        var catalog = new TagAliasCatalog();
        catalog.AddAlias("teto", "kasane teto");
        var query = new MediaQuery
        {
            Tags = [new TagClause { Name = "teto", Category = "character" }]
        };
        var expanded = catalog.ExpandQuery(query);
        Assert.Equal("teto", expanded.Tags[0].Name);
        Assert.Contains("kasane teto", expanded.Tags[0].Aliases);
    }

    [Fact]
    public void Custom_repo_parses_url_and_rejects_junk()
    {
        Assert.True(CustomModelSpec.TryParseRepo("https://huggingface.co/SmilingWolf/wd-swinv2-tagger-v3", out var repo));
        Assert.Equal("SmilingWolf/wd-swinv2-tagger-v3", repo);
        Assert.Equal("custom-smilingwolf-wd-swinv2-tagger-v3", CustomModelSpec.IdFromRepo(repo));
        Assert.False(CustomModelSpec.TryParseRepo("not a repo", out _));
        Assert.False(CustomModelSpec.TryParseRepo("../evil", out _));
    }

    [Fact]
    public async Task Hash_and_duplicates_group_identical_files()
    {
        var root = Fixture.CreateLibrary();
        try
        {
            var home = new TempHome();
            await using var service = new LibraryService(new JsonLibraryRegistry(home), new FileMediaScanner());
            await service.AddAsync(root);
            File.Copy(Path.Combine(root, "hutao.png"), Path.Combine(root, "hutao-copy.png"));
            var index = service.OpenIndexes.First();
            await service.ScanAsync(index);

            var hasher = new ContentHasher(service);
            await hasher.HashMissingAsync();
            var groups = await service.ListDuplicateGroupsAsync();
            Assert.Contains(groups, g => g.Count >= 2 && g.Any(i => i.FileName == "hutao.png"));
        }
        finally
        {
            TryDelete(root);
        }
    }

    private static void TryDelete(string root)
    {
        for (var i = 0; i < 5; i++)
        {
            try
            {
                if (Directory.Exists(root))
                {
                    Directory.Delete(root, recursive: true);
                }

                return;
            }
            catch (IOException)
            {
                Thread.Sleep(50);
            }
        }
    }

    private sealed class TempHome : Seiri.Core.Contracts.IAppHome
    {
        public TempHome()
        {
            Root = Path.Combine(Path.GetTempPath(), "seiri-home", Guid.NewGuid().ToString("N"));
            EnsureCreated();
        }

        public string Root { get; }
        public string SettingsPath => Path.Combine(Root, "settings.json");
        public string LibrariesPath => Path.Combine(Root, "libraries.json");
        public string ModelsDirectory => Path.Combine(Root, "models");
        public string LogsDirectory => Path.Combine(Root, "logs");

        public void EnsureCreated()
        {
            Directory.CreateDirectory(Root);
            Directory.CreateDirectory(ModelsDirectory);
            Directory.CreateDirectory(LogsDirectory);
        }
    }
}
