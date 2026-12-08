using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Onnx;

/// <summary>
/// GDI+ software decode for tagging and CLIP, with a CPU WIC fallback.
/// Shared by Seiri.exe and the tagger worker so the two processes cannot drift.
/// WIC CopyPixels is used when GDI+ rejects a file (WebP bytes named .jpg).
/// </summary>
public static class CpuImageLoader
{
    public static Task<TaggerImage> LoadScaledAsync(
        string path,
        uint maxEdge = 448,
        CancellationToken cancellationToken = default) =>
        DecodeWorker.RunAsync(() => LoadGdi(path, (int)maxEdge), cancellationToken);

    public static TaggerImage LoadGdi(string path, int maxEdge)
    {
        if (LooksLikeWicContainer(path))
        {
            try
            {
                return LoadWic(path, maxEdge);
            }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                AppLog.Write($"decode WIC failed {Path.GetFileName(path)}: {ex.Message}");
            }
        }

        try
        {
            return FromBitmap(path, maxEdge);
        }
        catch (Exception ex) when (ex is not OperationCanceledException and not InvalidDataException)
        {
            try
            {
                return LoadWic(path, maxEdge);
            }
            catch (Exception wicEx)
            {
                throw new InvalidDataException($"Could not decode '{path}'.", wicEx);
            }
        }
    }

    private static TaggerImage LoadWic(string path, int maxEdge)
    {
        var image = WicSoftwareDecoder.Load(path, maxEdge);
        AppLog.Write($"decode WIC fallback {Path.GetFileName(path)} {image.Width}x{image.Height}");
        return image;
    }

    private static bool LooksLikeWicContainer(string path)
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

            if (header[4] == (byte)'f' && header[5] == (byte)'t' && header[6] == (byte)'y' && header[7] == (byte)'p')
            {
                return true;
            }

            return false;
        }
        catch
        {
            return false;
        }
    }

    private static TaggerImage FromBitmap(string path, int maxEdge)
    {
        var orientation = ExifOrientation.TryReadPath(path);
        using var src = new Bitmap(path);
        var w = src.Width;
        var h = src.Height;
        if (w <= 0 || h <= 0)
        {
            throw new InvalidDataException($"Could not decode '{path}'.");
        }

        var nw = w;
        var nh = h;
        if (maxEdge > 0)
        {
            var factor = Math.Min(1.0, maxEdge / (double)Math.Max(w, h));
            nw = Math.Max(1, (int)Math.Round(w * factor));
            nh = Math.Max(1, (int)Math.Round(h * factor));
        }

        using var dest = new Bitmap(nw, nh, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(dest))
        {
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.DrawImage(src, 0, 0, nw, nh);
        }

        var rect = new Rectangle(0, 0, nw, nh);
        var data = dest.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        try
        {
            var bgra = new byte[nw * nh * 4];
            var stride = Math.Abs(data.Stride);
            for (var y = 0; y < nh; y++)
            {
                Marshal.Copy(IntPtr.Add(data.Scan0, y * stride), bgra, y * nw * 4, nw * 4);
            }

            var oriented = ExifOrientation.ApplyBgra(bgra, nw, nh, orientation);
            return new TaggerImage { Bgra = oriented.Bgra, Width = oriented.Width, Height = oriented.Height };
        }
        finally
        {
            dest.UnlockBits(data);
        }
    }
}
