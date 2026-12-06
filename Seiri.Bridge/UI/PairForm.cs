using System.Drawing;

namespace Seiri.Bridge.UI;

public sealed class PairForm : Form
{
    private readonly BridgeController _controller;
    private readonly Label _codeLabel;
    private readonly Label _countdownLabel;
    private readonly Label _addressesLabel;
    private readonly Label _fingerprintLabel;
    private readonly Label _networkWarningLabel;
    private readonly Button _newCodeBtn;
    private readonly System.Windows.Forms.Timer _timer;

    private DateTimeOffset _expiresAtUtc;

    public PairForm(BridgeController controller)
    {
        _controller = controller;
        Text = "Pair a phone — Seiri Bridge";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(460, 340);

        var root = new TableLayoutPanel
        {
            Dock = DockStyle.Fill,
            Padding = new Padding(16),
            RowCount = 7,
            ColumnCount = 1
        };

        var title = new Label
        {
            Text = "Enter this code on your phone in Seiri → Settings → Tag on PC → Add PC.",
            AutoSize = true,
            MaximumSize = new Size(420, 0),
            Margin = new Padding(0, 0, 0, 8)
        };

        _codeLabel = new Label
        {
            Text = "--- ---",
            Font = new Font("Consolas", 28f, FontStyle.Bold),
            AutoSize = true,
            Margin = new Padding(0, 4, 0, 4)
        };

        _countdownLabel = new Label
        {
            Text = "Opening pairing window...",
            ForeColor = SystemColors.GrayText,
            AutoSize = true,
            Margin = new Padding(0, 0, 0, 12)
        };

        _addressesLabel = new Label
        {
            AutoSize = true,
            MaximumSize = new Size(420, 0),
            Margin = new Padding(0, 0, 0, 8)
        };

        _fingerprintLabel = new Label
        {
            AutoSize = true,
            ForeColor = SystemColors.GrayText,
            Margin = new Padding(0, 0, 0, 8)
        };

        _networkWarningLabel = new Label
        {
            AutoSize = true,
            MaximumSize = new Size(420, 0),
            ForeColor = Color.DarkOrange,
            Margin = new Padding(0, 0, 0, 8),
            Visible = false
        };

        var footer = new FlowLayoutPanel
        {
            Dock = DockStyle.Fill,
            FlowDirection = FlowDirection.RightToLeft,
            AutoSize = true
        };
        var closeBtn = new Button { Text = "Close", AutoSize = true, DialogResult = DialogResult.Cancel };
        _newCodeBtn = new Button { Text = "New code", AutoSize = true };
        _newCodeBtn.Click += (_, _) => OpenNewWindow();
        footer.Controls.Add(closeBtn);
        footer.Controls.Add(_newCodeBtn);

        var privacy = new Label
        {
            Text = "LAN only — nothing leaves your network.",
            ForeColor = SystemColors.GrayText,
            AutoSize = true,
            Margin = new Padding(0, 4, 0, 8)
        };

        root.Controls.Add(title);
        root.Controls.Add(_codeLabel);
        root.Controls.Add(_countdownLabel);
        root.Controls.Add(_addressesLabel);
        root.Controls.Add(_fingerprintLabel);
        root.Controls.Add(_networkWarningLabel);
        root.Controls.Add(privacy);
        root.Controls.Add(footer);
        Controls.Add(root);

        _timer = new System.Windows.Forms.Timer { Interval = 500 };
        _timer.Tick += (_, _) => UpdateCountdown();

        _controller.Pairing.DevicePaired += OnDevicePaired;
        _controller.StatusChanged += OnStatusChanged;
        Shown += async (_, _) =>
        {
            await _controller.EnsureEnabledForPairingAsync();
            RefreshNetworkInfo();
            OpenNewWindow();
            _timer.Start();
        };
    }

    private void OpenNewWindow()
    {
        var window = _controller.Pairing.StartPairingWindow();
        _expiresAtUtc = window.ExpiresAtUtc;
        _codeLabel.Text = $"{window.Code[..3]}-{window.Code[3..]}";
        UpdateCountdown();
    }

    private void RefreshNetworkInfo()
    {
        var settings = _controller.SettingsStore.Load();
        var port = _controller.Host.IsListening ? _controller.Host.ActualPort : settings.Port;
        var ips = NetworkHelper.GetLanIpv4Addresses();
        var ipLines = ips.Count > 0
            ? string.Join(Environment.NewLine, ips.Select(ip => $"  https://{ip}:{port}"))
            : $"  No active private IPv4 found (port {port})";

        _addressesLabel.Text = $"PC: {Environment.MachineName}\nAddress(es):\n{ipLines}";
        _fingerprintLabel.Text = $"Certificate fingerprint: {_controller.CertStore.SpkiFingerprintShort}";

        var isPublic = NetworkHelper.IsActiveNetworkPublic();
        _networkWarningLabel.Visible = isPublic;
        if (isPublic)
        {
            _networkWarningLabel.Text = "Warning: Windows reports your active network as Public. Switch it to Private in Windows Settings so your phone can connect.";
        }
    }

    private void UpdateCountdown()
    {
        var remaining = _expiresAtUtc - DateTimeOffset.UtcNow;
        if (!_controller.Pairing.IsPairingOpen || remaining <= TimeSpan.Zero)
        {
            _codeLabel.Text = "Expired";
            _countdownLabel.Text = "Pairing window expired. Click 'New code' to try again.";
            return;
        }

        _countdownLabel.Text = $"Expires in {(int)Math.Ceiling(remaining.TotalSeconds)}s";
    }

    private void OnDevicePaired(DeviceRecord device)
    {
        if (IsDisposed)
        {
            return;
        }

        BeginInvoke(() =>
        {
            _timer.Stop();
            MessageBox.Show(
                this,
                $"Paired with {device.Name} ({device.Platform}).",
                "Seiri Bridge",
                MessageBoxButtons.OK,
                MessageBoxIcon.Information);
            Close();
        });
    }

    private void OnStatusChanged()
    {
        if (IsDisposed || !IsHandleCreated)
        {
            return;
        }

        BeginInvoke(RefreshNetworkInfo);
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _timer.Stop();
        _timer.Dispose();
        _controller.Pairing.DevicePaired -= OnDevicePaired;
        _controller.StatusChanged -= OnStatusChanged;
        _controller.Pairing.ClosePairingWindow();
        base.OnFormClosed(e);
    }
}
