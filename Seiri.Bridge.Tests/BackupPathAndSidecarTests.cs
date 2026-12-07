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
}
