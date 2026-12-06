using System.Diagnostics;
using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Bridge;

/// <summary>
/// Headless CLI commands (--selftest and --parity) exercised through the full JobEngine pipeline.
/// </summary>
public static class CliRunner
{
    public static async Task<int> RunAsync(string[] args, HomeResolver home, CancellationToken ct = default)
    {
        var selftestFolder = ReadArg(args, "--selftest");
        if (!string.IsNullOrWhiteSpace(selftestFolder))
        {
            var profile = ReadArg(args, "--profile") ?? SidecarProfiles.Android;
            var outDir = ReadArg(args, "--out") ?? Path.Combine(home.BridgeDirectory, "selftest-out", DateTime.Now.ToString("yyyyMMdd-HHmmss"));
            var limit = ReadIntArg(args, "--limit", int.MaxValue);
            return await RunSelftestAsync(home, selftestFolder, profile, outDir, limit, ct).ConfigureAwait(false);
        }

        var parityFolder = ReadArg(args, "--parity");
        if (!string.IsNullOrWhiteSpace(parityFolder))
        {
            var outDir = ReadArg(args, "--out") ?? Path.Combine(home.BridgeDirectory, "parity-out", DateTime.Now.ToString("yyyyMMdd-HHmmss"));
            var limit = ReadIntArg(args, "--limit", 200);
            return await RunParityAsync(home, parityFolder, outDir, limit, ct).ConfigureAwait(false);
        }

        return 1;
    }

    private static async Task<int> RunSelftestAsync(
        HomeResolver home,
        string folder,
        string profile,
        string outDir,
        int limit,
        CancellationToken ct)
    {
        if (!Directory.Exists(folder))
        {
            Console.Error.WriteLine($"Selftest folder not found: {folder}");
            return 2;
        }

        var images = CollectImages(folder, limit);
        if (images.Count == 0)
        {
            Console.Error.WriteLine($"No supported images found in: {folder}");
            return 3;
        }

        Directory.CreateDirectory(outDir);
        await using var engine = CreateEngine(home);
        await engine.StartAsync(ct).ConfigureAwait(false);

        var sw = Stopwatch.StartNew();
        var itemMap = new Dictionary<string, string>(StringComparer.Ordinal);
        var inputs = new List<JobItemInput>(images.Count);
        foreach (var path in images)
        {
            var hash = await HashFileAsync(path, ct).ConfigureAwait(false);
            if (!itemMap.ContainsKey(hash))
            {
                itemMap[hash] = path;
            }

            var len = new FileInfo(path).Length;
            inputs.Add(new JobItemInput(
                hash,
                Path.GetExtension(path).TrimStart('.'),
                Path.GetFileName(path),
                len,
                len,
                0,
                0,
                path));
        }

        var outcome = await engine.CreateJobAsync(
            deviceId: "selftest",
            clientJobId: Guid.NewGuid().ToString("D"),
            new JobSourceSpec(folder, Path.GetFileName(folder)),
            new JobOptionsSpec(profile, Backup: false, Policy: "replace"),
            inputs,
            ct: ct).ConfigureAwait(false);

        var status = await engine.WaitForJobAsync(outcome.JobId, ct).ConfigureAwait(false);
        sw.Stop();

        var written = 0;
        var afterSeq = 0;
        var writtenStems = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        while (true)
        {
            var page = await engine.GetResultsAsync(outcome.JobId, afterSeq, 500, ct).ConfigureAwait(false);
            if (page is null || page.Results.Count == 0)
            {
                break;
            }

            foreach (var r in page.Results)
            {
                if (r.Status == ItemStates.Tagged && r.Sidecar is not null && itemMap.TryGetValue(r.ItemKey, out var srcPath))
                {
                    var rel = Path.GetRelativePath(folder, srcPath);
                    var relSidecar = SidecarFormat.SidecarRelative(rel.Replace('\\', '/'));
                    var destPath = Path.Combine(outDir, relSidecar.Replace('/', Path.DirectorySeparatorChar));
                    if (writtenStems.Add(destPath))
                    {
                        Directory.CreateDirectory(Path.GetDirectoryName(destPath)!);
                        SidecarStore.AtomicWrite(destPath, r.Sidecar);
                        written++;
                    }
                }
            }

            afterSeq = page.LastSeq;
            await engine.AckResultsAsync(outcome.JobId, afterSeq, ct).ConfigureAwait(false);
            if (page.Done)
            {
                break;
            }
        }

        var msPerImage = status.Counts.Total > 0 ? sw.Elapsed.TotalMilliseconds / status.Counts.Total : 0;
        var summary = $"Selftest finished: state={status.State}, total={status.Counts.Total}, tagged={status.Counts.Tagged}, failed={status.Counts.Failed}, skipped={status.Counts.Skipped}, written={written}, elapsed={sw.Elapsed.TotalSeconds:F2}s ({msPerImage:F1} ms/img), out={outDir}";
        Console.WriteLine(summary);
        AppLog.Write(summary);
        return status.State is JobStates.Completed or JobStates.CompletedWithErrors ? 0 : 4;
    }

