using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Bridge.Tests;

public class SqliteLibraryIndexDateAndSidecarTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), $"seiri-index-{Guid.NewGuid():N}");

    public SqliteLibraryIndexDateAndSidecarTests()
    {
        Directory.CreateDirectory(Path.Combine(_root, GeneratedLayout.FolderName));
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_root, recursive: true);
        }
        catch
        {
        }
    }

    [Fact]
    public async Task Date_exact_uses_the_local_day_not_the_utc_date()
    {
        await using var index = new SqliteLibraryIndex(_root, GeneratedLayout.FolderName);
        await index.InitializeAsync();

        var day = new DateTime(2026, 12, 8);
        var morning = LocalDay.AtLocalMidnight(day).AddHours(2);
        var previousEvening = LocalDay.AtLocalMidnight(day).AddMinutes(-30);
        await index.UpsertMediaAsync(
        [
            Item("morning.jpg", morning),
            Item("evening.jpg", previousEvening)
        ]);

        var exact = await index.QueryAsync(new MediaQuery { DateExact = day });
        Assert.Contains(exact, item => item.RelPath == "morning.jpg");
        Assert.DoesNotContain(exact, item => item.RelPath == "evening.jpg");

        var after = await index.QueryAsync(new MediaQuery { DateAfter = day });
        Assert.DoesNotContain(after, item => item.RelPath == "morning.jpg");
        Assert.DoesNotContain(after, item => item.RelPath == "evening.jpg");

        var before = await index.QueryAsync(new MediaQuery { DateBefore = day });
        Assert.Contains(before, item => item.RelPath == "evening.jpg");
        Assert.DoesNotContain(before, item => item.RelPath == "morning.jpg");
    }

    [Fact]
    public async Task Missing_sidecar_clears_tags_only_when_the_image_is_still_there()
    {
        await using var index = new SqliteLibraryIndex(_root, GeneratedLayout.FolderName);
        await index.InitializeAsync();

        var keptImage = Path.Combine(_root, "kept.jpg");
        var keptSidecar = Path.Combine(_root, "kept.txt");
        var goneImage = Path.Combine(_root, "gone.jpg");
        var goneSidecar = Path.Combine(_root, "gone.txt");
        await File.WriteAllTextAsync(keptImage, "img");
        await File.WriteAllTextAsync(keptSidecar, "cat");
        await File.WriteAllTextAsync(goneImage, "img");
        await File.WriteAllTextAsync(goneSidecar, "dog");

        await index.UpsertMediaAsync([Item("kept.jpg", DateTimeOffset.UtcNow), Item("gone.jpg", DateTimeOffset.UtcNow)]);
        var imported = await index.QueryAsync(new MediaQuery());
        Assert.Equal(1, imported.Single(item => item.RelPath == "kept.jpg").TagCount);
        Assert.Equal(1, imported.Single(item => item.RelPath == "gone.jpg").TagCount);

        File.Delete(keptSidecar);
        File.Delete(goneImage);
        File.Delete(goneSidecar);
        await index.UpsertMediaAsync([Item("kept.jpg", DateTimeOffset.UtcNow), Item("gone.jpg", DateTimeOffset.UtcNow)]);

        var after = await index.QueryAsync(new MediaQuery());
        Assert.Equal(0, after.Single(item => item.RelPath == "kept.jpg").TagCount);
        Assert.Equal(1, after.Single(item => item.RelPath == "gone.jpg").TagCount);
    }

    [Fact]
    public void Jpeg_orientation_6_swaps_reported_dimensions()
    {
        var path = Path.Combine(_root, "turned.jpg");
        File.WriteAllBytes(path, JpegWithOrientation(6, width: 4, height: 2));
        var size = ImageDimensions.TryRead(path);
        Assert.Equal((2, 4), size);
    }

    [Fact]
    public void Webp_orientation_5_through_8_swaps_canvas_axes()
    {
        var vp8x = Path.Combine(_root, "turned.webp");
        File.WriteAllBytes(vp8x, WebpVp8X(8, 4, 6));
        Assert.Equal((4, 8), ImageDimensions.TryRead(vp8x));

        var namedJpg = Path.Combine(_root, "actually.jpg");
        File.WriteAllBytes(namedJpg, WebpVp8X(8, 4, 8));
        Assert.Equal((4, 8), ImageDimensions.TryRead(namedJpg));

        var upright = Path.Combine(_root, "upright.webp");
        File.WriteAllBytes(upright, WebpVp8X(8, 4, 1));
        Assert.Equal((8, 4), ImageDimensions.TryRead(upright));

        var flipped = Path.Combine(_root, "flipped.webp");
        File.WriteAllBytes(flipped, WebpVp8X(8, 4, 3));
        Assert.Equal((8, 4), ImageDimensions.TryRead(flipped));

        var lossy = Path.Combine(_root, "lossy.webp");
        File.WriteAllBytes(lossy, WebpVp8(8, 4, 5));
        Assert.Equal((4, 8), ImageDimensions.TryRead(lossy));

        var plain = Path.Combine(_root, "plain.webp");
        File.WriteAllBytes(plain, WebpVp8(8, 4, null));
        Assert.Equal((8, 4), ImageDimensions.TryRead(plain));
    }

    private MediaItem Item(string rel, DateTimeOffset modified) => new()
    {
        LibraryRoot = _root,
        RelPath = rel,
        FileName = rel,
        Ext = "jpg",
        Kind = MediaKind.Image,
        ByteSize = 4,
        MtimeUtc = modified,
        AddedAt = modified
    };

    private static byte[] JpegWithOrientation(ushort orientation, int width, int height)
    {
        var tiff = new byte[26];
        tiff[0] = (byte)'I';
        tiff[1] = (byte)'I';
        tiff[2] = 0x2A;
        tiff[4] = 8;
        tiff[8] = 1;
        tiff[10] = 0x12;
        tiff[11] = 0x01;
        tiff[12] = 3;
        tiff[14] = 1;
        tiff[18] = (byte)orientation;
        tiff[19] = (byte)(orientation >> 8);
        var payload = new byte[6 + tiff.Length];
        payload[0] = (byte)'E';
        payload[1] = (byte)'x';
        payload[2] = (byte)'i';
        payload[3] = (byte)'f';
        tiff.CopyTo(payload, 6);
        var len = 2 + payload.Length;
        var sof = new byte[]
        {
            0xFF, 0xC0, 0x00, 0x0B, 0x08,
            (byte)(height >> 8), (byte)height,
            (byte)(width >> 8), (byte)width,
            0x01, 0x01, 0x11, 0x00
        };
        var app = new byte[4 + payload.Length];
        app[0] = 0xFF;
        app[1] = 0xE1;
        app[2] = (byte)(len >> 8);
        app[3] = (byte)len;
        payload.CopyTo(app, 4);
        return [0xFF, 0xD8, .. app, .. sof, 0xFF, 0xD9];
    }

    private static byte[] WebpVp8X(int width, int height, ushort orientation)
    {
        var w = width - 1;
        var h = height - 1;
        var vp8x = new byte[]
        {
            (byte)'V', (byte)'P', (byte)'8', (byte)'X',
            10, 0, 0, 0,
            0x08, 0, 0, 0,
            (byte)w, (byte)(w >> 8), (byte)(w >> 16),
            (byte)h, (byte)(h >> 8), (byte)(h >> 16)
        };
        var exif = ExifChunk(orientation);
        var chunks = new byte[vp8x.Length + exif.Length];
        vp8x.CopyTo(chunks, 0);
        exif.CopyTo(chunks, vp8x.Length);
        return RiffWebp(chunks);
    }

    private static byte[] WebpVp8(int width, int height, ushort? orientation)
    {
        var frame = new byte[10];
        frame[6] = (byte)width;
        frame[7] = (byte)((width >> 8) & 0x3F);
        frame[8] = (byte)height;
        frame[9] = (byte)((height >> 8) & 0x3F);
        var header = new byte[]
        {
            (byte)'V', (byte)'P', (byte)'8', (byte)' ',
            10, 0, 0, 0
        };
        var exif = orientation is ushort value ? ExifChunk(value) : [];
        var chunks = new byte[header.Length + frame.Length + exif.Length];
        header.CopyTo(chunks, 0);
        frame.CopyTo(chunks, header.Length);
        exif.CopyTo(chunks, header.Length + frame.Length);
        return RiffWebp(chunks);
    }

    private static byte[] ExifChunk(ushort orientation)
    {
        var tiff = new byte[26];
        tiff[0] = (byte)'I';
        tiff[1] = (byte)'I';
        tiff[2] = 0x2A;
        tiff[4] = 8;
        tiff[8] = 1;
        tiff[10] = 0x12;
        tiff[11] = 0x01;
        tiff[12] = 3;
        tiff[14] = 1;
        tiff[18] = (byte)orientation;
        tiff[19] = (byte)(orientation >> 8);
        var payload = new byte[6 + tiff.Length];
        payload[0] = (byte)'E';
        payload[1] = (byte)'x';
        payload[2] = (byte)'i';
        payload[3] = (byte)'f';
        tiff.CopyTo(payload, 6);

        var chunk = new byte[8 + payload.Length];
        chunk[0] = (byte)'E';
        chunk[1] = (byte)'X';
        chunk[2] = (byte)'I';
        chunk[3] = (byte)'F';
        chunk[4] = (byte)payload.Length;
        chunk[5] = (byte)(payload.Length >> 8);
        chunk[6] = (byte)(payload.Length >> 16);
        chunk[7] = (byte)(payload.Length >> 24);
        payload.CopyTo(chunk, 8);
        return chunk;
    }

    private static byte[] RiffWebp(byte[] chunks)
    {
        var size = 4 + chunks.Length;
        var file = new byte[8 + size];
        file[0] = (byte)'R';
        file[1] = (byte)'I';
        file[2] = (byte)'F';
        file[3] = (byte)'F';
        file[4] = (byte)size;
        file[5] = (byte)(size >> 8);
        file[6] = (byte)(size >> 16);
        file[7] = (byte)(size >> 24);
        file[8] = (byte)'W';
        file[9] = (byte)'E';
        file[10] = (byte)'B';
        file[11] = (byte)'P';
        chunks.CopyTo(file, 12);
        return file;
    }
}
