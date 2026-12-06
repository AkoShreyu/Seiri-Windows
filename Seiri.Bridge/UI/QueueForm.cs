using System.Drawing;

namespace Seiri.Bridge.UI;

public sealed class QueueForm : Form
{
    private readonly BridgeController _controller;
    private readonly Label _summaryLabel;
    private readonly ListView _list;
    private readonly Button _approveBtn;
    private readonly Button _cancelBtn;
    private readonly Button _clearBtn;

    public QueueForm(BridgeController controller)
    {
        _controller = controller;
        Text = "Queue — Seiri Bridge";
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(760, 440);

        _summaryLabel = new Label
        {
            Dock = DockStyle.Top,
            Height = 28,
            Padding = new Padding(10, 6, 10, 0),
            Text = "Loading queue..."
        };

        _list = new ListView
        {
            Dock = DockStyle.Fill,
            View = View.Details,
            FullRowSelect = true,
            MultiSelect = false,
            HideSelection = false
        };
        _list.Columns.Add("Device", 120);
        _list.Columns.Add("Album", 140);
        _list.Columns.Add("State", 120);
        _list.Columns.Add("Progress", 95);
        _list.Columns.Add("Failed", 55);
        _list.Columns.Add("Updated", 130);
        _list.Columns.Add("Note", 90);
        _list.SelectedIndexChanged += (_, _) => UpdateButtons();

        var actions = new FlowLayoutPanel
        {
            Dock = DockStyle.Bottom,
            Height = 46,
            Padding = new Padding(8),
            FlowDirection = FlowDirection.LeftToRight
        };

        _approveBtn = new Button { Text = "Approve", AutoSize = true, Enabled = false };
        _approveBtn.Click += async (_, _) => await ApproveSelectedAsync();

        _cancelBtn = new Button { Text = "Cancel job", AutoSize = true, Enabled = false };
        _cancelBtn.Click += async (_, _) => await CancelSelectedAsync();

        _clearBtn = new Button { Text = "Clear finished", AutoSize = true };
        _clearBtn.Click += async (_, _) =>
        {
            await _controller.JobStore.ClearFinishedJobsAsync();
            await RefreshQueueAsync();
        };

        var refreshBtn = new Button { Text = "Refresh", AutoSize = true };
        refreshBtn.Click += async (_, _) => await RefreshQueueAsync();

        var closeBtn = new Button { Text = "Close", AutoSize = true };
        closeBtn.Click += (_, _) => Close();

        actions.Controls.Add(_approveBtn);
        actions.Controls.Add(_cancelBtn);
        actions.Controls.Add(_clearBtn);
        actions.Controls.Add(refreshBtn);
        actions.Controls.Add(closeBtn);

        Controls.Add(_list);
        Controls.Add(_summaryLabel);
        Controls.Add(actions);

        _controller.Engine.StateChanged += OnEngineChanged;
        Shown += async (_, _) => await RefreshQueueAsync();
    }

    private void OnEngineChanged()
    {
        if (IsDisposed || !IsHandleCreated)
        {
            return;
        }

        BeginInvoke(async () => await RefreshQueueAsync());
    }

    private async Task RefreshQueueAsync()
    {
        try
        {
            var jobs = await _controller.JobStore.ListJobsAsync(100);
            var taggedToday = await _controller.JobStore.CountTaggedTodayAsync();
            var waiting = _controller.TaggerHost.WaitingFor;
            var waitingText = string.IsNullOrEmpty(waiting) ? "ready" : $"waiting ({waiting})";
            _summaryLabel.Text = $"Tagged today: {taggedToday}   |   Worker status: {waitingText}";

            var selectedId = SelectedJob()?.JobId;
            _list.BeginUpdate();
            _list.Items.Clear();
            foreach (var job in jobs)
            {
                var lvi = new ListViewItem(job.DeviceName) { Tag = job };
                lvi.SubItems.Add(string.IsNullOrEmpty(job.AlbumName) ? "(unnamed)" : job.AlbumName);
                lvi.SubItems.Add(job.State);
                lvi.SubItems.Add($"{job.Tagged}/{job.Total}");
                lvi.SubItems.Add(job.Failed.ToString());
                lvi.SubItems.Add(job.UpdatedAt.ToLocalTime().ToString("g"));
                lvi.SubItems.Add(job.Message ?? string.Empty);
                if (job.JobId == selectedId)
                {
                    lvi.Selected = true;
                }

                _list.Items.Add(lvi);
            }

            _list.EndUpdate();
            UpdateButtons();
        }
        catch
        {
        }
    }

    private JobSummaryRow? SelectedJob() =>
        _list.SelectedItems.Count > 0 ? _list.SelectedItems[0].Tag as JobSummaryRow : null;

    private void UpdateButtons()
    {
        var job = SelectedJob();
        _approveBtn.Enabled = job is not null && job.State == JobStates.AwaitingApproval;
        _cancelBtn.Enabled = job is not null && !JobStates.IsTerminal(job.State);
    }

    private async Task ApproveSelectedAsync()
    {
        var job = SelectedJob();
        if (job is null)
        {
            return;
        }

        await _controller.Engine.ApproveJobAsync(job.JobId);
        await RefreshQueueAsync();
    }

    private async Task CancelSelectedAsync()
    {
        var job = SelectedJob();
        if (job is null)
        {
            return;
        }

        await _controller.Engine.CancelJobAsync(job.JobId);
        await RefreshQueueAsync();
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        _controller.Engine.StateChanged -= OnEngineChanged;
        base.OnFormClosed(e);
    }
}