    private static async Task<int> RunParityAsync(
        HomeResolver home,
        string folder,
        string outDir,
        int limit,
        CancellationToken ct)
    {
        if (!Directory.Exists(folder))
        {
            Console.Error.WriteLine($"Parity folder not found: {folder}");
            return 2;
        }

        var images = CollectImages(folder, limit);
        if (images.Count == 0)
        {
            Console.Error.WriteLine($"No supported images found in: {folder}");
            return 3;
        }

        Directory.CreateDirectory(outDir);
        var proxyDir = Path.Combine(outDir, "proxies");
        Directory.CreateDirectory(proxyDir);

        await using var engine = CreateEngine(home);
        await engine.StartAsync(ct).ConfigureAwait(false);

        var origInputs = new List<JobItemInput>(images.Count);
        var proxyInputs = new List<JobItemInput>(images.Count);
        var origKeyByPath = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var proxyKeyByPath = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var proxySkipped = new List<(string Path, string Reason)>();
        var totalProxyBytes = 0L;
        var totalOrigBytes = 0L;

        for (var i = 0; i < images.Count; i++)
        {
            var path = images[i];
            var origLen = new FileInfo(path).Length;
            totalOrigBytes += origLen;
            var origKey = await HashFileAsync(path, ct).ConfigureAwait(false);
            origKeyByPath[path] = origKey;
            origInputs.Add(new JobItemInput(
                origKey,
                Path.GetExtension(path).TrimStart('.'),
                Path.GetFileName(path),
                origLen,
                origLen,
                0,
                0,
                path));

            try
            {
                var (proxyPath, proxyKey, pw, ph, pBytes) = await ProxyGenerator.CreatePngProxyAsync(
                    path,
                    proxyDir,
                    $"item_{i}",
                    448,
                    ct).ConfigureAwait(false);
                totalProxyBytes += pBytes;
                proxyKeyByPath[path] = proxyKey;
                proxyInputs.Add(new JobItemInput(
                    proxyKey,
                    "png",
                    Path.GetFileName(path),
                    origLen,
                    pBytes,
                    pw,
                    ph,
                    proxyPath));
            }
            catch (Exception ex)
            {
                proxySkipped.Add((path, ex.Message));
            }
        }

        var origSw = Stopwatch.StartNew();
        var origOutcome = await engine.CreateJobAsync(
            "parity-orig",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec(folder, "parity-orig"),
            new JobOptionsSpec(SidecarProfiles.Android, Backup: false, Policy: "replace"),
            origInputs,
            ct: ct).ConfigureAwait(false);
        var origStatus = await engine.WaitForJobAsync(origOutcome.JobId, ct).ConfigureAwait(false);
        origSw.Stop();

        var proxySw = Stopwatch.StartNew();
        var proxyOutcome = await engine.CreateJobAsync(
            "parity-proxy",
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec(folder, "parity-proxy"),
            new JobOptionsSpec(SidecarProfiles.Android, Backup: false, Policy: "replace"),
            proxyInputs,
            ct: ct).ConfigureAwait(false);
        var proxyStatus = await engine.WaitForJobAsync(proxyOutcome.JobId, ct).ConfigureAwait(false);
        proxySw.Stop();

        var origResults = await DrainAllResultsAsync(engine, origOutcome.JobId, ct).ConfigureAwait(false);
        var proxyResults = await DrainAllResultsAsync(engine, proxyOutcome.JobId, ct).ConfigureAwait(false);

        var compared = 0;
        var ratingMatches = 0;
        var jaccards = new List<double>();
        var recalls = new List<double>();
        var precisions = new List<double>();
        var exactMatches = 0;

        var csv = new StringBuilder();
        csv.AppendLine("file,orig_rating,proxy_rating,orig_tags,proxy_tags,intersection,jaccard,recall,precision");

        foreach (var path in images)
        {
            if (!origKeyByPath.TryGetValue(path, out var okKey) || !proxyKeyByPath.TryGetValue(path, out var pkKey))
            {
                continue;
            }

            if (!origResults.TryGetValue(okKey, out var origRes) || !proxyResults.TryGetValue(pkKey, out var proxyRes))
            {
                continue;
            }

            if (origRes.Status != ItemStates.Tagged || proxyRes.Status != ItemStates.Tagged)
            {
                continue;
            }

            compared++;
            if (string.Equals(origRes.Rating, proxyRes.Rating, StringComparison.OrdinalIgnoreCase))
            {
                ratingMatches++;
            }

            var origTags = ParseNonRatingTags(origRes.Sidecar);
            var proxyTags = ParseNonRatingTags(proxyRes.Sidecar);
            var intersection = origTags.Intersect(proxyTags, StringComparer.OrdinalIgnoreCase).Count();
            var union = origTags.Union(proxyTags, StringComparer.OrdinalIgnoreCase).Count();
            var jaccard = union == 0 ? 1.0 : (double)intersection / union;
            var recall = origTags.Count == 0 ? 1.0 : (double)intersection / origTags.Count;
            var precision = proxyTags.Count == 0 ? 1.0 : (double)intersection / proxyTags.Count;

            if (jaccard >= 0.9999 && string.Equals(origRes.Rating, proxyRes.Rating, StringComparison.OrdinalIgnoreCase))
            {
                exactMatches++;
            }

            jaccards.Add(jaccard);
            recalls.Add(recall);
            precisions.Add(precision);

            var rel = Path.GetRelativePath(folder, path).Replace(',', '_');
            csv.AppendLine(string.Create(
                CultureInfo.InvariantCulture,
                $"{rel},{origRes.Rating ?? ""},{proxyRes.Rating ?? ""},{origTags.Count},{proxyTags.Count},{intersection},{jaccard:F4},{recall:F4},{precision:F4}"));
        }

        jaccards.Sort();
        var meanJaccard = jaccards.Count > 0 ? jaccards.Average() : 0;
        var medianJaccard = jaccards.Count > 0 ? jaccards[jaccards.Count / 2] : 0;
        var p10Jaccard = jaccards.Count > 0 ? jaccards[(int)(jaccards.Count * 0.10)] : 0;
        var meanRecall = recalls.Count > 0 ? recalls.Average() : 0;
        var meanPrecision = precisions.Count > 0 ? precisions.Average() : 0;
        var ratingPct = compared > 0 ? 100.0 * ratingMatches / compared : 0;

        var report = new StringBuilder();
        report.AppendLine("# Seiri Bridge Phase 2 Parity Gate Report");
        report.AppendLine($"- Folder: `{folder}`");
        report.AppendLine($"- Images sampled: {images.Count}, compared: {compared}, proxy decode skipped: {proxySkipped.Count}");
        report.AppendLine($"- ModelSig: `{origStatus.ModelSig ?? proxyStatus.ModelSig ?? "unknown"}`");
        report.AppendLine($"- Original total bytes: {totalOrigBytes / (1024.0 * 1024.0):F2} MB ({origSw.Elapsed.TotalSeconds:F2}s)");
        report.AppendLine($"- 448px PNG proxy total bytes: {totalProxyBytes / (1024.0 * 1024.0):F2} MB ({proxySw.Elapsed.TotalSeconds:F2}s, avg {(proxyInputs.Count > 0 ? totalProxyBytes / 1024.0 / proxyInputs.Count : 0):F1} KB/img)");
        report.AppendLine($"- Rating agreement: {ratingMatches}/{compared} ({ratingPct:F1}%)");
        report.AppendLine($"- Exact sidecar match: {exactMatches}/{compared}");
        report.AppendLine($"- Tag-set Jaccard overlap: mean={meanJaccard:F4}, median={medianJaccard:F4}, p10={p10Jaccard:F4}");
        report.AppendLine($"- Tag recall vs original: mean={meanRecall:F4}; precision vs original: mean={meanPrecision:F4}");

        await File.WriteAllTextAsync(Path.Combine(outDir, "parity-report.md"), report.ToString(), ct).ConfigureAwait(false);
        await File.WriteAllTextAsync(Path.Combine(outDir, "parity-details.csv"), csv.ToString(), ct).ConfigureAwait(false);
        Directory.Delete(proxyDir, recursive: true);

        Console.WriteLine(report.ToString());
        return 0;
    }

