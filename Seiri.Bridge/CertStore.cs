using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Manages the bridge's 10-year self-signed ECDSA P-256 HTTPS certificate and DPAPI-protected PFX password.
/// Reissuing keeps the same private key? No — reloading from cert.pfx keeps the SPKI pin stable across restarts.
/// </summary>
public sealed class CertStore : IDisposable
{
    private const string ServerAuthOid = "1.3.6.1.5.5.7.3.1";
    private readonly HomeResolver _home;

    private CertStore(HomeResolver home, X509Certificate2 certificate)
    {
        _home = home;
        Certificate = certificate;
        var spki = certificate.PublicKey.ExportSubjectPublicKeyInfo();
        SpkiSha256 = SHA256.HashData(spki);
        SpkiSha256Hex = Convert.ToHexStringLower(SpkiSha256);
        SpkiFingerprintShort = SpkiSha256Hex[..8];
    }

    public X509Certificate2 Certificate { get; }
    public byte[] SpkiSha256 { get; }
    public string SpkiSha256Hex { get; }
    public string SpkiFingerprintShort { get; }

    public string KeyProtectPath => Path.Combine(_home.BridgeDirectory, "cert.key.dpapi");

    public static CertStore LoadOrCreate(HomeResolver home)
    {
        ArgumentNullException.ThrowIfNull(home);
        Directory.CreateDirectory(home.BridgeDirectory);

        var certPath = home.CertPath;
        var keyPath = Path.Combine(home.BridgeDirectory, "cert.key.dpapi");

        if (File.Exists(certPath) && File.Exists(keyPath))
        {
            try
            {
                var protectedBytes = File.ReadAllBytes(keyPath);
                var pwdBytes = ProtectedData.Unprotect(protectedBytes, null, DataProtectionScope.CurrentUser);
                var password = Encoding.UTF8.GetString(pwdBytes);
                var loaded = X509CertificateLoader.LoadPkcs12FromFile(
                    certPath,
                    password,
                    X509KeyStorageFlags.Exportable | X509KeyStorageFlags.UserKeySet);

                if (loaded.HasPrivateKey && loaded.NotAfter > DateTime.UtcNow.AddDays(30))
                {
                    return new CertStore(home, loaded);
                }

                loaded.Dispose();
            }
            catch (Exception ex)
            {
                AppLog.Error("Failed to load existing bridge certificate; regenerating", ex);
            }
        }

        return CreateNew(home, certPath, keyPath);
    }

    private static CertStore CreateNew(HomeResolver home, string certPath, string keyPath)
    {
        using var ecdsa = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var req = new CertificateRequest(
            "CN=Seiri Bridge",
            ecdsa,
            HashAlgorithmName.SHA256);

        req.CertificateExtensions.Add(
            new X509BasicConstraintsExtension(false, false, 0, true));
        req.CertificateExtensions.Add(
            new X509KeyUsageExtension(X509KeyUsageFlags.DigitalSignature | X509KeyUsageFlags.KeyEncipherment, true));
        req.CertificateExtensions.Add(
            new X509EnhancedKeyUsageExtension([new Oid(ServerAuthOid)], false));
        req.CertificateExtensions.Add(
            new X509SubjectKeyIdentifierExtension(req.PublicKey, false));

        var now = DateTimeOffset.UtcNow;
        using var ephemeral = req.CreateSelfSigned(now.AddMinutes(-5), now.AddYears(10));

        var pwdBytes = RandomNumberGenerator.GetBytes(32);
        var password = Convert.ToBase64String(pwdBytes);
        var pfxBytes = ephemeral.Export(X509ContentType.Pfx, password);
        var protectedPwd = ProtectedData.Protect(Encoding.UTF8.GetBytes(password), null, DataProtectionScope.CurrentUser);

        var tmpCert = certPath + ".tmp";
        var tmpKey = keyPath + ".tmp";
        File.WriteAllBytes(tmpCert, pfxBytes);
        File.WriteAllBytes(tmpKey, protectedPwd);
        File.Move(tmpCert, certPath, overwrite: true);
        File.Move(tmpKey, keyPath, overwrite: true);

        var loaded = X509CertificateLoader.LoadPkcs12FromFile(
            certPath,
            password,
            X509KeyStorageFlags.Exportable | X509KeyStorageFlags.UserKeySet);
        AppLog.Write($"Generated new ECDSA P-256 bridge certificate spki={Convert.ToHexStringLower(SHA256.HashData(loaded.PublicKey.ExportSubjectPublicKeyInfo()))[..8]}");
        return new CertStore(home, loaded);
    }

    public void Dispose() => Certificate.Dispose();
}
