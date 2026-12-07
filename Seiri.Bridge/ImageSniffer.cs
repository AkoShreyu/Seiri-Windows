using System.Buffers.Binary;

namespace Seiri.Bridge;

public sealed record SniffedImage(string Extension, int Width, int Height);

/// <summary>
/// Magic-byte sniffing and header checks for uploaded proxies (PNG/JPEG, <= 100 MP) and backup originals.
/// </summary>
public static class ImageSniffer
{
    public const long MaxPixels = 100_000_000L;

    public static bool TryValidateOriginal(string filePath, out string? extension, out string error)
    {
        extension = null;
        error = string.Empty;

        try
        {
            using var fs = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read);
            Span<byte> header = stackalloc byte[32];
            var read = fs.Read(header);
            if (read < 2)
            {
                error = "File too small to be a valid image.";
                return false;
            }

            // PNG
            if (read >= 8
                && header[0] == 0x89 && header[1] == 0x50 && header[2] == 0x4E && header[3] == 0x47
                && header[4] == 0x0D && header[5] == 0x0A && header[6] == 0x1A && header[7] == 0x0A)
            {
                extension = ".png";
                return true;
            }

            // JPEG
            if (read >= 3 && header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF)
            {
                extension = ".jpg";
                return true;
            }

            // WebP: RIFF....WEBP
            if (read >= 12
                && header[0] == (byte)'R' && header[1] == (byte)'I' && header[2] == (byte)'F' && header[3] == (byte)'F'
                && header[8] == (byte)'W' && header[9] == (byte)'E' && header[10] == (byte)'B' && header[11] == (byte)'P')
            {
                extension = ".webp";
                return true;
            }

            // GIF87a / GIF89a
            if (read >= 6
                && header[0] == (byte)'G' && header[1] == (byte)'I' && header[2] == (byte)'F'
                && header[3] == (byte)'8' && (header[4] == (byte)'7' || header[4] == (byte)'9') && header[5] == (byte)'a')
            {
                extension = ".gif";
                return true;
            }

            // BMP
            if (header[0] == (byte)'B' && header[1] == (byte)'M')
            {
                extension = ".bmp";
                return true;
            }

            // TIFF (little or big endian)
            if (read >= 4
                && ((header[0] == (byte)'I' && header[1] == (byte)'I' && header[2] == 0x2A && header[3] == 0x00)
                    || (header[0] == (byte)'M' && header[1] == (byte)'M' && header[2] == 0x00 && header[3] == 0x2A)))
            {
                extension = ".tif";
                return true;
            }

            // JXL raw codestream (FF 0A) or ISOBMFF box (00 00 00 0C 4A 58 4C 20 0D 0A 87 0A)
            if ((header[0] == 0xFF && header[1] == 0x0A)
                || (read >= 12
                    && header[4] == (byte)'J' && header[5] == (byte)'X' && header[6] == (byte)'L' && header[7] == (byte)' '))
            {
                extension = ".jxl";
                return true;
            }

            // ISO BMFF (HEIC/HEIF/AVIF): "ftyp" at offset 4, major brand at 8..12
            if (read >= 12
                && header[4] == (byte)'f' && header[5] == (byte)'t' && header[6] == (byte)'y' && header[7] == (byte)'p')
            {
                var brand = System.Text.Encoding.ASCII.GetString(header.Slice(8, 4));
                if (brand is "avif" or "avis")
                {
                    extension = ".avif";
                    return true;
                }

                if (brand is "heic" or "heix" or "hevc" or "hevx" or "mif1" or "msf1")
                {
                    extension = ".heic";
                    return true;
                }
            }

            error = "Unsupported original image format.";
            return false;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            return false;
        }
    }

    public static bool TryValidateProxy(string filePath, out SniffedImage? info, out string error)
    {
        info = null;
        error = string.Empty;

        try
        {
            using var fs = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read);
            Span<byte> header = stackalloc byte[24];
            var read = fs.Read(header);
            if (read < 12)
            {
                error = "File too small to be a valid image.";
                return false;
            }

            // PNG: 89 50 4E 47 0D 0A 1A 0A + IHDR (13 bytes at offset 16..24)
            if (read >= 24
                && header[0] == 0x89 && header[1] == 0x50 && header[2] == 0x4E && header[3] == 0x47
                && header[4] == 0x0D && header[5] == 0x0A && header[6] == 0x1A && header[7] == 0x0A)
            {
                if (header[12] != (byte)'I' || header[13] != (byte)'H' || header[14] != (byte)'D' || header[15] != (byte)'R')
                {
                    error = "Malformed PNG IHDR header.";
                    return false;
                }

                var w = BinaryPrimitives.ReadInt32BigEndian(header.Slice(16, 4));
                var h = BinaryPrimitives.ReadInt32BigEndian(header.Slice(20, 4));
                if (w <= 0 || h <= 0 || (long)w * h > MaxPixels)
                {
                    error = $"Image dimensions {w}x{h} exceed limit.";
                    return false;
                }

                info = new SniffedImage(".png", w, h);
                return true;
            }

            // JPEG: FF D8 FF
            if (header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF)
            {
                fs.Position = 2;
                if (!TryReadJpegDimensions(fs, out var w, out var h))
                {
                    error = "Malformed JPEG header.";
                    return false;
                }

                if (w <= 0 || h <= 0 || (long)w * h > MaxPixels)
                {
                    error = $"Image dimensions {w}x{h} exceed limit.";
                    return false;
                }

                info = new SniffedImage(".jpg", w, h);
                return true;
            }

            error = "Unsupported proxy format (expected PNG or JPEG).";
            return false;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            return false;
        }
    }

    private static bool TryReadJpegDimensions(Stream fs, out int width, out int height)
    {
        width = 0;
        height = 0;
        Span<byte> buf = stackalloc byte[9];

        while (true)
        {
            var b = fs.ReadByte();
            if (b < 0)
            {
                return false;
            }

            if (b != 0xFF)
            {
                continue;
            }

            var marker = fs.ReadByte();
            while (marker == 0xFF)
            {
                marker = fs.ReadByte();
            }

            if (marker < 0 || marker == 0xD9 || marker == 0xDA)
            {
                return false;
            }

            if (marker == 0x00 || (marker >= 0xD0 && marker <= 0xD7) || marker == 0x01)
            {
                continue;
            }

            if (fs.Read(buf[..2]) != 2)
            {
                return false;
            }

            var len = BinaryPrimitives.ReadUInt16BigEndian(buf[..2]);
            if (len < 2)
            {
                return false;
            }

            // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
            if (marker is 0xC0 or 0xC1 or 0xC2 or 0xC3 or 0xC5 or 0xC6 or 0xC7 or 0xC9 or 0xCA or 0xCB or 0xCD or 0xCE or 0xCF)
            {
                if (len < 7 || fs.Read(buf[..5]) != 5)
                {
                    return false;
                }

                height = BinaryPrimitives.ReadUInt16BigEndian(buf.Slice(1, 2));
                width = BinaryPrimitives.ReadUInt16BigEndian(buf.Slice(3, 2));
                return width > 0 && height > 0;
            }

            fs.Seek(len - 2, SeekOrigin.Current);
        }
    }
}
