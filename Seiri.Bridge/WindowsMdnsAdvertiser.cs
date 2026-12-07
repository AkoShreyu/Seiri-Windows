using System.Net;
using System.Runtime.InteropServices;
using System.Text;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Advertises _seiribridge._tcp over Windows native mDNS / DNS-SD (dnsapi.dll, Windows 10 2004+).
/// Falls back to a logged no-op on unsupported OS builds without failing host startup.
/// </summary>
public sealed class WindowsMdnsAdvertiser : IDiscoveryAdvertiser
{
    public const string ServiceType = "_seiribridge._tcp.local";
    private const uint DnsQueryRequestVersion1 = 1;
    private const uint DnsRequestPending = 9506; // DNS_REQUEST_PENDING (0x2522)

    // Pin a single process-lifetime delegate so async Windows DNS-SD callbacks can never hit a collected delegate.
    private static readonly DnsServiceRegisterComplete StaticCallback = OnStaticRegistrationComplete;

    private readonly SemaphoreSlim _gate = new(1, 1);
    private RegistrationState? _active;
    private bool _disposed;

    public bool IsAdvertising => _active is not null;

    public static string BuildInstanceName(string? displayName)
    {
        var label = SanitizeDnsLabel(
            string.IsNullOrWhiteSpace(displayName) ? Environment.MachineName : displayName,
            fallback: "seiri-bridge");
        return $"{label}.{ServiceType}";
    }

    public static string BuildHostName(string? hostName = null)
    {
        var raw = string.IsNullOrWhiteSpace(hostName) ? ResolveLocalHostLabel() : hostName.Trim();
        if (raw.EndsWith(".local.", StringComparison.OrdinalIgnoreCase))
        {
            raw = raw[..^".local.".Length];
        }
        else if (raw.EndsWith(".local", StringComparison.OrdinalIgnoreCase))
        {
            raw = raw[..^".local".Length];
        }

        var label = SanitizeDnsLabel(raw, fallback: "localhost");
        return $"{label}.local";
    }

    public static (string[] Keys, string[] Values) BuildTxtEntries(
        string bridgeId,
        string displayName,
        string shortFingerprint)
    {
        var cleanName = string.IsNullOrWhiteSpace(displayName) ? Environment.MachineName : displayName.Trim();
        if (cleanName.Length > 64)
        {
            cleanName = cleanName[..64];
        }

        var fp = (shortFingerprint ?? string.Empty).Trim().ToLowerInvariant();
        if (fp.Length > 8)
        {
            fp = fp[..8];
        }

        return (
            ["v", "id", "name", "fp"],
            ["1", bridgeId ?? string.Empty, cleanName, fp]);
    }

