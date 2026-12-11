using Seiri.Core;

namespace Seiri.Tagging.Tests;

public class DownloadResumeTests
{
    [Fact]
    public void Status200_truncates_even_when_a_partial_exists()
    {
        var decision = DownloadResume.Decide(200, existingBytes: 40, contentRangeFrom: null, contentRangeLength: null, contentLength: 100);

        Assert.Equal(DownloadResumeAction.Truncate, decision.Action);
        Assert.Equal(0, decision.ReceivedBase);
        Assert.Equal(100, decision.Total);
    }

    [Fact]
    public void Status206_appends_only_when_content_range_starts_at_the_partial()
    {
        var good = DownloadResume.Decide(206, 40, contentRangeFrom: 40, contentRangeLength: 100, contentLength: 60);
        Assert.Equal(DownloadResumeAction.Append, good.Action);
        Assert.Equal(40, good.ReceivedBase);
        Assert.Equal(100, good.Total);

        var missing = DownloadResume.Decide(206, 40, contentRangeFrom: null, contentRangeLength: null, contentLength: 100);
        Assert.Equal(DownloadResumeAction.Restart, missing.Action);

        var shifted = DownloadResume.Decide(206, 40, contentRangeFrom: 0, contentRangeLength: 100, contentLength: 100);
        Assert.Equal(DownloadResumeAction.Restart, shifted.Action);
    }

    [Fact]
    public void Status416_completes_a_full_partial_and_restarts_anything_else()
    {
        var done = DownloadResume.Decide(416, 100, contentRangeFrom: null, contentRangeLength: 100, contentLength: null);
        Assert.Equal(DownloadResumeAction.Complete, done.Action);
        Assert.Equal(100, done.ReceivedBase);

        var shortPartial = DownloadResume.Decide(416, 40, contentRangeFrom: null, contentRangeLength: 100, contentLength: null);
        Assert.Equal(DownloadResumeAction.Restart, shortPartial.Action);

        var noLength = DownloadResume.Decide(416, 100, contentRangeFrom: null, contentRangeLength: null, contentLength: null);
        Assert.Equal(DownloadResumeAction.Restart, noLength.Action);
    }
}

public class LocalDayTests
{
    [Fact]
    public void Utc_bounds_cover_the_local_day_and_stop_at_the_next_midnight()
    {
        var day = new DateTime(2026, 12, 8);
        var (start, end) = LocalDay.UtcBounds(day);
        var morning = LocalDay.AtLocalMidnight(day).AddHours(2);
        var previousEvening = LocalDay.AtLocalMidnight(day).AddMinutes(-30);
        var nextMidnight = LocalDay.AtLocalMidnight(day.AddDays(1));

        Assert.True(morning.UtcDateTime >= start && morning.UtcDateTime < end);
        Assert.True(previousEvening.UtcDateTime < start);
        Assert.Equal(end, nextMidnight.UtcDateTime);
        Assert.Equal(day, LocalDay.CalendarDate(morning));
        Assert.Equal(day.AddDays(-1), LocalDay.CalendarDate(previousEvening));
    }
}

public class ExifOrientationTests
{
    [Fact]
    public void Jpeg_app1_orientation_6_swaps_axes_and_rotates_pixels_clockwise()
    {
        var jpeg = JpegWithOrientation(6);
        var path = Path.Combine(Path.GetTempPath(), $"seiri-exif-{Guid.NewGuid():N}.jpg");
        try
        {
            File.WriteAllBytes(path, jpeg);
            Assert.Equal(6, ExifOrientation.TryReadPath(path));
        }
        finally
        {
            File.Delete(path);
        }

        Assert.True(ExifOrientation.SwapsAxes(6));
        Assert.Equal(6, ExifOrientation.FromJpegApp1(App1Payload(6)));

        // A B
        // C D
        var bgra = Pixels(1, 2, 3, 4);
        var turned = ExifOrientation.ApplyBgra(bgra, 2, 2, 6);
        Assert.Equal(2, turned.Width);
        Assert.Equal(2, turned.Height);
        Assert.Equal(new byte[] { 3, 1, 4, 2 }, Channels(turned.Bgra));
    }

    [Theory]
    [InlineData(2, new byte[] { 2, 1, 4, 3 })]
    [InlineData(3, new byte[] { 4, 3, 2, 1 })]
    [InlineData(4, new byte[] { 3, 4, 1, 2 })]
    [InlineData(5, new byte[] { 1, 3, 2, 4 })]
    [InlineData(7, new byte[] { 4, 2, 3, 1 })]
    [InlineData(8, new byte[] { 2, 4, 1, 3 })]
    public void Apply_matches_the_exif_display_transform(int orientation, byte[] channels)
    {
        var turned = ExifOrientation.ApplyBgra(Pixels(1, 2, 3, 4), 2, 2, orientation);
        Assert.Equal(channels, Channels(turned.Bgra));
        Assert.Equal(2, turned.Width);
        Assert.Equal(2, turned.Height);
    }

