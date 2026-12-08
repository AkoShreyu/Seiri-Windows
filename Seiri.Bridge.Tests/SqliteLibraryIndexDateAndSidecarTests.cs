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
}
