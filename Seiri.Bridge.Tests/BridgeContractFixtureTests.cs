using System.Text.Json;

namespace Seiri.Bridge.Tests;

public class BridgeContractFixtureTests
{
    private static string FixturesDir()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null)
        {
            var candidate = Path.Combine(dir.FullName, "docs", "seiri-bridge", "fixtures");
            if (Directory.Exists(candidate))
            {
                return candidate;
            }

            dir = dir.Parent;
        }

        throw new DirectoryNotFoundException("Could not locate docs/seiri-bridge/fixtures.");
    }

    private static T ReadFixture<T>(string name)
    {
        var json = File.ReadAllText(Path.Combine(FixturesDir(), name));
        var value = JsonSerializer.Deserialize<T>(json, BridgeJson.Options);
        Assert.NotNull(value);
        return value;
    }

    [Fact]
    public void Fixtures_deserialize_into_bridge_api_dtos()
    {
        var info = ReadFixture<BridgeInfoResponseDto>("info.json");
        Assert.Equal(1, info.Protocol.Min);
        Assert.Equal(1, info.Protocol.Max);
        Assert.NotNull(info.Tagger);
        Assert.NotNull(info.Limits);
        Assert.Equal(448, info.Limits!.TagInputEdge);

        var pairReq = ReadFixture<PairRequestDto>("pair-request.json");
        Assert.Equal("moto g45", pairReq.DeviceName);
        Assert.Equal("android", pairReq.Platform);

        var pairResp = ReadFixture<PairResponseDto>("pair-response.json");
        Assert.False(string.IsNullOrEmpty(pairResp.DeviceId));
        Assert.False(string.IsNullOrEmpty(pairResp.Token));

        var createReq = ReadFixture<CreateJobRequestDto>("create-job-request.json");
        Assert.Equal(3, createReq.Items.Count);
        Assert.Equal("merge", createReq.Options?.Policy);

        var createResp = ReadFixture<CreateJobResponseDto>("create-job-response.json");
        Assert.Equal(3, createResp.Items.Count);
        Assert.Equal("needUpload", createResp.Items[0].State);
        Assert.Equal("haveResult", createResp.Items[1].State);
        Assert.Equal("rejected", createResp.Items[2].State);

        var status = ReadFixture<JobStatusResponseDto>("job-status.json");
        Assert.Equal("running", status.State);
        Assert.Equal(1300, status.Counts.Total);

        var results = ReadFixture<JobResultsResponseDto>("results.json");
        Assert.Equal(2, results.Results.Count);
        Assert.Equal("tagged", results.Results[0].Status);
        Assert.Equal("failed", results.Results[1].Status);
        Assert.False(results.Results[1].Retryable);

        var err = ReadFixture<BridgeErrorResponseDto>("error.json");
        Assert.Equal("hash_mismatch", err.Error.Code);
    }
}
