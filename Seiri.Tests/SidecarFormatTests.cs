using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Tests;

public class SidecarFormatTests
{
    [Fact]
    public void Parse_old_flat_file_as_general()
    {
        var tags = SidecarFormat.ParseRecords("1girl, long_hair, solo");
        Assert.Equal(3, tags.Count);
        Assert.All(tags, t => Assert.Equal("general", t.Category));
        Assert.Contains(tags, t => t.Name == "long hair");
    }

    [Fact]
    public void Parse_categorized_file()
    {
        var text = """
            rating:explicit
            character:frieren, himmel
            copyright:sousou no frieren
            1girl, elf, long hair
            """;
        var tags = SidecarFormat.ParseRecords(text);
        Assert.Contains(tags, t => t.Name == "explicit" && t.Category == "rating");
        Assert.Contains(tags, t => t.Name == "frieren" && t.Category == "character");
        Assert.Contains(tags, t => t.Name == "himmel" && t.Category == "character");
        Assert.Contains(tags, t => t.Name == "sousou no frieren" && t.Category == "copyright");
        Assert.Contains(tags, t => t.Name == "1girl" && t.Category == "general");
        Assert.Contains(tags, t => t.Name == "long hair" && t.Category == "general");
    }

    [Fact]
    public void Format_roundtrip_keeps_categories()
    {
        var settings = new AppSettings();
        var input = new List<TagRecord>
        {
            new() { Name = "explicit", Category = "rating" },
            new() { Name = "frieren", Category = "character" },
            new() { Name = "1girl", Category = "general" }
        };
        var text = SidecarFormat.Format(input, settings);
        Assert.Contains("rating:", text);
        Assert.Contains("character:", text);
        Assert.Contains("1girl", text);

        var parsed = SidecarFormat.ParseRecords(text);
        Assert.Contains(parsed, t => t.Name == "explicit" && t.Category == "rating");
        Assert.Contains(parsed, t => t.Name == "frieren" && t.Category == "character");
        Assert.Contains(parsed, t => t.Name == "1girl" && t.Category == "general");
    }

    [Fact]
    public void Format_general_only_looks_like_old_file()
    {
        var text = SidecarFormat.Format(["1girl", "solo"], new AppSettings());
        Assert.DoesNotContain("rating:", text);
        Assert.DoesNotContain("character:", text);
        Assert.Contains("1girl", text);
        Assert.Contains("solo", text);
    }
}
