using System.Diagnostics;
using System.Drawing;
using Seiri.Bridge.UI;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Full tray icon application context managing Pair, Devices, Queue, Settings windows,
/// live status tooltips, toast notifications, and --settings second-instance wakeups.
/// </summary>
public sealed class TrayApplicationContext : ApplicationContext
{
    public const string ShowSettingsEventName = @"Local\Seiri.Bridge.ShowSettings";
    public const string ShowQueueEventName = @"Local\Seiri.Bridge.ShowQueue";

    private readonly BridgeController _controller;
    private readonly Icon _baseIcon;
    private readonly NotifyIcon _notifyIcon;
    private readonly ToolStripMenuItem _statusItem;
    private readonly Control _uiMarshaler;
    private readonly CancellationTokenSource _cts = new();
    private readonly EventWaitHandle _showSettingsEvent;
    private readonly EventWaitHandle _showQueueEvent;
    private readonly System.Windows.Forms.Timer _refreshTimer;

    private PairForm? _pairForm;
    private DevicesForm? _devicesForm;
    private QueueForm? _queueForm;
    private SettingsForm? _settingsForm;
    private bool _publicWarned;
    private bool _firewallChecked;

    public TrayApplicationContext(BridgeController controller, bool openSettingsOnStart = false)
    {
        _controller = controller;
        _uiMarshaler = new Control();
        _ = _uiMarshaler.Handle; // Force HWND creation so BeginInvoke works before any Form is shown.

        _showSettingsEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ShowSettingsEventName);
        _showQueueEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ShowQueueEventName);

        var menu = new ContextMenuStrip();
        _statusItem = new ToolStripMenuItem("Seiri Bridge") { Enabled = false };
        menu.Items.Add(_statusItem);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Pair a phone...", null, (_, _) => ShowPairWindow());
        menu.Items.Add("Devices...", null, (_, _) => ShowDevicesWindow());
        menu.Items.Add("Queue...", null, (_, _) => ShowQueueWindow());
        menu.Items.Add("Settings...", null, (_, _) => ShowSettingsWindow());
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Open Seiri", null, (_, _) => OpenSeiriApp());
        menu.Items.Add("Open backup folder", null, (_, _) => OpenBackupFolder());
        menu.Items.Add("Open logs", null, (_, _) => OpenLogsFolder());
        menu.Items.Add("Quit", null, (_, _) => ExitThread());

        _baseIcon = LoadTrayIcon(controller.Home);
        _notifyIcon = new NotifyIcon
        {
            Icon = _baseIcon,
            Text = "Seiri Bridge",
            ContextMenuStrip = menu,
            Visible = true
        };
        _notifyIcon.DoubleClick += (_, _) => ShowQueueWindow();

        _controller.StatusChanged += OnStatusChanged;
        _controller.Pairing.StateChanged += OnStatusChanged;
        _controller.Engine.StateChanged += OnStatusChanged;
        _controller.Engine.JobFinished += OnJobFinished;
        _controller.Engine.ModelMissing += OnModelMissing;
        _controller.BackupStore.LowDiskWarning += OnBackupLowDisk;
        _controller.Host.JobAwaitingApproval += OnJobAwaitingApproval;

        _refreshTimer = new System.Windows.Forms.Timer { Interval = 3000 };
        _refreshTimer.Tick += async (_, _) => await RefreshStatusAsync();
        _refreshTimer.Start();

        _ = Task.Run(() => ListenForWakeupsAsync(_cts.Token));
        if (openSettingsOnStart)
        {
            ShowSettingsWindow();
        }

        _ = InitializeStartupChecksAsync();
    }

    private static Icon LoadTrayIcon(HomeResolver home)
    {
        try
        {
            var candidates = new[]
            {
                Path.Combine(AppContext.BaseDirectory, "Assets", "AppIcon.ico"),
                Path.Combine(home.Root, "Assets", "AppIcon.ico")
            };
            foreach (var path in candidates)
            {
                if (File.Exists(path))
                {
                    return new Icon(path);
                }
            }
        }
        catch
        {
        }

        return SystemIcons.Application;
    }

    private async Task InitializeStartupChecksAsync()
    {
        try
        {
            await RefreshStatusAsync();

            if (!_firewallChecked)
            {
                _firewallChecked = true;
                var settings = _controller.SettingsStore.Load();
                if (settings.Enabled)
                {
                    CheckNetworkAndFirewallOnce(settings.Port);
                }
            }
        }
        catch (Exception ex)
        {
            AppLog.Error("InitializeStartupChecksAsync", ex);
        }
    }

    private void CheckNetworkAndFirewallOnce(int port)
    {
        if (!_publicWarned && NetworkHelper.IsActiveNetworkPublic())
        {
            _publicWarned = true;
            ShowBalloon(
                "Network set to Public",
                "Windows is on a Public network profile. Switch it to Private in Windows Settings so your phone can connect.",
                ToolTipIcon.Warning);
        }

        var exe = Environment.ProcessPath ?? Path.Combine(AppContext.BaseDirectory, "Seiri.Bridge.exe");
        var fw = NetworkHelper.CheckFirewallRule(exe, port);
        if (fw == FirewallRuleStatus.Missing)
        {
            ShowBalloon(
                "Windows Firewall rule missing",
                "Open Seiri Bridge Settings → Models & Firewall → Fix Windows Firewall rule.",
                ToolTipIcon.Info);
        }
    }

    private async Task ListenForWakeupsAsync(CancellationToken ct)
    {
        var handles = new WaitHandle[] { _showSettingsEvent, _showQueueEvent, ct.WaitHandle };
        while (!ct.IsCancellationRequested)
        {
            try
            {
                var idx = WaitHandle.WaitAny(handles);
                if (idx == 0)
                {
                    MarshalToUi(ShowSettingsWindow);
                }
                else if (idx == 1)
                {
                    MarshalToUi(ShowQueueWindow);
                }
                else
                {
                    break;
                }
            }
            catch
            {
                break;
            }
        }
    }

    private void OnStatusChanged() => MarshalToUi(async () => await RefreshStatusAsync());

    private async Task RefreshStatusAsync()
    {
        try
        {
            var settings = _controller.SettingsStore.Load();
            var jobs = await _controller.JobStore.ListJobsAsync(10);
            var active = jobs.FirstOrDefault(j => !JobStates.IsTerminal(j.State));
            var waiting = _controller.TaggerHost.WaitingFor;

            string statusText;
            Icon icon = _baseIcon;

            if (!string.IsNullOrEmpty(_controller.LastHostError))
            {
                statusText = $"Error: {_controller.LastHostError}";
                icon = SystemIcons.Error;
            }
            else if (_controller.Pairing.IsPairingOpen)
            {
                statusText = "Pairing open (waiting for phone)";
                icon = SystemIcons.Information;
            }
            else if (active is not null)
            {
                var pct = active.Total > 0 ? (int)Math.Round(100.0 * active.Tagged / active.Total) : 0;
                statusText = !string.IsNullOrEmpty(waiting)
                    ? $"Paused ({waiting}) · {pct}%"
                    : $"Tagging for {active.DeviceName} · {pct}%";
                if (!string.IsNullOrEmpty(waiting))
                {
                    icon = SystemIcons.Warning;
                }
            }
            else if (!settings.Enabled)
            {
                statusText = "Disabled (enable in Settings or Pair a phone)";
            }
            else
            {
                statusText = _controller.Host.IsListening
                    ? $"Listening on port {_controller.Host.ActualPort} (Idle)"
                    : "Idle";
            }

            _statusItem.Text = statusText;
            var tooltip = $"Seiri Bridge — {statusText}";
            _notifyIcon.Text = tooltip.Length > 63 ? tooltip[..63] : tooltip;
            _notifyIcon.Icon = icon;
        }
        catch
        {
        }
    }

    private void OnJobFinished(JobStatusInfo status)
    {
        var text = $"Tagged {status.Counts.Tagged}/{status.Counts.Total}";
        if (status.Counts.Failed > 0)
        {
            text += $", {status.Counts.Failed} failed";
        }

        ShowBalloon("Phone tagging finished", text, status.Counts.Failed > 0 ? ToolTipIcon.Warning : ToolTipIcon.Info);
    }

    private void OnModelMissing(string msg) =>
        ShowBalloon("Tagger model missing", msg, ToolTipIcon.Warning);

    private void OnBackupLowDisk(string msg) =>
        ShowBalloon("Backup paused — low disk space", msg, ToolTipIcon.Warning);

    private void OnJobAwaitingApproval(string jobId, JobSummaryRow? row) =>
        ShowBalloon(
            "Phone job awaiting approval",
            $"{row?.DeviceName ?? "A paired phone"} submitted a job. Open Queue… to approve.",
            ToolTipIcon.Info);

    private void ShowBalloon(string title, string text, ToolTipIcon icon) =>
        MarshalToUi(() => _notifyIcon.ShowBalloonTip(5000, title, text, icon));

    public void ShowPairWindow()
    {
        if (_pairForm is { IsDisposed: false })
        {
            ActivateForm(_pairForm);
            return;
        }

        _pairForm = new PairForm(_controller);
        _pairForm.FormClosed += (_, _) => _pairForm = null;
        _pairForm.Show();
    }

    public void ShowDevicesWindow()
    {
        if (_devicesForm is { IsDisposed: false })
        {
            ActivateForm(_devicesForm);
            return;
        }

        _devicesForm = new DevicesForm(_controller);
        _devicesForm.FormClosed += (_, _) => _devicesForm = null;
        _devicesForm.Show();
    }

    public void ShowQueueWindow()
    {
        if (_queueForm is { IsDisposed: false })
        {
            ActivateForm(_queueForm);
            return;
        }

        _queueForm = new QueueForm(_controller);
        _queueForm.FormClosed += (_, _) => _queueForm = null;
        _queueForm.Show();
    }

    public void ShowSettingsWindow()
    {
        if (_settingsForm is { IsDisposed: false })
        {
            ActivateForm(_settingsForm);
            return;
        }

        _settingsForm = new SettingsForm(_controller);
        _settingsForm.FormClosed += (_, _) => _settingsForm = null;
        _settingsForm.Show();
    }

    private static void ActivateForm(Form form)
    {
        if (form.WindowState == FormWindowState.Minimized)
        {
            form.WindowState = FormWindowState.Normal;
        }

        form.Show();
        form.BringToFront();
        form.Activate();
    }

    private void OpenSeiriApp()
    {
        try
        {
            var seiriExe = Path.Combine(_controller.Home.Root, "Seiri.exe");
            if (!File.Exists(seiriExe))
            {
                seiriExe = Path.Combine(AppContext.BaseDirectory, "Seiri.exe");
            }

            if (File.Exists(seiriExe))
            {
                Process.Start(new ProcessStartInfo { FileName = seiriExe, UseShellExecute = true });
            }
            else
            {
                ShowBalloon("Seiri app not found", "Place Seiri.Bridge.exe in the same folder as Seiri.exe.", ToolTipIcon.Info);
            }
        }
        catch (Exception ex)
        {
            AppLog.Error("OpenSeiriApp", ex);
        }
    }

    private void OpenBackupFolder()
    {
        try
        {
            var settings = _controller.SettingsStore.Load();
            if (string.IsNullOrWhiteSpace(settings.BackupRoot))
            {
                ShowBalloon("Backup folder not set", "Choose a backup root folder in Settings → Storage & Backup.", ToolTipIcon.Info);
                ShowSettingsWindow();
                return;
            }

            Directory.CreateDirectory(settings.BackupRoot);
            Process.Start(new ProcessStartInfo
            {
                FileName = settings.BackupRoot,
                UseShellExecute = true
            });
        }
        catch (Exception ex)
        {
            AppLog.Error("OpenBackupFolder", ex);
        }
    }

    private void OpenLogsFolder()
    {
        try
        {
            Directory.CreateDirectory(_controller.Home.BridgeLogsDirectory);
            Process.Start(new ProcessStartInfo
            {
                FileName = _controller.Home.BridgeLogsDirectory,
                UseShellExecute = true
            });
        }
        catch
        {
        }
    }

    private void MarshalToUi(Action action)
    {
        if (_cts.IsCancellationRequested || _uiMarshaler.IsDisposed || !_uiMarshaler.IsHandleCreated)
        {
            return;
        }

        try
        {
            _uiMarshaler.BeginInvoke(action);
        }
        catch
        {
        }
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            _cts.Cancel();
            _refreshTimer.Stop();
            _refreshTimer.Dispose();

            _controller.StatusChanged -= OnStatusChanged;
            _controller.Pairing.StateChanged -= OnStatusChanged;
            _controller.Engine.StateChanged -= OnStatusChanged;
            _controller.Engine.JobFinished -= OnJobFinished;
            _controller.Engine.ModelMissing -= OnModelMissing;
            _controller.BackupStore.LowDiskWarning -= OnBackupLowDisk;
            _controller.Host.JobAwaitingApproval -= OnJobAwaitingApproval;

            _notifyIcon.Visible = false;
            _notifyIcon.Dispose();
            _showSettingsEvent.Dispose();
            _showQueueEvent.Dispose();
            _uiMarshaler.Dispose();
            _cts.Dispose();
        }

        base.Dispose(disposing);
    }
}
