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
    private readonly Func<bool>? _isFullscreenOverride;
    private readonly Func<DateTimeOffset> _utcNow;
    private readonly Func<TimeSpan, CancellationToken, Task> _delayAsync;
    private readonly TimeSpan _pollInterval;
    private nint _powerRequest;
    private bool _keepAwakeActive;
    private DateTimeOffset _lastImageUtc = DateTimeOffset.MinValue;
    private bool _disposed;

    public GpuGate(
        BridgeSettingsStore settingsStore,
        Func<bool>? isFullscreen = null,
        Func<DateTimeOffset>? utcNow = null,
        Func<TimeSpan, CancellationToken, Task>? delayAsync = null,
        TimeSpan? pollInterval = null)
    {
        _settingsStore = settingsStore;
        _isFullscreenOverride = isFullscreen;
        _utcNow = utcNow ?? (() => DateTimeOffset.UtcNow);
        _delayAsync = delayAsync ?? Task.Delay;
        _pollInterval = pollInterval is { } p && p > TimeSpan.Zero ? p : TimeSpan.FromSeconds(2);
    }

    public bool IsKeepAwakeActive => _keepAwakeActive;

    public bool IsFullscreenAppActive()
    {
        if (_isFullscreenOverride is not null)
        {
            return _isFullscreenOverride();
        }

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
        string? lastReason = null;
        void ReportReason(string? reason)
        {
            if (!string.Equals(lastReason, reason, StringComparison.Ordinal))
            {
                lastReason = reason;
                setWaitingFor(reason);
            }
        }

        setWaitingFor(null);

        while (!ct.IsCancellationRequested)
        {
            var settings = _settingsStore.Load();
            if (settings.PauseOnFullscreen && IsFullscreenAppActive())
            {
                ReportReason("fullscreen");
                await _delayAsync(_pollInterval, ct).ConfigureAwait(false);
                continue;
            }

            ReportReason(null);

            if (settings.MaxImagesPerMinute > 0 && _lastImageUtc != DateTimeOffset.MinValue)
            {
                var interval = TimeSpan.FromMinutes(1.0 / settings.MaxImagesPerMinute);
                var elapsed = _utcNow() - _lastImageUtc;
                if (elapsed < interval)
                {
                    var remaining = interval - elapsed;
                    var slice = remaining > _pollInterval ? _pollInterval : remaining;
                    await _delayAsync(slice, ct).ConfigureAwait(false);
                    continue;
                }
            }

            _lastImageUtc = _utcNow();
            return;
        }

        ct.ThrowIfCancellationRequested();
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
