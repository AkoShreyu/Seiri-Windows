using System.Diagnostics;
using System.Text;
using Seiri.Core.Contracts;

namespace Seiri.Tagging;

/// <summary>
/// Cross-process exclusive lock file (&lt;home&gt;/tagger.lock) ensuring at most one tagger runs per PC.
/// Automatically released by the OS if the owning process terminates unexpectedly.
/// </summary>
public sealed class TaggerLease : IAsyncDisposable
{
    private const int PollIntervalMs = 500;
    private readonly FileStream _stream;
    private readonly string _lockPath;
    private bool _disposed;

    private TaggerLease(FileStream stream, string lockPath)
    {
        _stream = stream;
        _lockPath = lockPath;
    }

    public static Task<TaggerLease> AcquireAsync(
        IAppHome home,
        string owner,
        CancellationToken cancellationToken = default,
        Action? onContended = null)
    {
        ArgumentNullException.ThrowIfNull(home);
        return AcquireAsync(Path.Combine(home.Root, "tagger.lock"), owner, cancellationToken, onContended);
    }

    public static async Task<TaggerLease> AcquireAsync(
        string lockFilePath,
        string owner,
        CancellationToken cancellationToken = default,
        Action? onContended = null)
    {
        if (string.IsNullOrWhiteSpace(lockFilePath))
        {
            throw new ArgumentException("Lock file path is required.", nameof(lockFilePath));
        }

        var dir = Path.GetDirectoryName(lockFilePath);
        if (!string.IsNullOrWhiteSpace(dir))
        {
            Directory.CreateDirectory(dir);
        }

        var notified = false;
        while (true)
        {
            cancellationToken.ThrowIfCancellationRequested();
            try
            {
                var stream = new FileStream(
                    lockFilePath,
                    FileMode.OpenOrCreate,
                    FileAccess.ReadWrite,
                    FileShare.None);
                try
                {
                    var payload = $"{{\"pid\":{Environment.ProcessId},\"owner\":\"{EscapeJson(owner)}\",\"since\":\"{DateTimeOffset.UtcNow:O}\"}}";
                    var bytes = Encoding.UTF8.GetBytes(payload);
                    stream.SetLength(0);
                    stream.Write(bytes, 0, bytes.Length);
                    stream.Flush();
                    return new TaggerLease(stream, lockFilePath);
                }
                catch
                {
                    await stream.DisposeAsync().ConfigureAwait(false);
                    throw;
                }
            }
            catch (IOException)
            {
                if (!notified)
                {
                    notified = true;
                    onContended?.Invoke();
                }

                await Task.Delay(PollIntervalMs, cancellationToken).ConfigureAwait(false);
            }
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        await _stream.DisposeAsync().ConfigureAwait(false);
        TryDeleteLockFile();
    }

    private void TryDeleteLockFile()
    {
        try
        {
            File.Delete(_lockPath);
        }
        catch (IOException)
        {
            // Another waiter may have opened the file immediately after release.
        }
        catch (UnauthorizedAccessException)
        {
        }
    }

    private static string EscapeJson(string value) =>
        value.Replace("\\", "\\\\", StringComparison.Ordinal).Replace("\"", "\\\"", StringComparison.Ordinal);
}
