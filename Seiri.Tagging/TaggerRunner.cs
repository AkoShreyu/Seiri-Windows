using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Tagging;

public sealed record TagWorkItem(string Id, string Path, string? DisplayName = null);

/// <summary>
/// Executes a bounded batch of items against <see cref="TaggerWorkerClient"/> with crash restart and retry-once semantics.
/// </summary>
public sealed class TaggerRunner
{
    private readonly TimeSpan? _tagTimeout;

    public TaggerRunner(TimeSpan? tagTimeout = null)
    {
        _tagTimeout = tagTimeout;
    }

    public async Task<TaggingRunResult> RunAsync(
        TaggerHello hello,
        IReadOnlyList<TagWorkItem> items,
        Func<TagWorkItem, TaggerOk, CancellationToken, Task> onTagged,
        Func<TagWorkItem, string, bool, CancellationToken, Task> onFailed,
        IProgress<TaggingProgress>? progress,
        string workerExePath,
        CancellationToken cancellationToken,
        Func<TagWorkItem, bool>? shouldSkip = null,
        Action<TaggerReady>? onReady = null)
    {
        ArgumentNullException.ThrowIfNull(hello);
        ArgumentNullException.ThrowIfNull(items);
        ArgumentNullException.ThrowIfNull(onTagged);
        ArgumentNullException.ThrowIfNull(onFailed);

        progress?.Report(new TaggingProgress
        {
            Total = items.Count,
            Phase = "loading",
            CurrentFile = "Loading models…"
        });

        await using var client = new TaggerWorkerClient(_tagTimeout);
        await client.StartAsync(hello, workerExePath, cancellationToken).ConfigureAwait(false);
        onReady?.Invoke(new TaggerReady { Pid = client.ProcessId, Models = [.. client.Models] });

        var tagged = 0;
        var failed = 0;
        var skipped = 0;
        var done = 0;
        var restarts = 0;

        foreach (var item in items)
        {
            cancellationToken.ThrowIfCancellationRequested();
            var label = item.DisplayName ?? Path.GetFileName(item.Path);
            progress?.Report(new TaggingProgress
            {
                Done = done,
                Total = items.Count,
                CurrentFile = label,
                Tagged = tagged,
                Failed = failed,
                Skipped = skipped,
                Phase = "tagging"
            });

            if (shouldSkip is not null && shouldSkip(item))
            {
                skipped++;
                done++;
                continue;
            }

            var retried = false;
            while (true)
            {
                var (outcome, errorMessage, retryable) = await TryTagItemAsync(
                    client,
                    item,
                    label,
                    items.Count,
                    done,
                    onTagged,
                    cancellationToken).ConfigureAwait(false);

                if (outcome == ItemOutcome.Tagged)
                {
                    tagged++;
                    break;
                }

                if (outcome == ItemOutcome.Failed)
                {
                    await SafeOnFailedAsync(onFailed, item, errorMessage, retryable, cancellationToken)
                        .ConfigureAwait(false);
                    failed++;
                    break;
                }

                restarts++;
                if (restarts > TaggerWorkerClient.MaxRestartsPerJob)
                {
                    await SafeOnFailedAsync(onFailed, item, errorMessage, retryable: true, cancellationToken)
                        .ConfigureAwait(false);
                    throw new InvalidOperationException("Tagger worker crashed repeatedly. Tagging stopped.");
                }

                AppLog.Write($"Restarting tagger worker ({restarts}/{TaggerWorkerClient.MaxRestartsPerJob}).");
                await client.RestartAsync(cancellationToken).ConfigureAwait(false);
                onReady?.Invoke(new TaggerReady { Pid = client.ProcessId, Models = [.. client.Models] });

                if (retried)
                {
                    await SafeOnFailedAsync(onFailed, item, errorMessage, retryable: true, cancellationToken)
                        .ConfigureAwait(false);
                    failed++;
                    break;
                }

                retried = true;
            }

            done++;
        }

        progress?.Report(new TaggingProgress
        {
            Done = done,
            Total = items.Count,
            CurrentFile = string.Empty,
            Tagged = tagged,
            Failed = failed,
            Skipped = skipped,
            Phase = "done"
        });

        return new TaggingRunResult
        {
            Tagged = tagged,
            Failed = failed,
            Skipped = skipped,
            Total = items.Count
        };
    }

    private static async Task<(ItemOutcome Outcome, string Message, bool Retryable)> TryTagItemAsync(
        TaggerWorkerClient client,
        TagWorkItem item,
        string label,
        int total,
        int done,
        Func<TagWorkItem, TaggerOk, CancellationToken, Task> onTagged,
        CancellationToken cancellationToken)
    {
        try
        {
            AppLog.Heartbeat($"tag {done + 1}/{total} {label}");
            var ok = await client.TagAsync(
                item.Path,
                item.Id,
                decoded => AppLog.Heartbeat($"decoded {label} {decoded.Width}x{decoded.Height}"),
                cancellationToken).ConfigureAwait(false);

            await onTagged(item, ok, cancellationToken).ConfigureAwait(false);
            AppLog.Heartbeat($"tagged {label}");
            return (ItemOutcome.Tagged, string.Empty, false);
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch (TaggerWorkerCrashException ex)
        {
            AppLog.Error($"tag worker crash {item.Path}", ex);
            return (ItemOutcome.RestartAndRetry, ex.Message, true);
        }
        catch (TaggerFailException ex)
        {
            AppLog.Error($"tag {item.Path}", ex);
            return ex.Retryable
                ? (ItemOutcome.RestartAndRetry, ex.Message, true)
                : (ItemOutcome.Failed, ex.Message, false);
        }
        catch (Exception ex)
        {
            AppLog.Error($"tag {item.Path}", ex);
            return (ItemOutcome.Failed, ex.Message, false);
        }
    }

    private static async Task SafeOnFailedAsync(
        Func<TagWorkItem, string, bool, CancellationToken, Task> onFailed,
        TagWorkItem item,
        string message,
        bool retryable,
        CancellationToken cancellationToken)
    {
        try
        {
            await onFailed(item, message, retryable, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLog.Error($"tag error mark {item.DisplayName ?? item.Path}", ex);
        }
    }

    private enum ItemOutcome
    {
        Tagged,
        Failed,
        RestartAndRetry
    }
}
