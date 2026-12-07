using System.Diagnostics;
using System.Drawing;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;

namespace Seiri.Bridge.UI;

/// <summary>
/// Full PC-side phone tagging settings editor covering every key in §6.10.
/// Edits &lt;home&gt;/bridge.json only; never writes settings.json.
/// </summary>
public sealed class SettingsForm : Form
{
    private readonly BridgeController _controller;

    private CheckBox _enabledChk = null!;
    private CheckBox _startWithWindowsChk = null!;
    private NumericUpDown _portNum = null!;
    private CheckBox _allowTailscaleChk = null!;
    private ComboBox _retagPolicyCmb = null!;
    private ComboBox _logLevelCmb = null!;

    private CheckBox _pauseFullscreenChk = null!;
    private CheckBox _lowPriorityChk = null!;
    private CheckBox _keepAwakeChk = null!;
    private NumericUpDown _maxImagesPerMinNum = null!;
    private NumericUpDown _idleUnloadMinNum = null!;

    private CheckBox _backupEnabledChk = null!;
    private TextBox _backupRootBox = null!;
    private NumericUpDown _backupMinFreeGbNum = null!;
    private CheckBox _deleteSpoolAfterAckChk = null!;
    private NumericUpDown _expireJobsDaysNum = null!;
    private NumericUpDown _resultCacheDaysNum = null!;
    private NumericUpDown _spoolCapGbNum = null!;
    private TextBox _spoolDirBox = null!;

    private CheckBox _inheritModelsChk = null!;
    private CheckBox _cpuOverrideChk = null!;
    private Label _inheritedModelsLbl = null!;
    private Label _firewallStatusLbl = null!;
    private Button _fixFirewallBtn = null!;
    private Button _downloadModelBtn = null!;
    private Label _downloadStatusLbl = null!;

    public SettingsForm(BridgeController controller)
    {
        _controller = controller;
        Text = "Seiri Bridge Settings";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(560, 520);

        BuildUi();
        LoadValues();
    }

