namespace Seiri.Core;

/// <summary>
/// EXIF orientation (1–8). Dimension reading and the tagger decoders share this so a phone
/// photo is not measured one way and embedded another.
/// </summary>
public static class ExifOrientation
{
    public static bool SwapsAxes(int orientation) => orientation is 5 or 6 or 7 or 8;

    public static int TryReadPath(string path)
    {
        try
        {
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
            return TryRead(stream);
        }
        catch
        {
            return 1;
        }
    }

    public static int TryRead(Stream stream)
    {
        try
        {
            if (!stream.CanSeek)
            {
                return 1;
            }

            Span<byte> header = stackalloc byte[12];
            var n = stream.Read(header);
            if (n >= 2 && header[0] == 0xFF && header[1] == 0xD8)
            {
                stream.Position = 2;
                return ReadJpeg(stream);
            }

            if (n >= 12
                && header[0] == (byte)'R' && header[1] == (byte)'I' && header[2] == (byte)'F' && header[3] == (byte)'F'
                && header[8] == (byte)'W' && header[9] == (byte)'E' && header[10] == (byte)'B' && header[11] == (byte)'P')
            {
                stream.Position = 12;
                return ReadWebp(stream);
            }

            stream.Position = 0;
            return ScanEmbeddedExif(stream);
        }
        catch
        {
            return 1;
        }
    }

    public static int FromJpegApp1(ReadOnlySpan<byte> payload)
    {
        if (payload.Length < 8
            || payload[0] != (byte)'E' || payload[1] != (byte)'x' || payload[2] != (byte)'i' || payload[3] != (byte)'f')
        {
            return 1;
        }

        return FromTiff(payload[6..]);
    }

    public static int FromTiff(ReadOnlySpan<byte> payload)
    {
        if (payload.Length < 8)
        {
            return 1;
        }

        var little = payload[0] == (byte)'I' && payload[1] == (byte)'I';
        var big = payload[0] == (byte)'M' && payload[1] == (byte)'M';
        if (!little && !big)
        {
            return 1;
        }

        var ifd = Read32(payload, 4, little);
        if (ifd < 0 || ifd + 2 > payload.Length)
        {
            return 1;
        }

        var count = Read16(payload, ifd, little);
        var pos = ifd + 2;
        for (var i = 0; i < count; i++, pos += 12)
        {
            if (pos + 12 > payload.Length)
            {
                break;
            }

            if (Read16(payload, pos, little) != 0x0112)
            {
                continue;
            }

            var type = Read16(payload, pos + 2, little);
            var value = type == 3 ? Read16(payload, pos + 8, little) : Read32(payload, pos + 8, little);
            return value is >= 1 and <= 8 ? value : 1;
        }

        return 1;
    }

    private static int Read16(ReadOnlySpan<byte> payload, int offset, bool little) =>
        little ? payload[offset] | (payload[offset + 1] << 8) : (payload[offset] << 8) | payload[offset + 1];

    private static int Read32(ReadOnlySpan<byte> payload, int offset, bool little) =>
        little
            ? payload[offset] | (payload[offset + 1] << 8) | (payload[offset + 2] << 16) | (payload[offset + 3] << 24)
            : (payload[offset] << 24) | (payload[offset + 1] << 16) | (payload[offset + 2] << 8) | payload[offset + 3];

