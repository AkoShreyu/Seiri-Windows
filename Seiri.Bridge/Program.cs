using System.Runtime.InteropServices;
using Seiri.Core;

namespace Seiri.Bridge;

internal static class Program
{
    public const string SingleInstanceMutexName = @"Local\Seiri.Bridge.SingleInstance";
    private const int AttachParentProcess = -1;

    [STAThread]
    private static int Main(string[] args)
    {
        var home = HomeResolver.Resolve(args);
        home.EnsureCreated();
        AppLog.Initialize(home.BridgeLogsDirectory, $"bridge-{DateTime.Now:yyyyMMdd}.log");

        if (HasCliCommand(args))
        {
            TryAttachParentConsole();
            AppLog.Write($"Seiri.Bridge CLI starting home={home.Root}");
            var exitCode = CliRunner.RunAsync(args, home).GetAwaiter().GetResult();
            AppLog.Flush();
            return exitCode;
        }

        var openSettings = HasArg(args, "--settings");
        var openShow = HasArg(args, "--show");

        using var instanceMutex = new Mutex(initiallyOwned: true, SingleInstanceMutexName, out var createdNew);
        if (!createdNew)
        {
            SignalExistingInstance(openSettings, openShow);
            return 0;
        }

        Application.SetUnhandledExceptionMode(UnhandledExceptionMode.CatchException);
        Application.ThreadException += (_, e) =>
        {
            AppLog.Fatal("UI ThreadException", e.Exception);
            AppLog.Flush();
        };
        AppDomain.CurrentDomain.UnhandledException += (_, e) =>
        {
            AppLog.Fatal("AppDomain UnhandledException", e.ExceptionObject as Exception);
            AppLog.Flush();
        };
        TaskScheduler.UnobservedTaskException += (_, e) =>
        {
            AppLog.Error("TaskScheduler UnobservedTaskException", e.Exception);
            e.SetObserved();
        };

        try
        {
            AppLog.Write($"Seiri.Bridge tray starting home={home.Root}");
            var controller = new BridgeController(home);
            controller.StartAsync().GetAwaiter().GetResult();
            AppLog.Write("BridgeController started.");

            ApplicationConfiguration.Initialize();
            using var context = new TrayApplicationContext(controller, openSettingsOnStart: openSettings);
            AppLog.Write("TrayApplicationContext created; entering Application.Run.");
            Application.Run(context);

            controller.DisposeAsync().AsTask().GetAwaiter().GetResult();
            AppLog.Write("Seiri.Bridge exiting cleanly");
            AppLog.Flush();
            return 0;
        }
        catch (Exception ex)
        {
            AppLog.Fatal("Seiri.Bridge fatal error", ex);
            AppLog.Flush();
            return 1;
        }
        finally
        {
            try
            {
                instanceMutex.ReleaseMutex();
            }
            catch
            {
            }
        }
    }

    private static void SignalExistingInstance(bool openSettings, bool openShow)
    {
        try
        {
            var eventName = openSettings || !openShow
                ? TrayApplicationContext.ShowSettingsEventName
                : TrayApplicationContext.ShowQueueEventName;
            if (EventWaitHandle.TryOpenExisting(eventName, out var handle))
            {
                using (handle)
                {
                    handle.Set();
                }
            }
        }
        catch
        {
        }
    }

    private static bool HasArg(string[] args, string flag) =>
        args.Any(a => a.Equals(flag, StringComparison.OrdinalIgnoreCase));

    private static bool HasCliCommand(string[] args) =>
        args.Any(a =>
            a.Equals("--selftest", StringComparison.OrdinalIgnoreCase)
            || a.StartsWith("--selftest=", StringComparison.OrdinalIgnoreCase)
            || a.Equals("--parity", StringComparison.OrdinalIgnoreCase)
            || a.StartsWith("--parity=", StringComparison.OrdinalIgnoreCase));

    private static void TryAttachParentConsole()
    {
        try
        {
            if (!Console.IsOutputRedirected)
            {
                AttachConsole(AttachParentProcess);
            }
        }
        catch
        {
        }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool AttachConsole(int dwProcessId);
}
