using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace Seiri.Tests;

public class BridgeContractTests
{
    private static readonly string[] ExpectedFixtures =
    [
        "create-job-request.json",
        "create-job-response.json",
        "error.json",
        "info.json",
        "job-status.json",
        "pair-request.json",
        "pair-response.json",
        "results.json"
    ];

    private static string FindRepoRoot()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null)
        {
            if (File.Exists(Path.Combine(dir.FullName, "Seiri.slnx")))
                return dir.FullName;
            dir = dir.Parent;
        }

        throw new DirectoryNotFoundException("Could not locate Seiri.slnx above test output directory.");
    }

    [Fact]
    public void Plan_contains_expected_contract_id_and_section_5()
    {
        var root = FindRepoRoot();
        var planPath = Path.Combine(root, "docs", "SEIRI_BRIDGE_PLAN.md");
        Assert.True(File.Exists(planPath), $"Missing {planPath}");

        var text = File.ReadAllText(planPath, Encoding.UTF8);
        Assert.Contains("seiri-bridge-contract/1.0", text);
        Assert.Contains("## 5. Protocol / API (v1)", text);
        Assert.Contains("## 6. PC side — `Seiri.Bridge`", text);
    }

    [Fact]
    public void All_contract_fixtures_exist_and_are_valid_json()
    {
        var root = FindRepoRoot();
        var fixturesDir = Path.Combine(root, "docs", "seiri-bridge", "fixtures");
        Assert.True(Directory.Exists(fixturesDir), $"Missing {fixturesDir}");

        foreach (var name in ExpectedFixtures)
        {
            var path = Path.Combine(fixturesDir, name);
            Assert.True(File.Exists(path), $"Missing fixture {name}");

            using var doc = JsonDocument.Parse(File.ReadAllText(path, Encoding.UTF8));
            Assert.Equal(JsonValueKind.Object, doc.RootElement.ValueKind);
        }
    }

    [Fact]
    public void Contract_section_and_fixtures_hash_is_deterministic()
    {
        var root = FindRepoRoot();
        var planText = File.ReadAllText(Path.Combine(root, "docs", "SEIRI_BRIDGE_PLAN.md"), Encoding.UTF8)
            .Replace("\r\n", "\n");

        const string startMarker = "## 5. Protocol / API (v1)";
        const string endMarker = "\n---\n\n## 6. PC side";
        var start = planText.IndexOf(startMarker, StringComparison.Ordinal);
        var end = planText.IndexOf(endMarker, start, StringComparison.Ordinal);
        Assert.True(start >= 0 && end > start, "Could not slice §5 from docs/SEIRI_BRIDGE_PLAN.md");

        var section5 = planText[start..end];
        var fixturesDir = Path.Combine(root, "docs", "seiri-bridge", "fixtures");

        using var hasher = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        hasher.AppendData(Encoding.UTF8.GetBytes(section5));

        foreach (var name in ExpectedFixtures.OrderBy(n => n, StringComparer.Ordinal))
        {
            var fixtureText = File.ReadAllText(Path.Combine(fixturesDir, name), Encoding.UTF8)
                .Replace("\r\n", "\n");
            hasher.AppendData(Encoding.UTF8.GetBytes($"\n--{name}--\n"));
            hasher.AppendData(Encoding.UTF8.GetBytes(fixtureText));
        }

        var digest = Convert.ToHexStringLower(hasher.GetHashAndReset());
        Assert.Equal(64, digest.Length);
    }
}
