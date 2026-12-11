using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Seiri.Core;
using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;
using Seiri.Services;

namespace Seiri.ViewModels;

public partial class ShellViewModel : ObservableObject
{
    private readonly LibraryService _libraries;
    private readonly ISettingsStore _settingsStore;
    private readonly TaggingService _tagging;
    private readonly LibraryWatcher _watcher = new();
    private readonly ContentHasher _hasher;
    private readonly TagAliasStore _aliasStore;
    private CancellationTokenSource? _taggingCts;
    private CancellationTokenSource? _hashCts;
    private OnnxEmbedder? _embedder;
    private RailSection _gallerySection = RailSection.All;
    private string? _galleryRoot;
    private readonly object _rescanLock = new();
    private readonly SemaphoreSlim _libraryUi = new(1, 1);
    private bool _rescanRunning;
    private readonly HashSet<string> _rescanQueued = new(StringComparer.OrdinalIgnoreCase);
    private int _libraryJobId;
    private int _libraryJobClosed;
    private long _lastLibraryReportMs;
    private LibraryJobPhase _lastLibraryPhase;
    private int _thumbJobId;
    private int _thumbDone;
    private int _thumbTotal;
    private string _thumbFolder = "library";

    public ShellViewModel(
        LibraryService libraries,
        ISettingsStore settingsStore,
        ThumbnailGenerator thumbs,
        IAppHome appHome,
        ModelDownloader downloader,
        TaggingService tagging,
        IReadOnlyList<ModelCatalogEntry> catalog)
    {
        _libraries = libraries;
        _settingsStore = settingsStore;
        _tagging = tagging;
        AppHome = appHome;
        Downloader = downloader;
        Settings = settingsStore.Load();
        Settings.ModelPresets = new Dictionary<string, ThresholdPreset>(
            Settings.ModelPresets ?? [], StringComparer.OrdinalIgnoreCase);
        Settings.EnabledModelIds ??= [];
        Settings.CustomModels ??= [];
        Settings.HardwareAcceleration ??= true;
        Thumbs = new ThumbnailQueue(thumbs, libraries);
        Gallery = new GalleryViewModel(this);
        Thumbs.DimensionsChanged += Gallery.ApplyDimensions;
        Thumbs.ThumbBacklogCompleted += OnThumbBacklogCompleted;
        _hasher = new ContentHasher(libraries);
        _aliasStore = new TagAliasStore(appHome);
        foreach (var entry in catalog.Concat(Settings.CustomModels))
        {
            if (Models.Any(m => m.Entry.Id.Equals(entry.Id, StringComparison.OrdinalIgnoreCase)))
            {
                continue;
            }

            Models.Add(new ModelCardViewModel(this, entry));
        }

        _watcher.Changed += OnWatchedLibraryChanged;
        ApplyTheme();
        NotifyTaggingState();
        UpdateStatusText = $"Current version: {AppVersion.FromAssembly(typeof(ShellViewModel).Assembly)}";
    }

    public GalleryViewModel Gallery { get; }
    public AppSettings Settings { get; }
    public IAppHome AppHome { get; }
    public ModelDownloader Downloader { get; }
    public ThumbnailQueue Thumbs { get; }

    public bool UseHardwareAcceleration
    {
        get => Settings.HardwareAcceleration != false;
        set
        {
            Settings.HardwareAcceleration = value;
            PersistSettings();
            Gallery.NotifyImageSourceChanged();
        }
    }
    public ObservableCollection<ModelCardViewModel> Models { get; } = [];

    public ObservableCollection<LibraryInfo> Libraries { get; } = [];

    [ObservableProperty]
    public partial bool RailExpanded { get; set; }

    [ObservableProperty]
    public partial bool IsSettingsOpen { get; set; }

    [ObservableProperty]
    public partial bool IsPreviewOpen { get; set; } = true;

    [ObservableProperty]
    public partial RailSection CurrentSection { get; set; } = RailSection.All;

    [ObservableProperty]
    public partial string? CurrentLibraryRoot { get; set; }

    [ObservableProperty]
    public partial string Status { get; set; } = "Add a folder to start";

    [ObservableProperty]
    public partial string? ErrorMessage { get; set; }

    [ObservableProperty]
    public partial bool IsTagging { get; set; }

    [ObservableProperty]
    public partial double TaggingPercent { get; set; }

    [ObservableProperty]
    public partial string TaggingMessage { get; set; } = string.Empty;

    [ObservableProperty]
    public partial bool IsLibraryLoading { get; set; } = true;

    [ObservableProperty]
    public partial string LoadingMessage { get; set; } = "Loading library…";

    [ObservableProperty]
    public partial bool IsScanning { get; set; }

    [ObservableProperty]
    public partial bool ScanIsDeterminate { get; set; }

    [ObservableProperty]
    public partial double ScanPercent { get; set; }

    [ObservableProperty]
    public partial string ScanMessage { get; set; } = string.Empty;

