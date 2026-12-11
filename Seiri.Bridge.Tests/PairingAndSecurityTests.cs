using System.Buffers.Binary;
using System.Net;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;

namespace Seiri.Bridge.Tests;

public class PairingAndSecurityTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-sec-{Guid.NewGuid():N}");

    public PairingAndSecurityTests()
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
    public void CertStore_generates_ecdsa_p256_cert_with_dpapi_and_reloads_same_spki()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();

        string hex1;
        using (var store1 = CertStore.LoadOrCreate(home))
        {
            Assert.True(File.Exists(home.CertPath));
            Assert.True(File.Exists(store1.KeyProtectPath));
            Assert.Equal(32, store1.SpkiSha256.Length);
            hex1 = store1.SpkiSha256Hex;
        }

        using var store2 = CertStore.LoadOrCreate(home);
        Assert.Equal(hex1, store2.SpkiSha256Hex);
    }

    [Fact]
    public void CertStore_load_failure_keeps_files_and_refuses_to_create_a_new_key()
    {
        var home = new HomeResolver(Path.Combine(_tempDir, "corrupt-cert"));
        home.EnsureCreated();

        byte[] keyBytes;
        using (var created = CertStore.LoadOrCreate(home))
        {
            keyBytes = File.ReadAllBytes(created.KeyProtectPath);
        }

        var garbage = new byte[] { 1, 2, 3, 4, 5 };
        File.WriteAllBytes(home.CertPath, garbage);

        var ex = Assert.Throws<InvalidOperationException>(() => CertStore.LoadOrCreate(home));
        Assert.Contains("were kept", ex.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(garbage, File.ReadAllBytes(home.CertPath));
        Assert.Equal(keyBytes, File.ReadAllBytes(Path.Combine(home.BridgeDirectory, "cert.key.dpapi")));

        File.Delete(Path.Combine(home.BridgeDirectory, "cert.key.dpapi"));
        var missingKey = Assert.Throws<InvalidOperationException>(() => CertStore.LoadOrCreate(home));
        Assert.Contains("were kept", missingKey.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(garbage, File.ReadAllBytes(home.CertPath));
        Assert.False(File.Exists(Path.Combine(home.BridgeDirectory, "cert.key.dpapi")));
    }

    [Fact]
    public void CertStore_missing_pfx_with_existing_dpapi_key_does_not_mint_a_new_key()
    {
        var home = new HomeResolver(Path.Combine(_tempDir, "missing-pfx"));
        home.EnsureCreated();

        byte[] keyBytes;
        using (var created = CertStore.LoadOrCreate(home))
        {
            keyBytes = File.ReadAllBytes(created.KeyProtectPath);
        }

        File.Delete(home.CertPath);
        Assert.False(File.Exists(home.CertPath));

        var ex = Assert.Throws<InvalidOperationException>(() => CertStore.LoadOrCreate(home));
        Assert.Contains("were kept", ex.Message, StringComparison.OrdinalIgnoreCase);
        Assert.False(File.Exists(home.CertPath));
        Assert.Equal(keyBytes, File.ReadAllBytes(Path.Combine(home.BridgeDirectory, "cert.key.dpapi")));
    }

    [Fact]
    public void CertStore_renews_expiring_certificate_with_the_same_key()
    {
        var home = new HomeResolver(Path.Combine(_tempDir, "renew-cert"));
        home.EnsureCreated();

        string hex;
        byte[] keyBytes;
        byte[] shortPfx;
        using (var created = CertStore.LoadOrCreate(home))
        {
            hex = created.SpkiSha256Hex;
            keyBytes = File.ReadAllBytes(created.KeyProtectPath);
            var password = Encoding.UTF8.GetString(
                ProtectedData.Unprotect(keyBytes, null, DataProtectionScope.CurrentUser));
            using var key = created.Certificate.GetECDsaPrivateKey();
            Assert.NotNull(key);
            var now = DateTimeOffset.UtcNow;
            using var shortLived = new CertificateRequest("CN=Seiri Bridge", key, HashAlgorithmName.SHA256)
                .CreateSelfSigned(now.AddMinutes(-5), now.AddDays(1));
            if (shortLived.HasPrivateKey)
            {
                shortPfx = shortLived.Export(X509ContentType.Pfx, password);
            }
            else
            {
                using var withKey = shortLived.CopyWithPrivateKey(key);
                shortPfx = withKey.Export(X509ContentType.Pfx, password);
            }
        }

        File.WriteAllBytes(home.CertPath, shortPfx);

        using var renewed = CertStore.LoadOrCreate(home);
        Assert.Equal(hex, renewed.SpkiSha256Hex);
        Assert.True(renewed.Certificate.NotAfter > DateTime.Now.AddYears(5));
        Assert.Equal(keyBytes, File.ReadAllBytes(renewed.KeyProtectPath));
    }

    [Fact]
    public async Task PairingService_verifies_hmac_proof_single_use_and_lockout_on_3_failures()
    {
        var home = new HomeResolver(_tempDir);
        home.EnsureCreated();
        using var cert = CertStore.LoadOrCreate(home);
        var settingsStore = new BridgeSettingsStore(home);
        await using var store = new JobStore(home.BridgeDbPath);
        await store.InitializeAsync();
        var pairing = new PairingService(cert, store, settingsStore);

        var nonce = RandomNumberGenerator.GetBytes(16);
        var req = new PairRequestDto
        {
            DeviceName = "moto g45",
            Platform = "android",
            AppVersion = "1.0",
            ClientNonce = Convert.ToBase64String(nonce),
            Proof = Convert.ToBase64String(PairingService.ComputeProof("000000", "cli", nonce, cert.SpkiSha256))
        };

        // Closed window rejected.
        var closed = await pairing.VerifyAndPairAsync(req, "192.168.1.50", "bridge-1", "PC");
        Assert.False(closed.Succeeded);
        Assert.Equal("pairing_closed", closed.ErrorCode);

        // 3 wrong proofs lock out and close window.
        var win1 = pairing.StartPairingWindow();
        var badReq = new PairRequestDto
        {
            DeviceName = "moto g45",
            Platform = "android",
            AppVersion = "1.0",
            ClientNonce = Convert.ToBase64String(nonce),
            Proof = Convert.ToBase64String(PairingService.ComputeProof("999999", "cli", nonce, cert.SpkiSha256))
        };
        if (win1.Code == "999999")
        {
            badReq.Proof = Convert.ToBase64String(PairingService.ComputeProof("111111", "cli", nonce, cert.SpkiSha256));
        }

        for (var i = 0; i < 3; i++)
        {
            var wrong = await pairing.VerifyAndPairAsync(badReq, "192.168.1.50", "bridge-1", "PC");
            Assert.False(wrong.Succeeded);
            Assert.Equal("pairing_failed", wrong.ErrorCode);
        }
        Assert.False(pairing.IsPairingOpen);

        // Valid proof succeeds, verifies serverProof, and consumes the code (single-use).
        var win2 = pairing.StartPairingWindow();
        var goodReq = new PairRequestDto
        {
            DeviceName = "Pixel 9",
            Platform = "android",
            AppVersion = "1.0",
            ClientNonce = Convert.ToBase64String(nonce),
            Proof = Convert.ToBase64String(PairingService.ComputeProof(win2.Code, "cli", nonce, cert.SpkiSha256))
        };

        var ok = await pairing.VerifyAndPairAsync(goodReq, "192.168.1.51", "bridge-1", "PC");
        Assert.True(ok.Succeeded);
        Assert.NotNull(ok.Response);
        Assert.False(pairing.IsPairingOpen);

        var expectedServerProof = Convert.ToBase64String(PairingService.ComputeProof(win2.Code, "srv", nonce, cert.SpkiSha256));
        Assert.Equal(expectedServerProof, ok.Response!.ServerProof);

        // Reuse rejected.
        var replay = await pairing.VerifyAndPairAsync(goodReq, "192.168.1.51", "bridge-1", "PC");
        Assert.False(replay.Succeeded);
        Assert.Equal("pairing_closed", replay.ErrorCode);
    }

    [Theory]
    [InlineData("127.0.0.1", false, true)]
    [InlineData("::1", false, true)]
    [InlineData("10.0.0.42", false, true)]
    [InlineData("172.16.5.1", false, true)]
    [InlineData("172.31.255.254", false, true)]
    [InlineData("172.32.0.1", false, false)]
    [InlineData("192.168.1.100", false, true)]
    [InlineData("192.169.1.1", false, false)]
    [InlineData("169.254.10.20", false, true)]
    [InlineData("::ffff:192.168.1.10", false, true)]
    [InlineData("fe80::1", false, true)]
    [InlineData("fd12:3456:789a::1", false, true)]
    [InlineData("100.64.0.5", false, false)]
    [InlineData("100.64.0.5", true, true)]
    [InlineData("8.8.8.8", true, false)]
    [InlineData("2001:4860:4860::8888", true, false)]
    public void LanFilter_enforces_private_ranges_and_tailscale_flag(string ipText, bool allowTailscale, bool expected)
    {
        var ip = IPAddress.Parse(ipText);
        Assert.Equal(expected, LanFilter.IsAllowed(ip, allowTailscale));
    }

    [Fact]
    public void ImageSniffer_validates_png_jpeg_and_rejects_bad_types_or_oversize()
    {
        var pngPath = Path.Combine(_tempDir, "valid.png");
        File.WriteAllBytes(pngPath, CreateMinimalPngHeaderBytes(448, 336));
        Assert.True(ImageSniffer.TryValidateProxy(pngPath, out var pngInfo, out _));
        Assert.Equal(".png", pngInfo!.Extension);
        Assert.Equal(448, pngInfo.Width);
        Assert.Equal(336, pngInfo.Height);

        var hugePng = Path.Combine(_tempDir, "huge.png");
        File.WriteAllBytes(hugePng, CreateMinimalPngHeaderBytes(20000, 10000)); // 200 MP > 100 MP
        Assert.False(ImageSniffer.TryValidateProxy(hugePng, out _, out _));

        var txtPath = Path.Combine(_tempDir, "fake.png");
        File.WriteAllText(txtPath, "not an image");
        Assert.False(ImageSniffer.TryValidateProxy(txtPath, out _, out _));
    }

    internal static byte[] CreateMinimalPngHeaderBytes(int width, int height)
    {
        var bytes = new byte[32];
        bytes[0] = 0x89; bytes[1] = 0x50; bytes[2] = 0x4E; bytes[3] = 0x47;
        bytes[4] = 0x0D; bytes[5] = 0x0A; bytes[6] = 0x1A; bytes[7] = 0x0A;
        bytes[12] = (byte)'I'; bytes[13] = (byte)'H'; bytes[14] = (byte)'D'; bytes[15] = (byte)'R';
        BinaryPrimitives.WriteInt32BigEndian(bytes.AsSpan(16, 4), width);
        BinaryPrimitives.WriteInt32BigEndian(bytes.AsSpan(20, 4), height);
        return bytes;
    }
}
