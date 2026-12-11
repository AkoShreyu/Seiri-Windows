using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Tests;

public class TaggerProtocolTests
{
    [Fact]
    public void Hello_roundtrips_models_and_provider()
    {
        var hello = new TaggerHello
        {
            AppHome = @"D:\Seiri",
            Provider = "GPU",
            MaxTags = 64,
            Models =
            [
                new TaggerHelloModel { Id = "wd-eva02-large-tagger-v3", Preprocess = "WdV3", General = 0.35f, Character = 0.85f },
                new TaggerHelloModel { Id = "pixai-tagger-v0.9", Preprocess = "PixaiV09", General = 0.30f, Character = 0.75f }
            ]
        };

        var json = TaggerProtocol.Write(hello);
        Assert.True(TaggerProtocol.TryRead(json, out var op, out var body));
        Assert.Equal(TaggerProtocol.Hello, op);
        var parsed = TaggerProtocol.Deserialize<TaggerHello>(body);
        Assert.Equal("GPU", parsed.Provider);
        Assert.Equal(64, parsed.MaxTags);
        Assert.Equal(2, parsed.Models.Count);
        Assert.Equal("pixai-tagger-v0.9", parsed.Models[1].Id);
        Assert.Equal("PixaiV09", parsed.Models[1].Preprocess);
    }

    [Fact]
    public void Ok_roundtrips_merged_tags()
    {
        var ok = new TaggerOk
        {
            Id = @"D:\lib\foo.png",
            FileName = "foo.png",
            Rating = new RatingScore { Name = "general", Score = 0.9f, ModelId = "wd-eva02-large-tagger-v3" },
            Tags = [new ScoredTag { Name = "1girl", Category = "general", Score = 0.8f, ModelId = "pixai-tagger-v0.9" }]
        };

        var json = TaggerProtocol.Write(ok);
        Assert.True(TaggerProtocol.TryRead(json, out var op, out var body));
        Assert.Equal(TaggerProtocol.Ok, op);
        var parsed = TaggerProtocol.Deserialize<TaggerOk>(body);
        Assert.Equal(ok.Id, parsed.Id);
        Assert.Equal("general", parsed.Rating?.Name);
        Assert.Single(parsed.Tags);
        Assert.Equal("1girl", parsed.Tags[0].Name);
    }

    [Fact]
    public void TryRead_skips_non_json_and_missing_op()
    {
        Assert.False(TaggerProtocol.TryRead("", out _, out _));
        Assert.False(TaggerProtocol.TryRead("ORT warning: something", out _, out _));
        Assert.False(TaggerProtocol.TryRead("{ \"pid\": 1 }", out _, out _));
        Assert.True(TaggerProtocol.TryRead("  {\"op\":\"fatal\",\"message\":\"x\"} ", out var op, out _));
        Assert.Equal(TaggerProtocol.Fatal, op);
    }
}
