using System.Net.NetworkInformation;
using Microsoft.Win32;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Coordinates BridgeHost, JobEngine, PairingService, CertStore, Discovery, and settings persistence.
/// </summary>
public sealed class BridgeController : IAsyncDisposable
{
    private const string RunRegistryKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string RunValueName = "SeiriBridge";

    private readonly SemaphoreSlim _lifecycleGate = new(1, 1);
    private bool _disposed;

    public BridgeController(HomeResolver home, IDiscoveryAdvertiser? discovery = null)
    {
        Home = home;
        SettingsStore = new BridgeSettingsStore(home);
        AppSettingsReader = new BridgeAppSettingsReader(home);
        CertStore = CertStore.LoadOrCreate(home);
        JobStore = new JobStore(home.BridgeDbPath);

        var settings = SettingsStore.Load();
        Spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
        TaggerHost = new BridgeTaggerHost(home, SettingsStore, AppSettingsReader);
        Engine = new JobEngine(home, SettingsStore, JobStore, Spool, TaggerHost);
        BackupStore = new BackupStore(SettingsStore, AppSettingsReader, JobStore, Spool);
        Pairing = new PairingService(CertStore, JobStore, SettingsStore);
        Host = new BridgeHost(home, SettingsStore, CertStore, JobStore, Spool, Engine, Pairing, BackupStore);
        Discovery = discovery ?? new WindowsMdnsAdvertiser();

        Engine.ItemTagged += OnEngineItemTagged;
        NetworkChange.NetworkAddressChanged += OnNetworkAddressChanged;
    }

    public HomeResolver Home { get; }
    public BridgeSettingsStore SettingsStore { get; }
    public BridgeAppSettingsReader AppSettingsReader { get; }
    public CertStore CertStore { get; }
    public JobStore JobStore { get; }
    public SpoolManager Spool { get; }
    public BridgeTaggerHost TaggerHost { get; }
    public JobEngine Engine { get; }
    public BackupStore BackupStore { get; }
    public PairingService Pairing { get; }
    public BridgeHost Host { get; }
    public IDiscoveryAdvertiser Discovery { get; }

    public event Action? StatusChanged;
    public string? LastHostError { get; private set; }

    public async Task StartAsync(CancellationToken ct = default)
    {
        await Engine.StartAsync(ct).ConfigureAwait(false);
        await ApplyListenerStateAsync(ct).ConfigureAwait(false);
    }

    public async Task ApplySettingsAsync(BridgeSettings updated, CancellationToken ct = default)
    {
        SettingsStore.Save(updated);
        SyncStartWithWindows(updated.StartWithWindows);
        await ApplyListenerStateAsync(ct).ConfigureAwait(false);
        StatusChanged?.Invoke();
    }

    public async Task EnsureEnabledForPairingAsync(CancellationToken ct = default)
    {
        var settings = SettingsStore.Load();
        if (!settings.Enabled)
        {
            settings.Enabled = true;
            SettingsStore.Save(settings);
        }

        await ApplyListenerStateAsync(ct).ConfigureAwait(false);
        StatusChanged?.Invoke();
    }

    public async Task ApplyListenerStateAsync(CancellationToken ct = default)
    {
        await _lifecycleGate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var settings = SettingsStore.Load();
            if (!settings.Enabled)
            {
                await Discovery.StopAsync().ConfigureAwait(false);
                await Host.StopAsync().ConfigureAwait(false);
                LastHostError = null;
                return;
            }

            if (Host.IsListening && Host.ActualPort == settings.Port)
            {
                return;
            }

            await Discovery.StopAsync().ConfigureAwait(false);
            await Host.StopAsync().ConfigureAwait(false);

            try
            {
                await Host.StartAsync(settings.Port, ct).ConfigureAwait(false);
                await Discovery.StartAsync(Host.BridgeId, Host.BridgeName, Host.ActualPort, CertStore.SpkiFingerprintShort, ct)
                    .ConfigureAwait(false);
                LastHostError = null;
            }
            catch (Exception ex)
            {
                LastHostError = ex.Message;
                AppLog.Error("BridgeHost start failed", ex);
            }
        }
        finally
        {
            _lifecycleGate.Release();
            StatusChanged?.Invoke();
        }
    }

    private void OnEngineItemTagged(QueuedWorkItem item)
    {
        _ = Task.Run(async () =>
        {
            try
            {
                await BackupStore.SyncSidecarAfterTaggingAsync(item.JobId, item.DeviceId, item.ItemKey).ConfigureAwait(false);
            }
            catch (Exception ex)
            {
                AppLog.Error($"Sync backup sidecar {item.ItemKey}", ex);
            }
        });
    }

    private void OnNetworkAddressChanged(object? sender, EventArgs e)
    {
        _ = Task.Run(async () =>
        {
            if (_disposed)
            {
                return;
            }

            try
            {
                await _lifecycleGate.WaitAsync().ConfigureAwait(false);
                try
                {
                    if (!_disposed && Host.IsListening)
                    {
                        await Discovery.StopAsync().ConfigureAwait(false);
                        await Discovery.StartAsync(Host.BridgeId, Host.BridgeName, Host.ActualPort, CertStore.SpkiFingerprintShort)
                            .ConfigureAwait(false);
                    }
                }
                finally
                {
                    _lifecycleGate.Release();
                }

                if (!_disposed)
                {
                    StatusChanged?.Invoke();
                }
            }
            catch (ObjectDisposedException)
            {
            }
            catch (Exception ex)
            {
                AppLog.Error("NetworkAddressChanged", ex);
            }
        });
    }

    private void SyncStartWithWindows(bool enabled)
    {
        if (!OperatingSystem.IsWindows())
        {
            return;
        }

        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(RunRegistryKey, writable: true)
                ?? Registry.CurrentUser.CreateSubKey(RunRegistryKey, writable: true);
            if (key is null)
            {
                return;
            }

            if (enabled)
            {
                var exe = Environment.ProcessPath ?? Path.Combine(AppContext.BaseDirectory, "Seiri.Bridge.exe");
                key.SetValue(RunValueName, $"\"{exe}\" --home \"{Home.Root}\"");
            }
            else
            {
                key.DeleteValue(RunValueName, throwOnMissingValue: false);
            }
        }
        catch (Exception ex)
        {
            AppLog.Error("SyncStartWithWindows", ex);
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        Engine.ItemTagged -= OnEngineItemTagged;
        NetworkChange.NetworkAddressChanged -= OnNetworkAddressChanged;
        await Discovery.DisposeAsync().ConfigureAwait(false);
        await Host.DisposeAsync().ConfigureAwait(false);
        await Engine.DisposeAsync().ConfigureAwait(false);
        CertStore.Dispose();
        _lifecycleGate.Dispose();
    }
}