    public async Task StartAsync(
        string bridgeId,
        string displayName,
        int port,
        string shortFingerprint,
        CancellationToken ct = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        ArgumentOutOfRangeException.ThrowIfLessThanOrEqual(port, 0);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(port, ushort.MaxValue);

        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            StopLocked();

            if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 19041))
            {
                AppLog.Write("mDNS advertisement skipped: requires Windows 10 2004 (build 19041) or later.");
                return;
            }

            var instanceName = BuildInstanceName(displayName);
            var hostName = BuildHostName();
            var (keys, values) = BuildTxtEntries(bridgeId, displayName, shortFingerprint);

            try
            {
                var pInstance = NativeMethods.DnsServiceConstructInstance(
                    instanceName,
                    hostName,
                    IntPtr.Zero,
                    IntPtr.Zero,
                    (ushort)port,
                    0,
                    0,
                    (uint)keys.Length,
                    keys,
                    values);

                if (pInstance == IntPtr.Zero)
                {
                    var err = Marshal.GetLastWin32Error();
                    AppLog.Write($"mDNS DnsServiceConstructInstance returned null (win32={err}).");
                    return;
                }

                var state = new RegistrationState(pInstance);
                var handle = GCHandle.Alloc(state);
                state.SelfHandle = handle;

                var callbackPtr = Marshal.GetFunctionPointerForDelegate(StaticCallback);
                state.Request = new DNS_SERVICE_REGISTER_REQUEST
                {
                    Version = DnsQueryRequestVersion1,
                    InterfaceIndex = 0,
                    pServiceInstance = pInstance,
                    pRegisterCompletionCallback = callbackPtr,
                    pQueryContext = GCHandle.ToIntPtr(handle),
                    hCredentials = IntPtr.Zero,
                    unicastEnabled = false
                };

                var status = NativeMethods.DnsServiceRegister(ref state.Request, IntPtr.Zero);
                if (status is not 0 and not DnsRequestPending)
                {
                    AppLog.Write($"mDNS DnsServiceRegister returned status {status}; manual IP still works.");
                    state.FreeResources();
                    return;
                }

                _active = state;
                AppLog.Write($"mDNS advertising '{instanceName}' on port {port} (status={status}).");
            }
            catch (EntryPointNotFoundException ex)
            {
                AppLog.Error("mDNS DnsServiceRegister unavailable", ex);
            }
            catch (DllNotFoundException ex)
            {
                AppLog.Error("mDNS dnsapi.dll unavailable", ex);
            }
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task StopAsync()
    {
        if (_disposed)
        {
            return;
        }

        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            StopLocked();
        }
        finally
        {
            _gate.Release();
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            StopLocked();
        }
        finally
        {
            _gate.Release();
            _gate.Dispose();
        }
    }

    private void StopLocked()
    {
        var state = _active;
        _active = null;
        if (state is null)
        {
            return;
        }

        Volatile.Write(ref state.Deregistering, true);
        try
        {
            var status = NativeMethods.DnsServiceDeRegister(ref state.Request, IntPtr.Zero);
            if (status is DnsRequestPending)
            {
                // Give Windows a brief moment to complete the async deregister callback; otherwise the callback frees state when it fires.
                state.DeRegisterCompleted.Task.Wait(TimeSpan.FromMilliseconds(200));
            }
            else
            {
                if (status != 0)
                {
                    AppLog.Write($"mDNS DnsServiceDeRegister returned status {status}.");
                }

                state.FreeResources();
            }
        }
        catch (Exception ex) when (ex is EntryPointNotFoundException or DllNotFoundException)
        {
            AppLog.Error("mDNS DnsServiceDeRegister unavailable", ex);
            state.FreeResources();
        }
    }

    private static void OnStaticRegistrationComplete(uint status, IntPtr pQueryContext, IntPtr pInstance)
    {
        RegistrationState? state = null;
        if (pQueryContext != IntPtr.Zero)
        {
            try
            {
                var handle = GCHandle.FromIntPtr(pQueryContext);
                if (handle.IsAllocated)
                {
                    state = handle.Target as RegistrationState;
                }
            }
            catch
            {
            }
        }

        if (status != 0)
        {
            AppLog.Write($"mDNS registration callback finished with status {status}.");
        }

        if (pInstance != IntPtr.Zero && (state is null || pInstance != state.ServiceInstance))
        {
            try
            {
                NativeMethods.DnsServiceFreeInstance(pInstance);
            }
            catch
            {
            }
        }

        if (state is not null && Volatile.Read(ref state.Deregistering))
        {
            state.DeRegisterCompleted.TrySetResult();
            state.FreeResources();
        }
    }

    private static string ResolveLocalHostLabel()
    {
        try
        {
            var host = Dns.GetHostName();
            if (!string.IsNullOrWhiteSpace(host))
            {
                return host;
            }
        }
        catch
        {
        }

        return Environment.MachineName;
    }

    private static string SanitizeDnsLabel(string input, string fallback)
    {
        var sb = new StringBuilder(input.Length);
        foreach (var ch in input.Trim())
        {
            if (char.IsControl(ch) || ch == '.')
            {
                sb.Append('-');
            }
            else
            {
                sb.Append(ch);
            }
        }

        var result = sb.ToString().Trim();
        if (string.IsNullOrEmpty(result))
        {
            result = fallback;
        }

        // DNS labels are capped at 63 UTF-8 octets.
        while (Encoding.UTF8.GetByteCount(result) > 63 && result.Length > 1)
        {
            result = result[..^1];
        }

        return result;
    }

    private sealed class RegistrationState(IntPtr serviceInstance)
    {
        public IntPtr ServiceInstance { get; } = serviceInstance;
        public GCHandle SelfHandle;
        public DNS_SERVICE_REGISTER_REQUEST Request;
        public bool Deregistering;
        public TaskCompletionSource DeRegisterCompleted { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private int _freed;

        public void FreeResources()
        {
            if (Interlocked.Exchange(ref _freed, 1) != 0)
            {
                return;
            }

            try
            {
                if (ServiceInstance != IntPtr.Zero)
                {
                    NativeMethods.DnsServiceFreeInstance(ServiceInstance);
                }
            }
            catch
            {
            }

            try
            {
                if (SelfHandle.IsAllocated)
                {
                    SelfHandle.Free();
                }
            }
            catch
            {
            }
        }
    }

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate void DnsServiceRegisterComplete(
        uint status,
        IntPtr pQueryContext,
        IntPtr pInstance);

    [StructLayout(LayoutKind.Sequential)]
    private struct DNS_SERVICE_REGISTER_REQUEST
    {
        public uint Version;
        public uint InterfaceIndex;
        public IntPtr pServiceInstance;
        public IntPtr pRegisterCompletionCallback;
        public IntPtr pQueryContext;
        public IntPtr hCredentials;
        [MarshalAs(UnmanagedType.Bool)]
        public bool unicastEnabled;
    }

    private static class NativeMethods
    {
        private const string DllName = "dnsapi.dll";

        [DllImport(DllName, CharSet = CharSet.Unicode, SetLastError = true)]
        public static extern IntPtr DnsServiceConstructInstance(
            string pServiceName,
            string pHostName,
            IntPtr pIp4,
            IntPtr pIp6,
            ushort wPort,
            ushort wPriority,
            ushort wWeight,
            uint dwPropertiesCount,
            [In] string[]? keys,
            [In] string[]? values);

        [DllImport(DllName, CharSet = CharSet.Unicode, SetLastError = true)]
        public static extern uint DnsServiceRegister(
            ref DNS_SERVICE_REGISTER_REQUEST pRequest,
            IntPtr pCancel);

        [DllImport(DllName, CharSet = CharSet.Unicode, SetLastError = true)]
        public static extern uint DnsServiceDeRegister(
            ref DNS_SERVICE_REGISTER_REQUEST pRequest,
            IntPtr pCancel);

        [DllImport(DllName, CharSet = CharSet.Unicode, SetLastError = true)]
        public static extern void DnsServiceFreeInstance(IntPtr pInstance);
    }
}
