using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Seiri.Core;
using Seiri.Core.Contracts;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;
using Seiri.Services;
using Seiri.ViewModels;

namespace Seiri;

public partial class App : Application
{
    private const string ActivateEventName = @"Local\Seiri.Activate";
    private static readonly object _activateGate = new();
    private static Mutex? _instanceMutex;
    private static EventWaitHandle? _activateEvent;
    private static RegisteredWaitHandle? _activateWait;
    private static int _activatePending;
    private static bool _windowReady;

    public static Window Window { get; private set; } = null!;
    public static Microsoft.UI.Dispatching.DispatcherQueue DispatcherQueue { get; private set; } = null!;
    public static nint WindowHandle => WinRT.Interop.WindowNative.GetWindowHandle(Window);
    public static ShellViewModel Shell { get; private set; } = null!;

    public App()
    {
        var logs = Path.Combine(AppContext.BaseDirectory, "logs");
        AppLog.Initialize(logs);
        CrashGuard.Install(Path.Combine(logs, "crash.log"));
        CrashGuard.HookManaged(this);
        try
        {
            InitializeComponent();
        }
        catch (Exception ex)
        {
            AppLog.Fatal("InitializeComponent", ex);
            throw;
        }
    }

    private const int SwShow = 5;
    private const int SwRestore = 9;

    // ASFW_ANY. The process the user just started still has foreground rights.
    private const uint AsfwAny = 0xFFFFFFFFu;

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(nint hWnd);

    [DllImport("user32.dll")]
    private static extern bool ShowWindow(nint hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    private static extern bool AllowSetForegroundWindow(uint dwProcessId);

    [DllImport("user32.dll")]
    private static extern bool IsIconic(nint hWnd);

    private static bool ActivateExistingInstance()
    {
        Mutex? mutex;
        var created = false;
        try
        {
            mutex = new Mutex(true, @"Local\Seiri.SingleInstance", out created);
        }
        catch (AbandonedMutexException ex)
        {
            mutex = ex.Mutex;
            created = mutex is not null;
        }

        if (mutex is null)
        {
            SignalExistingInstance();
            return true;
        }

        if (!created)
        {
            mutex.Dispose();
            SignalExistingInstance();
            return true;
        }

        _instanceMutex = mutex;
        StartActivateListener();
        return false;
    }

    private static void StartActivateListener()
    {
        try
        {
            _activateEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ActivateEventName);
            _activateWait = ThreadPool.RegisterWaitForSingleObject(
                _activateEvent,
                static (_, _) => RequestActivate(),
                null,
                Timeout.Infinite,
                executeOnlyOnce: false);
        }
        catch (Exception ex)
        {
            AppLog.Error("StartActivateListener", ex);
        }
    }

    private static void SignalExistingInstance()
    {
        try
        {
            using var ev = EventWaitHandle.OpenExisting(ActivateEventName);
            AllowSetForegroundWindow(AsfwAny);
            ev.Set();
        }
        catch (Exception ex) when (ex is WaitHandleCannotBeOpenedException or UnauthorizedAccessException)
        {
            AppLog.Error("SignalExistingInstance", ex);
        }
    }

    private static void RequestActivate()
    {
        Microsoft.UI.Dispatching.DispatcherQueue? queue;
        lock (_activateGate)
        {
            if (!_windowReady)
            {
                _activatePending = 1;
                return;
            }

            queue = DispatcherQueue;
        }

        queue?.TryEnqueue(ActivateThisWindowOnUi);
    }

    private static void ActivateThisWindowOnUi()
    {
        try
        {
            var window = Window;
            if (ReferenceEquals(window, null))
            {
                return;
            }

            var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(window);
            if (hwnd == 0)
            {
                return;
            }

            ShowWindow(hwnd, IsIconic(hwnd) ? SwRestore : SwShow);
            SetForegroundWindow(hwnd);
        }
        catch (Exception ex)
        {
            AppLog.Error("ActivateThisWindow", ex);
        }
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        try
        {
            if (ActivateExistingInstance())
            {
                Environment.Exit(0);
                return;
            }

            var appHome = new PortableAppHome();
            appHome.EnsureCreated();
            AppLog.Initialize(appHome.LogsDirectory);
            AppLog.Write("Seiri starting");

            ILibraryRegistry registry = new JsonLibraryRegistry(appHome);
            ISettingsStore settingsStore = new JsonSettingsStore(appHome);
            var libraries = new LibraryService(registry, new FileMediaScanner());
            var thumbs = new ThumbnailGenerator();
            var catalogPath = Path.Combine(AppContext.BaseDirectory, "Assets", "model-catalog.json");
            var catalog = ModelCatalog.Load(catalogPath);
            var downloader = new ModelDownloader(appHome);
            var tagging = new TaggingService(appHome, libraries);

            Shell = new ShellViewModel(libraries, settingsStore, thumbs, appHome, downloader, tagging, catalog);
            Window = new MainWindow(Shell);
            DispatcherQueue = Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread();
            var activateNow = false;
            lock (_activateGate)
            {
                _windowReady = true;
                activateNow = _activatePending == 1;
                _activatePending = 0;
            }

            Window.Closed += async (_, _) =>
            {
                try
                {
                    AppLog.Write("Seiri closing");
                    lock (_activateGate)
                    {
                        _windowReady = false;
                    }

                    Shell.DisposeWatcher();
                    await libraries.DisposeAsync();
                    _activateWait?.Unregister(null);
                    _activateEvent?.Dispose();
                    _instanceMutex?.ReleaseMutex();
                    _instanceMutex?.Dispose();
                    AppLog.Flush();
                }
                catch (Exception ex)
                {
                    AppLog.Error("Window.Closed", ex);
                }
            };
            Window.Activate();
            if (activateNow)
            {
                ActivateThisWindowOnUi();
            }
            AppLog.Write("Seiri started");
            AppLog.Run(() => StartAsync(), "StartAsync");
        }
        catch (Exception ex)
        {
            AppLog.Fatal("OnLaunched", ex);
            throw;
        }
    }

    private static async Task StartAsync()
    {
        try
        {
            await Shell.InitializeAsync();
            AppLog.Run(() => Shell.InitializeUpdaterOnLaunchAsync(), "InitializeUpdaterOnLaunch");
        }
        catch (Exception ex)
        {
            AppLog.Error("Initialize", ex);
            Shell.ErrorMessage = ex.Message;
            Shell.IsLibraryLoading = false;
            return;
        }

        var args = Environment.GetCommandLineArgs();
        for (var i = 0; i < args.Length - 1; i++)
        {
            if (!args[i].Equals("--library", StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }

            try
            {
                await Shell.AddLibraryAsync(args[i + 1]);
            }
            catch (InvalidOperationException)
            {
                // Already in the library list.
            }
            catch (Exception ex)
            {
                AppLog.Error("AddLibrary --library", ex);
                Shell.ErrorMessage = ex.Message;
            }
        }
    }
}
