using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using Windows.Graphics.Imaging;
using Windows.Storage;
using WinRtBitmapDecoder = Windows.Graphics.Imaging.BitmapDecoder;

namespace Seiri.Bridge;

/// <summary>
/// Builds 448-px lossless PNG proxies (first frame, alpha flattened onto white, never upscaled)
/// in a caller-owned directory without modifying source files.
/// </summary>
public static class ProxyGenerator
{
    public static async Task<(string ProxyPath, string Sha256, int Width, int Height, long Bytes)> CreatePngProxyAsync(
        string sourcePath,
        string destDirectory,
        string fileStem,
        int maxEdge = 448,
        CancellationToken ct = default)
    {
        Directory.CreateDirectory(destDirectory);
        var tempOut = Path.Combine(destDirectory, $"{fileStem}.tmp.png");

        var (width, height) = await RenderProxyPngAsync(sourcePath, tempOut, maxEdge, ct).ConfigureAwait(false);
        byte[] hash;
        await using (var fs = new FileStream(tempOut, FileMode.Open, FileAccess.Read, FileShare.Read, 65536, useAsync: true))
        {
            hash = await SHA256.HashDataAsync(fs, ct).ConfigureAwait(false);
        }

        var hex = Convert.ToHexStringLower(hash);
        var finalPath = Path.Combine(destDirectory, $"{hex}.png");
        if (!File.Exists(finalPath))
        {
            File.Move(tempOut, finalPath, overwrite: true);
        }
        else
        {
            File.Delete(tempOut);
        }

        var len = new FileInfo(finalPath).Length;
        return (finalPath, hex, width, height, len);
    }

    private static async Task<(int Width, int Height)> RenderProxyPngAsync(
        string sourcePath,
        string destPngPath,
        int maxEdge,
        CancellationToken ct)
    {
        if (!LooksLikeWicOnly(sourcePath))
        {
            try
            {
                return RenderWithGdi(sourcePath, destPngPath, maxEdge);
            }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
            }
        }

        return await RenderWithWinRtAsync(sourcePath, destPngPath, maxEdge, ct).ConfigureAwait(false);
    }

    private static (int Width, int Height) RenderWithGdi(string sourcePath, string destPngPath, int maxEdge)
    {
        using var src = new Bitmap(sourcePath);
        if (src.Width <= 0 || src.Height <= 0)
        {
            throw new InvalidDataException($"Could not decode '{sourcePath}'.");
        }

        var (tw, th) = ComputeTargetSize(src.Width, src.Height, maxEdge);
        using var dest = new Bitmap(tw, th, PixelFormat.Format24bppRgb);
        using (var g = Graphics.FromImage(dest))
        {
            g.Clear(Color.White);
            g.CompositingMode = CompositingMode.SourceOver;
            g.CompositingQuality = CompositingQuality.HighQuality;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.SmoothingMode = SmoothingMode.HighQuality;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.DrawImage(src, new Rectangle(0, 0, tw, th));
        }

        dest.Save(destPngPath, ImageFormat.Png);
        return (tw, th);
    }

    private static async Task<(int Width, int Height)> RenderWithWinRtAsync(
        string sourcePath,
        string destPngPath,
        int maxEdge,
        CancellationToken ct)
    {
        var storageFile = await StorageFile.GetFileFromPathAsync(Path.GetFullPath(sourcePath)).AsTask(ct).ConfigureAwait(false);
        using var stream = await storageFile.OpenReadAsync().AsTask(ct).ConfigureAwait(false);
        var decoder = await WinRtBitmapDecoder.CreateAsync(stream).AsTask(ct).ConfigureAwait(false);
        var sw = (int)decoder.PixelWidth;
        var sh = (int)decoder.PixelHeight;
        if (sw <= 0 || sh <= 0)
        {
            throw new InvalidDataException($"Could not decode '{sourcePath}'.");
        }

        var (tw, th) = ComputeTargetSize(sw, sh, maxEdge);
        var transform = new BitmapTransform
        {
            ScaledWidth = (uint)tw,
            ScaledHeight = (uint)th,
            InterpolationMode = BitmapInterpolationMode.Fant
        };

        var pixelData = await decoder.GetPixelDataAsync(
            BitmapPixelFormat.Bgra8,
            BitmapAlphaMode.Straight,
            transform,
            ExifOrientationMode.RespectExifOrientation,
            ColorManagementMode.DoNotColorManage).AsTask(ct).ConfigureAwait(false);

        var bgra = pixelData.DetachPixelData();
        using var dest = new Bitmap(tw, th, PixelFormat.Format24bppRgb);
        var data = dest.LockBits(new Rectangle(0, 0, tw, th), ImageLockMode.WriteOnly, PixelFormat.Format24bppRgb);
        try
        {
            var rowBytes = tw * 3;
            var rowBuffer = new byte[rowBytes];
            for (var y = 0; y < th; y++)
            {
                for (var x = 0; x < tw; x++)
                {
                    var srcIdx = (y * tw + x) * 4;
                    var a = bgra[srcIdx + 3];
                    var inv = 255 - a;
                    var b = (byte)((bgra[srcIdx] * a + 255 * inv) / 255);
                    var g = (byte)((bgra[srcIdx + 1] * a + 255 * inv) / 255);
                    var r = (byte)((bgra[srcIdx + 2] * a + 255 * inv) / 255);
                    var dstIdx = x * 3;
                    rowBuffer[dstIdx] = b;
                    rowBuffer[dstIdx + 1] = g;
                    rowBuffer[dstIdx + 2] = r;
                }

                Marshal.Copy(rowBuffer, 0, data.Scan0 + y * data.Stride, rowBytes);
            }
        }
        finally
        {
            dest.UnlockBits(data);
        }

        dest.Save(destPngPath, ImageFormat.Png);
        return (tw, th);
    }

    public static (int Width, int Height) ComputeTargetSize(int width, int height, int maxEdge)
    {
        var edge = Math.Max(width, height);
        if (edge <= maxEdge)
        {
            return (width, height);
        }

        var scale = maxEdge / (double)edge;
        return (Math.Max(1, (int)Math.Round(width * scale)), Math.Max(1, (int)Math.Round(height * scale)));
    }

    private static bool LooksLikeWicOnly(string path)
    {
        try
        {
            Span<byte> header = stackalloc byte[16];
            using var stream = File.OpenRead(path);
            if (stream.Read(header) < 12)
            {
                return false;
            }

            if (header[0] == (byte)'R' && header[1] == (byte)'I' && header[2] == (byte)'F' && header[3] == (byte)'F'
                && header[8] == (byte)'W' && header[9] == (byte)'E' && header[10] == (byte)'B' && header[11] == (byte)'P')
            {
                return true;
            }

            return header[4] == (byte)'f' && header[5] == (byte)'t' && header[6] == (byte)'y' && header[7] == (byte)'p';
        }
        catch
        {
            return false;
        }
    }
}
