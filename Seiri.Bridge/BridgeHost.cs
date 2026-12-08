using System.Collections.Concurrent;
using System.Net;
using System.Reflection;
using System.Security.Cryptography;
using System.Text.Json;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Server.Kestrel.Core;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Seiri.Core;

namespace Seiri.Bridge;

/// <summary>
/// Kestrel HTTPS host implementing the seiri-bridge-contract/1.0 REST API over LAN.
/// </summary>
public sealed class BridgeHost : IAsyncDisposable
{
    public const int ProtocolMin = 1;
    public const int ProtocolMax = 1;
    public const int MaxItemsPerJob = 2000;
    public const int MaxOpenJobsPerDevice = 3;
    public const long MaxProxyBytes = 5L * 1024 * 1024;
    public const long MaxOriginalBytes = 500L * 1024 * 1024;
    public const long MaxJsonBytes = 2L * 1024 * 1024;
    public const int UploadChunkBytes = 1048576;

    private readonly HomeResolver _home;
    private readonly BridgeSettingsStore _settingsStore;
    private readonly CertStore _certStore;
    private readonly JobStore _store;
    private readonly SpoolManager _spool;
    private readonly JobEngine _engine;
    private readonly PairingService _pairing;
    private readonly BackupStore _backup;
    private readonly ConcurrentDictionary<string, Queue<DateTimeOffset>> _authFailures = new(StringComparer.Ordinal);
    private readonly ConcurrentDictionary<string, DateTimeOffset> _authLockouts = new(StringComparer.Ordinal);

    private WebApplication? _app;
    private string _bridgeId = string.Empty;
    private bool _disposed;

    public BridgeHost(
        HomeResolver home,
        BridgeSettingsStore settingsStore,
        CertStore certStore,
        JobStore store,
        SpoolManager spool,
        JobEngine engine,
        PairingService pairing,
        BackupStore? backupStore = null)
    {
        _home = home;
        _settingsStore = settingsStore;
        _certStore = certStore;
        _store = store;
        _spool = spool;
        _engine = engine;
        _pairing = pairing;
        _backup = backupStore ?? new BackupStore(settingsStore, new BridgeAppSettingsReader(home), store, spool);
    }

    public int ActualPort { get; private set; }
    public bool IsListening => _app is not null;
    public string BridgeId => _bridgeId;
    public string BridgeName => Environment.MachineName;

    public event Action<string, JobSummaryRow?>? JobAwaitingApproval;

    public async Task StartAsync(int? portOverride = null, CancellationToken ct = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_app is not null)
        {
            return;
        }

        _bridgeId = await _store.GetOrCreateBridgeIdAsync(ct).ConfigureAwait(false);
        var settings = _settingsStore.Load();
        var port = portOverride ?? settings.Port;

        var builder = WebApplication.CreateSlimBuilder();
        builder.Logging.ClearProviders();

        builder.WebHost.ConfigureKestrel(options =>
        {
            options.Limits.MaxRequestBodySize = MaxProxyBytes + 64 * 1024;
            options.Limits.RequestHeadersTimeout = TimeSpan.FromSeconds(15);
            options.Limits.MinRequestBodyDataRate = new MinDataRate(1024, TimeSpan.FromSeconds(10));

            options.Listen(IPAddress.Any, port, listen =>
            {
                listen.UseHttps(_certStore.Certificate);
            });
        });

        var app = builder.Build();
        ConfigurePipeline(app);
        await app.StartAsync(ct).ConfigureAwait(false);

        var addresses = app.Services.GetRequiredService<Microsoft.AspNetCore.Hosting.Server.IServer>()
            .Features.Get<IServerAddressesFeature>();
        var first = addresses?.Addresses.FirstOrDefault();
        ActualPort = first is not null && Uri.TryCreate(first, UriKind.Absolute, out var uri)
            ? uri.Port
            : port;