    public bool CanTag => !IsTagging && HasEnabledModel && Libraries.Count > 0;
    public bool CanTagCurrent => CanTag && Gallery.SelectedItem is { Kind: MediaKind.Image };
    public bool HasEnabledModel => Models.Any(IsTaggerEnabled);
    public bool HasSimilarModel => Models.Any(m =>
        m.IsInstalled && m.Entry.Preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase));
    public string AliasStatus => _libraries.Aliases is { IsLoaded: true } aliases
        ? $"{aliases.AliasCount} aliases loaded · implications stored, not applied to sidecars"
        : "Not downloaded";

    private static bool IsTaggerEnabled(ModelCardViewModel model) =>
        model.IsInstalled && model.IsEnabled
        && !model.Entry.Preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase);
    public string TagUntaggedLabel => Gallery.TaggedFilter == TaggedFilter.Failed ? "Retry failed" : "Tag untagged";

    public double RailWidth => RailExpanded ? 240 : 48;

    public void NotifyPageTitle() => OnPropertyChanged(nameof(PageTitle));

    public string PageTitle => CurrentSection switch
    {
        RailSection.Favorites => "Favorites",
        RailSection.Tagging => "Tagging",
        RailSection.Tags => "Tags",
        RailSection.Directory when CurrentLibraryRoot is not null => new DirectoryInfo(CurrentLibraryRoot).Name,
        RailSection.Settings => "Settings",
        _ => "Gallery"
    };

    public bool ShowGallery => !IsSettingsOpen && CurrentSection != RailSection.Tags;
    public bool ShowTagsPage => CurrentSection == RailSection.Tags;

    public async Task InitializeAsync()
    {
        RailExpanded = Settings.RailExpanded;
        IsPreviewOpen = Settings.PreviewPaneOpen;
        Gallery.Layout = Settings.Layout;
        Gallery.Density = Settings.LayoutDensity;
        Gallery.GroupBy = Settings.GroupBy;
        OnPropertyChanged(nameof(RailWidth));

        IsLibraryLoading = true;
        LoadingMessage = "Opening libraries…";
        try
        {
            var infos = await Task.Run(() => _libraries.LoadPersistedAsync()).ConfigureAwait(true);
            await UiThread.RunAsync(() =>
            {
                Libraries.Clear();
                foreach (var info in infos)
                {
                    Libraries.Add(info);
                    if (!info.IsOffline)
                    {
                        _watcher.Watch(info.RootPath);
                    }
                }
            }).ConfigureAwait(true);

            if (Settings.UseDanbooruAliases)
            {
                LoadingMessage = "Loading tag aliases…";
                try
                {
                    var loaded = await Task.Run(() => _aliasStore.Load()).ConfigureAwait(true);
                    _libraries.Aliases = loaded.IsLoaded ? loaded : null;
                }
                catch (Exception ex)
                {
                    AppLog.Error("load aliases", ex);
                }
            }

            LoadingMessage = "Reading the gallery index…";
            await Gallery.RefreshAsync();
        }
        finally
        {
            IsLibraryLoading = false;
            LoadingMessage = "Loading library…";
        }

        _hashCts = new CancellationTokenSource();
        AppLog.Run(() => HashInBackgroundAsync(_hashCts.Token), "background hash");
    }

    public MediaQuery CreateQuery()
    {
        var seed = new MediaQuery
        {
            Section = CurrentSection == RailSection.Settings ? RailSection.All : CurrentSection,
            LibraryRoot = CurrentSection == RailSection.Directory ? CurrentLibraryRoot : null,
            Kind = Gallery.KindFilter,
            Tagged = CurrentSection == RailSection.Tagging ? Gallery.TaggedFilter : TaggedFilter.All,
            Sort = Gallery.Sort,
            Direction = Gallery.Direction
        };
        return QueryParser.Parse(Gallery.SearchText, seed);
    }

    public async Task AddLibraryAsync(string path)
    {
        ErrorMessage = null;
        var folder = new DirectoryInfo(path).Name;
        var job = BeginLibraryJob(folder);
        LibraryInfo info;
        await _libraryUi.WaitAsync().ConfigureAwait(false);
        try
        {
            info = await Task.Run(() => _libraries.AddAsync(path, progress: progress => ReportLibrary(job, progress))).ConfigureAwait(false);
            await UiThread.RunAsync(async () =>
            {
                var existing = Libraries.FirstOrDefault(l => l.RootPath.Equals(info.RootPath, StringComparison.OrdinalIgnoreCase));
                if (existing is not null)
                {
                    Libraries.Remove(existing);
                }

                Libraries.Add(info);
                _watcher.Watch(info.RootPath);
                await Gallery.RefreshAsync().ConfigureAwait(true);
                Status = $"{info.ImageCount} photo{(info.ImageCount == 1 ? "" : "s")}, {info.VideoCount} video{(info.VideoCount == 1 ? "" : "s")}";
            }).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLog.Error($"AddLibrary {path}", ex);
            ErrorMessage = ex.Message;
            Status = Gallery.Subtitle;
            CloseLibraryJob(job);
            throw;
        }
        finally
        {
            _libraryUi.Release();
        }

        try
        {
            await RunThumbBacklogAsync(job, info.RootPath).ConfigureAwait(false);
        }
        finally
        {
            CloseLibraryJob(job);
        }
    }

    public async Task RemoveLibraryAsync(string path, bool deleteGenerated)
    {
        await _libraryUi.WaitAsync().ConfigureAwait(false);
        try
        {
            AbandonLibraryWork(path);
            _watcher.Unwatch(path);
            await _libraries.RemoveAsync(path, deleteGenerated).ConfigureAwait(false);
            await UiThread.RunAsync(() =>
            {
                if (string.Equals(_galleryRoot, path, StringComparison.OrdinalIgnoreCase))
                {
                    _gallerySection = RailSection.All;
                    _galleryRoot = null;
                }

                if (CurrentSection == RailSection.Directory
                    && string.Equals(CurrentLibraryRoot, path, StringComparison.OrdinalIgnoreCase))
                {
                    Navigate(RailSection.All, null);
                }

                var existing = Libraries.FirstOrDefault(l => l.RootPath.Equals(path, StringComparison.OrdinalIgnoreCase));
                if (existing is not null)
                {
                    Libraries.Remove(existing);
                }
            }).ConfigureAwait(false);
            await Gallery.RefreshAsync().ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLog.Error("RemoveLibrary", ex);
            ErrorMessage = ex.Message;
        }
        finally
        {
            _libraryUi.Release();
        }
    }

    public async Task RescanAsync(string? root = null)
    {
        var folder = root is null ? "libraries" : new DirectoryInfo(root).Name;
        var job = BeginLibraryJob(folder);
        var indexes = new List<ILibraryIndex>();
        var runThumbs = true;
        await _libraryUi.WaitAsync().ConfigureAwait(false);
        try
        {
            indexes = root is null
                ? _libraries.OpenIndexes.ToList()
                : _libraries.OpenIndexes.Where(i => i.RootPath.Equals(root, StringComparison.OrdinalIgnoreCase)).ToList();
            foreach (var index in indexes)
            {
                if (!LibraryJobLive(job))
                {
                    runThumbs = false;
                    break;
                }

                await Task.Run(() => _libraries.ScanAsync(index, progress: progress => ReportLibrary(job, progress))).ConfigureAwait(false);
            }

            if (LibraryJobLive(job))
            {
                await UiThread.RunAsync(async () =>
                {
                    await RefreshLibraryInfosAsync().ConfigureAwait(true);
                    await Gallery.RefreshAsync().ConfigureAwait(true);
                }).ConfigureAwait(false);
            }
            else
            {
                runThumbs = false;
            }
        }
        catch (Exception ex)
        {
            AppLog.Error($"Rescan {root}", ex);
            await UiThread.RunAsync(() =>
            {
                ErrorMessage = $"Scan failed: {ex.Message}";
                Status = Gallery.Subtitle;
            }).ConfigureAwait(false);
            runThumbs = false;
        }
        finally
        {
            _libraryUi.Release();
        }

        try
        {
            if (!runThumbs)
            {
                return;
            }

            if (root is not null)
            {
                await RunThumbBacklogAsync(job, root).ConfigureAwait(false);
            }
            else
            {
                foreach (var index in indexes)
                {
                    await RunThumbBacklogAsync(job, index.RootPath).ConfigureAwait(false);
                }
            }
        }
        finally
        {
            CloseLibraryJob(job);
        }
    }

    private void AbandonLibraryWork(string path)
    {
        Thumbs.DropRoot(path);
        CloseLibraryJob(Volatile.Read(ref _libraryJobId));
    }

    private bool LibraryJobLive(int jobId) =>
        jobId == Volatile.Read(ref _libraryJobId) && jobId > Volatile.Read(ref _libraryJobClosed);

    private int BeginLibraryJob(string folder)
    {
        var id = Interlocked.Increment(ref _libraryJobId);
        _lastLibraryReportMs = 0;
        _lastLibraryPhase = LibraryJobPhase.Counting;
        void Show()
        {
            if (id != _libraryJobId)
            {
                return;
            }

            IsScanning = true;
            ScanIsDeterminate = false;
            ScanPercent = 0;
            ScanMessage = $"Scanning {folder}…";
        }

        DispatchLibraryUi(Show);
        return id;
    }

    private void CloseLibraryJob(int jobId)
    {
        if (jobId != Volatile.Read(ref _libraryJobId))
        {
            return;
        }

        if (Interlocked.Exchange(ref _libraryJobClosed, jobId) == jobId)
        {
            return;
        }

        DispatchLibraryUi(() =>
        {
            if (jobId != _libraryJobId || _libraryJobClosed != jobId)
            {
                return;
            }

            IsScanning = false;
            ScanIsDeterminate = false;
            ScanPercent = 0;
            ScanMessage = string.Empty;
        });
    }

    private void ReportLibrary(int jobId, ScanProgress progress)
    {
        if (jobId != Volatile.Read(ref _libraryJobId) || jobId <= Volatile.Read(ref _libraryJobClosed))
        {
            return;
        }

        var now = Environment.TickCount64;
        var finishedPhase = progress.Total is > 0 && progress.Done >= progress.Total;
        if (!finishedPhase && progress.Phase == _lastLibraryPhase && now - _lastLibraryReportMs < 250)
        {
            return;
        }

        _lastLibraryReportMs = now;
        _lastLibraryPhase = progress.Phase;
        DispatchLibraryUi(() => ApplyLibraryProgress(jobId, progress));
    }

    private void ApplyLibraryProgress(int jobId, ScanProgress progress)
    {
        if (jobId != _libraryJobId || jobId <= _libraryJobClosed)
        {
            return;
        }

        IsScanning = true;
        var total = progress.Total.GetValueOrDefault();
        ScanIsDeterminate = progress.Total is > 0;
        ScanPercent = progress.Total is > 0
            ? Math.Clamp(100.0 * progress.Done / progress.Total.Value, 0, 100)
            : 0;
        ScanMessage = progress.Phase switch
        {
            LibraryJobPhase.Counting when progress.Total is null => $"Counting files in {progress.FolderName}…",
            LibraryJobPhase.Counting => $"Found {progress.Done:N0} files in {progress.FolderName}",
            LibraryJobPhase.Scanning => $"Scanning {progress.FolderName}… {progress.Done:N0} / {total:N0}",
            LibraryJobPhase.Indexing => $"Updating index for {progress.FolderName}…",
            LibraryJobPhase.Thumbnails => $"Thumbnails… {progress.Done:N0} / {total:N0}",
            _ => ScanMessage
        };
    }

    private void DispatchLibraryUi(Action work)
    {
        var queue = UiThread.Queue;
        if (queue is null || queue.HasThreadAccess)
        {
            work();
            return;
        }

        queue.TryEnqueue(() =>
        {
            try
            {
                work();
            }
            catch (Exception ex)
            {
                AppLog.Error("library progress", ex);
            }
        });
    }

    private async Task RunThumbBacklogAsync(int jobId, string root)
    {
        if (!LibraryJobLive(jobId))
        {
            return;
        }

        IReadOnlyList<MediaItem> items;
        try
        {
            items = await _libraries.QueryAsync(new MediaQuery
            {
                Section = RailSection.Directory,
                LibraryRoot = root
            }).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLog.Error($"thumb backlog {root}", ex);
            return;
        }

        var pending = items.Where(NeedsThumb).ToList();
        var folder = new DirectoryInfo(root).Name;
        if (pending.Count == 0)
        {
            ReportLibrary(jobId, new ScanProgress(folder, LibraryJobPhase.Thumbnails, 0, 0));
            return;
        }

        _thumbJobId = jobId;
        _thumbDone = 0;
        _thumbTotal = pending.Count;
        _thumbFolder = folder;
        Thumbs.TrackBacklog(pending);
        ReportLibrary(jobId, new ScanProgress(folder, LibraryJobPhase.Thumbnails, 0, pending.Count));
        foreach (var item in pending)
        {
            if (!LibraryJobLive(jobId))
            {
                return;
            }

            await Thumbs.EnsureAsync(item).ConfigureAwait(false);
        }
    }

    private void OnThumbBacklogCompleted()
    {
        var jobId = _thumbJobId;
        var total = _thumbTotal;
        if (total <= 0 || jobId != Volatile.Read(ref _libraryJobId))
        {
            return;
        }

        var done = Interlocked.Increment(ref _thumbDone);
        ReportLibrary(jobId, new ScanProgress(_thumbFolder, LibraryJobPhase.Thumbnails, done, total));
    }

    private static bool NeedsThumb(MediaItem item)
    {
        var dest = item.ThumbFullPath;
        var ready = !string.IsNullOrEmpty(dest) && File.Exists(dest) && new FileInfo(dest).Length > 0;
        if (!ready)
        {
            return true;
        }

        var source = item.FullPath;
        if (File.Exists(source) && File.GetLastWriteTimeUtc(source) > File.GetLastWriteTimeUtc(dest!))
        {
            return true;
        }

        return string.IsNullOrEmpty(item.ColorBucket);
    }

    public async Task RefreshLibraryInfosAsync()
    {
        for (var i = 0; i < Libraries.Count; i++)
        {
            var root = Libraries[i].RootPath;
            var index = _libraries.OpenIndexes.FirstOrDefault(x =>
                x.RootPath.Equals(root, StringComparison.OrdinalIgnoreCase));
            if (index is null)
            {
                continue;
            }

            Libraries[i] = await index.GetInfoAsync();
        }
    }

    public void Navigate(RailSection section, string? libraryRoot)
    {
        var fromSettings = CurrentSection == RailSection.Settings;
        if (section == RailSection.Settings)
        {
            if (CurrentSection != RailSection.Settings)
            {
                _gallerySection = CurrentSection;
                _galleryRoot = CurrentLibraryRoot;
            }

            CurrentSection = RailSection.Settings;
            IsSettingsOpen = true;
            Gallery.CloseSuggestions();
            OnPropertyChanged(nameof(PageTitle));
            OnPropertyChanged(nameof(ShowGallery));
            OnPropertyChanged(nameof(ShowTagsPage));
            return;
        }

        CurrentSection = section;
        CurrentLibraryRoot = libraryRoot;
        IsSettingsOpen = false;
        Gallery.CloseSuggestions();
        OnPropertyChanged(nameof(PageTitle));
        OnPropertyChanged(nameof(ShowGallery));
        OnPropertyChanged(nameof(ShowTagsPage));
        Gallery.NotifyHeader();
        OnPropertyChanged(nameof(ShowDirectoryTagging));
        NotifyTaggingState();
        if (section == RailSection.Tags)
        {
            AppLog.Run(() => Gallery.LoadTagBrowserAsync(), "LoadTagBrowser");
            return;
        }

        if (fromSettings
            && section == _gallerySection
            && string.Equals(libraryRoot, _galleryRoot, StringComparison.OrdinalIgnoreCase)
            && Gallery.Items.Count > 0)
        {
            return;
        }

        AppLog.Run(() => Gallery.RefreshAsync(), "Navigate refresh");
    }

    public void PersistSettings()
    {
        Settings.RailExpanded = RailExpanded;
        Settings.PreviewPaneOpen = IsPreviewOpen;
        try
        {
            _settingsStore.Save(Settings);
        }
        catch (Exception ex)
        {
            AppLog.Error("PersistSettings", ex);
            ErrorMessage = "Could not save settings.";
        }

        ApplyTheme();
        ApplyCanvasBackground();
    }

    public void ApplyTheme()
    {
        if (App.Window?.Content is FrameworkElement root)
        {
            root.RequestedTheme = Settings.Theme switch
            {
                "Light" => ElementTheme.Light,
                "Dark" => ElementTheme.Dark,
                _ => ElementTheme.Default
            };
        }

        (App.Window as MainWindow)?.ApplyCaptionButtons();
    }

    public void ApplyCanvasBackground() =>
        (App.Window as MainWindow)?.ApplyCanvasBackground();

    public bool ShowDirectoryTagging => CurrentSection == RailSection.Directory && CurrentLibraryRoot is not null;

    public void PauseWatcher() => _watcher.Pause();

    public void ResumeWatcher() => _watcher.Resume();

    public Task DeleteItemAsync(MediaItem item) => _libraries.DeleteItemAsync(item);

    public Task<bool> RelPathExistsAsync(MediaItem item, string relPath) => _libraries.RelPathExistsAsync(item, relPath);

    public Task RenameItemAsync(MediaItem item, RenamePlan plan) => _libraries.RenameItemAsync(item, plan);

    public Task SetFavoriteAsync(MediaItem item, bool value) => _libraries.SetFavoriteAsync(item, value);

    public Task<IReadOnlyList<MediaItem>> QueryAsync(MediaQuery query) => _libraries.QueryAsync(query);

    public Task<IReadOnlyList<MediaItem>> QueryOpenLibraryAsync(MediaQuery query) =>
        _libraries.QueryOpenLibraryAsync(query);

    public Task<int> CountAsync(MediaQuery query) => _libraries.CountAsync(query);

    public Task<IReadOnlyList<string>> GetTagsAsync(MediaItem item) => _libraries.GetTagsAsync(item);

    public Task<IReadOnlyList<TagRecord>> GetTagRecordsAsync(MediaItem item) => _libraries.GetTagRecordsAsync(item);

    public Task<IReadOnlyList<TagRecord>> SuggestTagsAsync(string? prefix) => _libraries.SuggestTagsAsync(prefix);

    public Task<IReadOnlyList<string>> ListFolderNamesAsync() => _libraries.ListFolderNamesAsync();

    public Task<IReadOnlyList<TagRecord>> ListTagsAsync() => _libraries.ListTagsAsync();

    public Task<IReadOnlyList<string>> ListExtensionsAsync() => _libraries.ListExtensionsAsync();

    public Task<MediaItem?> SaveTagsAsync(MediaItem item, IReadOnlyList<string> tags) =>
        _libraries.SetTagsAsync(item, tags, Settings);

    public Task<MediaItem?> SaveTagsAsync(MediaItem item, IReadOnlyList<TagRecord> tags) =>
        _libraries.SetTagsAsync(item, tags, Settings);

    public void NotifyTaggingState()
    {
        OnPropertyChanged(nameof(CanTag));
        OnPropertyChanged(nameof(CanTagCurrent));
        OnPropertyChanged(nameof(HasEnabledModel));
        OnPropertyChanged(nameof(TagUntaggedLabel));
    }

    public Task UnloadModelAsync(string id) => _tagging.UnloadAsync(id);

    public void DisposeWatcher()
    {
        _taggingCts?.Cancel();
        _updateDownloadCts?.Cancel();
        _hashCts?.Cancel();
        _watcher.Dispose();
        Downloader.Dispose();
        _updater.Dispose();
        AppLog.Run(() => _tagging.DisposeAsync().AsTask(), "dispose tagging");
        if (_embedder is not null)
        {
            AppLog.Run(() => _embedder.DisposeAsync().AsTask(), "dispose embedder");
        }
    }

    public async Task EnsureHashesAsync()
    {
        if (IsTagging)
        {
            Status = "Wait until tagging finishes.";
            return;
        }

        Status = "Hashing files…";
        try
        {
            await _hasher.HashMissingAsync(new Progress<string>(msg => Status = msg));
        }
        finally
        {
            Status = Gallery.Subtitle;
        }
    }

    public Task<IReadOnlyList<IReadOnlyList<MediaItem>>> ListDuplicateGroupsAsync() =>
        _libraries.ListDuplicateGroupsAsync();

    public Task AddCustomModelAsync(ModelCatalogEntry entry)
    {
        if (Models.Any(m => m.Entry.Id.Equals(entry.Id, StringComparison.OrdinalIgnoreCase)))
        {
            ErrorMessage = "A model with that id is already in the list.";
            return Task.CompletedTask;
        }

        Settings.CustomModels.Add(entry);
        PersistSettings();
        Models.Add(new ModelCardViewModel(this, entry));
        NotifyTaggingState();
        return Task.CompletedTask;
    }

    public void PersistCustomModels()
    {
        Settings.CustomModels = Models
            .Select(m => m.Entry)
            .Where(e => e.Id.StartsWith("custom-", StringComparison.OrdinalIgnoreCase)
                || e.Preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase))
            .ToList();
        PersistSettings();
    }

    public async Task DownloadAliasesAsync()
    {
        Status = "Downloading Danbooru aliases…";
        try
        {
            var catalog = await _aliasStore.DownloadAsync();
            _libraries.Aliases = Settings.UseDanbooruAliases ? catalog : null;
            Status = $"{catalog.AliasCount} aliases, {catalog.ImplicationCount} implications (search-only; sidecars unchanged)";
            OnPropertyChanged(nameof(AliasStatus));
        }
        catch (Exception ex)
        {
            ErrorMessage = $"Could not download aliases: {ex.Message}";
            Status = Gallery.Subtitle;
        }
    }

    public void ApplyAliasSetting()
    {
        if (Settings.UseDanbooruAliases)
        {
            var loaded = _aliasStore.Load();
            _libraries.Aliases = loaded.IsLoaded ? loaded : null;
        }
        else
        {
            _libraries.Aliases = null;
        }

        PersistSettings();
        OnPropertyChanged(nameof(AliasStatus));
        AppLog.Run(() => Gallery.RefreshAsync(), "alias setting refresh");
    }

    public async Task<IReadOnlyList<(MediaItem Item, float Score)>> FindSimilarAsync(MediaItem seed)
    {
        var card = Models.FirstOrDefault(m =>
            m.IsInstalled && m.Entry.Preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase));
        if (card is null)
        {
            ErrorMessage = "Install a similar-images encoder in Settings (CLIP-style ONNX).";
            return [];
        }

        Status = "Finding similar images…";
        try
        {
            AppLog.Write($"Find similar seed={seed.FileName} model={card.Entry.Id}");
            _embedder ??= new OnnxEmbedder(card.Entry, AppHome, Settings.ExecutionProvider);
            var pixels = await ImagePixelLoader.LoadScaledAsync(seed.FullPath);
            var vector = await _embedder.EmbedAsync(pixels);
            await _libraries.UpsertEmbeddingAsync(seed, card.Entry.Id, vector);

            var others = await _libraries.ListEmbeddingsAsync(card.Entry.Id);
            if (others.Count < 8)
            {
                await BackfillEmbeddingsAsync(card.Entry, 24);
                others = await _libraries.ListEmbeddingsAsync(card.Entry.Id);
            }

            return others
                .Where(o => o.Item.Id != seed.Id || !o.Item.LibraryRoot.Equals(seed.LibraryRoot, StringComparison.OrdinalIgnoreCase))
                .Where(o => o.Vector.Length == vector.Length)
                .Select(o => (o.Item, Score: OnnxEmbedder.Cosine(vector, o.Vector)))
                .OrderByDescending(o => o.Score)
                .Take(24)
                .ToList();
        }
        catch (Exception ex)
        {
            AppLog.Error("Find similar", ex);
            ErrorMessage = $"Similar search failed: {ex.Message}";
            return [];
        }
        finally
        {
            Status = Gallery.Subtitle;
        }
    }

    private async Task BackfillEmbeddingsAsync(ModelCatalogEntry entry, int limit)
    {
        if (_embedder is null)
        {
            return;
        }

        var query = CreateQuery();
        query.Kind = MediaKindFilter.Images;
        var items = (await QueryAsync(query)).Where(i => i.Kind == MediaKind.Image).Take(limit).ToList();
        foreach (var item in items)
        {
            if (await _libraries.GetEmbeddingAsync(item, entry.Id) is not null)
            {
                continue;
            }

            if (!File.Exists(item.FullPath))
            {
                continue;
            }

            try
            {
                var pixels = await ImagePixelLoader.LoadScaledAsync(item.FullPath);
                var vector = await _embedder.EmbedAsync(pixels);
                await _libraries.UpsertEmbeddingAsync(item, entry.Id, vector);
            }
            catch (Exception ex)
            {
                AppLog.Error($"Similar backfill {item.FileName}", ex);
            }
        }
    }

    private async Task HashInBackgroundAsync(CancellationToken cancellationToken)
    {
        try
        {
            await Task.Delay(2500, cancellationToken);
            await _hasher.HashMissingAsync(cancellationToken: cancellationToken);
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            AppLog.Error("background hash", ex);
        }
    }

    private void OnWatchedLibraryChanged(string root)
    {
        _ = UiThread.RunAsync(() => WatchRescanAsync(root));
    }

    private async Task WatchRescanAsync(string root)
    {
        lock (_rescanLock)
        {
            if (_rescanRunning)
            {
                _rescanQueued.Add(root);
                return;
            }

            _rescanRunning = true;
        }

        while (true)
        {
            try
            {
                await RescanAsync(root).ConfigureAwait(true);
            }
            catch (Exception ex)
            {
                AppLog.Error($"watch rescan {root}", ex);
            }

            lock (_rescanLock)
            {
                if (_rescanQueued.Count == 0)
                {
                    _rescanRunning = false;
                    return;
                }

                root = _rescanQueued.First();
                _rescanQueued.Remove(root);
            }
        }
    }

    partial void OnRailExpandedChanged(bool value)
    {
        OnPropertyChanged(nameof(RailWidth));
        PersistSettings();
    }

    [RelayCommand]
    private void ToggleRail()
    {
        RailExpanded = !RailExpanded;
    }

    [RelayCommand]
    private void TogglePreview()
    {
        IsPreviewOpen = !IsPreviewOpen;
        PersistSettings();
    }

    [RelayCommand]
    private void OpenSettings()
    {
        foreach (var model in Models)
        {
            model.RefreshInstalled();
        }

        NotifyTaggingState();
        Navigate(RailSection.Settings, null);
    }

    [RelayCommand]
    private void CloseSettings() => Navigate(_gallerySection, _galleryRoot);

    [RelayCommand]
    private void CancelTagging() => _taggingCts?.Cancel();

    [RelayCommand]
    private async Task TagFolderUntaggedAsync()
    {
        var query = CreateQuery();
        query.Kind = MediaKindFilter.Images;
        query.Tagged = TaggedFilter.Untagged;
        var items = (await QueryAsync(query)).Where(i => i.Kind == MediaKind.Image).ToList();
        if (items.Count == 0)
        {
            ErrorMessage = "No untagged images in this folder.";
            return;
        }

        await TagItemsAsync(items, overwrite: false, title: "Tag untagged in this folder", primary: "Tag untagged");
    }

    [RelayCommand]
    private async Task RetagFolderAsync()
    {
        var query = CreateQuery();
        query.Kind = MediaKindFilter.Images;
        query.Tagged = TaggedFilter.All;
        var items = (await QueryAsync(query)).Where(i => i.Kind == MediaKind.Image).ToList();
        if (items.Count == 0)
        {
            ErrorMessage = "No images in this folder.";
            return;
        }

        await TagItemsAsync(
            items,
            overwrite: true,
            title: "Retag all in this folder",
            primary: "Retag");
    }

    [RelayCommand]
    private async Task TagUntaggedAsync()
    {
        var retryFailed = CurrentSection == RailSection.Tagging && Gallery.TaggedFilter == TaggedFilter.Failed;
        var query = CreateQuery();
        query.Kind = MediaKindFilter.Images;
        query.Tagged = retryFailed ? TaggedFilter.Failed : TaggedFilter.Untagged;
        var items = (await QueryAsync(query)).Where(i => i.Kind == MediaKind.Image).ToList();
        if (items.Count == 0)
        {
            ErrorMessage = retryFailed ? "No failed images to retry." : "No untagged images.";
            return;
        }

        await TagItemsAsync(
            items,
            overwrite: retryFailed,
            title: retryFailed ? "Retry failed images" : "Tag untagged images",
            primary: retryFailed ? "Retry" : "Tag untagged");
    }

    public async Task TagItemsAsync(IReadOnlyList<MediaItem> items, bool overwrite, string title, string primary)
    {
        if (IsTagging)
        {
            return;
        }

        if (!HasEnabledModel)
        {
            ErrorMessage = "Download and enable a model in Settings → Models to tag.";
            return;
        }

        var images = items.Where(i => i.Kind == MediaKind.Image).ToList();
        if (images.Count == 0)
        {
            ErrorMessage = "Select an image to tag. Videos are skipped.";
            return;
        }

        var enabled = Models.Where(IsTaggerEnabled).Select(m => m.Entry).ToList();
        var names = string.Join(", ", enabled.Select(e => e.DisplayName));
        var dialog = new ContentDialog
        {
            Title = title,
            Content = overwrite
                ? $"{images.Count} photo{(images.Count == 1 ? "" : "s")} will be tagged with {names}. Existing sidecar tags will be replaced. Nothing is uploaded."
                : $"{images.Count} photo{(images.Count == 1 ? "" : "s")} will be tagged with {names}. Videos are skipped. Tags are written to sidecar .txt files next to each image. Nothing is uploaded.",
            PrimaryButtonText = primary,
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = App.Window.Content.XamlRoot
        };

        if (await dialog.ShowAsync() != ContentDialogResult.Primary)
        {
            return;
        }

        IsTagging = true;
        TaggingPercent = 0;
        TaggingMessage = "Loading models…";
        NotifyTaggingState();
        _taggingCts?.Cancel();
        var cts = _taggingCts = new CancellationTokenSource();
        _hasher.Pause();
        var yieldGpu = ExecutionProviders.WantsDirectMl(Settings.ExecutionProvider);
        if (yieldGpu)
        {
            GpuWork.BeginUiYield();
            Gallery.NotifyImageSourceChanged();
            TaggingMessage = "Preparing GPU…";
            await Task.Delay(1000);
        }

        try
        {
            var lastUi = new long[1];
            var progress = new Progress<TaggingProgress>(p =>
            {
                if (!p.ShouldPublishUi(ref lastUi[0]))
                {
                    return;
                }

                TaggingPercent = p.Percent;
                TaggingMessage = p.Phase == "loading"
                    ? p.CurrentFile
                    : $"{p.Done}/{p.Total} · {p.CurrentFile} · {p.Tagged} tagged, {p.Failed} failed";
            });
            _watcher.Pause();
            Thumbs.PauseHeavyWork();
            AppLog.Heartbeat(
                $"Tagging start provider={Settings.ExecutionProvider} models={string.Join(',', enabled.Select(e => e.Id))} hasher paused=true");
            TaggingRunResult result;
            try
            {
                result = await Task.Run(
                    () => _tagging.RunAsync(images, enabled, Settings, progress, cts.Token, overwrite),
                    cts.Token);
            }
            finally
            {
                Thumbs.ResumeHeavyWork();
                _watcher.Resume();
            }
            TaggingMessage = $"{result.Tagged} tagged, {result.Failed} failed, {result.Skipped} skipped.";
            await Gallery.RefreshAsync(force: true);
            if (result.Failed > 0)
            {
                ErrorMessage = $"{result.Failed} image{(result.Failed == 1 ? "" : "s")} failed. Review them on the Failed filter.";
            }
        }
        catch (OperationCanceledException)
        {
            TaggingMessage = "Tagging cancelled.";
            await Gallery.RefreshAsync(force: true);
        }
        catch (Exception ex)
        {
            AppLog.Error("TagItems", ex);
            ErrorMessage = ex.Message;
            TaggingMessage = "Tagging failed to start.";
        }
        finally
        {
            _hasher.Resume();
            if (yieldGpu)
            {
                GpuWork.EndUiYield();
                Gallery.NotifyImageSourceChanged();
            }

            IsTagging = false;
            NotifyTaggingState();
            if (_pendingInstallAfterTagging && _stagedUpdate is not null)
            {
                _pendingInstallAfterTagging = false;
                ApplyStagedUpdate();
            }
        }
    }

    private readonly UpdateService _updater = new();
    private CancellationTokenSource? _updateDownloadCts;
    private ReleaseInfo? _availableRelease;
    private StagedUpdate? _stagedUpdate;
    private bool _pendingInstallAfterTagging;

    [ObservableProperty]
    public partial string UpdateStatusText { get; set; } = string.Empty;

    [ObservableProperty]
    public partial string UpdateNotesText { get; set; } = string.Empty;

    [ObservableProperty]
    public partial bool HasUpdateNotes { get; set; }

    [ObservableProperty]
    public partial bool IsUpdateChecking { get; set; }

    [ObservableProperty]
    public partial bool IsUpdateAvailable { get; set; }

    [ObservableProperty]
    public partial bool IsUpdateDownloading { get; set; }

    [ObservableProperty]
    public partial double UpdateDownloadPercent { get; set; }

    [ObservableProperty]
    public partial bool IsUpdateReadyToInstall { get; set; }

    [ObservableProperty]
    public partial string? UpdateBannerMessage { get; set; }

    [ObservableProperty]
    public partial bool IsUpdateBannerOpen { get; set; }

    [ObservableProperty]
    public partial bool IsUpdateBannerActionVisible { get; set; }

    public bool IncludePrereleases
    {
        get => Settings.IncludePrereleases;
        set
        {
            if (Settings.IncludePrereleases == value)
            {
                return;
            }

            Settings.IncludePrereleases = value;
            Settings.UpdateEtag = null;
            PersistSettings();
            OnPropertyChanged();
        }
    }

    private static SemVer CurrentSemVer()
    {
        var raw = AppVersion.FromAssembly(typeof(ShellViewModel).Assembly);
        return SemVer.TryParse(raw, out var parsed) ? parsed : new SemVer(0, 0, 0);
    }

    public async Task InitializeUpdaterOnLaunchAsync()
    {
        var current = CurrentSemVer();
        if (!string.IsNullOrWhiteSpace(Settings.PendingUpdatedVersion)
            && SemVer.TryParse(Settings.PendingUpdatedVersion, out var pending))
        {
            Settings.PendingUpdatedVersion = null;
            PersistSettings();
            if (current >= pending)
            {
                _updater.CleanupOldUpdates();
                await UiThread.RunAsync(() =>
                {
                    UpdateBannerMessage = $"Updated to Seiri {current}.";
                    IsUpdateBannerActionVisible = false;
                    IsUpdateBannerOpen = true;
                });
            }
        }

        await RunUpdateCheckAsync(forceCheck: false, showBannerIfNew: true);
    }

    [RelayCommand]
    private Task CheckForUpdatesAsync() => RunUpdateCheckAsync(forceCheck: true, showBannerIfNew: false);

    private async Task RunUpdateCheckAsync(bool forceCheck, bool showBannerIfNew)
    {
        if (IsUpdateChecking || IsUpdateDownloading)
        {
            return;
        }

        var current = CurrentSemVer();
        if (forceCheck)
        {
            IsUpdateChecking = true;
            IsUpdateAvailable = false;
            IsUpdateReadyToInstall = false;
            HasUpdateNotes = false;
            UpdateNotesText = string.Empty;
            UpdateStatusText = "Checking for updates…";
        }

        try
        {
            var result = await Task.Run(() => _updater.CheckForUpdatesAsync(current, Settings, forceCheck));
            PersistSettings();

            switch (result.Status)
            {
                case UpdateCheckStatus.Throttled:
                    break;
                case UpdateCheckStatus.UpToDate:
                    _availableRelease = null;
                    _stagedUpdate = null;
                    IsUpdateAvailable = false;
                    IsUpdateReadyToInstall = false;
                    HasUpdateNotes = false;
                    UpdateNotesText = string.Empty;
                    if (forceCheck)
                    {
                        UpdateStatusText = $"Up to date (Seiri {current}).";
                    }
                    break;
                case UpdateCheckStatus.UpdateAvailable when result.Release is { } release:
                    _availableRelease = release;
                    _stagedUpdate = null;
                    IsUpdateReadyToInstall = false;
                    IsUpdateAvailable = true;
                    UpdateNotesText = release.ReleaseNotes;
                    HasUpdateNotes = !string.IsNullOrWhiteSpace(release.ReleaseNotes);
                    UpdateStatusText = $"v{release.Version} available";
                    if (showBannerIfNew && ShouldShowLaunchBanner(release.Version.ToString()))
                    {
                        Settings.LastUpdateBannerUtc = DateTimeOffset.UtcNow;
                        PersistSettings();
                        UpdateBannerMessage = $"Seiri v{release.Version} is available.";
                        IsUpdateBannerActionVisible = true;
                        IsUpdateBannerOpen = true;
                    }
                    break;
                case UpdateCheckStatus.CouldNotCheck:
                    if (forceCheck)
                    {
                        UpdateStatusText = result.Message ?? "Couldn't check for updates.";
                    }
                    break;
            }
        }
        finally
        {
            IsUpdateChecking = false;
        }
    }

    private bool ShouldShowLaunchBanner(string version)
    {
        if (string.Equals(Settings.DismissedUpdateVersion, version, StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        return Settings.LastUpdateBannerUtc is not { } last
            || DateTimeOffset.UtcNow - last >= UpdateService.AutoCheckInterval;
    }

    [RelayCommand]
    private void DismissUpdateBanner()
    {
        IsUpdateBannerOpen = false;
        if (IsUpdateBannerActionVisible && _availableRelease is not null)
        {
            Settings.DismissedUpdateVersion = _availableRelease.Version.ToString();
            PersistSettings();
        }
    }

    [RelayCommand]
    private void OpenUpdatesInSettings()
    {
        IsUpdateBannerOpen = false;
        IsSettingsOpen = true;
    }

    [RelayCommand]
    private async Task DownloadUpdateAsync()
    {
        if (_availableRelease is not { } release || IsUpdateDownloading)
        {
            return;
        }

        IsUpdateDownloading = true;
        IsUpdateAvailable = false;
        IsUpdateReadyToInstall = false;
        UpdateDownloadPercent = 0;
        UpdateStatusText = $"Downloading v{release.Version}…";

        _updateDownloadCts?.Cancel();
        _updateDownloadCts?.Dispose();
        var cts = _updateDownloadCts = new CancellationTokenSource();

        var lastReport = 0L;
        var progress = new Progress<UpdateDownloadProgress>(p =>
        {
            var now = Environment.TickCount64;
            if (p.BytesReceived != p.TotalBytes && now - lastReport < 100)
            {
                return;
            }

            lastReport = now;
            UpdateDownloadPercent = p.Percent;
            var mbDone = p.BytesReceived / (1024.0 * 1024.0);
            UpdateStatusText = p.TotalBytes is > 0
                ? $"Downloading v{release.Version}… {mbDone:0.0} / {p.TotalBytes.Value / (1024.0 * 1024.0):0.0} MB"
                : $"Downloading v{release.Version}… {mbDone:0.0} MB";
        });

        try
        {
            var staged = await Task.Run(() => _updater.DownloadAndStageAsync(release, CurrentSemVer(), progress, cts.Token), cts.Token);
            _stagedUpdate = staged;
            IsUpdateReadyToInstall = true;
            UpdateStatusText = $"v{release.Version} downloaded and verified. Restart to update.";
        }
        catch (OperationCanceledException)
        {
            IsUpdateAvailable = _availableRelease is not null;
            UpdateStatusText = "Download cancelled.";
        }
        catch (Exception ex)
        {
            AppLog.Error("DownloadUpdateAsync", ex);
            IsUpdateAvailable = _availableRelease is not null;
            UpdateStatusText = ex.Message;
        }
        finally
        {
            IsUpdateDownloading = false;
        }
    }

    [RelayCommand]
    private void CancelUpdateDownload() => _updateDownloadCts?.Cancel();

    [RelayCommand]
    private async Task RestartToUpdateAsync()
    {
        if (_stagedUpdate is null)
        {
            return;
        }

        if (IsTagging)
        {
            var dialog = new ContentDialog
            {
                Title = "Tagging in progress",
                Content = "Update after tagging finishes?",
                PrimaryButtonText = "Update after tagging",
                CloseButtonText = "Not now",
                DefaultButton = ContentDialogButton.Primary,
                XamlRoot = App.Window.Content.XamlRoot
            };

            if (await dialog.ShowAsync() == ContentDialogResult.Primary)
            {
                _pendingInstallAfterTagging = true;
                UpdateStatusText = "Waiting for tagging to finish before restarting…";
            }

            return;
        }

        ApplyStagedUpdate();
    }

    private void ApplyStagedUpdate()
    {
        if (_stagedUpdate is null)
        {
            return;
        }

        try
        {
            Settings.PendingUpdatedVersion = _stagedUpdate.Release.Version.ToString();
            PersistSettings();
            _updater.WriteAndLaunchApplyScript(_stagedUpdate, AppHome.Root);
            Application.Current.Exit();
        }
        catch (Exception ex)
        {
            Settings.PendingUpdatedVersion = null;
            PersistSettings();
            AppLog.Error("ApplyStagedUpdate", ex);
            UpdateStatusText = $"Could not start updater: {ex.Message}";
        }
    }
}