    private static JobEngine CreateEngine(HomeResolver home)
    {
        var bridgeStore = new BridgeSettingsStore(home);
        var appReader = new BridgeAppSettingsReader(home);
        var settings = bridgeStore.Load();
        var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        var jobStore = new JobStore(home.BridgeDbPath);
        var host = new BridgeTaggerHost(home, bridgeStore, appReader);
        return new JobEngine(home, bridgeStore, jobStore, spool, host);
    }

    private static List<string> CollectImages(string folder, int limit)
    {
        var list = new List<string>();
        foreach (var file in Directory.EnumerateFiles(folder, "*", SearchOption.AllDirectories)
                     .OrderBy(p => p, StringComparer.OrdinalIgnoreCase))
        {
            if (MediaExtensions.Classify(Path.GetExtension(file)) == MediaKind.Image)
            {
                list.Add(file);
                if (list.Count >= limit)
                {
                    break;
                }
            }
        }

        return list;
    }

    private static async Task<Dictionary<string, BridgeItemResult>> DrainAllResultsAsync(
        JobEngine engine,
        string jobId,
        CancellationToken ct)
    {
        var map = new Dictionary<string, BridgeItemResult>(StringComparer.Ordinal);
        var after = 0;
        while (true)
        {
            var page = await engine.GetResultsAsync(jobId, after, 500, ct).ConfigureAwait(false);
            if (page is null || page.Results.Count == 0)
            {
                break;
            }

            foreach (var r in page.Results)
            {
                map[r.ItemKey] = r;
            }

            after = page.LastSeq;
            await engine.AckResultsAsync(jobId, after, ct).ConfigureAwait(false);
            if (page.Done)
            {
                break;
            }
        }

        return map;
    }

    private static HashSet<string> ParseNonRatingTags(string? sidecar)
    {
        if (string.IsNullOrWhiteSpace(sidecar))
        {
            return new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        }

        return SidecarFormat.ParseRecords(sidecar)
            .Where(r => !string.Equals(r.Category, "rating", StringComparison.OrdinalIgnoreCase))
            .Select(r => r.Name)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
    }

    private static async Task<string> HashFileAsync(string path, CancellationToken ct)
    {
        await using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, 256 * 1024, useAsync: true);
        var hash = await SHA256.HashDataAsync(stream, ct).ConfigureAwait(false);
        return Convert.ToHexStringLower(hash);
    }

    private static string? ReadArg(string[] args, string name)
    {
        for (var i = 0; i < args.Length; i++)
        {
            if (args[i].Equals(name, StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length)
            {
                return args[i + 1];
            }

            var prefix = name + "=";
            if (args[i].StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
            {
                return args[i][prefix.Length..];
            }
        }

        return null;
    }

    private static int ReadIntArg(string[] args, string name, int fallback)
    {
        var raw = ReadArg(args, name);
        return int.TryParse(raw, CultureInfo.InvariantCulture, out var parsed) && parsed > 0
            ? parsed
            : fallback;
    }
}
