using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Seiri.Core;
using Seiri.Core.Tagging;

namespace Seiri.Tagging;

public sealed class TaggerWorkerCrashException : Exception
{
    public TaggerWorkerCrashException(string message, bool restartLimitExceeded = false) : base(message)
    {
        RestartLimitExceeded = restartLimitExceeded;
    }

    public bool RestartLimitExceeded { get; }
}

public sealed class TaggerFailException : Exception
{
    public TaggerFailException(string message, bool retryable) : base(message)
    {
        Retryable = retryable;
    }

    public bool Retryable { get; }
}

/// <summary>
/// Parent side of newline-delimited JSON over the worker stdin/stdout pipe.
/// </summary>
public sealed class TaggerWorkerClient : IAsyncDisposable
{
    public const int MaxRestartsPerJob = 5;
    public static readonly TimeSpan DefaultTagTimeout = TimeSpan.FromMinutes(2);
    private const int ReadyTimeoutMs = 180_000;

    private readonly TimeSpan _tagTimeout;
    private Process? _process;
    private nint _job;
    private TaggerHello? _hello;
    private string? _workerExePath;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private bool _disposed;

    public TaggerWorkerClient(TimeSpan? tagTimeout = null)
    {
        if (tagTimeout is { } configured && configured <= TimeSpan.Zero)
        {
            throw new ArgumentOutOfRangeException(nameof(tagTimeout));
        }

        _tagTimeout = tagTimeout ?? DefaultTagTimeout;
    }

    public int ProcessId => _process?.Id ?? 0;
    public bool IsRunning => _process is { HasExited: false };
    public IReadOnlyList<TaggerReadyModel> Models { get; private set; } = [];

    public static string ResolveExePath(string? baseDirectory = null)
    {
        var root = string.IsNullOrWhiteSpace(baseDirectory) ? AppContext.BaseDirectory : baseDirectory;
        var path = Path.Combine(root, "Seiri.TaggerWorker.exe");
        if (!File.Exists(path))
        {
            throw new FileNotFoundException(
                "Tagger worker is missing (Seiri.TaggerWorker.exe). Repair the Seiri folder so the worker sits next to Seiri.exe.",
                path);
        }

        return path;
    }

    public Task StartAsync(TaggerHello hello, CancellationToken cancellationToken) =>
        StartAsync(hello, ResolveExePath(), cancellationToken);

    public async Task StartAsync(TaggerHello hello, string workerExePath, CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(hello);
        if (string.IsNullOrWhiteSpace(workerExePath))
        {
            workerExePath = ResolveExePath();
        }
        else if (!File.Exists(workerExePath))
        {
            throw new FileNotFoundException($"Tagger worker executable not found: {workerExePath}", workerExePath);
        }

        await _gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            await StopCoreAsync(sendBye: false).ConfigureAwait(false);
            _hello = hello;
            _workerExePath = workerExePath;
            var workingDir = Path.GetDirectoryName(workerExePath);
            if (string.IsNullOrWhiteSpace(workingDir))
            {
                workingDir = AppContext.BaseDirectory;
            }

            var start = new ProcessStartInfo
            {
                FileName = workerExePath,
                WorkingDirectory = workingDir,
                UseShellExecute = false,
                CreateNoWindow = true,
                WindowStyle = ProcessWindowStyle.Hidden,
                RedirectStandardInput = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardInputEncoding = new UTF8Encoding(false),
                StandardOutputEncoding = new UTF8Encoding(false),
                StandardErrorEncoding = new UTF8Encoding(false)
            };
            start.ArgumentList.Add("--home");
            start.ArgumentList.Add(hello.AppHome);
            start.ArgumentList.Add("--provider");
            start.ArgumentList.Add(hello.Provider);
            start.Environment["SEIRI_HOME"] = hello.AppHome;

            var process = new Process { StartInfo = start, EnableRaisingEvents = true };
            if (!process.Start())
            {
                process.Dispose();
                throw new InvalidOperationException($"Could not start {Path.GetFileName(workerExePath)}.");
            }

            _process = process;
            _job = OperatingSystem.IsWindows() ? AssignKillOnClose(process) : 0;
            _ = DrainStderrAsync(process);
            AppLog.Heartbeat($"worker start pid={process.Id} provider={hello.Provider}");
            await SendLineAsync(process, TaggerProtocol.Write(hello)).ConfigureAwait(false);
            var ready = await ReadUntilAsync(
                process,
                TaggerProtocol.Ready,
                ReadyTimeoutMs,
                cancellationToken).ConfigureAwait(false);
            var parsed = TaggerProtocol.Deserialize<TaggerReady>(ready);
            Models = parsed.Models;
            AppLog.Heartbeat(
                $"worker ready pid={process.Id} models={string.Join(',', parsed.Models.Select(m => $"{m.Id}:{m.Provider}"))}");
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task RestartAsync(CancellationToken cancellationToken)
    {
        var hello = _hello ?? throw new InvalidOperationException("Worker has not been started.");
        var exe = _workerExePath ?? ResolveExePath();
        await StartAsync(hello, exe, cancellationToken).ConfigureAwait(false);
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
            await StopCoreAsync(sendBye: true).ConfigureAwait(false);
        }
        finally
        {
            _gate.Release();
        }
    }

