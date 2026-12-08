using Seiri.Core;

namespace Seiri.Infrastructure;

public sealed class LibraryWatcher : IDisposable
{
    private readonly Dictionary<string, FileSystemWatcher> _watchers = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, CancellationTokenSource> _debounce = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _errorPending = new(StringComparer.OrdinalIgnoreCase);
    private readonly object _gate = new();

    public event Action<string>? Changed;

    private int _pause;

    public void Watch(string root)
    {
        lock (_gate)
        {
            if (_watchers.ContainsKey(root) || !Directory.Exists(root))
            {
                return;
            }

            FileSystemWatcher watcher;
            try
            {
                watcher = new FileSystemWatcher(root)
                {
                    IncludeSubdirectories = true,
                    NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName | NotifyFilters.LastWrite | NotifyFilters.Size,
                    InternalBufferSize = 64 * 1024,
                    EnableRaisingEvents = true
                };
            }
            catch (Exception ex)
            {
                AppLog.Error($"watch {root}", ex);
                return;
            }

            watcher.Changed += (_, e) => OnEvent(root, e.FullPath);
            watcher.Created += (_, e) => OnEvent(root, e.FullPath);
            watcher.Deleted += (_, e) => OnEvent(root, e.FullPath);
            watcher.Renamed += (_, e) => OnEvent(root, e.FullPath);
            watcher.Error += (_, e) => OnWatcherError(root, e);
            _watchers[root] = watcher;
        }
    }

    public void Pause() => Interlocked.Increment(ref _pause);

    public void Resume()
    {
        string[] pending = [];
        lock (_gate)
        {
            if (Interlocked.Decrement(ref _pause) == 0 && _errorPending.Count > 0)
            {
                pending = [.. _errorPending];
                _errorPending.Clear();
            }
        }

        foreach (var root in pending)
        {
            OnEvent(root, root, ignorePause: true);
        }
    }

    public void Unwatch(string root)
    {
        lock (_gate)
        {
            _errorPending.Remove(root);
            if (_watchers.Remove(root, out var watcher))
            {
                watcher.Dispose();
            }
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            foreach (var watcher in _watchers.Values)
            {
                watcher.Dispose();
            }

            _watchers.Clear();
            foreach (var cts in _debounce.Values)
            {
                cts.Cancel();
                cts.Dispose();
            }

            _debounce.Clear();
            _errorPending.Clear();
        }
    }

    private void OnWatcherError(string root, ErrorEventArgs e)
    {
        AppLog.Error($"watcher {root}", e.GetException());
        var deliver = false;
        lock (_gate)
        {
            if (_pause > 0)
            {
                _errorPending.Add(root);
            }
            else
            {
                deliver = true;
            }
        }

        if (deliver)
        {
            OnEvent(root, root, ignorePause: true);
        }
    }

    private void OnEvent(string root, string fullPath, bool ignorePause = false)
    {
        try
        {
            OnEventCore(root, fullPath, ignorePause);
        }
        catch (Exception ex)
        {
            AppLog.Error($"watcher event {root}", ex);
        }
    }

    private void OnEventCore(string root, string fullPath, bool ignorePause)
    {
        if (string.IsNullOrEmpty(fullPath))
        {
            return;
        }

        if (!ignorePause && Volatile.Read(ref _pause) > 0)
        {
            return;
        }

        if (GeneratedLayout.IsGeneratedDirectoryName(Path.GetFileName(fullPath)))
        {
            return;
        }

        var generated = GeneratedLayout.GetFolder(root);
        if (fullPath.StartsWith(generated + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase)
            || fullPath.StartsWith(GeneratedLayout.GetFolder(root, GeneratedLayout.FallbackFolderName) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
        {
            return;
        }

        CancellationTokenSource cts;
        lock (_gate)
        {
            if (_debounce.TryGetValue(root, out var existing))
            {
                existing.Cancel();
                existing.Dispose();
            }

            cts = new CancellationTokenSource();
            _debounce[root] = cts;
        }

        AppLog.Run(() => DebounceAsync(root, cts), $"watcher debounce {root}");
    }

    private async Task DebounceAsync(string root, CancellationTokenSource cts)
    {
        await Task.Delay(400, cts.Token).ConfigureAwait(false);
        Changed?.Invoke(root);
    }
}