    public static (byte[] Bgra, int Width, int Height) ApplyBgra(byte[] bgra, int width, int height, int orientation)
    {
        if (bgra is null)
        {
            throw new ArgumentNullException(nameof(bgra));
        }

        if (width <= 0 || height <= 0 || orientation is < 2 or > 8)
        {
            return (bgra, width, height);
        }

        if ((long)width * height * 4 > bgra.Length)
        {
            throw new ArgumentException("BGRA buffer is shorter than width * height.", nameof(bgra));
        }

        var swap = SwapsAxes(orientation);
        var nw = swap ? height : width;
        var nh = swap ? width : height;
        var dest = new byte[nw * nh * 4];
        for (var y = 0; y < nh; y++)
        {
            for (var x = 0; x < nw; x++)
            {
                int sx;
                int sy;
                switch (orientation)
                {
                    case 2:
                        sx = width - 1 - x;
                        sy = y;
                        break;
                    case 3:
                        sx = width - 1 - x;
                        sy = height - 1 - y;
                        break;
                    case 4:
                        sx = x;
                        sy = height - 1 - y;
                        break;
                    case 5:
                        sx = y;
                        sy = x;
                        break;
                    case 6:
                        sx = y;
                        sy = height - 1 - x;
                        break;
                    case 7:
                        sx = width - 1 - y;
                        sy = height - 1 - x;
                        break;
                    default:
                        sx = width - 1 - y;
                        sy = x;
                        break;
                }

                var s = (sy * width + sx) * 4;
                var d = (y * nw + x) * 4;
                dest[d] = bgra[s];
                dest[d + 1] = bgra[s + 1];
                dest[d + 2] = bgra[s + 2];
                dest[d + 3] = bgra[s + 3];
            }
        }

        return (dest, nw, nh);
    }

    private static int ReadJpeg(Stream stream)
    {
        var orientation = 1;
        while (stream.Position < stream.Length)
        {
            var b = stream.ReadByte();
            if (b < 0)
            {
                return orientation;
            }

            if (b != 0xFF)
            {
                continue;
            }

            int marker;
            do
            {
                marker = stream.ReadByte();
            }
            while (marker == 0xFF);

            if (marker < 0 || marker == 0xD9 || marker == 0xDA)
            {
                return orientation;
            }

            if (marker is >= 0xD0 and <= 0xD7 or 0x01)
            {
                continue;
            }

            var lenHi = stream.ReadByte();
            var lenLo = stream.ReadByte();
            if (lenHi < 0 || lenLo < 0)
            {
                return orientation;
            }

            var len = (lenHi << 8) | lenLo;
            if (len < 2)
            {
                return orientation;
            }

            var payloadLength = len - 2;
            if (marker == 0xE1)
            {
                if (payloadLength is > 0 and <= 1024 * 1024)
                {
                    var payload = new byte[payloadLength];
                    if (stream.Read(payload) == payload.Length)
                    {
                        var value = FromJpegApp1(payload);
                        if (value != 1)
                        {
                            orientation = value;
                        }
                    }
                }
                else if (payloadLength > 0)
                {
                    stream.Position += payloadLength;
                }

                continue;
            }

            if (marker is 0xC0 or 0xC1 or 0xC2 or 0xC3 or 0xC9 or 0xCA or 0xCB)
            {
                return orientation;
            }

            stream.Position += payloadLength;
        }

        return orientation;
    }

    private static int ReadWebp(Stream stream)
    {
        Span<byte> hdr = stackalloc byte[8];
        while (stream.Position + 8 <= stream.Length)
        {
            if (stream.Read(hdr) < 8)
            {
                return 1;
            }

            var size = hdr[4] | (hdr[5] << 8) | (hdr[6] << 16) | (hdr[7] << 24);
            if (size < 0 || stream.Position + size > stream.Length)
            {
                return 1;
            }

            var isExif = hdr[0] == (byte)'E' && hdr[1] == (byte)'X' && hdr[2] == (byte)'I' && hdr[3] == (byte)'F';
            if (!isExif)
            {
                stream.Position += size + (size & 1);
                continue;
            }

            var data = new byte[size];
            if (stream.Read(data) != size)
            {
                return 1;
            }

            if (data.Length >= 6 && data[0] == (byte)'E' && data[1] == (byte)'x' && data[2] == (byte)'i' && data[3] == (byte)'f')
            {
                return FromJpegApp1(data);
            }

            return FromTiff(data);
        }

        return 1;
    }

    private static int ScanEmbeddedExif(Stream stream)
    {
        var remaining = stream.Length - stream.Position;
        if (remaining < 8)
        {
            return 1;
        }

        var count = (int)Math.Min(remaining, 4 * 1024 * 1024);
        var buf = new byte[count];
        var read = stream.Read(buf);
        var span = buf.AsSpan(0, read);
        ReadOnlySpan<byte> magic = "Exif\0\0"u8;
        var idx = span.IndexOf(magic);
        if (idx < 0)
        {
            return 1;
        }

        return FromJpegApp1(span[idx..]);
    }
}