    public async Task<TaggerOk> TagAsync(
        string path,
        string id,
        Action<TaggerDecoded>? onDecoded,
        CancellationToken cancellationToken)
    {
        await _gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            var process = _process ?? throw new TaggerWorkerCrashException("Tagger worker is not running.");
            if (process.HasExited)
            {
                throw new TaggerWorkerCrashException($"Tagger worker exited ({process.ExitCode}).");
            }

            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            timeout.CancelAfter(_tagTimeout);
            var finished = 0;
            using var killOnTimeout = timeout.Token.Register(() =>
            {
                // Closing the pipe is what unblocks a stdout read. Caller cancel still throws
                // OperationCanceledException; only the per-image timeout becomes a worker crash.
                if (Volatile.Read(ref finished) != 0)
                {
                    return;
                }

                try
                {
                    if (!process.HasExited)
                    {
                        process.Kill(entireProcessTree: true);
                    }
                }
                catch (Exception ex)
                {
                    AppLog.Error("worker tag timeout", ex);
                }
            });

            try
            {
                var request = new TaggerTag { Id = id, Path = path };
                await SendLineAsync(process, TaggerProtocol.Write(request)).ConfigureAwait(false);

                while (true)
                {
                    string? json;
                    try
                    {
                        json = await ReadJsonLineAsync(process, timeout.Token).ConfigureAwait(false);
                    }
                    catch (Exception) when (IsTagTimeout(cancellationToken, timeout))
                    {
                        await KillWorkerAsync(process).ConfigureAwait(false);
                        throw TagTimeoutException();
                    }

                    if (json is null)
                    {
                        if (IsTagTimeout(cancellationToken, timeout))
                        {
                            await KillWorkerAsync(process).ConfigureAwait(false);
                            throw TagTimeoutException();
                        }

                        cancellationToken.ThrowIfCancellationRequested();
                        var code = process.HasExited ? process.ExitCode.ToString() : "running";
                        throw new TaggerWorkerCrashException($"Tagger worker stopped answering (exit {code}).");
                    }

                    if (!TaggerProtocol.TryRead(json, out var op, out var body))
                    {
                        continue;
                    }

                    if (op.Equals(TaggerProtocol.Decoded, StringComparison.OrdinalIgnoreCase))
                    {
                        var decoded = TaggerProtocol.Deserialize<TaggerDecoded>(body);
                        if (IdsMatch(decoded.Id, id))
                        {
                            onDecoded?.Invoke(decoded);
                        }

                        continue;
                    }

                    if (op.Equals(TaggerProtocol.Ok, StringComparison.OrdinalIgnoreCase))
                    {
                        var ok = TaggerProtocol.Deserialize<TaggerOk>(body);
                        if (IdsMatch(ok.Id, id))
                        {
                            return ok;
                        }

                        continue;
                    }

                    if (op.Equals(TaggerProtocol.Fail, StringComparison.OrdinalIgnoreCase))
                    {
                        var fail = TaggerProtocol.Deserialize<TaggerFail>(body);
                        if (IdsMatch(fail.Id, id))
                        {
                            throw new TaggerFailException(fail.Message, fail.Retryable);
                        }

                        continue;
                    }

                    if (op.Equals(TaggerProtocol.Fatal, StringComparison.OrdinalIgnoreCase))
                    {
                        var fatal = TaggerProtocol.Deserialize<TaggerFatal>(body);
                        throw new TaggerWorkerCrashException(fatal.Message);
                    }
                }
            }
            finally
            {
                Volatile.Write(ref finished, 1);
            }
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

        try
        {
            await _gate.WaitAsync().ConfigureAwait(false);
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        try
        {
            if (_disposed)
            {
                return;
            }

            await StopCoreAsync(sendBye: true).ConfigureAwait(false);
            _disposed = true;
        }
        finally
        {
            _gate.Release();
            if (_disposed)
            {
                _gate.Dispose();
            }
        }
    }

    private bool IsTagTimeout(CancellationToken cancellationToken, CancellationTokenSource timeout) =>
        !cancellationToken.IsCancellationRequested && timeout.IsCancellationRequested;

    private TaggerWorkerCrashException TagTimeoutException()
    {
        var window = _tagTimeout.TotalSeconds >= 1
            ? $"{_tagTimeout.TotalSeconds:0}s"
            : $"{_tagTimeout.TotalMilliseconds:0}ms";
        return new TaggerWorkerCrashException($"Tagger worker timed out after {window} and was stopped.");
    }

    private static async Task KillWorkerAsync(Process process)
    {
        try
        {
            if (!process.HasExited)
            {
                process.Kill(entireProcessTree: true);
            }

            await WaitForExitAsync(process, 2000).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLog.Error("worker tag timeout", ex);
        }
    }

    private async Task StopCoreAsync(bool sendBye)
    {
        var process = _process;
        _process = null;
        Models = [];
        if (process is null)
        {
            CloseJob();
            return;
        }

        try
        {
            if (sendBye && !process.HasExited)
            {
                try
                {
                    await SendLineAsync(process, TaggerProtocol.Write(new TaggerCancel())).ConfigureAwait(false);
                    await SendLineAsync(process, TaggerProtocol.Write(new TaggerBye())).ConfigureAwait(false);
                }
                catch (Exception ex)
                {
                    AppLog.Error("worker bye", ex);
                }
            }

            if (!process.HasExited)
            {
                if (sendBye)
                {
                    var exited = await WaitForExitAsync(process, 3000).ConfigureAwait(false);
                    if (!exited)
                    {
                        process.Kill(entireProcessTree: true);
                        await WaitForExitAsync(process, 2000).ConfigureAwait(false);
                    }
                }
                else
                {
                    process.Kill(entireProcessTree: true);
                    await WaitForExitAsync(process, 2000).ConfigureAwait(false);
                }
            }
        }
        catch (Exception ex)
        {
            AppLog.Error("worker stop", ex);
            try
            {
                if (!process.HasExited)
                {
                    process.Kill(entireProcessTree: true);
                }
            }
            catch
            {
            }
        }
        finally
        {
            CloseJob();
            process.Dispose();
        }
    }

    private static bool IdsMatch(string? left, string right) =>
        string.Equals(left, right, StringComparison.OrdinalIgnoreCase);

    private static async Task SendLineAsync(Process process, string json)
    {
        await process.StandardInput.WriteLineAsync(json).ConfigureAwait(false);
        await process.StandardInput.FlushAsync().ConfigureAwait(false);
    }

    private static async Task<string> ReadUntilAsync(
        Process process,
        string op,
        int timeoutMs,
        CancellationToken cancellationToken)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeout.CancelAfter(timeoutMs);
        while (true)
        {
            var json = await ReadJsonLineAsync(process, timeout.Token).ConfigureAwait(false);
            if (json is null)
            {
                var code = process.HasExited ? process.ExitCode.ToString() : "running";
                throw new TaggerWorkerCrashException($"Tagger worker exited before {op} (exit {code}).");
            }

            if (TaggerProtocol.TryRead(json, out var readOp, out var body)
                && readOp.Equals(op, StringComparison.OrdinalIgnoreCase))
            {
                return body;
            }

            if (TaggerProtocol.TryRead(json, out var fatalOp, out var fatalBody)
                && fatalOp.Equals(TaggerProtocol.Fatal, StringComparison.OrdinalIgnoreCase))
            {
                var fatal = TaggerProtocol.Deserialize<TaggerFatal>(fatalBody);
                throw new TaggerWorkerCrashException(fatal.Message);
            }
        }
    }

