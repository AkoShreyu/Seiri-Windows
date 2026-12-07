using System.Drawing;
using System.Drawing.Imaging;
using Net.Codecrete.QrCodeGenerator;

namespace Seiri.Bridge;

/// <summary>
/// Builds §3.2 pairing URIs (seiribridge://pair?h=...&p=...&c=...&fp=...) and renders QR bitmaps.
/// </summary>
public static class PairingQrBuilder
{
    public static string BuildUri(string hostIp, int port, string code, string spkiSha256Hex)
    {
        if (string.IsNullOrWhiteSpace(hostIp))
        {
            throw new ArgumentException("Host IP is required.", nameof(hostIp));
        }

        ArgumentOutOfRangeException.ThrowIfLessThanOrEqual(port, 0);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(port, 65535);

        var normalizedCode = (code ?? string.Empty).Replace("-", "", StringComparison.Ordinal).Trim();
        if (normalizedCode.Length != 6 || !normalizedCode.All(char.IsAsciiDigit))
        {
            throw new ArgumentException("Pairing code must be 6 ASCII digits.", nameof(code));
        }

        var normalizedFp = (spkiSha256Hex ?? string.Empty).Trim().ToLowerInvariant();
        if (string.IsNullOrEmpty(normalizedFp))
        {
            throw new ArgumentException("SPKI SHA-256 fingerprint is required.", nameof(spkiSha256Hex));
        }

        return $"seiribridge://pair?h={Uri.EscapeDataString(hostIp.Trim())}&p={port}&c={normalizedCode}&fp={Uri.EscapeDataString(normalizedFp)}";
    }

    public static Bitmap RenderBitmap(string payload, int pixelsPerModule = 8, int borderModules = 3)
    {
        if (string.IsNullOrEmpty(payload))
        {
            throw new ArgumentException("QR payload cannot be empty.", nameof(payload));
        }

        ArgumentOutOfRangeException.ThrowIfLessThan(pixelsPerModule, 1);
        ArgumentOutOfRangeException.ThrowIfNegative(borderModules);

        var qr = QrCode.EncodeText(payload, QrCode.Ecc.Medium);
        var totalModules = qr.Size + (borderModules * 2);
        var sizePx = totalModules * pixelsPerModule;

        var bmp = new Bitmap(sizePx, sizePx, PixelFormat.Format24bppRgb);
        using var g = Graphics.FromImage(bmp);
        g.Clear(Color.White);

        for (var y = 0; y < qr.Size; y++)
        {
            for (var x = 0; x < qr.Size; x++)
            {
                if (qr.GetModule(x, y))
                {
                    g.FillRectangle(
                        Brushes.Black,
                        (x + borderModules) * pixelsPerModule,
                        (y + borderModules) * pixelsPerModule,
                        pixelsPerModule,
                        pixelsPerModule);
                }
            }
        }

        return bmp;
    }
}
