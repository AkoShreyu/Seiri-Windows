using System.Drawing;

namespace Seiri.Bridge.UI;

public sealed class DevicesForm : Form
{
    private readonly BridgeController _controller;
    private readonly ListView _list;
    private readonly CheckBox _allowBackupCheck;
    private readonly CheckBox _requireApprovalCheck;
    private readonly Button _revokeBtn;
    private readonly Button _refreshBtn;
    private IReadOnlyList<DeviceRecord> _devices = [];
    private bool _syncingSelection;
    private bool _savingFlags;

    public DevicesForm(BridgeController controller)
    {
        _controller = controller;
        Text = "Paired Devices — Seiri Bridge";
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(680, 420);

        _list = new ListView
        {
            Dock = DockStyle.Fill,
            View = View.Details,
            FullRowSelect = true,
            MultiSelect = false,
            HideSelection = false
        };
        _list.Columns.Add("Device", 150);
        _list.Columns.Add("Platform", 80);
        _list.Columns.Add("Last seen", 145);
        _list.Columns.Add("Last IP", 110);
        _list.Columns.Add("Status", 95);
        _list.Columns.Add("Flags", 80);
        _list.SelectedIndexChanged += (_, _) => UpdateSelectionPanel();

        var actions = new FlowLayoutPanel
        {
            Dock = DockStyle.Bottom,
            Height = 48,
            Padding = new Padding(8),
            FlowDirection = FlowDirection.LeftToRight
        };

        _allowBackupCheck = new CheckBox { Text = "Allow backup", AutoSize = true, Enabled = false };
        _allowBackupCheck.CheckedChanged += async (_, _) => await SaveFlagsAsync();

        _requireApprovalCheck = new CheckBox { Text = "Ask before accepting jobs", AutoSize = true, Enabled = false };
        _requireApprovalCheck.CheckedChanged += async (_, _) => await SaveFlagsAsync();

        _revokeBtn = new Button { Text = "Revoke", AutoSize = true, Enabled = false };
        _revokeBtn.Click += async (_, _) => await RevokeSelectedAsync();

        _refreshBtn = new Button { Text = "Refresh", AutoSize = true };
        _refreshBtn.Click += async (_, _) => await LoadDevicesAsync();

        var closeBtn = new Button { Text = "Close", AutoSize = true };
        closeBtn.Click += (_, _) => Close();

        actions.Controls.Add(_allowBackupCheck);
        actions.Controls.Add(_requireApprovalCheck);
        actions.Controls.Add(_revokeBtn);
        actions.Controls.Add(_refreshBtn);
        actions.Controls.Add(closeBtn);

        Controls.Add(_list);
        Controls.Add(actions);

        Controls.Add(_list);
        Controls.Add(actions);

        _controller.Pairing.DevicePaired += OnDevicePaired;
        _controller.StatusChanged += OnStatusChanged;
        Shown += async (_, _) => await LoadDevicesAsync();
    }

    private void OnDevicePaired(DeviceRecord _) => BeginReload();
    private void OnStatusChanged() => BeginReload();

    private void BeginReload()
    {
        if (IsDisposed || !IsHandleCreated)
        {
            return;
        }

        BeginInvoke(async () => await LoadDevicesAsync());
    }

    private async Task LoadDevicesAsync()
    {
        var selectedId = SelectedDevice()?.DeviceId;
        _devices = await _controller.JobStore.ListDevicesAsync();
        _syncingSelection = true;
        try
        {
            _list.BeginUpdate();
            try
            {
                _list.Items.Clear();
                ListViewItem? toSelect = null;
                foreach (var d in _devices)
                {
                    var status = d.RevokedAt is null ? "Active" : "Revoked";
                    var flags = $"{(d.AllowBackup ? "B" : "-")}{(d.RequireApproval ? "A" : "-")}";
                    var lvi = new ListViewItem(d.Name) { Tag = d };
                    lvi.SubItems.Add(d.Platform);
                    lvi.SubItems.Add(d.LastSeenAt?.ToLocalTime().ToString("g") ?? "-");
                    lvi.SubItems.Add(d.LastIp ?? "-");
                    lvi.SubItems.Add(status);
                    lvi.SubItems.Add(flags);
                    _list.Items.Add(lvi);
                    if (selectedId is not null && string.Equals(d.DeviceId, selectedId, StringComparison.Ordinal))
                    {
                        toSelect = lvi;
                    }
                }

                if (toSelect is not null)
                {
                    toSelect.Selected = true;
                }
            }
            finally
            {
                _list.EndUpdate();
            }
        }
        finally
        {
            _syncingSelection = false;
        }

        UpdateSelectionPanel();
    }

    private DeviceRecord? SelectedDevice() =>
        _list.SelectedItems.Count > 0 ? _list.SelectedItems[0].Tag as DeviceRecord : null;

    private void UpdateSelectionPanel()
    {
        _syncingSelection = true;
        try
        {
            var dev = SelectedDevice();
            var active = dev is not null && dev.RevokedAt is null;
            _allowBackupCheck.Enabled = active;
            _requireApprovalCheck.Enabled = active;
            _revokeBtn.Enabled = active;
            _allowBackupCheck.Checked = dev?.AllowBackup ?? false;
            _requireApprovalCheck.Checked = dev?.RequireApproval ?? false;
        }
        finally
        {
            _syncingSelection = false;
        }
    }

    private async Task SaveFlagsAsync()
    {
        if (_syncingSelection || _savingFlags)
        {
            return;
        }

        var dev = SelectedDevice();
        if (dev is null || dev.RevokedAt is not null)
        {
            return;
        }

        _savingFlags = true;
        try
        {
            await _controller.JobStore.SetDeviceFlagsAsync(
                dev.DeviceId,
                _allowBackupCheck.Checked,
                _requireApprovalCheck.Checked);
            await LoadDevicesAsync();
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, $"Could not save device settings: {ex.Message}", "Seiri Bridge", MessageBoxButtons.OK, MessageBoxIcon.Error);
            await LoadDevicesAsync();
        }
        finally
        {
            _savingFlags = false;
        }
    }

    private async Task RevokeSelectedAsync()
    {
        var dev = SelectedDevice();
        if (dev is null || dev.RevokedAt is not null)
        {
            return;
        }

        var confirm = MessageBox.Show(
            this,
            $"Revoke access for '{dev.Name}'? That phone will no longer be able to submit tagging jobs until re-paired.",
            "Revoke device",
            MessageBoxButtons.YesNo,
            MessageBoxIcon.Warning);
        if (confirm != DialogResult.Yes)
        {
            return;
        }

        try
        {
            await _controller.JobStore.RevokeDeviceAsync(dev.DeviceId);
            await LoadDevicesAsync();
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, $"Could not revoke device: {ex.Message}", "Seiri Bridge", MessageBoxButtons.OK, MessageBoxIcon.Error);
        }
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _controller.Pairing.DevicePaired -= OnDevicePaired;
        _controller.StatusChanged -= OnStatusChanged;
        base.OnFormClosed(e);
    }
}
