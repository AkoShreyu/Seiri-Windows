using System.Runtime.InteropServices;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Fullscreen game/app pause, Windows power-request keep-awake during active jobs, and rate limiting.
/// </summary>
public sealed class GpuGate : IDisposable
{
    private const int PowerRequestSystemRequired = 1;
    private const int ReasonContextSimpleString = 0x1;
    private const uint PowerRequestContextVersion = 0;

    private readonly BridgeSettingsStore _settingsStore;
    private nint _powerRequest;
    private bool _keepAwakeActive;
    private DateTimeOffset _lastImageUtc = DateTimeOffset.MinValue;
    private bool _disposed;

    public GpuGate(BridgeSettingsStore settingsStore)
    {
        _settingsStore = settingsStore;
    }

    public bool IsFullscreenAppActive()
    {
        if (!OperatingSystem.IsWindows())
        {
            return false;
        }

        try
        {
            if (SHQueryUserNotificationState(out var state) == 0)
            {
                return state is QueryUserNotificationState.Busy
                    or QueryUserNotificationState.RunningD3dFullScreen
                    or QueryUserNotificationState.PresentationMode;
            }
        }
        catch
        {
        }

        return false;
    }

    public async Task WaitBeforeItemAsync(Action<string?> setWaitingFor, CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            var settings = _settingsStore.Load();
            if (settings.PauseOnFullscreen && IsFullscreenAppActive())
            {
                setWaitingFor("fullscreen");
                await Task.Delay(2000, ct).ConfigureAwait(false);
                continue;
            }

            setWaitingFor(null);

            if (settings.MaxImagesPerMinute > 0 && _lastImageUtc != DateTimeOffset.MinValue)
            {
                var interval = TimeSpan.FromMinutes(1.0 / settings.MaxImagesPerMinute);
                var elapsed = DateTimeOffset.UtcNow - _lastImageUtc;
                if (elapsed < interval)
                {
                    await Task.Delay(interval - elapsed, ct).ConfigureAwait(false);
                }
            }

            _lastImageUtc = DateTimeOffset.UtcNow;
            return;
        }
    }

    public void SetKeepAwake(bool active)
    {
        if (_disposed || !OperatingSystem.IsWindows())
        {
            return;
        }

        var settings = _settingsStore.Load();
        var want = active && settings.KeepAwakeDuringJobs;
        if (want == _keepAwakeActive)
        {
            return;
        }

        try
        {
            if (want)
            {
                EnsurePowerRequest();
                if (_powerRequest != 0 && PowerSetRequest(_powerRequest, PowerRequestSystemRequired))
                {
                    _keepAwakeActive = true;
                }
            }
            else
            {
                if (_powerRequest != 0)
                {
                    PowerClearRequest(_powerRequest, PowerRequestSystemRequired);
                }

                _keepAwakeActive = false;
            }
        }
        catch (Exception ex)
        {
            AppLog.Error("GpuGate power request", ex);
        }
    }

    private void EnsurePowerRequest()
    {
        if (_powerRequest != 0)
        {
            return;
        }

        var ctx = new ReasonContext
        {
            Version = PowerRequestContextVersion,
            Flags = ReasonContextSimpleString,
            SimpleReasonString = "Seiri Bridge is tagging photos from a paired phone"
        };
        _powerRequest = PowerCreateRequest(ref ctx);
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        if (_powerRequest != 0)
        {
            try
            {
                if (_keepAwakeActive)
                {
                    PowerClearRequest(_powerRequest, PowerRequestSystemRequired);
                }

                CloseHandle(_powerRequest);
            }
            catch
            {
            }

            _powerRequest = 0;
            _keepAwakeActive = false;
        }
    }

    private enum QueryUserNotificationState
    {
        NotPresent = 1,
        Busy = 2,
        RunningD3dFullScreen = 3,
        PresentationMode = 4,
        AcceptsNotifications = 5,
        QuietTime = 6,
        App = 7
    }

    [DllImport("shell32.dll")]
    private static extern int SHQueryUserNotificationState(out QueryUserNotificationState pquns);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ReasonContext
    {
        public uint Version;
        public uint Flags;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string SimpleReasonString;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern nint PowerCreateRequest(ref ReasonContext context);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool PowerSetRequest(nint powerRequest, int requestType);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool PowerClearRequest(nint powerRequest, int requestType);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(nint handle);
}
