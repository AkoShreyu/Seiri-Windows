using System.Runtime.InteropServices;
using Seiri.Core;

namespace Seiri.Bridge;

internal static class Program
{
    private const string SingleInstanceMutexName = @"Local\Seiri.Bridge.SingleInstance";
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

        using var instanceMutex = new Mutex(initiallyOwned: true, SingleInstanceMutexName, out var createdNew);
        if (!createdNew)
        {
            AppLog.Write("Seiri.Bridge already running; exiting second instance.");
            return 0;
        }

        try
        {
            AppLog.Write($"Seiri.Bridge tray starting home={home.Root}");
            var bridgeStore = new BridgeSettingsStore(home);
            var appReader = new BridgeAppSettingsReader(home);
            var settings = bridgeStore.Load();
            var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
            var jobStore = new JobStore(home.BridgeDbPath);
            var taggerHost = new BridgeTaggerHost(home, bridgeStore, appReader);
            var engine = new JobEngine(home, bridgeStore, jobStore, spool, taggerHost);

            engine.StartAsync().GetAwaiter().GetResult();

            ApplicationConfiguration.Initialize();
            using var context = new TrayApplicationContext(home, engine);
            Application.Run(context);

            engine.DisposeAsync().AsTask().GetAwaiter().GetResult();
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
