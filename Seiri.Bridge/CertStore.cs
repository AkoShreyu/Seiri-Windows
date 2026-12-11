using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Manages the bridge's 10-year self-signed ECDSA P-256 HTTPS certificate and DPAPI-protected PFX password.
/// Reloading cert.pfx keeps the SPKI pin stable. Renewal re-signs that same key. A failed load keeps the files.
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

        if (!File.Exists(certPath))
        {
            if (File.Exists(keyPath))
            {
                AppLog.Write(
                    $"Bridge certificate '{certPath}' is missing while '{keyPath}' still exists. Refusing to mint a new key.");
                throw new InvalidOperationException(
                    $"Bridge certificate at '{certPath}' is missing but the DPAPI key file exists. The existing certificate files were kept. Paired phones were not re-paired. Restore '{certPath}' and restart Seiri Bridge.");
            }

            return CreateNew(home, certPath, keyPath);
        }

        if (!File.Exists(keyPath))
        {
            throw new InvalidOperationException(
                $"Bridge certificate at '{certPath}' exists but the DPAPI key file is missing. The existing certificate files were kept. Paired phones were not re-paired. Restore '{keyPath}' and restart Seiri Bridge.");
        }

        X509Certificate2 loaded;
        string password;
        try
        {
            var protectedBytes = File.ReadAllBytes(keyPath);
            var pwdBytes = ProtectedData.Unprotect(protectedBytes, null, DataProtectionScope.CurrentUser);
            password = Encoding.UTF8.GetString(pwdBytes);
            loaded = X509CertificateLoader.LoadPkcs12FromFile(
                certPath,
                password,
                X509KeyStorageFlags.Exportable | X509KeyStorageFlags.UserKeySet);
        }
        catch (Exception ex)
        {
            AppLog.Error("Failed to load existing bridge certificate", ex);
            throw new InvalidOperationException(
                $"Bridge certificate at '{certPath}' could not be loaded. The existing certificate files were kept. Paired phones were not re-paired. Fix the certificate or DPAPI key and restart Seiri Bridge.",
                ex);
        }

        if (!loaded.HasPrivateKey)
        {
            loaded.Dispose();
            throw new InvalidOperationException(
                $"Bridge certificate at '{certPath}' has no private key. The existing certificate files were kept. Paired phones were not re-paired.");
        }

        if (loaded.NotAfter <= DateTime.UtcNow.AddDays(30))
        {
            try
            {
                RenewInPlace(loaded, certPath, password);
            }
            catch
            {
                loaded.Dispose();
                throw;
            }

            loaded.Dispose();
            loaded = X509CertificateLoader.LoadPkcs12FromFile(
                certPath,
                password,
                X509KeyStorageFlags.Exportable | X509KeyStorageFlags.UserKeySet);
            if (!loaded.HasPrivateKey)
            {
                loaded.Dispose();
                throw new InvalidOperationException(
                    $"Renewed bridge certificate at '{certPath}' reloaded without a private key. Paired phones were not re-paired.");
            }
        }

        return new CertStore(home, loaded);
    }

    private static CertificateRequest CreateRequest(ECDsa key)
    {
        var req = new CertificateRequest("CN=Seiri Bridge", key, HashAlgorithmName.SHA256);
        req.CertificateExtensions.Add(
            new X509BasicConstraintsExtension(false, false, 0, true));
        req.CertificateExtensions.Add(
            new X509KeyUsageExtension(X509KeyUsageFlags.DigitalSignature | X509KeyUsageFlags.KeyEncipherment, true));
        req.CertificateExtensions.Add(
            new X509EnhancedKeyUsageExtension([new Oid(ServerAuthOid)], false));
        req.CertificateExtensions.Add(
            new X509SubjectKeyIdentifierExtension(req.PublicKey, false));
        return req;
    }

    private static void RenewInPlace(X509Certificate2 current, string certPath, string password)
    {
        using var key = current.GetECDsaPrivateKey()
            ?? throw new InvalidOperationException(
                $"Bridge certificate at '{certPath}' has no ECDSA private key. The existing certificate files were kept.");

        var now = DateTimeOffset.UtcNow;
        using var generated = CreateRequest(key).CreateSelfSigned(now.AddMinutes(-5), now.AddYears(10));
        using var ownedCopy = generated.HasPrivateKey ? null : generated.CopyWithPrivateKey(key);
        var renewed = ownedCopy ?? generated;
        if (!renewed.HasPrivateKey)
        {
            throw new InvalidOperationException(
                $"Renewed bridge certificate at '{certPath}' is missing its private key. The existing certificate files were kept.");
        }

        var oldSpki = SHA256.HashData(current.PublicKey.ExportSubjectPublicKeyInfo());
        var newSpki = SHA256.HashData(renewed.PublicKey.ExportSubjectPublicKeyInfo());
        if (!oldSpki.AsSpan().SequenceEqual(newSpki))
        {
            throw new InvalidOperationException(
                $"Renewed bridge certificate key does not match the existing key. The existing certificate files were kept.");
        }

        var pfxBytes = renewed.Export(X509ContentType.Pfx, password);
        var tmpCert = certPath + ".tmp";
        try
        {
            File.WriteAllBytes(tmpCert, pfxBytes);
            File.Move(tmpCert, certPath, overwrite: true);
        }
        catch
        {
            try
            {
                if (File.Exists(tmpCert))
                {
                    File.Delete(tmpCert);
                }
            }
            catch (Exception ex)
            {
                AppLog.Error($"cert tmp {tmpCert}", ex);
            }

            throw;
        }

        AppLog.Write($"Renewed bridge certificate with the existing key spki={Convert.ToHexStringLower(newSpki)[..8]}");
    }

    private static CertStore CreateNew(HomeResolver home, string certPath, string keyPath)
    {
        using var ecdsa = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var now = DateTimeOffset.UtcNow;
        using var ephemeral = CreateRequest(ecdsa).CreateSelfSigned(now.AddMinutes(-5), now.AddYears(10));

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