    [Fact]
    public void Orientation_8_swaps_a_wide_frame_to_tall()
    {
        var wide = new byte[2 * 1 * 4];
        wide[0] = 1;
        wide[4] = 2;
        var turned = ExifOrientation.ApplyBgra(wide, 2, 1, 8);
        Assert.Equal(1, turned.Width);
        Assert.Equal(2, turned.Height);
        Assert.Equal(2, turned.Bgra[0]);
        Assert.Equal(1, turned.Bgra[4]);
    }

    private static byte[] Pixels(byte a, byte b, byte c, byte d)
    {
        var bgra = new byte[2 * 2 * 4];
        bgra[0] = a;
        bgra[4] = b;
        bgra[8] = c;
        bgra[12] = d;
        return bgra;
    }

    private static byte[] Channels(byte[] bgra)
    {
        var values = new byte[bgra.Length / 4];
        for (var i = 0; i < values.Length; i++)
        {
            values[i] = bgra[i * 4];
        }

        return values;
    }

    private static byte[] App1Payload(ushort orientation)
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
        return payload;
    }

    private static byte[] JpegWithOrientation(ushort orientation)
    {
        var payload = App1Payload(orientation);
        var len = 2 + payload.Length;
        return [0xFF, 0xD8, 0xFF, 0xE1, (byte)(len >> 8), (byte)len, .. payload, 0xFF, 0xD9];
    }
}

public class SidecarShareTests
{
    [Fact]
    public void Same_stem_in_one_folder_shares_a_sidecar_across_extensions()
    {
        (string RelPath, string? SidecarRel)[] indexed =
        [
            ("roll/shot.jpg", null),
            ("roll/shot.png", "roll/shot.txt"),
            ("roll/other.jpg", null),
            ("elsewhere/shot.jpg", null)
        ];

        Assert.True(SidecarFormat.SharedWithAnother("roll/shot.jpg", null, indexed));
        Assert.True(SidecarFormat.SharedWithAnother("roll/shot.HEIC", null, indexed));
        Assert.False(SidecarFormat.SharedWithAnother("roll/other.jpg", null, indexed));
        Assert.False(SidecarFormat.SharedWithAnother("elsewhere/shot.jpg", null, indexed));
        Assert.False(SidecarFormat.SharedWithAnother("roll/shot.jpg", "roll/shot.jpg", [
            ("roll/shot.png", "roll/shot.txt")
        ]));
    }

    [Fact]
    public void Kept_notice_names_a_sidecar_only_while_it_is_still_on_disk()
    {
        var root = Path.Combine(Path.GetTempPath(), $"seiri-kept-{Guid.NewGuid():N}");
        Directory.CreateDirectory(root);
        try
        {
            var first = Path.Combine(root, "shot.txt");
            var second = Path.Combine(root, "other.txt");
            File.WriteAllText(first, "a");
            File.WriteAllText(second, "b");

            Assert.Equal(
                "Kept other.txt. Another file in this folder uses that sidecar, so its tags were left in place.",
                SidecarFormat.KeptSidecarMessage([first, second]));

            File.Delete(second);
            Assert.Equal(
                "Kept shot.txt. Another file in this folder uses that sidecar, so its tags were left in place.",
                SidecarFormat.KeptSidecarMessage([first, second]));

            File.Delete(first);
            Assert.Null(SidecarFormat.KeptSidecarMessage([first, second]));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }
}

public class SidecarPresenceTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), $"seiri-side-{Guid.NewGuid():N}");

    public SidecarPresenceTests() => Directory.CreateDirectory(_root);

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
    public void Clears_only_when_the_image_is_present_and_the_sidecar_is_gone()
    {
        var image = Path.Combine(_root, "shot.jpg");
        var sidecar = Path.Combine(_root, "shot.txt");
        File.WriteAllText(image, "img");
        File.WriteAllText(sidecar, "cat");

        Assert.False(SidecarPresence.ImagePresentAndSidecarGone(image, sidecar));

        File.Delete(sidecar);
        Assert.True(SidecarPresence.ImagePresentAndSidecarGone(image, sidecar));

        File.Delete(image);
        Assert.False(SidecarPresence.ImagePresentAndSidecarGone(image, sidecar));
    }

    [Fact]
    public void An_unreadable_sidecar_is_not_treated_as_gone()
    {
        var image = Path.Combine(_root, "shot.jpg");
        File.WriteAllText(image, "img");
        var locked = Path.Combine(_root, "locked");
        Directory.CreateDirectory(locked);
        var sidecar = Path.Combine(locked, "shot.txt");
        File.WriteAllText(sidecar, "cat");
        try
        {
            if (OperatingSystem.IsLinux() || OperatingSystem.IsMacOS())
            {
                new DirectoryInfo(locked).UnixFileMode = UnixFileMode.None;
            }

            Assert.False(SidecarPresence.ImagePresentAndSidecarGone(image, sidecar));
        }
        finally
        {
            if (OperatingSystem.IsLinux() || OperatingSystem.IsMacOS())
            {
                new DirectoryInfo(locked).UnixFileMode = UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute;
            }
        }
    }
}