    private static async Task<string?> ReadJsonLineAsync(Process process, CancellationToken cancellationToken)
    {
        while (true)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (process.HasExited)
            {
                string? rest;
                try
                {
                    rest = await process.StandardOutput.ReadLineAsync(cancellationToken).ConfigureAwait(false);
                }
                catch (Exception)
                {
                    return null;
                }

                if (rest is null)
                {
                    return null;
                }

                if (TaggerProtocol.TryRead(rest, out _, out _))
                {
                    return rest;
                }

                continue;
            }

            var line = await process.StandardOutput.ReadLineAsync(cancellationToken).ConfigureAwait(false);
            if (line is null)
            {
                return null;
            }

            if (TaggerProtocol.TryRead(line, out _, out _))
            {
                return line;
            }

            if (!string.IsNullOrWhiteSpace(line))
            {
                AppLog.Write($"worker stdout: {line}");
            }
        }
    }

    private static async Task DrainStderrAsync(Process process)
    {
        try
        {
            while (await process.StandardError.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                if (!string.IsNullOrWhiteSpace(line))
                {
                    AppLog.Write($"worker: {line}");
                }
            }
        }
        catch
        {
        }
    }

    private static async Task<bool> WaitForExitAsync(Process process, int timeoutMs)
    {
        try
        {
            using var cts = new CancellationTokenSource(timeoutMs);
            await process.WaitForExitAsync(cts.Token).ConfigureAwait(false);
            return true;
        }
        catch (OperationCanceledException)
        {
            return process.HasExited;
        }
    }

    private nint AssignKillOnClose(Process process)
    {
        try
        {
            var job = CreateJobObject(0, null);
            if (job == 0)
            {
                return 0;
            }

            var info = new JobObjectExtendedLimitInformation
            {
                BasicLimitInformation = new JobObjectBasicLimitInformation
                {
                    LimitFlags = JobObjectLimitKillOnJobClose
                }
            };
            var size = Marshal.SizeOf<JobObjectExtendedLimitInformation>();
            var ptr = Marshal.AllocHGlobal(size);
            try
            {
                Marshal.StructureToPtr(info, ptr, false);
                if (!SetInformationJobObject(job, JobObjectExtendedLimitInformationClass, ptr, (uint)size))
                {
                    CloseHandle(job);
                    return 0;
                }
            }
            finally
            {
                Marshal.FreeHGlobal(ptr);
            }

            if (!AssignProcessToJobObject(job, process.Handle))
            {
                CloseHandle(job);
                return 0;
            }

            return job;
        }
        catch (Exception ex)
        {
            AppLog.Error("worker job object", ex);
            return 0;
        }
    }

    private void CloseJob()
    {
        if (_job == 0)
        {
            return;
        }

        try
        {
            CloseHandle(_job);
        }
        catch
        {
        }

        _job = 0;
    }

    private const uint JobObjectLimitKillOnJobClose = 0x2000;
    private const int JobObjectExtendedLimitInformationClass = 9;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint CreateJobObject(nint attributes, string? name);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetInformationJobObject(nint job, int infoClass, nint info, uint infoLength);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool AssignProcessToJobObject(nint job, nint process);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(nint handle);

    [StructLayout(LayoutKind.Sequential)]
    private struct JobObjectBasicLimitInformation
    {
        public long PerProcessUserTimeLimit;
        public long PerJobUserTimeLimit;
        public uint LimitFlags;
        public nuint MinimumWorkingSetSize;
        public nuint MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public nuint Affinity;
        public uint PriorityClass;
        public uint SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IoCounters
    {
        public ulong ReadOperationCount;
        public ulong WriteOperationCount;
        public ulong OtherOperationCount;
        public ulong ReadTransferCount;
        public ulong WriteTransferCount;
        public ulong OtherTransferCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct JobObjectExtendedLimitInformation
    {
        public JobObjectBasicLimitInformation BasicLimitInformation;
        public IoCounters IoInfo;
        public nuint ProcessMemoryLimit;
        public nuint JobMemoryLimit;
        public nuint PeakProcessMemoryUsed;
        public nuint PeakJobMemoryUsed;
    }
}
