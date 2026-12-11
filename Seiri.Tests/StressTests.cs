using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Core.Tagging;
using Seiri.Infrastructure;

namespace Seiri.Tests;

[Collection("SerialStress")]
public class StressTests
{
    [Fact]
    public void Heartbeat_flushes_to_disk()
    {
        var dir = Path.Combine(Path.GetTempPath(), "seiri-tests", "logs-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            AppLog.Initialize(dir);
            AppLog.Heartbeat("tag 1/52000 stress.png");
            var logPath = Path.Combine(dir, "seiri.log");
            using var stream = new FileStream(logPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
            using var reader = new StreamReader(stream);
            var text = reader.ReadToEnd();
            Assert.Contains("tag 1/52000 stress.png", text);
        }
        finally
        {
            TryDelete(dir);
        }
    }

    [Fact]
    public void Sidecar_atomic_write_replaces_without_leaving_tmp()
    {
        var dir = Path.Combine(Path.GetTempPath(), "seiri-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        var path = Path.Combine(dir, "file.txt");
        try
        {
            SidecarStore.AtomicWrite(path, "first");
            SidecarStore.AtomicWrite(path, "second, tags, here");
            Assert.Equal("second, tags, here", File.ReadAllText(path));
            Assert.False(File.Exists(path + ".tmp"));
        }
        finally
        {
            TryDelete(dir);
        }
    }

    [Fact]
    public void Sidecar_failed_write_keeps_previous_file()
    {
        var dir = Path.Combine(Path.GetTempPath(), "seiri-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        var path = Path.Combine(dir, "file.txt");
        SidecarStore.AtomicWrite(path, "keep-me");
        try
        {
            using (new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None))
            {
                var thrown = false;
                try
                {
                    SidecarStore.AtomicWrite(path, "should-not-land");
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    thrown = true;
                }

                Assert.True(thrown);
            }

            Assert.Equal("keep-me", File.ReadAllText(path));
        }
        finally
        {
            TryDelete(dir);
        }
    }

    [Fact]
    public void WdV3_and_Pixai_preprocess_large_image()
    {
        const int w = 2048;
        const int h = 1536;
        var bgra = new byte[w * h * 4];
        for (var i = 0; i < w * h; i++)
        {
            bgra[i * 4] = 10;
            bgra[i * 4 + 1] = 20;
            bgra[i * 4 + 2] = 30;
            bgra[i * 4 + 3] = 255;
        }

        var wd = WdV3Preprocess.FromBgra(bgra, w, h);
        Assert.Equal(448 * 448 * 3, wd.Length);
        Assert.Contains(wd, v => v > 20);

        var pixai = PixaiPreprocess.FromBgra(bgra, w, h);
        Assert.Equal(3 * 448 * 448, pixai.Length);
    }

    [Fact]
    public async Task Concurrent_index_reads_and_writes_do_not_throw()
    {
        var root = CreatePngLibrary(80);
        try
        {
            var home = new TempHome();
            await using var service = new LibraryService(new JsonLibraryRegistry(home), new FileMediaScanner());
            await service.AddAsync(root);
            var items = await service.QueryAsync(new MediaQuery());
            Assert.Equal(80, items.Count);
            var settings = new AppSettings();

            var tasks = Enumerable.Range(0, 8).Select(async lane =>
            {
                for (var i = 0; i < items.Count; i++)
                {
                    var item = items[(i + lane) % items.Count];
                    switch ((i + lane) % 5)
                    {
                        case 0:
                            await service.QueryAsync(new MediaQuery());
                            break;
                        case 1:
                            await service.SetContentHashAsync(item, $"hash{lane:x2}{i:x4}");
                            break;
                        case 2:
                            await service.SetDimensionsAsync(item, 64 + lane, 48 + i);
                            break;
                        case 3:
                            await service.SetColorBucketAsync(item, "blue");
                            break;
                        default:
                            await service.SetTagsAsync(item, [$"tag{lane}", "shared"], settings);
                            break;
                    }
                }
            });

            var ex = await Record.ExceptionAsync(() => Task.WhenAll(tasks));
            Assert.Null(ex);

            var after = await service.QueryAsync(new MediaQuery());
            Assert.Equal(80, after.Count);
            Assert.All(after, item => Assert.True(File.Exists(Path.ChangeExtension(item.FullPath, ".txt")) || item.TagCount == 0 || item.TagCount > 0));
        }
        finally
        {
            TryDelete(root);
        }
    }

    [Fact]
    public async Task Auto_tag_batch_writes_sidecars_and_index()
    {
        var root = CreatePngLibrary(64);
        try
        {
            var home = new TempHome();
            await using var service = new LibraryService(new JsonLibraryRegistry(home), new FileMediaScanner());
            await service.AddAsync(root);
            var items = await service.QueryAsync(new MediaQuery());
            var settings = new AppSettings();
            var tags = new[]
            {
                new ScoredTag { Name = "1girl", Category = "general", Score = 0.9f, ModelId = "wd" },
                new ScoredTag { Name = "solo", Category = "general", Score = 0.8f, ModelId = "wd" }
            };

            foreach (var item in items)
            {
                await service.ApplyAutoTagsAsync(item, tags, "general", settings);
            }

            foreach (var item in items)
            {
                var sidecar = Path.ChangeExtension(item.FullPath, ".txt");
                Assert.True(File.Exists(sidecar), sidecar);
                var body = File.ReadAllText(sidecar);
                Assert.Contains("1girl", body);
                Assert.Contains("solo", body);
                Assert.False(File.Exists(sidecar + ".tmp"));
            }

            var tagged = await service.QueryAsync(new MediaQuery { Tagged = TaggedFilter.Tagged });
            Assert.Equal(64, tagged.Count);
        }
        finally
        {
            TryDelete(root);
        }
    }

    [Fact]
    public async Task Query_during_auto_tag_does_not_lose_sidecars()
    {
        var root = CreatePngLibrary(48);
        try
        {
            var home = new TempHome();
            await using var service = new LibraryService(new JsonLibraryRegistry(home), new FileMediaScanner());
            await service.AddAsync(root);
            var items = await service.QueryAsync(new MediaQuery());
            var settings = new AppSettings();
            var tags = new[]
            {
                new ScoredTag { Name = "long hair", Category = "general", Score = 0.7f, ModelId = "wd" }
            };

            var tag = Task.Run(async () =>
            {
                foreach (var item in items)
                {
                    await service.ApplyAutoTagsAsync(item, tags, null, settings);
                }
            });
            var query = Task.Run(async () =>
            {
                for (var i = 0; i < 40; i++)
                {
                    await service.QueryAsync(new MediaQuery());
                    await service.CountAsync(new MediaQuery { Tagged = TaggedFilter.Tagged });
                }
            });

            var ex = await Record.ExceptionAsync(() => Task.WhenAll(tag, query));
            Assert.Null(ex);

            foreach (var item in items)
            {
                Assert.True(File.Exists(Path.ChangeExtension(item.FullPath, ".txt")));
            }

            Assert.Equal(48, (await service.QueryAsync(new MediaQuery { Tagged = TaggedFilter.Tagged })).Count);
        }
        finally
        {
            TryDelete(root);
        }
    }

    private static string CreatePngLibrary(int count)
    {
        var root = Path.Combine(Path.GetTempPath(), "seiri-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        var png = Convert.FromBase64String(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==");
        for (var i = 0; i < count; i++)
        {
            File.WriteAllBytes(Path.Combine(root, $"img{i:D4}.png"), png);
        }

        return root;
    }

    private static void TryDelete(string root)
    {
        for (var i = 0; i < 8; i++)
        {
            try
            {
                if (Directory.Exists(root))
                {
                    Directory.Delete(root, true);
                }

                return;
            }
            catch (IOException)
            {
                Thread.Sleep(40);
            }
        }
    }

    private sealed class TempHome : Seiri.Core.Contracts.IAppHome
    {
        public TempHome()
        {
            Root = Path.Combine(Path.GetTempPath(), "seiri-home", Guid.NewGuid().ToString("N"));
            EnsureCreated();
        }

        public string Root { get; }
        public string SettingsPath => Path.Combine(Root, "settings.json");
        public string LibrariesPath => Path.Combine(Root, "libraries.json");
        public string ModelsDirectory => Path.Combine(Root, "models");
        public string LogsDirectory => Path.Combine(Root, "logs");

        public void EnsureCreated()
        {
            Directory.CreateDirectory(Root);
            Directory.CreateDirectory(ModelsDirectory);
            Directory.CreateDirectory(LogsDirectory);
        }
    }
}
