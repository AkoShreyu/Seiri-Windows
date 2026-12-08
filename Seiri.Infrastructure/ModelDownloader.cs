using System.Net.Http.Headers;
using System.Security.Cryptography;
using Seiri.Core;
using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Infrastructure;

public sealed class ModelDownloader : IDisposable
{
    private readonly IAppHome _home;
    private readonly HttpClient _http;

    public ModelDownloader(IAppHome home, HttpClient? http = null)
    {
        _home = home;
        _http = http ?? new HttpClient(new SocketsHttpHandler { AllowAutoRedirect = true })
        {
            Timeout = Timeout.InfiniteTimeSpan
        };
        if (!_http.DefaultRequestHeaders.UserAgent.Any())
        {
            _http.DefaultRequestHeaders.UserAgent.ParseAdd("Seiri/1.0 (WinUI; local tagger)");
        }
    }

    public static string ModelDirectory(IAppHome home, string id) =>
        Path.Combine(home.ModelsDirectory, id);

    public static string FilePath(IAppHome home, string id, string fileName) =>
        Path.Combine(ModelDirectory(home, id), fileName);

    public static bool IsInstalled(IAppHome home, ModelCatalogEntry entry)
    {
        var dir = ModelDirectory(home, entry.Id);
        if (!Directory.Exists(dir))
        {
            return false;
        }

        foreach (var file in entry.Files)
        {
            var path = Path.Combine(dir, file.Name);
            if (!File.Exists(path) || new FileInfo(path).Length == 0)
            {
                return false;
            }
        }

        return entry.Files.Count > 0;
    }

