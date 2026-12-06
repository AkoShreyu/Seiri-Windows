using Seiri.Core.Contracts;

namespace Seiri.Bridge;

/// <summary>
/// Resolves the shared Seiri home folder and bridge sub-paths without mutating app-owned files.
/// Order: --home arg -> SEIRI_HOME env -> folder containing Seiri.exe next to Seiri.Bridge.exe -> bridge base dir.
/// </summary>
public sealed class HomeResolver : IAppHome
{
    public HomeResolver(string root)
    {
        if (string.IsNullOrWhiteSpace(root))
        {
            throw new ArgumentException("Home root cannot be empty.", nameof(root));
        }

        Root = Path.GetFullPath(root);
    }

    public string Root { get; }
    public string SettingsPath => Path.Combine(Root, "settings.json");
    public string LibrariesPath => Path.Combine(Root, "libraries.json");
    public string ModelsDirectory => Path.Combine(Root, "models");
    public string LogsDirectory => Path.Combine(Root, "logs");

    public string BridgeDirectory => Path.Combine(Root, "bridge");
    public string BridgeSettingsPath => Path.Combine(Root, "bridge.json");
    public string BridgeDbPath => Path.Combine(BridgeDirectory, "bridge.db");
    public string BridgeLogsDirectory => Path.Combine(BridgeDirectory, "logs");
    public string DefaultSpoolDirectory => Path.Combine(BridgeDirectory, "spool");
    public string CertPath => Path.Combine(BridgeDirectory, "cert.pfx");
    public bool IsStandalone => !File.Exists(Path.Combine(Root, "Seiri.exe"));

    public void EnsureCreated()
    {
        Directory.CreateDirectory(BridgeDirectory);
        Directory.CreateDirectory(BridgeLogsDirectory);
        Directory.CreateDirectory(DefaultSpoolDirectory);
        if (IsStandalone)
        {
            Directory.CreateDirectory(ModelsDirectory);
            Directory.CreateDirectory(LogsDirectory);
        }
    }

    public string ResolveSpoolDirectory(BridgeSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        return string.IsNullOrWhiteSpace(settings.SpoolDirectory)
            ? DefaultSpoolDirectory
            : Path.GetFullPath(settings.SpoolDirectory);
    }

    public string ResolveCatalogPath()
    {
        var inHome = Path.Combine(Root, "Assets", "model-catalog.json");
        if (File.Exists(inHome))
        {
            return inHome;
        }

        return Path.Combine(AppContext.BaseDirectory, "Assets", "model-catalog.json");
    }

    public static HomeResolver Resolve(
        string[]? args = null,
        string? envOverride = null,
        string? baseDirOverride = null)
    {
        var fromArg = ReadHomeArg(args);
        if (!string.IsNullOrWhiteSpace(fromArg))
        {
            return new HomeResolver(fromArg);
        }

        var env = envOverride ?? Environment.GetEnvironmentVariable("SEIRI_HOME");
        if (!string.IsNullOrWhiteSpace(env))
        {
            return new HomeResolver(env);
        }

        var baseDir = string.IsNullOrWhiteSpace(baseDirOverride) ? AppContext.BaseDirectory : baseDirOverride;
        return new HomeResolver(baseDir);
    }

    private static string? ReadHomeArg(string[]? args)
    {
        if (args is null || args.Length == 0)
        {
            return null;
        }

        for (var i = 0; i < args.Length; i++)
        {
            if (args[i].Equals("--home", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length)
            {
                return args[i + 1];
            }

            const string prefix = "--home=";
            if (args[i].StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
            {
                return args[i][prefix.Length..];
            }
        }

        return null;
    }
}
