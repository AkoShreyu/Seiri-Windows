using System.Security.Cryptography;
using System.Text;
using Microsoft.Data.Sqlite;
using Seiri.Core;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Bridge.Tests;

public class BackupPathAndSidecarTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-bkpath-{Guid.NewGuid():N}");

    public BackupPathAndSidecarTests()
    {
        Directory.CreateDirectory(_tempDir);
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_tempDir, recursive: true);
        }
        catch
        {
        }
    }

    [Fact]
    public void ResolveTargetPath_prevents_traversal_drive_letters_ads_and_control_chars()
    {
        var backupRoot = Path.Combine(_tempDir, "Backup");
        var rootWithSep = Path.GetFullPath(backupRoot).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
        var sha = new string('a', 64);

        var (full, rel) = BackupPathSanitizer.ResolveTargetPath(
            backupRoot,
            "Pixel:9\\..\\Pro",
            @"C:\..\..\Pictures\Reddit:stream\..\Sub.",
            "Reddit",
            "../../evil:ads\nname . .jpg",
            ".jpg",
            sha);

        Assert.StartsWith(rootWithSep, full, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("..", rel, StringComparison.Ordinal);
        Assert.DoesNotContain(":", rel, StringComparison.Ordinal);
        Assert.Contains("Pictures/Reddit_stream/Sub/", rel, StringComparison.Ordinal);
        Assert.EndsWith(".jpg", full, StringComparison.OrdinalIgnoreCase);
    }

    [Theory]
    [InlineData("CON")]
    [InlineData("PRN")]
    [InlineData("AUX")]
    [InlineData("NUL.")]
    [InlineData("COM1.png")]
    [InlineData("LPT9 .jpg")]
    public void ResolveTargetPath_escapes_reserved_windows_names(string rawFileName)
    {
        var backupRoot = Path.Combine(_tempDir, "Backup");
        var sha = new string('b', 64);

        var (full, _) = BackupPathSanitizer.ResolveTargetPath(
            backupRoot,
            "CON",
            "NUL/COM2",
            null,
            rawFileName,
            ".jpg",
            sha);

        var stem = Path.GetFileNameWithoutExtension(full);
        Assert.StartsWith("_", stem, StringComparison.Ordinal);
        var parts = Path.GetRelativePath(backupRoot, full).Split(Path.DirectorySeparatorChar);
        Assert.Equal("_CON", parts[0]);
        Assert.Equal("_NUL", parts[1]);
        Assert.Equal("_COM2", parts[2]);
    }

    [Fact]
    public void ResolveTargetPath_caps_overlong_paths_and_preserves_extension()
    {
        var backupRoot = Path.Combine(_tempDir, "Backup");
        var sha = new string('c', 64);
        var deepAlbum = string.Join("/", Enumerable.Range(1, 15).Select(i => $"very_long_folder_segment_{i:D2}_extra"));
        var longName = new string('z', 220) + ".webp";

        var (full, _) = BackupPathSanitizer.ResolveTargetPath(
            backupRoot,
            new string('d', 80),
            deepAlbum,
            null,
            longName,
            ".webp",
            sha);

        Assert.True(full.Length <= BackupPathSanitizer.MaxFullPathLength, $"Path too long: {full.Length}");
        Assert.EndsWith(".webp", full, StringComparison.OrdinalIgnoreCase);
        var rootWithSep = Path.GetFullPath(backupRoot).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
        Assert.StartsWith(rootWithSep, full, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void ResolveTargetPath_disambiguates_different_hashes_at_same_name()
    {
        var backupRoot = Path.Combine(_tempDir, "Backup");
        var sha1 = new string('1', 64);
        var sha2 = new string('2', 64);

        var first = BackupPathSanitizer.ResolveTargetPath(
            backupRoot, "Phone", "Pictures/Reddit", "Reddit", "photo.jpg", ".jpg", sha1);

        var second = BackupPathSanitizer.ResolveTargetPath(
            backupRoot,
            "Phone",
            "Pictures/Reddit",
            "Reddit",
            "photo.jpg",
            ".jpg",
            sha2,
            existingHashAtRelPath: rel => string.Equals(rel, first.RelativeUnixPath, StringComparison.OrdinalIgnoreCase) ? sha1 : null);

        Assert.NotEqual(first.RelativeUnixPath, second.RelativeUnixPath);
        Assert.EndsWith("photo (2).jpg", second.RelativeUnixPath, StringComparison.Ordinal);
    }

    [Fact]
    public void BackupSidecarWriter_honors_desktop_profile_merge_and_replace()
    {
        var desktopSettings = new AppSettings
        {
            SidecarFormat = "comma-space",
            WriteUnderscores = false
        };

        List<TagRecord> newTags =
        [
            new() { Name = "hatsune miku", Category = "character" },
            new() { Name = "vocaloid", Category = "copyright" },
            new() { Name = "iroha", Category = "artist" },
            new() { Name = "highres", Category = "meta" },
            new() { Name = "1girl", Category = "general" },
            new() { Name = "smile", Category = "general" }
        ];

        var existing = "rating: sensitive\n1girl, blue hair, twintails";
        var merged = BackupSidecarWriter.BuildDesktopSidecar(newTags, "general", desktopSettings, existing, "merge");

        // Preserves existing rating & order while appending unique new tags + desktop prefixed categories.
        Assert.Contains("rating: sensitive", merged);
        Assert.Contains("character: hatsune miku", merged);
        Assert.Contains("copyright: vocaloid", merged);
        Assert.Contains("artist: iroha", merged);
        Assert.Contains("meta: highres", merged);
        Assert.True(
            merged.IndexOf("blue hair", StringComparison.Ordinal) < merged.IndexOf("smile", StringComparison.Ordinal),
            "Existing tag order should be preserved before newly appended tags.");

        var parsed = SidecarFormat.ParseRecords(merged);
        Assert.Contains(parsed, r => r.Name == "blue hair");
        Assert.Contains(parsed, r => r.Name == "smile");

        var replaced = BackupSidecarWriter.BuildDesktopSidecar(newTags, "general", desktopSettings, existing, "replace");
        Assert.Contains("rating: general", replaced);
        Assert.DoesNotContain("blue hair", replaced);
    }

    [Fact]
    public void ImageSniffer_TryValidateOriginal_validates_supported_headers_and_rejects_text()
    {
        var webpPath = Path.Combine(_tempDir, "sample.webp");
        File.WriteAllBytes(webpPath, [(byte)'R', (byte)'I', (byte)'F', (byte)'F', 0, 0, 0, 0, (byte)'W', (byte)'E', (byte)'B', (byte)'P']);
        Assert.True(ImageSniffer.TryValidateOriginal(webpPath, out var ext, out _));
        Assert.Equal(".webp", ext);

        var avifPath = Path.Combine(_tempDir, "sample.avif");
        File.WriteAllBytes(avifPath, [0, 0, 0, 16, (byte)'f', (byte)'t', (byte)'y', (byte)'p', (byte)'a', (byte)'v', (byte)'i', (byte)'f']);
        Assert.True(ImageSniffer.TryValidateOriginal(avifPath, out ext, out _));
        Assert.Equal(".avif", ext);

        var garbagePath = Path.Combine(_tempDir, "bad.jpg");
        File.WriteAllText(garbagePath, "not an image file");
        Assert.False(ImageSniffer.TryValidateOriginal(garbagePath, out _, out _));
    }

    [Fact]
    public async Task EvaluateGate_uses_backup_unavailable_for_disabled_device_and_empty_root()
    {
        var dir = Path.Combine(_tempDir, "gate");
        var home = new HomeResolver(dir);
        home.EnsureCreated();
        var settingsStore = new BridgeSettingsStore(home);
        await using var store = new JobStore(home.BridgeDbPath);
        var spool = new SpoolManager(Path.Combine(dir, "spool"));
        var backup = new BackupStore(settingsStore, new BridgeAppSettingsReader(home), store, spool, _ => long.MaxValue);
        var allowed = new DeviceRecord("d", "Phone", "android", DateTimeOffset.UtcNow, null, null, null, true, false);
        var blocked = allowed with { AllowBackup = false };

        var settings = settingsStore.Load();
        settings.BackupEnabled = false;
        settings.BackupRoot = Path.Combine(dir, "root");
        settingsStore.Save(settings);
        var disabled = backup.EvaluateGate(allowed);
        Assert.False(disabled.Allowed);
        Assert.Equal(403, disabled.HttpStatus);
        Assert.Equal("backup_unavailable", disabled.ErrorCode);

        settings.BackupEnabled = true;
        settingsStore.Save(settings);
        var deviceOff = backup.EvaluateGate(blocked);
        Assert.Equal(403, deviceOff.HttpStatus);
        Assert.Equal("backup_unavailable", deviceOff.ErrorCode);

        settings.BackupRoot = "  ";
        settingsStore.Save(settings);
        var empty = backup.EvaluateGate(allowed);
        Assert.False(empty.Allowed);
        Assert.Equal("backup_unavailable", empty.ErrorCode);

        settings.BackupRoot = Path.Combine(dir, "root");
        settingsStore.Save(settings);
        var open = backup.EvaluateGate(allowed);
        Assert.True(open.Allowed);
    }

    [Fact]
    public async Task Backup_dedupe_is_limited_to_the_same_device_and_does_not_touch_another_devices_file()
    {
        await using var lab = await BackupLab.Open(Path.Combine(_tempDir, "dedupe"));
        var (alice, _) = await lab.Store.RegisterDeviceAsync("Alice", "android", null, true);
        var (bob, _) = await lab.Store.RegisterDeviceAsync("Bob", "android", null, true);
        var bytes = TinyBmp(7);
        var sha = Sha(bytes);
        const string sig = "sig-dedupe";

        var aliceKey = Key("alice-1");
        var aliceJob = await CreateBackupJob(lab, alice, aliceKey, "AlbumA", bytes.Length, "merge", sig);
        await SeedTags(lab.Store, aliceJob, alice.DeviceId, aliceKey, sig, "cat");
        var stored = await CommitOriginal(lab, alice, aliceJob, aliceKey, bytes, sha);
        Assert.True(stored.Succeeded);
        Assert.False(stored.Deduplicated);
        Assert.StartsWith("Alice/", stored.RelPath!.Replace('\\', '/'), StringComparison.Ordinal);
        var aliceSidecar = SidecarPath(lab.Root, stored.RelPath);
        var aliceText = await File.ReadAllTextAsync(aliceSidecar);
        Assert.Contains("cat", aliceText);

        var bobKey = Key("bob-1");
        var bobJob = await CreateBackupJob(lab, bob, bobKey, "AlbumB", bytes.Length, "merge", sig);
        await SeedTags(lab.Store, bobJob, bob.DeviceId, bobKey, sig, "dog");
        var bobItem = await lab.Store.GetBackupUploadItemAsync(bobJob, bob.DeviceId, bobKey);
        Assert.Null(await lab.Backup.TryDeduplicateByHeaderAsync(bobItem!, bob, lab.Root, sha));

        var bobStored = await CommitOriginal(lab, bob, bobJob, bobKey, bytes, sha);
        Assert.True(bobStored.Succeeded);
        Assert.False(bobStored.Deduplicated);
        Assert.StartsWith("Bob/", bobStored.RelPath!.Replace('\\', '/'), StringComparison.Ordinal);
        Assert.Equal(aliceText, await File.ReadAllTextAsync(aliceSidecar));
        var bobSidecar = SidecarPath(lab.Root, bobStored.RelPath);
        var bobText = await File.ReadAllTextAsync(bobSidecar);
        Assert.Contains("dog", bobText);
        Assert.DoesNotContain("dog", await File.ReadAllTextAsync(aliceSidecar));

        var aliceKey2 = Key("alice-2");
        var aliceJob2 = await CreateBackupJob(lab, alice, aliceKey2, "AlbumC", bytes.Length, "merge", sig);
        await SeedTags(lab.Store, aliceJob2, alice.DeviceId, aliceKey2, sig, "tiger");
        var aliceItem2 = await lab.Store.GetBackupUploadItemAsync(aliceJob2, alice.DeviceId, aliceKey2);
        var sameDevice = await lab.Backup.TryDeduplicateByHeaderAsync(aliceItem2!, alice, lab.Root, sha);
        Assert.NotNull(sameDevice);
        Assert.True(sameDevice!.Deduplicated);
        Assert.StartsWith("Alice/", sameDevice.RelPath!.Replace('\\', '/'), StringComparison.Ordinal);
        Assert.Equal(2, Directory.GetFiles(lab.Root, "pic.bmp", SearchOption.AllDirectories).Length);
        var aliceAfterDedupe = await File.ReadAllTextAsync(aliceSidecar);
        Assert.Contains("cat", aliceAfterDedupe);
        Assert.Contains("tiger", aliceAfterDedupe);
        Assert.Equal(bobText, await File.ReadAllTextAsync(bobSidecar));
    }

    [Fact]
    public async Task Backup_sidecar_uses_the_job_policy_and_falls_back_to_retag_policy()
    {
        await using var lab = await BackupLab.Open(Path.Combine(_tempDir, "policy"));
        var settings = lab.Settings.Load();
        settings.RetagPolicy = "replace";
        lab.Settings.Save(settings);

        var (device, _) = await lab.Store.RegisterDeviceAsync("Pat", "android", null, true);
        var bytes = TinyBmp(4);
        var sha = Sha(bytes);
        var key = Key("policy-item");
        const string sig = "sig-policy";
        var jobId = await CreateBackupJob(lab, device, key, "Pics", bytes.Length, "merge", sig);
        await SeedTags(lab.Store, jobId, device.DeviceId, key, sig, "oldtag");
        var stored = await CommitOriginal(lab, device, jobId, key, bytes, sha);
        Assert.True(stored.Succeeded);
        var sidecar = SidecarPath(lab.Root, stored.RelPath!);

        await File.WriteAllTextAsync(sidecar, "keepme, oldtag");
        await SeedTags(lab.Store, jobId, device.DeviceId, key, sig, "fresh");
        await lab.Backup.SyncSidecarAfterTaggingAsync(jobId, device.DeviceId, key);
        var merged = await File.ReadAllTextAsync(sidecar);
        Assert.Contains("keepme", merged);
        Assert.Contains("fresh", merged);

        await using (var conn = new SqliteConnection($"Data Source={lab.Home.BridgeDbPath};Pooling=False"))
        {
            await conn.OpenAsync();
            await using (var pragma = conn.CreateCommand())
            {
                pragma.CommandText = "PRAGMA busy_timeout = 5000;";
                await pragma.ExecuteNonQueryAsync();
            }

            await using var cmd = conn.CreateCommand();
            cmd.CommandText = "UPDATE jobs SET policy = '' WHERE job_id = $id;";
            cmd.Parameters.AddWithValue("$id", jobId);
            Assert.Equal(1, await cmd.ExecuteNonQueryAsync());
        }

        settings = lab.Settings.Load();
        settings.RetagPolicy = "replace";
        lab.Settings.Save(settings);
        await File.WriteAllTextAsync(sidecar, "keepme");
        await SeedTags(lab.Store, jobId, device.DeviceId, key, sig, "fresh");
        await lab.Backup.SyncSidecarAfterTaggingAsync(jobId, device.DeviceId, key);
        var replaced = await File.ReadAllTextAsync(sidecar);
        Assert.DoesNotContain("keepme", replaced);
        Assert.Contains("fresh", replaced);
    }

    private static byte[] TinyBmp(byte marker)
    {
        var bytes = new byte[32];
        bytes[0] = (byte)'B';
        bytes[1] = (byte)'M';
        bytes[2] = marker;
        return bytes;
    }

    private static string Sha(byte[] bytes) => Convert.ToHexStringLower(SHA256.HashData(bytes));

    private static string Key(string label) =>
        Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(label)));

    private static string SidecarPath(string backupRoot, string relPath)
    {
        var full = Path.GetFullPath(Path.Combine(backupRoot, relPath.Replace('/', Path.DirectorySeparatorChar)));
        return Path.ChangeExtension(full, ".txt");
    }

    private static async Task<string> CreateBackupJob(
        BackupLab lab,
        DeviceRecord device,
        string itemKey,
        string album,
        long origBytes,
        string policy,
        string modelSig)
    {
        var outcome = await lab.Store.CreateOrGetJobAsync(
            device.DeviceId,
            Guid.NewGuid().ToString("D"),
            new JobSourceSpec(album, album),
            new JobOptionsSpec("android", true, policy),
            [new JobItemInput(itemKey, "bmp", "pic.bmp", origBytes, 10, 8, 8)],
            new AppSettings(),
            modelSig,
            30,
            1024,
            false,
            lab.Spool);
        return outcome.JobId;
    }

    private static async Task SeedTags(JobStore store, string jobId, string deviceId, string itemKey, string modelSig, string tag)
    {
        await store.CompleteItemTaggedAsync(
            new QueuedWorkItem(jobId, deviceId, itemKey, "android", string.Empty),
            new TaggerOk
            {
                Id = itemKey,
                Tags = [new ScoredTag { Name = tag, Category = "general", Score = 0.9f, ModelId = "t" }]
            },
            modelSig,
            new AppSettings());
    }

    private static async Task<BackupCommitOutcome> CommitOriginal(
        BackupLab lab,
        DeviceRecord device,
        string jobId,
        string itemKey,
        byte[] bytes,
        string sha)
    {
        var item = await lab.Store.GetBackupUploadItemAsync(jobId, device.DeviceId, itemKey);
        Assert.NotNull(item);
        var part = lab.Spool.GetOriginalPartPath(jobId, itemKey);
        Directory.CreateDirectory(Path.GetDirectoryName(part)!);
        await File.WriteAllBytesAsync(part, bytes);
        return await lab.Backup.CommitUploadedOriginalAsync(item, device, lab.Root, 1, part, sha);
    }

    private sealed class BackupLab : IAsyncDisposable
    {
        public HomeResolver Home { get; }
        public BridgeSettingsStore Settings { get; }
        public JobStore Store { get; }
        public SpoolManager Spool { get; }
        public BackupStore Backup { get; }
        public string Root { get; }

        private BackupLab(
            HomeResolver home,
            BridgeSettingsStore settings,
            JobStore store,
            SpoolManager spool,
            BackupStore backup,
            string root)
        {
            Home = home;
            Settings = settings;
            Store = store;
            Spool = spool;
            Backup = backup;
            Root = root;
        }

        public static async Task<BackupLab> Open(string dir)
        {
            var home = new HomeResolver(dir);
            home.EnsureCreated();
            var settingsStore = new BridgeSettingsStore(home);
            var settings = settingsStore.Load();
            settings.BackupEnabled = true;
            settings.BackupRoot = Path.Combine(dir, "backup");
            settings.RetagPolicy = "merge";
            settings.BackupMinFreeGb = 1;
            settingsStore.Save(settings);
            Directory.CreateDirectory(settings.BackupRoot);
            var store = new JobStore(home.BridgeDbPath);
            await store.InitializeAsync();
            var spool = new SpoolManager(home.ResolveSpoolDirectory(settings));
            var backup = new BackupStore(
                settingsStore,
                new BridgeAppSettingsReader(home),
                store,
                spool,
                _ => long.MaxValue);
            return new BackupLab(home, settingsStore, store, spool, backup, settings.BackupRoot);
        }

        public async ValueTask DisposeAsync() => await Store.DisposeAsync();
    }
}
