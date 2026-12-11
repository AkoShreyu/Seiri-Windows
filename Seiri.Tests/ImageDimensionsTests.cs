using Seiri.Infrastructure;

namespace Seiri.Tests;

public class ImageDimensionsTests
{
    [Fact]
    public void Reads_png_size()
    {
        var path = Path.GetFullPath(Path.Combine("..", "..", "..", "..", "test-library", "hutao.png"));
        if (!File.Exists(path))
        {
            path = Path.GetFullPath(Path.Combine("..", "..", "..", "..", "..", "test-library", "hutao.png"));
        }

        Assert.True(File.Exists(path), path);
        var size = ImageDimensions.TryRead(path);
        Assert.NotNull(size);
        Assert.Equal(50, size.Value.Width);
        Assert.Equal(50, size.Value.Height);
    }

    [Fact]
    public void Reads_wide_png_size()
    {
        var path = Path.GetFullPath(Path.Combine("..", "..", "..", "..", "test-library", "characters", "zhongli.png"));
        if (!File.Exists(path))
        {
            path = Path.GetFullPath(Path.Combine("..", "..", "..", "..", "..", "test-library", "characters", "zhongli.png"));
        }

        Assert.True(File.Exists(path), path);
        var size = ImageDimensions.TryRead(path);
        Assert.NotNull(size);
        Assert.Equal(620, size.Value.Width);
        Assert.Equal(300, size.Value.Height);
    }

    [Fact]
    public void Jpeg_exif_orientation_6_swaps_width_and_height()
    {
        var path = Path.Combine(Path.GetTempPath(), "seiri-tests", Guid.NewGuid().ToString("N") + ".jpg");
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        try
        {
            File.WriteAllBytes(path, JpegWithSofAndExifOrientation(width: 10, height: 20, orientation: 6));
            var size = ImageDimensions.TryRead(path);
            Assert.NotNull(size);
            Assert.Equal(20, size.Value.Width);
            Assert.Equal(10, size.Value.Height);
        }
        finally
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
    }

    [Fact]
    public void Jpeg_exif_orientation_1_keeps_sof_size()
    {
        var path = Path.Combine(Path.GetTempPath(), "seiri-tests", Guid.NewGuid().ToString("N") + ".jpg");
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        try
        {
            File.WriteAllBytes(path, JpegWithSofAndExifOrientation(width: 10, height: 20, orientation: 1));
            var size = ImageDimensions.TryRead(path);
            Assert.NotNull(size);
            Assert.Equal(10, size.Value.Width);
            Assert.Equal(20, size.Value.Height);
        }
        finally
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
    }

    private static byte[] JpegWithSofAndExifOrientation(int width, int height, int orientation)
    {
        var tiff = new byte[]
        {
            (byte)'I', (byte)'I', 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00,
            0x01, 0x00,
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, (byte)orientation, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00
        };
        var app1Payload = new byte[6 + tiff.Length];
        app1Payload[0] = (byte)'E';
        app1Payload[1] = (byte)'x';
        app1Payload[2] = (byte)'i';
        app1Payload[3] = (byte)'f';
        Buffer.BlockCopy(tiff, 0, app1Payload, 6, tiff.Length);
        var app1Len = app1Payload.Length + 2;
        return
        [
            0xFF, 0xD8,
            0xFF, 0xE1, (byte)(app1Len >> 8), (byte)(app1Len & 0xFF),
            .. app1Payload,
            0xFF, 0xC0, 0x00, 0x0B, 0x08,
            (byte)(height >> 8), (byte)(height & 0xFF),
            (byte)(width >> 8), (byte)(width & 0xFF),
            0x01, 0x01, 0x11, 0x00
        ];
    }
}
