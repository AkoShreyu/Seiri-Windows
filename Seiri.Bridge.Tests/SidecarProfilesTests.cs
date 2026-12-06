using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Bridge.Tests;

public class SidecarProfilesTests
{
    [Fact]
    public void Android_profile_uses_lf_trailing_newline_and_folds_extra_categories()
    {
        var tags = new List<TagRecord>
        {
            new() { Name = "frieren", Category = "character" },
            new() { Name = "fern", Category = "character" },
            new() { Name = "sousou_no_frieren", Category = "copyright" },
            new() { Name = "artist_name", Category = "artist" },
            new() { Name = "highres", Category = "meta" },
            new() { Name = "1girl", Category = "general" },
            new() { Name = "long_hair", Category = "general" },
            new() { Name = "^_^", Category = "general" }
        };

        // Even when desktop settings ask for underscores and newline format, Android profile enforces comma-space & LF.
        var desktopSettings = new AppSettings
        {
            SidecarFormat = "newline",
            WriteUnderscores = true
        };

        var androidText = SidecarProfiles.Format(tags, desktopSettings, rating: "sensitive", profile: SidecarProfiles.Android);

        Assert.DoesNotContain("\r", androidText);
        Assert.EndsWith("\n", androidText);
        Assert.Equal(
            "rating: sensitive\ncharacter: frieren, fern\nsousou no frieren, artist name, highres, 1girl, long hair, ^_^" + "\n",
            androidText);
        Assert.Equal(8, SidecarProfiles.CountTags(androidText));
    }

    [Fact]
    public void Desktop_profile_preserves_categories_and_desktop_settings()
    {
        var tags = new List<TagRecord>
        {
            new() { Name = "frieren", Category = "character" },
            new() { Name = "sousou_no_frieren", Category = "copyright" },
            new() { Name = "long_hair", Category = "general" },
            new() { Name = "0_0", Category = "general" }
        };

        var settings = new AppSettings
        {
            SidecarFormat = "comma-space",
            WriteUnderscores = true
        };

        var desktopText = SidecarProfiles.Format(tags, settings, rating: "general", profile: SidecarProfiles.Desktop);
        var expected = SidecarFormat.Format(tags, settings, rating: "general");

        Assert.Equal(expected, desktopText);
        Assert.Contains("copyright: sousou_no_frieren", desktopText);
        Assert.Contains("0_0", desktopText);
    }

    [Fact]
    public void Empty_model_output_with_or_without_rating_is_handled_cleanly()
    {
        var settings = new AppSettings();

        Assert.Equal(string.Empty, SidecarProfiles.Format(Array.Empty<TagRecord>(), settings, rating: null, profile: SidecarProfiles.Android));
        Assert.Equal("rating: general\n", SidecarProfiles.Format(Array.Empty<TagRecord>(), settings, rating: "general", profile: SidecarProfiles.Android));
        Assert.Equal(0, SidecarProfiles.CountTags("rating: general\n"));
    }
}