        _app = app;
        AppLog.Write($"BridgeHost listening on https://0.0.0.0:{ActualPort} spki={_certStore.SpkiFingerprintShort}");
    }

    public async Task StopAsync()
    {
        var app = _app;
        _app = null;
        ActualPort = 0;
        if (app is null)
        {
            return;
        }

        try
        {
            await app.StopAsync().ConfigureAwait(false);
            await app.DisposeAsync().ConfigureAwait(false);
            AppLog.Write("BridgeHost stopped.");
        }
        catch (Exception ex)
        {
            AppLog.Error("BridgeHost stop", ex);
        }
    }

    private void ConfigurePipeline(WebApplication app)
    {
        app.Use(async (ctx, next) =>
        {
            var settings = _settingsStore.Load();
            if (!LanFilter.IsAllowed(ctx.Connection.RemoteIpAddress, settings.AllowTailscale))
            {
                ctx.Abort();
                return;
            }

            if (ctx.Request.Headers.TryGetValue("X-Seiri-Protocol", out var protoValues))
            {
                var raw = protoValues.ToString().Trim();
                if (!int.TryParse(raw, out var ver) || ver < ProtocolMin || ver > ProtocolMax)
                {
                    await WriteErrorAsync(ctx, 400, "protocol_unsupported", $"Unsupported protocol version '{raw}'. Supported: {ProtocolMin}..{ProtocolMax}.").ConfigureAwait(false);
                    return;
                }
            }

            await next().ConfigureAwait(false);
        });

        app.MapGet("/v1/info", HandleGetInfoAsync);
        app.MapPost("/v1/pair", HandlePairAsync);
        app.MapDelete("/v1/devices/me", HandleDeleteSelfAsync);
        app.MapPost("/v1/jobs", HandleCreateJobAsync);
        app.MapGet("/v1/jobs/{jobId}", HandleGetJobAsync);
        app.MapMethods("/v1/jobs/{jobId}/items/{itemKey}/proxy", ["HEAD"], HandleHeadProxyAsync);
        app.MapPut("/v1/jobs/{jobId}/items/{itemKey}/proxy", HandlePutProxyAsync);
        app.MapMethods("/v1/jobs/{jobId}/items/{itemKey}/original", ["HEAD"], HandleHeadOriginalAsync);
        app.MapPut("/v1/jobs/{jobId}/items/{itemKey}/original", HandlePutOriginalAsync);
        app.MapGet("/v1/jobs/{jobId}/results", HandleGetResultsAsync);
        app.MapPost("/v1/jobs/{jobId}/ack", HandleAckAsync);
        app.MapPost("/v1/jobs/{jobId}/cancel", HandleCancelJobAsync);
        app.MapDelete("/v1/jobs/{jobId}", HandleDeleteJobAsync);
    }

    private async Task HandleGetInfoAsync(HttpContext ctx)
    {
        var dto = new BridgeInfoResponseDto
        {
            BridgeId = _bridgeId,
            Name = BridgeName,
            Protocol = new BridgeProtocolRangeDto { Min = ProtocolMin, Max = ProtocolMax },
            PairingOpen = _pairing.IsPairingOpen
        };

        if (ctx.Request.Headers.TryGetValue("Authorization", out var authHeader)
            && !string.IsNullOrWhiteSpace(authHeader.ToString()))
        {
            var auth = await AuthenticateWithRateLimitAsync(ctx, authHeader.ToString()).ConfigureAwait(false);
            if (!auth.Ok)
            {
                return;
            }

            var resolved = _engine.TaggerHost.ResolveCurrentConfig();
            var pendingJobs = await _store.CountPendingJobsAsync(ctx.RequestAborted).ConfigureAwait(false);
            var version = Assembly.GetExecutingAssembly().GetName().Version?.ToString(3) ?? "1.0.0";

            dto.BridgeVersion = version;
            dto.Tagger = new BridgeInfoTaggerDto
            {
                Ready = resolved.Models.Count > 0,
                Provider = resolved.EffectiveProvider,
                ModelSig = resolved.ModelSig,
                MaxTags = resolved.MaxTags,
                Models =
                [
                    .. resolved.Models.Select(m => new BridgeInfoModelDto
                    {
                        Id = m.Entry.Id,
                        Sha256 = m.Sha256,
                        Preprocess = m.Entry.Preprocess,
                        General = m.GeneralThreshold,
                        Character = m.CharacterThreshold
                    })
                ]
            };
            dto.Limits = new BridgeInfoLimitsDto
            {
                MaxItemsPerJob = MaxItemsPerJob,
                MaxProxyBytes = MaxProxyBytes,
                MaxOriginalBytes = MaxOriginalBytes,
                TagInputEdge = 448,
                UploadChunkBytes = UploadChunkBytes
            };
            dto.Lease = new BridgeInfoLeaseDto
            {
                BusyWith = _engine.TaggerHost.WaitingFor == "app"
                    ? "app"
                    : (_engine.TaggerHost.IsWorkerRunning ? "bridge" : null)
            };
            dto.Queue = new BridgeInfoQueueDto { PendingJobs = pendingJobs };
            dto.Backup = new BridgeInfoBackupDto
            {
                Allowed = _backup.EvaluateGate(auth.Device!).Allowed
            };
        }

        await Results.Json(dto, BridgeJson.Options, statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandlePairAsync(HttpContext ctx)
    {
        var req = await ReadJsonBodyAsync<PairRequestDto>(ctx).ConfigureAwait(false);
        if (req is null)
        {
            return;
        }

        var remoteIp = GetRemoteIpString(ctx);
        var outcome = await _pairing.VerifyAndPairAsync(req, remoteIp, _bridgeId, BridgeName, ctx.RequestAborted)
            .ConfigureAwait(false);

        if (!outcome.Succeeded)
        {
            await WriteErrorAsync(ctx, outcome.HttpStatus, outcome.ErrorCode!, outcome.ErrorMessage!).ConfigureAwait(false);
            return;
        }

        await Results.Json(outcome.Response!, BridgeJson.Options, statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandleDeleteSelfAsync(HttpContext ctx)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        await _store.RevokeDeviceAsync(device.DeviceId, ctx.RequestAborted).ConfigureAwait(false);
        AppLog.Write($"Device self-unpaired id={device.DeviceId} name={device.Name}");
        ctx.Response.StatusCode = 204;
    }

    private async Task HandleCreateJobAsync(HttpContext ctx)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        var req = await ReadJsonBodyAsync<CreateJobRequestDto>(ctx).ConfigureAwait(false);
        if (req is null)
        {
            return;
        }

        if (string.IsNullOrWhiteSpace(req.ClientJobId))
        {
            await WriteErrorAsync(ctx, 400, "bad_request", "clientJobId is required.").ConfigureAwait(false);
            return;
        }

        if (req.Items.Count > MaxItemsPerJob)
        {
            await WriteErrorAsync(ctx, 400, "too_large", $"Job exceeds maxItemsPerJob ({MaxItemsPerJob}).").ConfigureAwait(false);
            return;
        }

        var openJobs = await _store.CountOpenJobsForDeviceAsync(device.DeviceId, ctx.RequestAborted).ConfigureAwait(false);
        if (openJobs >= MaxOpenJobsPerDevice)
        {
            // Allow idempotent re-submission of an existing clientJobId even when at limit.
            var existingId = await _store.FindJobIdByClientJobIdAsync(device.DeviceId, req.ClientJobId, ctx.RequestAborted)
                .ConfigureAwait(false);
            if (string.IsNullOrEmpty(existingId))
            {
                await WriteErrorAsync(ctx, 429, "too_many_jobs", $"Too many open jobs (limit {MaxOpenJobsPerDevice}).", retryAfterSec: 15)
                    .ConfigureAwait(false);
                return;
            }
        }

        var incomingBytes = 0L;
        foreach (var item in req.Items)
        {
            if (item.ProxyBytes > MaxProxyBytes || item.ProxyBytes < 0)
            {
                await WriteErrorAsync(ctx, 413, "too_large", $"Proxy size {item.ProxyBytes} exceeds {MaxProxyBytes} bytes.").ConfigureAwait(false);
                return;
            }

            incomingBytes += item.ProxyBytes;
        }

        var settings = _settingsStore.Load();
        var capBytes = (long)Math.Max(1, settings.SpoolCapGb) * 1024L * 1024L * 1024L;
        if (_spool.GetTotalSpoolBytes() + incomingBytes > capBytes || !_spool.HasEnoughDiskSpace(incomingBytes))
        {
            await WriteErrorAsync(ctx, 507, "disk_full", "Insufficient spool or disk space on PC.").ConfigureAwait(false);
            return;
        }

        var inputs = req.Items.Select(i => new JobItemInput(
            i.ItemKey,
            i.Ext,
            i.OrigName,
            i.OrigBytes,
            i.ProxyBytes,
            i.Width,
            i.Height)).ToList();

        var outcome = await _engine.CreateJobAsync(
            device.DeviceId,
            req.ClientJobId,
            new JobSourceSpec(req.Source?.AlbumPath, req.Source?.AlbumName),
            new JobOptionsSpec(
                req.Options?.Profile ?? SidecarProfiles.Android,
                Backup: req.Options?.Backup ?? false,
                Policy: req.Options?.Policy ?? "merge"),
            inputs,
            UploadChunkBytes,
            requireApproval: device.RequireApproval,
            ctx.RequestAborted).ConfigureAwait(false);

        if (device.RequireApproval && outcome.State == JobStates.AwaitingApproval && !outcome.IsExisting)
        {
            var jobs = await _store.ListJobsAsync(50, ctx.RequestAborted).ConfigureAwait(false);
            JobAwaitingApproval?.Invoke(outcome.JobId, jobs.FirstOrDefault(j => j.JobId == outcome.JobId));
        }

        var response = new CreateJobResponseDto
        {
            JobId = outcome.JobId,
            State = outcome.State,
            UploadChunkBytes = outcome.UploadChunkBytes,
            Items =
            [
                .. outcome.Items.Select(i => new CreateJobResponseItemDto
                {
                    ItemKey = i.ItemKey,
                    State = i.State,
                    Error = i.Error
                })
            ]
        };

        await Results.Json(response, BridgeJson.Options, statusCode: outcome.IsExisting ? 200 : 201)
            .ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandleGetJobAsync(HttpContext ctx, string jobId)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var status = await _engine.GetJobStatusAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        if (status is null || !string.Equals(status.DeviceId, device.DeviceId, StringComparison.Ordinal))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var dto = new JobStatusResponseDto
        {
            JobId = status.JobId,
            State = status.State,
            Counts = new JobStatusCountsDto
            {
                Total = status.Counts.Total,
                Uploaded = status.Counts.Uploaded,
                Tagged = status.Counts.Tagged,
                Failed = status.Counts.Failed,
                Skipped = status.Counts.Skipped
            },
            Queue = new JobStatusQueueDto
            {
                Position = status.Queue.Position,
                WaitingFor = status.Queue.WaitingFor
            },
            LastSeq = status.LastSeq,
            ModelSig = status.ModelSig,
            Message = status.Message
        };

        await Results.Json(dto, BridgeJson.Options, statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandleHeadProxyAsync(HttpContext ctx, string jobId, string itemKey)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId) || !SpoolManager.IsValidItemKey(itemKey))
        {
            await WriteErrorAsync(ctx, 400, "not_found", "Invalid jobId or itemKey.").ConfigureAwait(false);
            return;
        }

        var item = await _store.GetUploadItemAsync(jobId, device.DeviceId, itemKey, ctx.RequestAborted).ConfigureAwait(false);
        if (item is null)
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Item not found.").ConfigureAwait(false);
            return;
        }

        long offset;
        if (item.State is ItemStates.Queued or ItemStates.Tagging or ItemStates.Tagged)
        {
            offset = item.ProxyBytes;
        }
        else
        {
            var finalPath = item.SpoolPath ?? _spool.GetProxyPath(jobId, itemKey, ".png");
            var partPath = _spool.GetPartPath(finalPath);
            offset = File.Exists(partPath) ? new FileInfo(partPath).Length : 0L;
        }

        ctx.Response.Headers["Upload-Offset"] = offset.ToString();
        ctx.Response.StatusCode = 200;
    }

    private async Task HandlePutProxyAsync(HttpContext ctx, string jobId, string itemKey)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId) || !SpoolManager.IsValidItemKey(itemKey))
        {
            await WriteErrorAsync(ctx, 400, "not_found", "Invalid jobId or itemKey.").ConfigureAwait(false);
            return;
        }

        var item = await _store.GetUploadItemAsync(jobId, device.DeviceId, itemKey, ctx.RequestAborted).ConfigureAwait(false);
        if (item is null)
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Item not found.").ConfigureAwait(false);
            return;
        }

        if (item.State is ItemStates.Queued or ItemStates.Tagging or ItemStates.Tagged)
        {
            await Results.Json(new UploadProgressResponseDto { Offset = item.ProxyBytes, Complete = true }, BridgeJson.Options, statusCode: 200)
                .ExecuteAsync(ctx).ConfigureAwait(false);
            return;
        }

        if (item.ProxyBytes > MaxProxyBytes || item.ProxyBytes <= 0)
        {
            await WriteErrorAsync(ctx, 413, "too_large", "Proxy exceeds allowed maximum size.").ConfigureAwait(false);
            return;
        }

        var offsetStr = ctx.Request.Query["offset"].ToString();
        if (!long.TryParse(offsetStr, out var requestedOffset) || requestedOffset < 0)
        {
            requestedOffset = 0;
        }

        var finalPath = item.SpoolPath ?? _spool.GetProxyPath(jobId, itemKey, ".png");
        var partPath = _spool.GetPartPath(finalPath);
        Directory.CreateDirectory(Path.GetDirectoryName(partPath)!);

        var currentLength = File.Exists(partPath) ? new FileInfo(partPath).Length : 0L;
        if (requestedOffset != currentLength)
        {
            await Results.Json(new UploadConflictResponseDto { Offset = currentLength }, BridgeJson.Options, statusCode: 409)
                .ExecuteAsync(ctx).ConfigureAwait(false);
            return;
        }

        if (!_spool.HasEnoughDiskSpace(item.ProxyBytes - currentLength))
        {
            await WriteErrorAsync(ctx, 507, "disk_full", "Insufficient free disk space on PC.").ConfigureAwait(false);
            return;
        }

        long newLength;
        await using (var fs = new FileStream(partPath, FileMode.OpenOrCreate, FileAccess.Write, FileShare.None, 65536, useAsync: true))
        {
            fs.Seek(currentLength, SeekOrigin.Begin);
            var buffer = new byte[64 * 1024];
            var totalWritten = 0L;
            while (true)
            {
                var read = await ctx.Request.Body.ReadAsync(buffer, ctx.RequestAborted).ConfigureAwait(false);
                if (read <= 0)
                {
                    break;
                }

                totalWritten += read;
                if (currentLength + totalWritten > MaxProxyBytes || currentLength + totalWritten > item.ProxyBytes)
                {
                    await fs.DisposeAsync().ConfigureAwait(false);
                    TryDelete(partPath);
                    await WriteErrorAsync(ctx, 413, "too_large", "Uploaded bytes exceed declared proxy size or limit.").ConfigureAwait(false);
                    return;
                }

                await fs.WriteAsync(buffer.AsMemory(0, read), ctx.RequestAborted).ConfigureAwait(false);
            }

            await fs.FlushAsync(ctx.RequestAborted).ConfigureAwait(false);
            fs.Flush(flushToDisk: true);
            newLength = fs.Length;
        }

        if (newLength < item.ProxyBytes)
        {
            await _store.MarkItemUploadingAsync(jobId, itemKey, finalPath, ctx.RequestAborted).ConfigureAwait(false);
            await Results.Json(new UploadProgressResponseDto { Offset = newLength, Complete = false }, BridgeJson.Options, statusCode: 200)
                .ExecuteAsync(ctx).ConfigureAwait(false);
            return;
        }

        // Verify SHA-256 against itemKey (and optional X-Content-SHA256 header).
        string actualHash;
        await using (var readFs = new FileStream(partPath, FileMode.Open, FileAccess.Read, FileShare.Read, 65536, useAsync: true))
        {
            var hash = await SHA256.HashDataAsync(readFs, ctx.RequestAborted).ConfigureAwait(false);
            actualHash = Convert.ToHexStringLower(hash);
        }

        var declaredHeaderSha = ctx.Request.Headers["X-Content-SHA256"].ToString().Trim().ToLowerInvariant();
        if (!string.Equals(actualHash, itemKey, StringComparison.Ordinal)
            || (!string.IsNullOrEmpty(declaredHeaderSha) && !string.Equals(actualHash, declaredHeaderSha, StringComparison.Ordinal)))
        {
            TryDelete(partPath);
            await WriteErrorAsync(ctx, 400, "hash_mismatch", "Uploaded proxy SHA-256 did not match itemKey.").ConfigureAwait(false);
            return;
        }

        if (!ImageSniffer.TryValidateProxy(partPath, out var sniffed, out var sniffError) || sniffed is null)
        {
            TryDelete(partPath);
            await WriteErrorAsync(ctx, 400, "unsupported_type", sniffError).ConfigureAwait(false);
            return;
        }

        var typedFinalPath = _spool.GetProxyPath(jobId, itemKey, sniffed.Extension);
        File.Move(partPath, typedFinalPath, overwrite: true);
        await _engine.MarkItemUploadedAsync(jobId, itemKey, typedFinalPath, ctx.RequestAborted).ConfigureAwait(false);

        await Results.Json(new UploadProgressResponseDto { Offset = newLength, Complete = true }, BridgeJson.Options, statusCode: 200)
            .ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandleHeadOriginalAsync(HttpContext ctx, string jobId, string itemKey)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        var gate = _backup.EvaluateGate(device);
        if (!gate.Allowed)
        {
            await WriteErrorAsync(ctx, gate.HttpStatus, gate.ErrorCode, gate.ErrorMessage).ConfigureAwait(false);
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId) || !SpoolManager.IsValidItemKey(itemKey))
        {
            await WriteErrorAsync(ctx, 400, "not_found", "Invalid jobId or itemKey.").ConfigureAwait(false);
            return;
        }

        var item = await _store.GetBackupUploadItemAsync(jobId, device.DeviceId, itemKey, ctx.RequestAborted).ConfigureAwait(false);
        if (item is null)
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Item not found.").ConfigureAwait(false);
            return;
        }

        long offset;
        if (item.BackupState == "stored")
        {
            offset = item.OrigBytes;
        }
        else
        {
            var partPath = _spool.GetOriginalPartPath(jobId, itemKey);
            offset = File.Exists(partPath) ? new FileInfo(partPath).Length : 0L;
        }

        ctx.Response.Headers["Upload-Offset"] = offset.ToString();
        ctx.Response.StatusCode = 200;
    }

    private async Task HandlePutOriginalAsync(HttpContext ctx, string jobId, string itemKey)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        var gate = _backup.EvaluateGate(device);
        if (!gate.Allowed)
        {
            await WriteErrorAsync(ctx, gate.HttpStatus, gate.ErrorCode, gate.ErrorMessage).ConfigureAwait(false);
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId) || !SpoolManager.IsValidItemKey(itemKey))
        {
            await WriteErrorAsync(ctx, 400, "not_found", "Invalid jobId or itemKey.").ConfigureAwait(false);
            return;
        }

        var item = await _store.GetBackupUploadItemAsync(jobId, device.DeviceId, itemKey, ctx.RequestAborted).ConfigureAwait(false);
        if (item is null)
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Item not found.").ConfigureAwait(false);
            return;
        }

        if (item.BackupState == "stored")
        {
            await Results.Json(
                new UploadProgressResponseDto
                {
                    Offset = item.OrigBytes,
                    Complete = true,
                    State = "stored",
                    RelPath = item.BackupRelPath
                },
                BridgeJson.Options,
                statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
            return;
        }

        if (item.OrigBytes <= 0 || item.OrigBytes > MaxOriginalBytes)
        {
            await WriteErrorAsync(ctx, 413, "too_large", "Original exceeds allowed maximum size.").ConfigureAwait(false);
            return;
        }

        var offsetStr = ctx.Request.Query["offset"].ToString();
        if (!long.TryParse(offsetStr, out var requestedOffset) || requestedOffset < 0)
        {
            requestedOffset = 0;
        }

        var declaredHeaderSha = ctx.Request.Headers["X-Content-SHA256"].ToString().Trim().ToLowerInvariant();
        var partPath = _spool.GetOriginalPartPath(jobId, itemKey);
        var currentLength = File.Exists(partPath) ? new FileInfo(partPath).Length : 0L;
        if (requestedOffset != currentLength)
        {
            await Results.Json(new UploadConflictResponseDto { Offset = currentLength }, BridgeJson.Options, statusCode: 409)
                .ExecuteAsync(ctx).ConfigureAwait(false);
            return;
        }

        // First chunk must declare the original hash. Dedupe only matches this device's files.
        if (currentLength == 0)
        {
            if (!SpoolManager.IsValidItemKey(declaredHeaderSha))
            {
                await WriteErrorAsync(
                    ctx,
                    400,
                    "hash_mismatch",
                    "X-Content-SHA256 is required on the first chunk.").ConfigureAwait(false);
                return;
            }

            var deduped = await _backup.TryDeduplicateByHeaderAsync(
                item,
                device,
                gate.BackupRoot,
                declaredHeaderSha,
                ctx.RequestAborted).ConfigureAwait(false);
            if (deduped is not null)
            {
                await Results.Json(
                    new UploadProgressResponseDto
                    {
                        Offset = deduped.Offset,
                        Complete = true,
                        State = deduped.State,
                        Deduplicated = deduped.Deduplicated,
                        RelPath = deduped.RelPath
                    },
                    BridgeJson.Options,
                    statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
                return;
            }
        }

        Directory.CreateDirectory(Path.GetDirectoryName(partPath)!);

        var remainingBytes = item.OrigBytes - currentLength;
        if (!_spool.HasEnoughDiskSpace(remainingBytes) || !_backup.HasEnoughDiskSpace(gate.BackupRoot, remainingBytes, gate.MinFreeGb))
        {
            await WriteErrorAsync(ctx, 507, "disk_full", "Insufficient free disk space on PC for backup.").ConfigureAwait(false);
            return;
        }

        var maxBodyFeature = ctx.Features.Get<Microsoft.AspNetCore.Http.Features.IHttpMaxRequestBodySizeFeature>();
        if (maxBodyFeature is { IsReadOnly: false })
        {
            maxBodyFeature.MaxRequestBodySize = MaxOriginalBytes;
        }

        long newLength;
        await using (var fs = new FileStream(partPath, FileMode.OpenOrCreate, FileAccess.Write, FileShare.None, 65536, useAsync: true))
        {
            fs.Seek(currentLength, SeekOrigin.Begin);
            var buffer = new byte[64 * 1024];
            var totalWritten = 0L;
            while (true)
            {
                var read = await ctx.Request.Body.ReadAsync(buffer, ctx.RequestAborted).ConfigureAwait(false);
                if (read <= 0)
                {
                    break;
                }

                totalWritten += read;
                if (currentLength + totalWritten > MaxOriginalBytes || currentLength + totalWritten > item.OrigBytes)
                {
                    await fs.DisposeAsync().ConfigureAwait(false);
                    TryDelete(partPath);
                    await WriteErrorAsync(ctx, 413, "too_large", "Uploaded bytes exceed declared original size or limit.").ConfigureAwait(false);
                    return;
                }

                await fs.WriteAsync(buffer.AsMemory(0, read), ctx.RequestAborted).ConfigureAwait(false);
            }

            await fs.FlushAsync(ctx.RequestAborted).ConfigureAwait(false);
            fs.Flush(flushToDisk: true);
            newLength = fs.Length;
        }

        if (newLength < item.OrigBytes)
        {
            await _store.MarkBackupUploadingAsync(jobId, itemKey, ctx.RequestAborted).ConfigureAwait(false);
            await Results.Json(
                new UploadProgressResponseDto
                {
                    Offset = newLength,
                    Complete = false,
                    State = "uploading"
                },
                BridgeJson.Options,
                statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
            return;
        }

        var outcome = await _backup.CommitUploadedOriginalAsync(
            item,
            device,
            gate.BackupRoot,
            gate.MinFreeGb,
            partPath,
            declaredHeaderSha,
            ctx.RequestAborted).ConfigureAwait(false);

        if (!outcome.Succeeded)
        {
            await WriteErrorAsync(ctx, outcome.HttpStatus, outcome.ErrorCode!, outcome.ErrorMessage!).ConfigureAwait(false);
            return;
        }

        await Results.Json(
            new UploadProgressResponseDto
            {
                Offset = outcome.Offset,
                Complete = true,
                State = outcome.State,
                Deduplicated = outcome.Deduplicated,
                RelPath = outcome.RelPath
            },
            BridgeJson.Options,
            statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandleGetResultsAsync(HttpContext ctx, string jobId)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var owner = await _store.GetJobOwnerAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        if (!string.Equals(owner, device.DeviceId, StringComparison.Ordinal))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var after = int.TryParse(ctx.Request.Query["after"].ToString(), out var a) && a >= 0 ? a : 0;
        var limit = int.TryParse(ctx.Request.Query["limit"].ToString(), out var l) && l > 0 ? l : 500;

        var page = await _engine.GetResultsAsync(jobId, after, limit, ctx.RequestAborted).ConfigureAwait(false);
        if (page is null)
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var dto = new JobResultsResponseDto
        {
            LastSeq = page.LastSeq,
            Done = page.Done,
            Results =
            [
                .. page.Results.Select(r => new JobResultItemDto
                {
                    Seq = r.Seq,
                    ItemKey = r.ItemKey,
                    Status = r.Status,
                    Sidecar = r.Sidecar,
                    TagCount = r.TagCount,
                    Rating = r.Rating,
                    ModelSig = r.ModelSig,
                    Error = r.Error,
                    Message = r.Message,
                    Retryable = r.Retryable
                })
            ]
        };

        await Results.Json(dto, BridgeJson.Options, statusCode: 200).ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private async Task HandleAckAsync(HttpContext ctx, string jobId)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var owner = await _store.GetJobOwnerAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        if (!string.Equals(owner, device.DeviceId, StringComparison.Ordinal))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var req = await ReadJsonBodyAsync<AckResultsRequestDto>(ctx).ConfigureAwait(false);
        if (req is null)
        {
            return;
        }

        await _engine.AckResultsAsync(jobId, req.UpToSeq, ctx.RequestAborted).ConfigureAwait(false);
        ctx.Response.StatusCode = 204;
    }

    private async Task HandleCancelJobAsync(HttpContext ctx, string jobId)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var owner = await _store.GetJobOwnerAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        if (!string.Equals(owner, device.DeviceId, StringComparison.Ordinal))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        await _engine.CancelJobAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        ctx.Response.StatusCode = 204;
    }

    private async Task HandleDeleteJobAsync(HttpContext ctx, string jobId)
    {
        var device = await RequireDeviceAsync(ctx).ConfigureAwait(false);
        if (device is null)
        {
            return;
        }

        if (!SpoolManager.IsValidJobId(jobId))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        var owner = await _store.GetJobOwnerAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        if (!string.Equals(owner, device.DeviceId, StringComparison.Ordinal))
        {
            await WriteErrorAsync(ctx, 404, "not_found", "Job not found.").ConfigureAwait(false);
            return;
        }

        await _engine.DeleteJobAsync(jobId, ctx.RequestAborted).ConfigureAwait(false);
        ctx.Response.StatusCode = 204;
    }

    private async Task<DeviceRecord?> RequireDeviceAsync(HttpContext ctx)
    {
        var header = ctx.Request.Headers["Authorization"].ToString();
        var (ok, device) = await AuthenticateWithRateLimitAsync(ctx, header).ConfigureAwait(false);
        return ok ? device : null;
    }

    private async Task<(bool Ok, DeviceRecord? Device)> AuthenticateWithRateLimitAsync(HttpContext ctx, string? authHeader)
    {
        var ipKey = GetRemoteIpString(ctx) ?? "unknown";
        var now = DateTimeOffset.UtcNow;

        if (_authLockouts.TryGetValue(ipKey, out var blockedUntil))
        {
            if (now < blockedUntil)
            {
                var retry = Math.Max(1, (int)Math.Ceiling((blockedUntil - now).TotalSeconds));
                await WriteErrorAsync(ctx, 429, "unauthorized", "Too many authentication failures. Back off.", retry)
                    .ConfigureAwait(false);
                return (false, null);
            }

            _authLockouts.TryRemove(ipKey, out _);
        }

        var result = await _store.AuthenticateDeviceAsync(authHeader, ipKey, ctx.RequestAborted).ConfigureAwait(false);
        if (result.Succeeded && result.Device is not null)
        {
            return (true, result.Device);
        }

        // Record failure toward 10/min per-IP rate limit.
        var queue = _authFailures.GetOrAdd(ipKey, _ => new Queue<DateTimeOffset>());
        var triggerBackoff = false;
        lock (queue)
        {
            while (queue.Count > 0 && now - queue.Peek() > TimeSpan.FromMinutes(1))
            {
                queue.Dequeue();
            }

            queue.Enqueue(now);
            if (queue.Count >= 10)
            {
                queue.Clear();
                _authLockouts[ipKey] = now.AddSeconds(60);
                triggerBackoff = true;
            }
        }

        if (triggerBackoff)
        {
            await WriteErrorAsync(ctx, 429, "unauthorized", "Too many authentication failures. Back off.", retryAfterSec: 60)
                .ConfigureAwait(false);
            return (false, null);
        }

        if (result.FailureKind == AuthFailureKind.DeviceRevoked)
        {
            await WriteErrorAsync(ctx, 401, "device_revoked", "This device has been revoked on the PC.").ConfigureAwait(false);
        }
        else
        {
            await WriteErrorAsync(ctx, 401, "unauthorized", "Missing or invalid bearer token.").ConfigureAwait(false);
        }

        return (false, null);
    }

    private static async Task<T?> ReadJsonBodyAsync<T>(HttpContext ctx) where T : class
    {
        if (ctx.Request.ContentLength is > MaxJsonBytes)
        {
            await WriteErrorAsync(ctx, 413, "too_large", $"JSON body exceeds {MaxJsonBytes} bytes.").ConfigureAwait(false);
            return null;
        }

        try
        {
            using var ms = new MemoryStream();
            var buf = new byte[16 * 1024];
            while (true)
            {
                var n = await ctx.Request.Body.ReadAsync(buf, ctx.RequestAborted).ConfigureAwait(false);
                if (n <= 0)
                {
                    break;
                }

                if (ms.Length + n > MaxJsonBytes)
                {
                    await WriteErrorAsync(ctx, 413, "too_large", $"JSON body exceeds {MaxJsonBytes} bytes.").ConfigureAwait(false);
                    return null;
                }

                ms.Write(buf, 0, n);
            }

            ms.Position = 0;
            var obj = await JsonSerializer.DeserializeAsync<T>(ms, BridgeJson.Options, ctx.RequestAborted).ConfigureAwait(false);
            if (obj is null)
            {
                await WriteErrorAsync(ctx, 400, "bad_request", "Empty JSON body.").ConfigureAwait(false);
                return null;
            }

            return obj;
        }
        catch (JsonException ex)
        {
            await WriteErrorAsync(ctx, 400, "bad_request", $"Invalid JSON: {ex.Message}").ConfigureAwait(false);
            return null;
        }
    }

    private static async Task WriteErrorAsync(HttpContext ctx, int status, string code, string message, int? retryAfterSec = null)
    {
        ctx.Response.StatusCode = status;
        if (retryAfterSec is > 0)
        {
            ctx.Response.Headers["Retry-After"] = retryAfterSec.Value.ToString();
        }

        var payload = new BridgeErrorResponseDto
        {
            Error = new BridgeErrorDetailDto
            {
                Code = code,
                Message = message,
                RetryAfterSec = retryAfterSec
            }
        };
        await Results.Json(payload, BridgeJson.Options, statusCode: status).ExecuteAsync(ctx).ConfigureAwait(false);
    }

    private static string? GetRemoteIpString(HttpContext ctx)
    {
        var ip = ctx.Connection.RemoteIpAddress;
        if (ip is null)
        {
            return null;
        }

        if (ip.IsIPv4MappedToIPv6)
        {
            ip = ip.MapToIPv4();
        }

        return ip.ToString();
    }

    private static void TryDelete(string path)
    {
        try
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
        catch
        {
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        await StopAsync().ConfigureAwait(false);
    }
}

public static class BridgeJson
{
    public static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true
    };
}
