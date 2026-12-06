using System.Net;
using System.Net.Sockets;

namespace Seiri.Bridge;

/// <summary>
/// Restricts incoming connections to loopback, RFC1918, IPv4/IPv6 link-local, IPv6 ULA,
/// and opt-in Tailscale CGNAT (100.64.0.0/10).
/// </summary>
public static class LanFilter
{
    public static bool IsAllowed(IPAddress? address, bool allowTailscale)
    {
        if (address is null)
        {
            return false;
        }

        if (address.IsIPv4MappedToIPv6)
        {
            address = address.MapToIPv4();
        }

        if (IPAddress.IsLoopback(address))
        {
            return true;
        }

        if (address.AddressFamily == AddressFamily.InterNetwork)
        {
            Span<byte> b = stackalloc byte[4];
            if (!address.TryWriteBytes(b, out _))
            {
                return false;
            }

            // 10.0.0.0/8
            if (b[0] == 10)
            {
                return true;
            }

            // 172.16.0.0/12
            if (b[0] == 172 && b[1] >= 16 && b[1] <= 31)
            {
                return true;
            }

            // 192.168.0.0/16
            if (b[0] == 192 && b[1] == 168)
            {
                return true;
            }

            // 169.254.0.0/16 link-local
            if (b[0] == 169 && b[1] == 254)
            {
                return true;
            }

            // 100.64.0.0/10 (Tailscale CGNAT, opt-in)
            if (allowTailscale && b[0] == 100 && b[1] >= 64 && b[1] <= 127)
            {
                return true;
            }

            return false;
        }

        if (address.AddressFamily == AddressFamily.InterNetworkV6)
        {
            if (address.IsIPv6LinkLocal)
            {
                return true;
            }

            Span<byte> b = stackalloc byte[16];
            if (!address.TryWriteBytes(b, out _))
            {
                return false;
            }

            // fc00::/7 Unique Local Addresses (ULA)
            return (b[0] & 0xFE) == 0xFC;
        }

        return false;
    }
}
