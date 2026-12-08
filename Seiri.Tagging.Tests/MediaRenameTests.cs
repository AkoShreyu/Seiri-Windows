using Seiri.Core;

namespace Seiri.Tagging.Tests;

public class MediaRenameTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), $"seiri-rename-{Guid.NewGuid():N}");

    public MediaRenameTests()
    {
        Directory.CreateDirectory(_root);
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
    public void DestinationOccupied_ignores_the_source_and_flags_a_stranger()
    {
        var source = Path.Combine(_root, "a.png");
        var stranger = Path.Combine(_root, "b.txt");
        File.WriteAllText(source, "image");
        File.WriteAllText(stranger, "other");

        Assert.False(MediaRename.DestinationOccupied(source, source));
        Assert.False(MediaRename.DestinationOccupied(source, Path.Combine(_root, "missing.png")));
        Assert.True(MediaRename.DestinationOccupied(source, stranger));
        Assert.True(MediaRename.DestinationOccupied(null, stranger));
    }

    [Fact]
    public async Task ApplyAsync_rolls_back_when_a_later_move_or_the_index_update_fails()
    {
        var image = Path.Combine(_root, "a.png");
        var sidecar = Path.Combine(_root, "a.txt");
        var thumbDir = Path.Combine(_root, "thumbnail");
        var thumb = Path.Combine(thumbDir, "a.png.jpg");
        Directory.CreateDirectory(thumbDir);
        File.WriteAllText(image, "image");
        File.WriteAllText(sidecar, "tags");
        File.WriteAllText(thumb, "thumb");
        File.WriteAllText(Path.Combine(_root, "b.txt"), "stranger");

        var blocked = new List<MediaRename.Move>
        {
            new(image, Path.Combine(_root, "b.png")),
            new(sidecar, Path.Combine(_root, "b.txt")),
            new(thumb, Path.Combine(thumbDir, "b.png.jpg"))
        };

        await Assert.ThrowsAsync<IOException>(() => MediaRename.ApplyAsync(blocked, () => Task.CompletedTask));
        Assert.Equal("image", File.ReadAllText(image));
        Assert.Equal("tags", File.ReadAllText(sidecar));
        Assert.Equal("thumb", File.ReadAllText(thumb));
        Assert.False(File.Exists(Path.Combine(_root, "b.png")));
        Assert.Equal("stranger", File.ReadAllText(Path.Combine(_root, "b.txt")));

        var image2 = Path.Combine(_root, "c.png");
        var sidecar2 = Path.Combine(_root, "c.txt");
        var thumb2 = Path.Combine(thumbDir, "c.png.jpg");
        var moved = new List<MediaRename.Move>
        {
            new(image, image2),
            new(sidecar, sidecar2),
            new(thumb, thumb2)
        };

        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            MediaRename.ApplyAsync(moved, () => throw new InvalidOperationException("index")));

        Assert.Equal("image", File.ReadAllText(image));
        Assert.Equal("tags", File.ReadAllText(sidecar));
        Assert.Equal("thumb", File.ReadAllText(thumb));
        Assert.False(File.Exists(image2));
        Assert.False(File.Exists(sidecar2));
        Assert.False(File.Exists(thumb2));
    }

    [Fact]
    public async Task ApplyAsync_moves_image_sidecar_and_thumb_then_commits()
    {
        var image = Path.Combine(_root, "a.png");
        var sidecar = Path.Combine(_root, "a.txt");
        File.WriteAllText(image, "image");
        File.WriteAllText(sidecar, "tags");
        var destDir = Path.Combine(_root, "nested");
        var image2 = Path.Combine(destDir, "b.png");
        var sidecar2 = Path.Combine(destDir, "b.txt");
        var committed = false;

        await MediaRename.ApplyAsync(
            [new MediaRename.Move(image, image2), new MediaRename.Move(sidecar, sidecar2)],
            () =>
            {
                committed = true;
                return Task.CompletedTask;
            });

        Assert.True(committed);
        Assert.Equal("image", File.ReadAllText(image2));
        Assert.Equal("tags", File.ReadAllText(sidecar2));
        Assert.False(File.Exists(image));
        Assert.False(File.Exists(sidecar));
    }

    [Fact]
    public async Task ApplyAsync_copies_a_shared_sidecar_and_deletes_the_copy_on_rollback()
    {
        var image = Path.Combine(_root, "shot.jpg");
        var sidecar = Path.Combine(_root, "shot.txt");
        File.WriteAllText(image, "image");
        File.WriteAllText(sidecar, "tags");
        var image2 = Path.Combine(_root, "photo.jpg");
        var sidecar2 = Path.Combine(_root, "photo.txt");

        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            MediaRename.ApplyAsync(
                [new MediaRename.Move(image, image2), new MediaRename.Move(sidecar, sidecar2, Copy: true)],
                () => throw new InvalidOperationException("index")));

        Assert.Equal("image", File.ReadAllText(image));
        Assert.Equal("tags", File.ReadAllText(sidecar));
        Assert.False(File.Exists(image2));
        Assert.False(File.Exists(sidecar2));

        var committed = false;
        await MediaRename.ApplyAsync(
            [new MediaRename.Move(image, image2), new MediaRename.Move(sidecar, sidecar2, Copy: true)],
            () =>
            {
                committed = true;
                return Task.CompletedTask;
            });

        Assert.True(committed);
        Assert.Equal("image", File.ReadAllText(image2));
        Assert.Equal("tags", File.ReadAllText(sidecar));
        Assert.Equal("tags", File.ReadAllText(sidecar2));
        Assert.False(File.Exists(image));
    }
}
