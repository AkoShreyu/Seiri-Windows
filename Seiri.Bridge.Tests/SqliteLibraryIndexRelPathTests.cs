using Microsoft.Data.Sqlite;
using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Bridge.Tests;

public class SqliteLibraryIndexRelPathTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), $"seiri-index-{Guid.NewGuid():N}");

    public SqliteLibraryIndexRelPathTests()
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
    public async Task RelPathExists_includes_missing_rows_and_excludes_the_current_id()
    {
        await using var index = new SqliteLibraryIndex(_root, GeneratedLayout.FolderName);
        await index.InitializeAsync();

        await index.UpsertMediaAsync(
        [
            Item("keep.png"),
            Item("gone.png")
        ]);

        var present = await index.QueryAsync(new MediaQuery());
        var keepId = present.Single(i => i.RelPath == "keep.png").Id;
        var goneId = present.Single(i => i.RelPath == "gone.png").Id;

        await index.MarkMissingExceptAsync(["keep.png"]);

        var visible = await index.QueryAsync(new MediaQuery());
        Assert.DoesNotContain(visible, i => i.RelPath == "gone.png");

        Assert.True(await index.RelPathExistsAsync("gone.png", exceptMediaId: 0));
        Assert.True(await index.RelPathExistsAsync("keep.png", exceptMediaId: goneId));
        Assert.False(await index.RelPathExistsAsync("gone.png", exceptMediaId: goneId));
        Assert.False(await index.RelPathExistsAsync("free.png", exceptMediaId: keepId));

        var clash = new RenamePlan("gone.png", "gone.png", "gone.txt", "thumbnail/gone.png.jpg");
        await Assert.ThrowsAsync<SqliteException>(() => index.UpdatePathsAsync(keepId, clash));
        Assert.True(await index.RelPathExistsAsync("keep.png", exceptMediaId: goneId));
        Assert.False(await index.RelPathExistsAsync("keep.png", exceptMediaId: keepId));
        Assert.True(await index.RelPathExistsAsync("gone.png", exceptMediaId: keepId));
    }

    private MediaItem Item(string rel) => new()
    {
        LibraryRoot = _root,
        RelPath = rel,
        FileName = rel,
        Ext = "png",
        Kind = MediaKind.Image,
        ByteSize = 4,
        MtimeUtc = DateTimeOffset.UtcNow,
        AddedAt = DateTimeOffset.UtcNow
    };
}
