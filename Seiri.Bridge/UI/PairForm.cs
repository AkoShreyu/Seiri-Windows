using System.Drawing;

namespace Seiri.Bridge.UI;

public sealed class PairForm : Form
{
    private readonly BridgeController _controller;
    private readonly Label _codeLabel;
    private readonly Label _countdownLabel;
    private readonly Label _addressesLabel;
    private readonly ComboBox _ipSelector;
    private readonly Label _fingerprintLabel;
    private readonly Label _networkWarningLabel;
    private readonly PictureBox _qrBox;
    private readonly Label _qrHintLabel;
    private readonly Button _copyLinkBtn;
    private readonly Button _newCodeBtn;
    private readonly System.Windows.Forms.Timer _timer;

    private DateTimeOffset _expiresAtUtc;
    private string? _activeCode;
    private int _currentPort;
    private string? _currentQrUri;
    private bool _syncingIps;

    public PairForm(BridgeController controller)
    {
        _controller = controller;
        Text = "Pair a phone — Seiri Bridge";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(710, 390);

        var layout = new TableLayoutPanel
        {
            Dock = DockStyle.Fill,
            Padding = new Padding(16),
            ColumnCount = 2,
            RowCount = 2
        };
        layout.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
        layout.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 250f));
        layout.RowStyles.Add(new RowStyle(SizeType.Percent, 100f));
        layout.RowStyles.Add(new RowStyle(SizeType.AutoSize));

        var left = new TableLayoutPanel
        {
            Dock = DockStyle.Fill,
            RowCount = 8,
            ColumnCount = 1,
            Padding = new Padding(0, 0, 12, 0)
        };

        var title = new Label
        {
            Text = "Enter this code on your phone in Seiri → Settings → Tag on PC → Add PC, or scan the QR code.",
            AutoSize = true,
            MaximumSize = new Size(410, 0),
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
            Margin = new Padding(0, 0, 0, 10)
        };

        _addressesLabel = new Label
        {
            AutoSize = true,
            MaximumSize = new Size(410, 0),
            Margin = new Padding(0, 0, 0, 6)
        };

        var ipRow = new FlowLayoutPanel
        {
            AutoSize = true,
            FlowDirection = FlowDirection.LeftToRight,
            WrapContents = false,
            Margin = new Padding(0, 0, 0, 8)
        };
        ipRow.Controls.Add(new Label
        {
            Text = "QR IP:",
            AutoSize = true,
            Padding = new Padding(0, 5, 4, 0)
        });
        _ipSelector = new ComboBox
        {
            DropDownStyle = ComboBoxStyle.DropDownList,
            Width = 175
        };
        _ipSelector.SelectedIndexChanged += (_, _) =>
        {
            if (!_syncingIps)
            {
                RefreshQrCode();
            }
        };
        ipRow.Controls.Add(_ipSelector);

        _fingerprintLabel = new Label
        {
            AutoSize = true,
            ForeColor = SystemColors.GrayText,
            Margin = new Padding(0, 0, 0, 8)
        };

        _networkWarningLabel = new Label
        {
            AutoSize = true,
            MaximumSize = new Size(410, 0),
            ForeColor = Color.DarkOrange,
            Margin = new Padding(0, 0, 0, 8),
            Visible = false
        };

        var privacy = new Label
        {
            Text = "LAN only — nothing leaves your network.",
            ForeColor = SystemColors.GrayText,
            AutoSize = true,
            Margin = new Padding(0, 4, 0, 4)
        };

        left.Controls.Add(title);
        left.Controls.Add(_codeLabel);
        left.Controls.Add(_countdownLabel);
        left.Controls.Add(_addressesLabel);
        left.Controls.Add(ipRow);
        left.Controls.Add(_fingerprintLabel);
        left.Controls.Add(_networkWarningLabel);
        left.Controls.Add(privacy);

        var right = new TableLayoutPanel
        {
            Dock = DockStyle.Fill,
            RowCount = 2,
            ColumnCount = 1,
            Padding = new Padding(8, 0, 0, 0)
        };
        right.RowStyles.Add(new RowStyle(SizeType.AutoSize));
        right.RowStyles.Add(new RowStyle(SizeType.AutoSize));

        _qrBox = new PictureBox
        {
            Size = new Size(228, 228),
            SizeMode = PictureBoxSizeMode.Zoom,
            BorderStyle = BorderStyle.FixedSingle,
            BackColor = Color.White,
            Margin = new Padding(4, 4, 4, 6)
        };

        _qrHintLabel = new Label
        {
            Text = "Preparing pairing QR code...",
            ForeColor = SystemColors.GrayText,
            AutoSize = false,
            Size = new Size(236, 36),
            TextAlign = ContentAlignment.TopCenter
        };

        right.Controls.Add(_qrBox);
        right.Controls.Add(_qrHintLabel);

        var footer = new FlowLayoutPanel
        {
            Dock = DockStyle.Fill,
            FlowDirection = FlowDirection.RightToLeft,
            AutoSize = true
        };
        layout.SetColumnSpan(footer, 2);

        var closeBtn = new Button { Text = "Close", AutoSize = true, DialogResult = DialogResult.Cancel };
        _newCodeBtn = new Button { Text = "New code", AutoSize = true };
        _newCodeBtn.Click += (_, _) => OpenNewWindow();
        _copyLinkBtn = new Button { Text = "Copy link", AutoSize = true, Enabled = false };
        _copyLinkBtn.Click += (_, _) => CopyPairingLink();
        footer.Controls.Add(closeBtn);
        footer.Controls.Add(_newCodeBtn);
        footer.Controls.Add(_copyLinkBtn);

        layout.Controls.Add(left, 0, 0);
        layout.Controls.Add(right, 1, 0);
        layout.Controls.Add(footer, 0, 1);
        Controls.Add(layout);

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
        _activeCode = window.Code;
        _expiresAtUtc = window.ExpiresAtUtc;
        _codeLabel.Text = $"{window.Code[..3]}-{window.Code[3..]}";
        RefreshQrCode();
        UpdateCountdown();
    }

    private void RefreshNetworkInfo()
    {
        var settings = _controller.SettingsStore.Load();
        var port = _controller.Host.IsListening ? _controller.Host.ActualPort : settings.Port;
        _currentPort = port;
        var ips = NetworkHelper.GetLanIpv4Addresses();
        var ipLines = ips.Count > 0
            ? string.Join(Environment.NewLine, ips.Select(ip => $"  https://{ip}:{port}"))
            : $"  No active private IPv4 found (port {port})";

        _addressesLabel.Text = $"PC: {Environment.MachineName}\nAddress(es):\n{ipLines}";
        _fingerprintLabel.Text = $"Certificate fingerprint: {_controller.CertStore.SpkiFingerprintShort}";

        var previousSelected = _ipSelector.SelectedItem as string;
        _syncingIps = true;
        try
        {
            _ipSelector.Items.Clear();
            foreach (var ip in ips)
            {
                _ipSelector.Items.Add(ip);
            }

            if (ips.Count > 0)
            {
                var idx = !string.IsNullOrEmpty(previousSelected)
                    ? ips.ToList().FindIndex(ip => string.Equals(ip, previousSelected, StringComparison.Ordinal))
                    : 0;
                _ipSelector.SelectedIndex = idx >= 0 ? idx : 0;
                _ipSelector.Enabled = ips.Count > 1;
            }
            else
            {
                _ipSelector.Enabled = false;
            }
        }
        finally
        {
            _syncingIps = false;
        }

        RefreshQrCode();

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
            if (_activeCode is not null)
            {
                _activeCode = null;
                RefreshQrCode();
            }

            return;
        }

        _countdownLabel.Text = $"Expires in {(int)Math.Ceiling(remaining.TotalSeconds)}s";
    }

    private void RefreshQrCode()
    {
        var oldImage = _qrBox.Image;
        _qrBox.Image = null;
        oldImage?.Dispose();
        _currentQrUri = null;
        _copyLinkBtn.Enabled = false;

        if (!_controller.Pairing.IsPairingOpen || string.IsNullOrEmpty(_activeCode) || _currentPort <= 0)
        {
            _qrHintLabel.Text = "Click 'New code' to generate a QR code.";
            return;
        }

        var selectedIp = _ipSelector.SelectedItem as string;
        if (string.IsNullOrWhiteSpace(selectedIp))
        {
            _qrHintLabel.Text = "No active LAN IPv4 address for QR.";
            return;
        }

        try
        {
            var uri = PairingQrBuilder.BuildUri(
                selectedIp,
                _currentPort,
                _activeCode,
                _controller.CertStore.SpkiSha256Hex);
            _qrBox.Image = PairingQrBuilder.RenderBitmap(uri);
            _currentQrUri = uri;
            _copyLinkBtn.Enabled = true;
            _qrHintLabel.Text = $"Scan in Seiri Android\n({selectedIp}:{_currentPort})";
        }
        catch (Exception ex)
        {
            _qrHintLabel.Text = $"QR error: {ex.Message}";
        }
    }

    private void CopyPairingLink()
    {
        if (string.IsNullOrEmpty(_currentQrUri))
        {
            return;
        }

        try
        {
            Clipboard.SetText(_currentQrUri);
            _qrHintLabel.Text = "Pairing link copied to clipboard.";
        }
        catch (Exception ex)
        {
            _qrHintLabel.Text = $"Clipboard error: {ex.Message}";
        }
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
        var img = _qrBox.Image;
        _qrBox.Image = null;
        img?.Dispose();
        _controller.Pairing.DevicePaired -= OnDevicePaired;
        _controller.StatusChanged -= OnStatusChanged;
        _controller.Pairing.ClosePairingWindow();
        base.OnFormClosed(e);
    }
}
