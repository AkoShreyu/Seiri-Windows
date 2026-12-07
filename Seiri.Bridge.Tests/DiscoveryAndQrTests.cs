using System.Drawing;

namespace Seiri.Bridge.Tests;

public class DiscoveryAndQrTests
{
    [Fact]
    public void BuildInstanceName_sanitizes_and_appends_service_type()
    {
        var name = WindowsMdnsAdvertiser.BuildInstanceName("Aura.Desktop\nPC");
        Assert.Equal("Aura-Desktop-PC._seiribridge._tcp.local", name);

        var longName = new string('x', 90);
        var built = WindowsMdnsAdvertiser.BuildInstanceName(longName);
        var label = built[..built.IndexOf('.', StringComparison.Ordinal)];
        Assert.True(System.Text.Encoding.UTF8.GetByteCount(label) <= 63);
        Assert.EndsWith($".{WindowsMdnsAdvertiser.ServiceType}", built, StringComparison.Ordinal);
    }

    [Fact]
    public void BuildHostName_normalizes_local_suffix()
    {
        Assert.Equal("my-pc.local", WindowsMdnsAdvertiser.BuildHostName("my-pc"));
        Assert.Equal("my-pc.local", WindowsMdnsAdvertiser.BuildHostName("my-pc.local"));
        Assert.Equal("my-pc.local", WindowsMdnsAdvertiser.BuildHostName("my-pc.local."));
    }

    [Fact]
    public void BuildTxtEntries_matches_spec()
    {
        var (keys, values) = WindowsMdnsAdvertiser.BuildTxtEntries(
            "7a9d3b2c-0000-4000-8000-000000000001",
            "Workstation",
            "ABCDEF0123456789");

        Assert.Equal(["v", "id", "name", "fp"], keys);
        Assert.Equal(["1", "7a9d3b2c-0000-4000-8000-000000000001", "Workstation", "abcdef01"], values);
    }

    [Fact]
    public async Task WindowsMdnsAdvertiser_start_restart_stop_lifecycle_does_not_throw()
    {
        await using var advertiser = new WindowsMdnsAdvertiser();

        await advertiser.StartAsync("bridge-1", "SeiriTestPC", 47821, "0123abcd");
        await advertiser.StartAsync("bridge-1", "SeiriTestPC", 47822, "0123abcd");
        await advertiser.StopAsync();

        Assert.False(advertiser.IsAdvertising);
    }

    [Fact]
    public void PairingQrBuilder_BuildUri_formats_expected_payload()
    {
        var fp = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        var uri = PairingQrBuilder.BuildUri("192.168.1.42", 47821, "123-456", fp);

        Assert.Equal(
            $"seiribridge://pair?h=192.168.1.42&p=47821&c=123456&fp={fp}",
            uri);
    }

    [Fact]
    public void PairingQrBuilder_RenderBitmap_produces_monochrome_square_bitmap()
    {
        var uri = PairingQrBuilder.BuildUri(
            "192.168.1.42",
            47821,
            "654321",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");

        using var bmp = PairingQrBuilder.RenderBitmap(uri, pixelsPerModule: 4, borderModules: 2);
        Assert.Equal(bmp.Width, bmp.Height);
        Assert.True(bmp.Width > 80);

        var hasBlack = false;
        var hasWhite = false;
        for (var y = 0; y < bmp.Height && (!hasBlack || !hasWhite); y += 2)
        {
            for (var x = 0; x < bmp.Width && (!hasBlack || !hasWhite); x += 2)
            {
                var px = bmp.GetPixel(x, y);
                if (px.R == 0 && px.G == 0 && px.B == 0)
                {
                    hasBlack = true;
                }
                else if (px.R == 255 && px.G == 255 && px.B == 255)
                {
                    hasWhite = true;
                }
            }
        }

        Assert.True(hasBlack && hasWhite);
    }
}
