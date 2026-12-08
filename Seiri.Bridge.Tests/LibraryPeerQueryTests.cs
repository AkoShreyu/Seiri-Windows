using Seiri.Core.Contracts;
using Seiri.Core.Models;
using Seiri.Infrastructure;

namespace Seiri.Bridge.Tests;

public class LibraryPeerQueryTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), $"seiri-peers-{Guid.NewGuid():N}");

    public LibraryPeerQueryTests() => Directory.CreateDirectory(_root);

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
    public async Task Open_library_query_throws_when_the_index_is_missing_or_fails()
    {
        var registry = new MemoryRegistry();
        await using var libraries = new LibraryService(registry, new FileMediaScanner());
        File.WriteAllText(Path.Combine(_root, "shot.jpg"), "not-a-real-jpeg");

        var info = await libraries.AddAsync(_root);
        var rows = await libraries.QueryOpenLibraryAsync(new MediaQuery { LibraryRoot = info.RootPath });
        Assert.Contains(rows, item => item.RelPath == "shot.jpg");

        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            libraries.QueryOpenLibraryAsync(new MediaQuery { LibraryRoot = Path.Combine(_root, "missing") }));

        var index = Assert.Single(libraries.OpenIndexes);
        await index.DisposeAsync();

        var failed = await Record.ExceptionAsync(() =>
            libraries.QueryOpenLibraryAsync(new MediaQuery { LibraryRoot = info.RootPath }));
        Assert.NotNull(failed);

        var swallowed = await libraries.QueryAsync(new MediaQuery { LibraryRoot = info.RootPath });
        Assert.Empty(swallowed);
    }

    private sealed class MemoryRegistry : ILibraryRegistry
    {
        private List<string> _roots = [];

        public IReadOnlyList<string> GetRoots() => _roots;

        public void Save(IEnumerable<string> roots) => _roots = roots.ToList();
    }
}
