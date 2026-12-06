using System.Security.Cryptography;
using System.Text;
using Seiri.Core;

namespace Seiri.Bridge;

public sealed record PairingWindowInfo(string Code, DateTimeOffset ExpiresAtUtc);

public sealed record PairingOutcome(
    bool Succeeded,
    int HttpStatus,
    string? ErrorCode,
    string? ErrorMessage,
    PairResponseDto? Response,
    DeviceRecord? Device);

/// <summary>
/// Manages the 120-second CSPRNG 6-digit pairing window with SPKI-bound HMAC proof verification (MITM-proof).
/// Never logs codes or tokens.
/// </summary>
public sealed class PairingService
{
    private const int WindowSeconds = 120;
    private const int MaxWrongAttempts = 3;

    private readonly object _lock = new();
    private readonly CertStore _certStore;
    private readonly JobStore _store;
    private readonly BridgeSettingsStore _settingsStore;

    private string? _activeCode;
    private DateTimeOffset _expiresAtUtc;
    private int _wrongAttempts;

    public PairingService(CertStore certStore, JobStore store, BridgeSettingsStore settingsStore)
    {
        _certStore = certStore;
        _store = store;
        _settingsStore = settingsStore;
    }

    public event Action<DeviceRecord>? DevicePaired;
    public event Action? StateChanged;

    public bool IsPairingOpen
    {
        get
        {
            lock (_lock)
            {
                return IsOpenLocked();
            }
        }
    }

    public PairingWindowInfo? CurrentWindow
    {
        get
        {
            lock (_lock)
            {
                return IsOpenLocked() ? new PairingWindowInfo(_activeCode!, _expiresAtUtc) : null;
            }
        }
    }

    public PairingWindowInfo StartPairingWindow()
    {
        var code = RandomNumberGenerator.GetInt32(0, 1_000_000).ToString("D6");
        var expires = DateTimeOffset.UtcNow.AddSeconds(WindowSeconds);
        lock (_lock)
        {
            _activeCode = code;
            _expiresAtUtc = expires;
            _wrongAttempts = 0;
        }

        AppLog.Write("Pairing window opened for 120s.");
        StateChanged?.Invoke();
        return new PairingWindowInfo(code, expires);
    }

    public void ClosePairingWindow()
    {
        lock (_lock)
        {
            _activeCode = null;
            _wrongAttempts = 0;
        }

        StateChanged?.Invoke();
    }

    public async Task<PairingOutcome> VerifyAndPairAsync(
        PairRequestDto request,
        string? remoteIp,
        string bridgeId,
        string bridgeName,
        CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(request);

        if (string.IsNullOrWhiteSpace(request.DeviceName)
            || string.IsNullOrWhiteSpace(request.ClientNonce)
            || string.IsNullOrWhiteSpace(request.Proof))
        {
            return new PairingOutcome(false, 400, "pairing_failed", "Device name, nonce, and proof are required.", null, null);
        }

        byte[] clientNonceBytes;
        byte[] clientProofBytes;
        try
        {
            clientNonceBytes = Convert.FromBase64String(request.ClientNonce);
            clientProofBytes = Convert.FromBase64String(request.Proof);
        }
        catch (FormatException)
        {
            return new PairingOutcome(false, 400, "pairing_failed", "Malformed base64 nonce or proof.", null, null);
        }

        if (clientNonceBytes.Length < 8 || clientProofBytes.Length != 32)
        {
            return new PairingOutcome(false, 400, "pairing_failed", "Invalid nonce or proof length.", null, null);
        }

        string code;
        lock (_lock)
        {
            if (!IsOpenLocked())
            {
                return new PairingOutcome(false, 403, "pairing_closed", "Pairing window is closed on this PC.", null, null);
            }

            code = _activeCode!;
            var expectedCli = ComputeProof(code, "cli", clientNonceBytes, _certStore.SpkiSha256);
            if (!CryptographicOperations.FixedTimeEquals(clientProofBytes, expectedCli))
            {
                _wrongAttempts++;
                if (_wrongAttempts >= MaxWrongAttempts)
                {
                    _activeCode = null;
                    AppLog.Write("Pairing window closed after 3 failed attempts.");
                }

                StateChanged?.Invoke();
                return new PairingOutcome(false, 403, "pairing_failed", "Invalid pairing code.", null, null);
            }

            // Single-use: consume the active code immediately upon verification.
            _activeCode = null;
            _wrongAttempts = 0;
        }

        var settings = _settingsStore.Load();
        var (device, plainToken) = await _store.RegisterDeviceAsync(
            request.DeviceName.Trim(),
            string.IsNullOrWhiteSpace(request.Platform) ? "android" : request.Platform.Trim(),
            remoteIp,
            allowBackup: settings.BackupEnabled,
            ct).ConfigureAwait(false);

        var serverProof = Convert.ToBase64String(
            ComputeProof(code, "srv", clientNonceBytes, _certStore.SpkiSha256));

        var response = new PairResponseDto
        {
            DeviceId = device.DeviceId,
            Token = plainToken,
            BridgeId = bridgeId,
            BridgeName = bridgeName,
            Protocol = new BridgeProtocolRangeDto { Min = 1, Max = 1 },
            ServerProof = serverProof
        };

        AppLog.Write($"Paired new device id={device.DeviceId} name={device.Name}");
        StateChanged?.Invoke();
        DevicePaired?.Invoke(device);
        return new PairingOutcome(true, 200, null, null, response, device);
    }

    public static byte[] ComputeProof(string sixDigitCode, string label, ReadOnlySpan<byte> clientNonce, ReadOnlySpan<byte> spkiSha256)
    {
        var normalizedCode = sixDigitCode.Replace("-", string.Empty, StringComparison.Ordinal).Trim();
        var key = Encoding.UTF8.GetBytes(normalizedCode);
        var labelBytes = Encoding.UTF8.GetBytes(label);
        var msg = new byte[labelBytes.Length + clientNonce.Length + spkiSha256.Length];
        labelBytes.CopyTo(msg, 0);
        clientNonce.CopyTo(msg.AsSpan(labelBytes.Length));
        spkiSha256.CopyTo(msg.AsSpan(labelBytes.Length + clientNonce.Length));
        return HMACSHA256.HashData(key, msg);
    }

    private bool IsOpenLocked()
    {
        if (_activeCode is null)
        {
            return false;
        }

        if (DateTimeOffset.UtcNow > _expiresAtUtc)
        {
            _activeCode = null;
            _wrongAttempts = 0;
            return false;
        }

        return true;
    }
}
