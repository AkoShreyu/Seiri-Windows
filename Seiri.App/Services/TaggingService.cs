using Seiri.Core;
using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;
using Seiri.Tagging;

namespace Seiri.Services;

public sealed class TaggingService : IAsyncDisposable
{
    private readonly IAppHome _home;
    private readonly LibraryService _libraries;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private readonly CancellationTokenSource _disposeCts = new();
    private readonly TaggerRunner _runner = new();

    public TaggingService(IAppHome home, LibraryService libraries)
    {
        _home = home;
        _libraries = libraries;
    }

    public Task UnloadAsync(string id)
    {
        // Sessions live in the worker for one job; disabling a model is a no-op here.
        _ = id;
        return Task.CompletedTask;
    }

    public async Task<TaggingRunResult> RunAsync(
        IReadOnlyList<MediaItem> items,
        IReadOnlyList<ModelCatalogEntry> models,
        AppSettings settings,
        IProgress<TaggingProgress>? progress,
        CancellationToken cancellationToken,
        bool overwrite = false)
    {
        if (models.Count == 0)
        {
            throw new InvalidOperationException("Enable at least one installed model in Settings → Models.");
        }

        var workerExePath = TaggerWorkerClient.ResolveExePath();
        var hello = TaggerHelloFactory.Create(_home, settings, models);

        var workItems = new List<TagWorkItem>(items.Count);
        var itemMap = new Dictionary<string, MediaItem>(items.Count, StringComparer.Ordinal);
        for (var i = 0; i < items.Count; i++)
        {
            var item = items[i];
            var workId = i.ToString();
            workItems.Add(new TagWorkItem(workId, item.FullPath, item.FileName));
            itemMap[workId] = item;
        }

        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, _disposeCts.Token);
        await _gate.WaitAsync(linked.Token).ConfigureAwait(false);
        try
        {
            await using var lease = await TaggerLease.AcquireAsync(
                _home,
                "app",
                linked.Token,
                onContended: () => progress?.Report(new TaggingProgress
                {
                    Total = items.Count,
                    Phase = "loading",
                    CurrentFile = "Seiri Bridge is tagging — waiting…"
                })).ConfigureAwait(false);

            return await _runner.RunAsync(
                hello,
                workItems,
                onTagged: (workItem, ok, ct) =>
                {
                    var media = itemMap[workItem.Id];
                    return _libraries.ApplyAutoTagsAsync(media, ok.Tags, ok.Rating?.Name, settings, ct);
                },
                onFailed: (workItem, message, _, ct) =>
                {
                    var media = itemMap[workItem.Id];
                    return _libraries.SetTagErrorAsync(media, message, ct);
                },
                progress,
                workerExePath,
                linked.Token,
                shouldSkip: workItem =>
                {
                    var item = itemMap[workItem.Id];
                    if (item.Kind != MediaKind.Image)
                    {
                        return true;
                    }

                    var sidecarRel = item.SidecarRel ?? SidecarFormat.SidecarRelative(item.RelPath);
                    var sidecarPath = GeneratedLayout.ToFullPath(item.LibraryRoot, sidecarRel);
                    return !overwrite && item.TagCount == 0 && File.Exists(sidecarPath) && item.TagError is null;
                },
                onReady: ready => LogProvider(settings.ExecutionProvider, ready.Models)).ConfigureAwait(false);
        }
        finally
        {
            try
            {
                await _libraries.RecalcUseCountsAsync(CancellationToken.None).ConfigureAwait(false);
            }
            catch (Exception ex)
            {
                AppLog.Error("recalc use counts after tagging", ex);
            }

            _gate.Release();
        }
    }

    public async ValueTask DisposeAsync()
    {
        try
        {
            await _disposeCts.CancelAsync().ConfigureAwait(false);
            await _gate.WaitAsync().ConfigureAwait(false);
            _gate.Release();
        }
        catch (ObjectDisposedException)
        {
        }
        finally
        {
            _gate.Dispose();
            _disposeCts.Dispose();
        }
    }

    private static void LogProvider(string requested, IReadOnlyList<TaggerReadyModel> models)
    {
        var wantDml = ExecutionProviders.WantsDirectMl(requested);
        if (wantDml && models.Any(m => !m.Provider.Equals("DirectML", StringComparison.OrdinalIgnoreCase)))
        {
            AppLog.Write("GPU requested but at least one tagger is on CPU (DirectML failed to load).");
        }
        else if (wantDml)
        {
            AppLog.Write($"Tagging on DirectML with {models.Count} model(s).");
        }
    }
}