    public async Task DownloadAsync(
        ModelCatalogEntry entry,
        IProgress<ModelDownloadProgress>? progress = null,
        CancellationToken cancellationToken = default)
    {
        var dir = ModelDirectory(_home, entry.Id);
        Directory.CreateDirectory(dir);

        foreach (var file in entry.Files)
        {
            cancellationToken.ThrowIfCancellationRequested();
            var dest = Path.Combine(dir, file.Name);
            var destDir = Path.GetDirectoryName(dest);
            if (!string.IsNullOrEmpty(destDir))
            {
                Directory.CreateDirectory(destDir);
            }

            var partial = dest + ".partial";
            var url = $"https://huggingface.co/{entry.Repo}/resolve/main/{file.Name}?download=true";
            var resume = true;
            for (var attempt = 0; attempt < 2; attempt++)
            {
                cancellationToken.ThrowIfCancellationRequested();
                long existing = 0;
                if (resume && File.Exists(partial))
                {
                    existing = new FileInfo(partial).Length;
                }
                else if (File.Exists(partial))
                {
                    File.Delete(partial);
                }

                using var request = new HttpRequestMessage(HttpMethod.Get, url);
                if (existing > 0)
                {
                    request.Headers.Range = new RangeHeaderValue(existing, null);
                }

                using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, cancellationToken)
                    .ConfigureAwait(false);
                var status = (int)response.StatusCode;
                if (status is not (DownloadResume.Ok or DownloadResume.PartialContent or DownloadResume.RangeNotSatisfiable))
                {
                    response.EnsureSuccessStatusCode();
                }

                var range = response.Content.Headers.ContentRange;
                var decision = DownloadResume.Decide(
                    status,
                    existing,
                    range?.From,
                    range?.Length,
                    response.Content.Headers.ContentLength);
                if (decision.Action == DownloadResumeAction.Restart)
                {
                    resume = false;
                    if (attempt == 1)
                    {
                        throw new InvalidDataException($"Could not download {file.Name}.");
                    }

                    continue;
                }

                if (decision.Action != DownloadResumeAction.Complete)
                {
                    await using var output = new FileStream(
                        partial,
                        decision.Action == DownloadResumeAction.Append ? FileMode.Append : FileMode.Create,
                        FileAccess.Write,
                        FileShare.None,
                        256 * 1024,
                        useAsync: true);
                    await using var input = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);

                    var buffer = new byte[256 * 1024];
                    var received = decision.ReceivedBase;
                    int read;
                    while ((read = await input.ReadAsync(buffer.AsMemory(0, buffer.Length), cancellationToken).ConfigureAwait(false)) > 0)
                    {
                        await output.WriteAsync(buffer.AsMemory(0, read), cancellationToken).ConfigureAwait(false);
                        received += read;
                        progress?.Report(new ModelDownloadProgress
                        {
                            FileName = file.Name,
                            BytesReceived = received,
                            TotalBytes = decision.Total
                        });
                    }

                    await output.FlushAsync(cancellationToken).ConfigureAwait(false);
                }

                response.Dispose();
                await PromotePartialAsync(partial, dest, file.Name, file.Sha256, cancellationToken).ConfigureAwait(false);
                break;
            }
        }
    }

    private static async Task PromotePartialAsync(
        string partial,
        string dest,
        string fileName,
        string? sha256,
        CancellationToken cancellationToken)
    {
        if (!string.IsNullOrEmpty(sha256))
        {
            var hash = await HashFileAsync(partial, cancellationToken).ConfigureAwait(false);
            if (!hash.Equals(sha256, StringComparison.OrdinalIgnoreCase))
            {
                File.Delete(partial);
                throw new InvalidDataException($"Checksum mismatch for {fileName}.");
            }
        }

        File.Move(partial, dest, overwrite: true);
    }

    public async Task InstallLocalAsync(
        ModelCatalogEntry entry,
        string onnxPath,
        string? csvPath,
        CancellationToken cancellationToken = default)
    {
        if (!File.Exists(onnxPath))
        {
            throw new FileNotFoundException("ONNX file not found.", onnxPath);
        }

        var onnxInfo = new FileInfo(onnxPath);
        if (onnxInfo.Length < CustomModelSpec.MinOnnxBytes)
        {
            throw new InvalidDataException("ONNX file is too small to be a tagger or encoder.");
        }

        if (onnxInfo.Length > CustomModelSpec.MaxOnnxBytes)
        {
            throw new InvalidDataException("ONNX file is larger than 8 GB.");
        }

        if (!onnxPath.EndsWith(".onnx", StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidDataException("Pick a .onnx file.");
        }

        if (!string.IsNullOrEmpty(csvPath))
        {
            if (!File.Exists(csvPath))
            {
                throw new FileNotFoundException("Tag CSV not found.", csvPath);
            }

            var tags = TagCsvParser.Parse(await File.ReadAllTextAsync(csvPath, cancellationToken).ConfigureAwait(false));
            if (tags.Count < CustomModelSpec.MinCsvTags)
            {
                throw new InvalidDataException("selected_tags.csv has no tag names.");
            }
        }
        else if (!entry.Preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidDataException("Tagger models need a selected_tags.csv with a name column.");
        }

        var dir = ModelDirectory(_home, entry.Id);
        Directory.CreateDirectory(dir);
        File.Copy(onnxPath, Path.Combine(dir, "model.onnx"), overwrite: true);
        if (!string.IsNullOrEmpty(csvPath))
        {
            File.Copy(csvPath, Path.Combine(dir, "selected_tags.csv"), overwrite: true);
        }

        entry.SizeBytes = onnxInfo.Length;
        await Task.CompletedTask.ConfigureAwait(false);
    }

    public Task DeleteAsync(ModelCatalogEntry entry, CancellationToken cancellationToken = default)
    {
        cancellationToken.ThrowIfCancellationRequested();
        var dir = ModelDirectory(_home, entry.Id);
        if (Directory.Exists(dir))
        {
            Directory.Delete(dir, recursive: true);
        }

        return Task.CompletedTask;
    }

    public static async Task<string> HashFileAsync(string path, CancellationToken cancellationToken = default)
    {
        await using var stream = File.OpenRead(path);
        var hash = await SHA256.HashDataAsync(stream, cancellationToken).ConfigureAwait(false);
        return Convert.ToHexString(hash).ToLowerInvariant();
    }

    public void Dispose() => _http.Dispose();
}
