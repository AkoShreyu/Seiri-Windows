using System.Diagnostics;
using System.Drawing;

namespace Seiri.Bridge;

/// <summary>
/// Minimal WinForms tray stub for Phase 2 (idle icon + Open logs + Quit) backed by JobEngine.
/// Full windows (Pair, Devices, Queue, Settings) are added in Phase 3.
/// </summary>
public sealed class TrayApplicationContext : ApplicationContext
{
    private readonly HomeResolver _home;
    private readonly JobEngine _engine;
    private readonly NotifyIcon _notifyIcon;

    public TrayApplicationContext(HomeResolver home, JobEngine engine)
    {
        _home = home;
        _engine = engine;

        var menu = new ContextMenuStrip();
        menu.Items.Add("Seiri Bridge (Phase 2 headless stub)").Enabled = false;
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Open logs", null, (_, _) => OpenLogsFolder());
        menu.Items.Add("Quit", null, (_, _) => ExitThread());

        _notifyIcon = new NotifyIcon
        {
            Icon = SystemIcons.Application,
            Text = "Seiri Bridge (Idle)",
            ContextMenuStrip = menu,
            Visible = true
        };
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            _notifyIcon.Visible = false;
            _notifyIcon.Dispose();
        }

        base.Dispose(disposing);
    }

    private void OpenLogsFolder()
    {
        try
        {
            Directory.CreateDirectory(_home.BridgeLogsDirectory);
            Process.Start(new ProcessStartInfo
            {
                FileName = _home.BridgeLogsDirectory,
                UseShellExecute = true
            });
        }
        catch
        {
        }
    }
}
