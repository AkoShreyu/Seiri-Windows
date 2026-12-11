using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Tests;

public class GalleryLayoutTests
{
    [Fact]
    public void Grid_headers_span_full_width_and_tiles_are_square()
    {
        var items = new List<GalleryEntry>
        {
            GalleryEntry.ForHeader("January 1, 2026"),
            GalleryEntry.ForMedia(Item(1, 800, 600)),
            GalleryEntry.ForMedia(Item(2, 800, 600)),
            GalleryEntry.ForHeader("January 2, 2026"),
            GalleryEntry.ForMedia(Item(3, 100, 100))
        };

        var (rects, height) = GalleryLayoutMath.Build(
            items, GalleryLayoutMode.Grid, width: 456, tileSize: 220, spacing: 8,
            masonryColumnWidth: 220, riverRowHeight: 200);

        Assert.Equal(5, rects.Length);
        Assert.Equal(456, rects[0].Width);
        Assert.Equal(GalleryLayoutMath.HeaderHeight, rects[0].Height);
        Assert.Equal(rects[1].Width, rects[1].Height);
        Assert.True(rects[3].Y > rects[1].Y);
        Assert.True(height > rects[^1].Y);
    }

    [Fact]
    public void Viewport_of_50k_grid_realizes_dozens_not_thousands()
    {
        var entries = new List<GalleryEntry>(50_400);
        for (var i = 0; i < 50_000; i++)
        {
            if (i % 200 == 0)
            {
                entries.Add(GalleryEntry.ForHeader($"Day {i / 200}"));
            }

            entries.Add(GalleryEntry.ForMedia(Item(i, 640, 480)));
        }

        var sw = System.Diagnostics.Stopwatch.StartNew();
        var (rects, height) = GalleryLayoutMath.Build(
            entries, GalleryLayoutMode.Grid, width: 1200, tileSize: 220, spacing: 8,
            masonryColumnWidth: 220, riverRowHeight: 200);
        sw.Stop();

        Assert.True(sw.ElapsedMilliseconds < 250, $"layout took {sw.ElapsedMilliseconds}ms");
        Assert.Equal(entries.Count, rects.Length);
        Assert.True(height > 1_000_000);

        var visible = GalleryLayoutMath.CountVisible(rects, top: 0, bottom: 900);
        Assert.InRange(visible, 10, 80);
        var indices = GalleryLayoutMath.CollectVisible(rects, 0, 900);
        Assert.Equal(visible, indices.Count);
        Assert.True(indices[0] < indices[^1]);
        var later = GalleryLayoutMath.CollectVisible(rects, 500_000, 500_900);
        Assert.InRange(later.Count, 10, 80);
        Assert.True(later[0] > indices[^1]);
    }

    [Fact]
    public void ReplaceAll_is_a_single_reset()
    {
        var collection = new ResettableCollection<int>();
        var events = 0;
        collection.CollectionChanged += (_, _) => events++;
        collection.ReplaceAll([1, 2, 3, 4, 5]);
        Assert.Equal(1, events);
        Assert.Equal(5, collection.Count);
        collection.ReplaceAll(Enumerable.Range(0, 10_000).ToList());
        Assert.Equal(2, events);
        Assert.Equal(10_000, collection.Count);
    }

    [Fact]
    public void Grouping_name_uses_first_letter()
    {
        var items = new List<MediaItem>
        {
            Named(1, "alpha.png"),
            Named(2, "beta.png"),
            Named(3, "1start.png")
        };
        var entries = GalleryGrouping.Build(items, GroupKey.Name);
        Assert.Contains(entries, e => e.IsHeader && e.Header == "A");
        Assert.Contains(entries, e => e.IsHeader && e.Header == "B");
        Assert.Contains(entries, e => e.IsHeader && e.Header == "#");
        var (rects, _) = GalleryLayoutMath.Build(
            entries, GalleryLayoutMode.Grid, width: 456, tileSize: 220, spacing: 8,
            masonryColumnWidth: 220, riverRowHeight: 200);
        var marks = GalleryGrouping.Marks(entries, rects);
        Assert.True(marks.Length >= 3);
        Assert.Contains(marks, m => m.Major && m.TrackLabel == "A");
    }

    [Fact]
    public void Grouping_without_headers_still_labels_media()
    {
        var items = new List<MediaItem>
        {
            Named(1, "alpha.png"),
            Named(2, "beta.png")
        };
        var entries = GalleryGrouping.Build(items, GroupKey.Name, insertHeaders: false);
        Assert.DoesNotContain(entries, e => e.IsHeader);
        Assert.Contains(entries, e => e.GroupLabel == "A");
        Assert.Contains(entries, e => e.GroupLabel == "B");
    }

    [Fact]
    public void PlanRename_keeps_folder_and_extension()
    {
        var item = Named(1, "zhongli.png");
        item = new MediaItem
        {
            Id = item.Id,
            LibraryRoot = item.LibraryRoot,
            RelPath = "characters/zhongli.png",
            FileName = "zhongli.png",
            Ext = "png",
            Kind = MediaKind.Image,
            ByteSize = 1,
            MtimeUtc = DateTimeOffset.UtcNow,
            AddedAt = DateTimeOffset.UtcNow
        };
        var plan = MediaPaths.PlanRename(item, "zhongli2");
        Assert.Equal("characters/zhongli2.png", plan.RelPath);
        Assert.Equal("zhongli2.png", plan.FileName);
        Assert.Equal("characters/zhongli2.txt", plan.SidecarRel);
        Assert.Equal("thumbnail/characters/zhongli2.png.jpg", plan.ThumbRel);
    }

    [Fact]
    public void Masonry_uses_aspect_ratio()
    {
        var items = new List<GalleryEntry>
        {
            GalleryEntry.ForMedia(Item(1, 100, 200)),
            GalleryEntry.ForMedia(Item(2, 200, 100))
        };
        var (rects, _) = GalleryLayoutMath.Build(
            items, GalleryLayoutMode.Masonry, width: 448, tileSize: 220, spacing: 8,
            masonryColumnWidth: 220, riverRowHeight: 200);
        Assert.True(rects[0].Height > rects[0].Width);
        Assert.True(rects[1].Width > rects[1].Height);
    }

    private static MediaItem Item(int id, int w, int h) => new()
    {
        Id = id,
        FileName = $"{id}.png",
        RelPath = $"{id}.png",
        Ext = "png",
        Kind = MediaKind.Image,
        Width = w,
        Height = h,
        MtimeUtc = DateTimeOffset.UtcNow,
        AddedAt = DateTimeOffset.UtcNow
    };

    private static MediaItem Named(int id, string fileName)
    {
        var item = Item(id, 10, 10);
        return new MediaItem
        {
            Id = item.Id,
            FileName = fileName,
            RelPath = fileName,
            Ext = "png",
            Kind = MediaKind.Image,
            Width = 10,
            Height = 10,
            MtimeUtc = item.MtimeUtc,
            AddedAt = item.AddedAt
        };
    }
}
