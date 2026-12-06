using System.Diagnostics;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Runtime.InteropServices;

namespace Seiri.Bridge;

public enum FirewallRuleStatus
{
    Missing,
    Matches,
    NeedsUpdate,
    Unknown
}

/// <summary>
/// LAN IP enumeration, active Windows network category check (Public vs Private),
/// and Windows Firewall rule management for Seiri.Bridge.exe.
/// </summary>
public static class NetworkHelper
{
    public const string FirewallRuleName = "Seiri Bridge";

    public static IReadOnlyList<string> GetLanIpv4Addresses()
    {
        var preferred = new List<string>();
        var fallback = new List<string>();

        foreach (var nic in NetworkInterface.GetAllNetworkInterfaces())
        {
            if (nic.OperationalStatus != OperationalStatus.Up
                || nic.NetworkInterfaceType is NetworkInterfaceType.Loopback or NetworkInterfaceType.Tunnel)
            {
                continue;
            }

            var isVirtual = IsLikelyVirtualAdapter(nic.Name, nic.Description);
            foreach (var unicast in nic.GetIPProperties().UnicastAddresses)
            {
                var ip = unicast.Address;
                if (ip.AddressFamily != AddressFamily.InterNetwork || IPAddress.IsLoopback(ip))
                {
                    continue;
                }

                if (!LanFilter.IsAllowed(ip, allowTailscale: false))
                {
                    continue;
                }

                var str = ip.ToString();
                if (isVirtual)
                {
                    fallback.Add(str);
                }
                else
                {
                    preferred.Add(str);
                }
            }
        }

        return preferred.Count > 0
            ? preferred.Distinct(StringComparer.Ordinal).ToList()
            : fallback.Distinct(StringComparer.Ordinal).ToList();
    }

    public static bool IsActiveNetworkPublic()
    {
        try
        {
            var managerType = Type.GetTypeFromCLSID(new Guid("DCB00C01-570F-4A9B-8D69-199FDBA5723B"));
            if (managerType is null)
            {
                return false;
            }

            dynamic? manager = Activator.CreateInstance(managerType);
            if (manager is null)
            {
                return false;
            }

            try
            {
                // NLM_ENUM_NETWORK_CONNECTED = 1
                var networks = manager.GetNetworks(1);
                var hasAnyConnected = false;
                var hasPrivateOrDomain = false;
                var hasPublic = false;

                foreach (dynamic net in networks)
                {
                    hasAnyConnected = true;
                    // NLM_NETWORK_CATEGORY_PUBLIC = 0, PRIVATE = 1, DOMAIN_AUTHENTICATED = 2
                    int category = net.GetCategory();
                    if (category == 0)
                    {
                        hasPublic = true;
                    }
                    else if (category is 1 or 2)
                    {
                        hasPrivateOrDomain = true;
                    }

                    Marshal.FinalReleaseComObject(net);
                }

                return hasAnyConnected && hasPublic && !hasPrivateOrDomain;
            }
            finally
            {
                Marshal.FinalReleaseComObject(manager);
            }
        }
        catch
        {
            return false;
        }
    }

    public static FirewallRuleStatus CheckFirewallRule(string exePath, int port)
    {
        try
        {
            var psi = new ProcessStartInfo
            {
                FileName = "netsh.exe",
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true
            };
            psi.ArgumentList.Add("advfirewall");
            psi.ArgumentList.Add("firewall");
            psi.ArgumentList.Add("show");
            psi.ArgumentList.Add("rule");
            psi.ArgumentList.Add($"name={FirewallRuleName}");
            psi.ArgumentList.Add("verbose");

            using var proc = Process.Start(psi);
            if (proc is null)
            {
                return FirewallRuleStatus.Unknown;
            }

            var output = proc.StandardOutput.ReadToEnd();
            proc.WaitForExit(3000);
            if (proc.ExitCode != 0 || !output.Contains(FirewallRuleName, StringComparison.OrdinalIgnoreCase))
            {
                return FirewallRuleStatus.Missing;
            }

            var hasPort = output.Contains(port.ToString(), StringComparison.OrdinalIgnoreCase);
            var hasExe = output.Contains(Path.GetFullPath(exePath), StringComparison.OrdinalIgnoreCase);
            var hasPrivate = output.Contains("Private", StringComparison.OrdinalIgnoreCase);
            return hasPort && hasExe && hasPrivate ? FirewallRuleStatus.Matches : FirewallRuleStatus.NeedsUpdate;
        }
        catch
        {
            return FirewallRuleStatus.Unknown;
        }
    }

    public static bool InstallOrUpdateFirewallRuleElevated(string exePath, int port)
    {
        var fullExe = Path.GetFullPath(exePath).Replace("\"", string.Empty, StringComparison.Ordinal);
        var cmdArgs = $"/c netsh advfirewall firewall delete rule name=\"{FirewallRuleName}\" >nul 2>&1 & "
            + $"netsh advfirewall firewall add rule name=\"{FirewallRuleName}\" dir=in action=allow "
            + $"program=\"{fullExe}\" protocol=TCP localport={port} profile=private remoteip=localsubnet";

        try
        {
            using var proc = Process.Start(new ProcessStartInfo
            {
                FileName = "cmd.exe",
                Arguments = cmdArgs,
                Verb = "runas",
                UseShellExecute = true,
                WindowStyle = ProcessWindowStyle.Hidden
            });
            if (proc is null)
            {
                return false;
            }

            proc.WaitForExit(30_000);
            return proc.ExitCode == 0;
        }
        catch
        {
            return false;
        }
    }

    private static bool IsLikelyVirtualAdapter(string name, string description) =>
        name.Contains("vEthernet", StringComparison.OrdinalIgnoreCase)
        || name.Contains("WSL", StringComparison.OrdinalIgnoreCase)
        || name.Contains("Hyper-V", StringComparison.OrdinalIgnoreCase)
        || description.Contains("Hyper-V", StringComparison.OrdinalIgnoreCase)
        || description.Contains("Virtual", StringComparison.OrdinalIgnoreCase)
        || description.Contains("VMware", StringComparison.OrdinalIgnoreCase)
        || description.Contains("VirtualBox", StringComparison.OrdinalIgnoreCase)
        || description.Contains("Tailscale", StringComparison.OrdinalIgnoreCase)
        || description.Contains("WireGuard", StringComparison.OrdinalIgnoreCase);
}