    private void BuildUi()
    {
        var tabs = new TabControl { Dock = DockStyle.Fill };

        // Tab 1: General
        var generalPage = new TabPage("General") { Padding = new Padding(12) };
        var genPanel = CreateGrid(2);
        _enabledChk = new CheckBox { Text = "Enable phone tagging server (accept LAN jobs)", AutoSize = true };
        _startWithWindowsChk = new CheckBox { Text = "Start Seiri Bridge with Windows", AutoSize = true };
        _portNum = new NumericUpDown { Minimum = 1024, Maximum = 65535, Width = 100 };
        _allowTailscaleChk = new CheckBox { Text = "Allow Tailscale CGNAT (100.64.0.0/10)", AutoSize = true };
        _retagPolicyCmb = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Width = 140 };
        _retagPolicyCmb.Items.AddRange(["merge", "replace"]);
        _logLevelCmb = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Width = 140 };
        _logLevelCmb.Items.AddRange(["info", "debug", "warn"]);

        AddSpanRow(genPanel, _enabledChk);
        AddSpanRow(genPanel, _startWithWindowsChk);
        AddLabeledRow(genPanel, "HTTPS Port:", _portNum);
        AddSpanRow(genPanel, _allowTailscaleChk);
        AddLabeledRow(genPanel, "Backup re-tag policy:", _retagPolicyCmb);
        AddLabeledRow(genPanel, "Log level:", _logLevelCmb);

        var openFolderBtn = new Button { Text = "Open settings folder", AutoSize = true };
        openFolderBtn.Click += (_, _) => OpenFolder(_controller.Home.Root);
        var devicesBtn = new Button { Text = "Manage devices…", AutoSize = true };
        devicesBtn.Click += (_, _) =>
        {
            using var dlg = new DevicesForm(_controller);
            dlg.ShowDialog(this);
        };
        var rowBtns = new FlowLayoutPanel { AutoSize = true };
        rowBtns.Controls.Add(devicesBtn);
        rowBtns.Controls.Add(openFolderBtn);
        AddSpanRow(genPanel, rowBtns);
        generalPage.Controls.Add(genPanel);

        // Tab 2: Performance & Power
        var perfPage = new TabPage("GPU & Power") { Padding = new Padding(12) };
        var perfPanel = CreateGrid(2);
        _pauseFullscreenChk = new CheckBox { Text = "Pause while a fullscreen game/app is running", AutoSize = true };
        _lowPriorityChk = new CheckBox { Text = "Run tagger worker at BelowNormal priority", AutoSize = true };
        _keepAwakeChk = new CheckBox { Text = "Keep PC awake while jobs are queued or running", AutoSize = true };
        _maxImagesPerMinNum = new NumericUpDown { Minimum = 0, Maximum = 600, Width = 100 };
        _idleUnloadMinNum = new NumericUpDown { Minimum = 1, Maximum = 120, Width = 100 };

        AddSpanRow(perfPanel, _pauseFullscreenChk);
        AddSpanRow(perfPanel, _lowPriorityChk);
        AddSpanRow(perfPanel, _keepAwakeChk);
        AddLabeledRow(perfPanel, "Max images/min (0 = unlimited):", _maxImagesPerMinNum);
        AddLabeledRow(perfPanel, "Unload worker after idle (min):", _idleUnloadMinNum);
        perfPage.Controls.Add(perfPanel);

        // Tab 3: Storage & Backup
        var storagePage = new TabPage("Storage & Backup") { Padding = new Padding(12) };
        var storPanel = CreateGrid(2);
        _backupEnabledChk = new CheckBox { Text = "Allow backups from phones (requires per-device toggle)", AutoSize = true };
        _backupRootBox = new TextBox { Width = 270 };
        var browseBackupBtn = new Button { Text = "Browse…", AutoSize = true };
        browseBackupBtn.Click += (_, _) => PickFolder(_backupRootBox);
        var backupRow = new FlowLayoutPanel { AutoSize = true, Margin = new Padding(0) };
        backupRow.Controls.Add(_backupRootBox);
        backupRow.Controls.Add(browseBackupBtn);

        _backupMinFreeGbNum = new NumericUpDown { Minimum = 1, Maximum = 500, Width = 100 };
        _deleteSpoolAfterAckChk = new CheckBox { Text = "Delete spool files after phone acknowledges results", AutoSize = true };
        _expireJobsDaysNum = new NumericUpDown { Minimum = 1, Maximum = 365, Width = 100 };
        _resultCacheDaysNum = new NumericUpDown { Minimum = 1, Maximum = 365, Width = 100 };
        _spoolCapGbNum = new NumericUpDown { Minimum = 1, Maximum = 200, Width = 100 };
        _spoolDirBox = new TextBox { Width = 270, PlaceholderText = "(default: <home>/bridge/spool)" };
        var browseSpoolBtn = new Button { Text = "Browse…", AutoSize = true };
        browseSpoolBtn.Click += (_, _) => PickFolder(_spoolDirBox);
        var spoolRow = new FlowLayoutPanel { AutoSize = true, Margin = new Padding(0) };
        spoolRow.Controls.Add(_spoolDirBox);
        spoolRow.Controls.Add(browseSpoolBtn);

        AddSpanRow(storPanel, _backupEnabledChk);
        AddLabeledRow(storPanel, "Backup root folder:", backupRow);
        AddLabeledRow(storPanel, "Min free disk for backup (GB):", _backupMinFreeGbNum);
        AddSpanRow(storPanel, _deleteSpoolAfterAckChk);
        AddLabeledRow(storPanel, "Expire jobs after (days):", _expireJobsDaysNum);
        AddLabeledRow(storPanel, "Result cache retention (days):", _resultCacheDaysNum);
        AddLabeledRow(storPanel, "Spool cap (GB):", _spoolCapGbNum);
        AddLabeledRow(storPanel, "Spool directory:", spoolRow);
        storagePage.Controls.Add(storPanel);

        // Tab 4: Models & Network
        var netPage = new TabPage("Models & Firewall") { Padding = new Padding(12) };
        var netPanel = CreateGrid(1);
        _inheritModelsChk = new CheckBox { Text = "Inherit enabled models & thresholds read-only from Seiri settings.json", AutoSize = true };
        _cpuOverrideChk = new CheckBox { Text = "Use CPU for phone jobs (override DirectML)", AutoSize = true };
        _inheritedModelsLbl = new Label { AutoSize = true, MaximumSize = new Size(500, 0), ForeColor = SystemColors.GrayText };

        _firewallStatusLbl = new Label { AutoSize = true, MaximumSize = new Size(500, 0) };
        _fixFirewallBtn = new Button { Text = "Fix Windows Firewall rule", AutoSize = true };
        _fixFirewallBtn.Click += (_, _) => FixFirewall();

        _downloadModelBtn = new Button
        {
            Text = "Download default model (WD SwinV2 v3, ~450 MB)",
            AutoSize = true,
            Visible = _controller.Home.IsStandalone
        };
        _downloadModelBtn.Click += async (_, _) => await DownloadDefaultModelAsync();
        _downloadStatusLbl = new Label { AutoSize = true, MaximumSize = new Size(500, 0), Visible = _controller.Home.IsStandalone };

        AddSpanRow(netPanel, _inheritModelsChk);
        AddSpanRow(netPanel, _cpuOverrideChk);
        AddSpanRow(netPanel, _inheritedModelsLbl);
        AddSpanRow(netPanel, _firewallStatusLbl);
        AddSpanRow(netPanel, _fixFirewallBtn);
        AddSpanRow(netPanel, _downloadModelBtn);
        AddSpanRow(netPanel, _downloadStatusLbl);
        netPage.Controls.Add(netPanel);

        tabs.TabPages.Add(generalPage);
        tabs.TabPages.Add(perfPage);
        tabs.TabPages.Add(storagePage);
        tabs.TabPages.Add(netPage);

        var bottomBar = new FlowLayoutPanel
        {
            Dock = DockStyle.Bottom,
            Height = 46,
            Padding = new Padding(8),
            FlowDirection = FlowDirection.RightToLeft
        };
        var cancelBtn = new Button { Text = "Cancel", AutoSize = true, DialogResult = DialogResult.Cancel };
        var saveBtn = new Button { Text = "Save", AutoSize = true };
        saveBtn.Click += async (_, _) => await SaveAndCloseAsync();
        bottomBar.Controls.Add(cancelBtn);
        bottomBar.Controls.Add(saveBtn);

        Controls.Add(tabs);
        Controls.Add(bottomBar);
    }

    private void LoadValues()
    {
        var s = _controller.SettingsStore.Load();
        _enabledChk.Checked = s.Enabled;
        _startWithWindowsChk.Checked = s.StartWithWindows;
        _portNum.Value = Math.Clamp(s.Port, 1024, 65535);
        _allowTailscaleChk.Checked = s.AllowTailscale;
        _retagPolicyCmb.SelectedItem = s.RetagPolicy.Equals("replace", StringComparison.OrdinalIgnoreCase) ? "replace" : "merge";
        _logLevelCmb.SelectedItem = s.LogLevel is "debug" or "warn" ? s.LogLevel : "info";

        _pauseFullscreenChk.Checked = s.PauseOnFullscreen;
        _lowPriorityChk.Checked = s.LowPriority;
        _keepAwakeChk.Checked = s.KeepAwakeDuringJobs;
        _maxImagesPerMinNum.Value = Math.Clamp(s.MaxImagesPerMinute, 0, 600);
        _idleUnloadMinNum.Value = Math.Clamp(s.IdleUnloadMinutes, 1, 120);

        _backupEnabledChk.Checked = s.BackupEnabled;
        _backupRootBox.Text = s.BackupRoot;
        _backupMinFreeGbNum.Value = Math.Clamp(s.BackupMinFreeGb, 1, 500);
        _deleteSpoolAfterAckChk.Checked = s.DeleteSpoolAfterAck;
        _expireJobsDaysNum.Value = Math.Clamp(s.ExpireJobsAfterDays, 1, 365);
        _resultCacheDaysNum.Value = Math.Clamp(s.ResultCacheDays, 1, 365);
        _spoolCapGbNum.Value = Math.Clamp(s.SpoolCapGb, 1, 200);
        _spoolDirBox.Text = s.SpoolDirectory;

        _inheritModelsChk.Checked = s.InheritModelsFromApp;
        _cpuOverrideChk.Checked = string.Equals(s.ProviderOverride, "CPU", StringComparison.OrdinalIgnoreCase);

        RefreshModelAndFirewallStatus();
    }

    private void RefreshModelAndFirewallStatus()
    {
        var resolved = _controller.TaggerHost.ResolveCurrentConfig();
        _inheritedModelsLbl.Text = resolved.Models.Count == 0
            ? "Active models: NONE (enable/download a tagger model in Seiri → Settings → Models)"
            : $"Active models ({resolved.EffectiveProvider}, maxTags={resolved.MaxTags}):\n  "
                + string.Join("\n  ", resolved.Models.Select(m => $"{m.Entry.Id} (general={m.GeneralThreshold:0.##}, char={m.CharacterThreshold:0.##})"));

        var exe = Environment.ProcessPath ?? Path.Combine(AppContext.BaseDirectory, "Seiri.Bridge.exe");
        var fw = NetworkHelper.CheckFirewallRule(exe, (int)_portNum.Value);
        var isPublic = NetworkHelper.IsActiveNetworkPublic();
        _firewallStatusLbl.Text = $"Windows Firewall rule ('{NetworkHelper.FirewallRuleName}'): {fw}"
            + (isPublic ? "\nWarning: Active network is Public (switch to Private in Windows Settings)." : string.Empty);
    }

    private void FixFirewall()
    {
        var port = (int)_portNum.Value;
        var confirm = MessageBox.Show(
            this,
            $"Allow Seiri Bridge to accept local network (Private profile) connections on TCP port {port}?\n\nWindows will ask for administrator approval once.",
            "Windows Firewall",
            MessageBoxButtons.OKCancel,
            MessageBoxIcon.Information);
        if (confirm != DialogResult.OK)
        {
            return;
        }

        var exe = Environment.ProcessPath ?? Path.Combine(AppContext.BaseDirectory, "Seiri.Bridge.exe");
        NetworkHelper.InstallOrUpdateFirewallRuleElevated(exe, port);
        RefreshModelAndFirewallStatus();
    }

    private async Task DownloadDefaultModelAsync()
    {
        var entry = ModelCatalog.BuiltIn.First(m => m.Id == "wd-swinv2-tagger-v3");
        _downloadModelBtn.Enabled = false;
        _downloadStatusLbl.Text = "Downloading WD SwinV2 v3...";
        try
        {
            using var downloader = new ModelDownloader(_controller.Home);
            var progress = new Progress<ModelDownloadProgress>(p =>
            {
                if (!IsDisposed)
                {
                    _downloadStatusLbl.Text = p.TotalBytes is > 0
                        ? $"Downloading {p.FileName}: {p.Percent:F0}%"
                        : $"Downloading {p.FileName}: {p.BytesReceived / (1024 * 1024)} MB";
                }
            });
            await downloader.DownloadAsync(entry, progress);
            _downloadStatusLbl.Text = "Downloaded WD SwinV2 v3.";
            RefreshModelAndFirewallStatus();
        }
        catch (Exception ex)
        {
            _downloadStatusLbl.Text = $"Download failed: {ex.Message}";
        }
        finally
        {
            _downloadModelBtn.Enabled = true;
        }
    }

    private async Task SaveAndCloseAsync()
    {
        if (_backupEnabledChk.Checked && string.IsNullOrWhiteSpace(_backupRootBox.Text))
        {
            MessageBox.Show(
                this,
                "Please choose a Backup root folder before enabling phone backups.",
                "Seiri Bridge Settings",
                MessageBoxButtons.OK,
                MessageBoxIcon.Warning);
            return;
        }

        var current = _controller.SettingsStore.Load();
        current.Enabled = _enabledChk.Checked;
        current.StartWithWindows = _startWithWindowsChk.Checked;
        current.Port = (int)_portNum.Value;
        current.AllowTailscale = _allowTailscaleChk.Checked;
        current.RetagPolicy = _retagPolicyCmb.SelectedItem?.ToString() ?? "merge";
        current.LogLevel = _logLevelCmb.SelectedItem?.ToString() ?? "info";

        current.PauseOnFullscreen = _pauseFullscreenChk.Checked;
        current.LowPriority = _lowPriorityChk.Checked;
        current.KeepAwakeDuringJobs = _keepAwakeChk.Checked;
        current.MaxImagesPerMinute = (int)_maxImagesPerMinNum.Value;
        current.IdleUnloadMinutes = (int)_idleUnloadMinNum.Value;

        current.BackupEnabled = _backupEnabledChk.Checked;
        current.BackupRoot = _backupRootBox.Text.Trim();
        current.BackupMinFreeGb = (int)_backupMinFreeGbNum.Value;
        current.DeleteSpoolAfterAck = _deleteSpoolAfterAckChk.Checked;
        current.ExpireJobsAfterDays = (int)_expireJobsDaysNum.Value;
        current.ResultCacheDays = (int)_resultCacheDaysNum.Value;
        current.SpoolCapGb = (int)_spoolCapGbNum.Value;
        current.SpoolDirectory = _spoolDirBox.Text.Trim();

        current.InheritModelsFromApp = _inheritModelsChk.Checked;
        current.ProviderOverride = _cpuOverrideChk.Checked ? "CPU" : null;

        await _controller.ApplySettingsAsync(current);
        DialogResult = DialogResult.OK;
        Close();
    }

    private static TableLayoutPanel CreateGrid(int columns) =>
        new()
        {
            Dock = DockStyle.Fill,
            AutoScroll = true,
            ColumnCount = columns,
            AutoSize = false
        };

    private static void AddSpanRow(TableLayoutPanel panel, Control control)
    {
        control.Margin = new Padding(0, 4, 0, 6);
        panel.RowCount++;
        panel.Controls.Add(control, 0, panel.RowCount - 1);
        if (panel.ColumnCount > 1)
        {
            panel.SetColumnSpan(control, panel.ColumnCount);
        }
    }

    private static void AddLabeledRow(TableLayoutPanel panel, string label, Control control)
    {
        var lbl = new Label { Text = label, AutoSize = true, Anchor = AnchorStyles.Left, Margin = new Padding(0, 8, 12, 6) };
        control.Margin = new Padding(0, 4, 0, 6);
        panel.RowCount++;
        panel.Controls.Add(lbl, 0, panel.RowCount - 1);
        panel.Controls.Add(control, 1, panel.RowCount - 1);
    }

    private void PickFolder(TextBox target)
    {
        using var dlg = new FolderBrowserDialog();
        if (!string.IsNullOrWhiteSpace(target.Text) && Directory.Exists(target.Text))
        {
            dlg.SelectedPath = target.Text;
        }

        if (dlg.ShowDialog(this) == DialogResult.OK)
        {
            target.Text = dlg.SelectedPath;
        }
    }

    private static void OpenFolder(string path)
    {
        try
        {
            Process.Start(new ProcessStartInfo { FileName = path, UseShellExecute = true });
        }
        catch
        {
        }
    }
}
