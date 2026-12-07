using System.Text.Json.Serialization;

namespace Seiri.Bridge;

/// <summary>
/// Wire DTOs implementing seiri-bridge-contract/1.0 (§5).
/// </summary>
public sealed class BridgeProtocolRangeDto
{
    [JsonPropertyName("min")]
    public int Min { get; set; } = 1;

    [JsonPropertyName("max")]
    public int Max { get; set; } = 1;
}

public sealed class BridgeInfoModelDto
{
    [JsonPropertyName("id")]
    public string Id { get; set; } = string.Empty;

    [JsonPropertyName("sha256")]
    public string Sha256 { get; set; } = string.Empty;

    [JsonPropertyName("preprocess")]
    public string Preprocess { get; set; } = string.Empty;

    [JsonPropertyName("general")]
    public float General { get; set; }

    [JsonPropertyName("character")]
    public float Character { get; set; }
}

public sealed class BridgeInfoTaggerDto
{
    [JsonPropertyName("ready")]
    public bool Ready { get; set; }

    [JsonPropertyName("provider")]
    public string Provider { get; set; } = string.Empty;

    [JsonPropertyName("models")]
    public List<BridgeInfoModelDto> Models { get; set; } = [];

    [JsonPropertyName("modelSig")]
    public string ModelSig { get; set; } = string.Empty;

    [JsonPropertyName("maxTags")]
    public int MaxTags { get; set; }
}

public sealed class BridgeInfoLimitsDto
{
    [JsonPropertyName("maxItemsPerJob")]
    public int MaxItemsPerJob { get; set; } = 2000;

    [JsonPropertyName("maxProxyBytes")]
    public long MaxProxyBytes { get; set; } = 5 * 1024 * 1024;

    [JsonPropertyName("maxOriginalBytes")]
    public long MaxOriginalBytes { get; set; } = 500L * 1024 * 1024;

    [JsonPropertyName("tagInputEdge")]
    public int TagInputEdge { get; set; } = 448;

    [JsonPropertyName("uploadChunkBytes")]
    public int UploadChunkBytes { get; set; } = 1048576;
}

public sealed class BridgeInfoLeaseDto
{
    [JsonPropertyName("busyWith")]
    public string? BusyWith { get; set; }
}

public sealed class BridgeInfoQueueDto
{
    [JsonPropertyName("pendingJobs")]
    public int PendingJobs { get; set; }
}

public sealed class BridgeInfoBackupDto
{
    [JsonPropertyName("allowed")]
    public bool Allowed { get; set; }
}

public sealed class BridgeInfoResponseDto
{
    [JsonPropertyName("bridgeId")]
    public string BridgeId { get; set; } = string.Empty;

    [JsonPropertyName("name")]
    public string Name { get; set; } = string.Empty;

    [JsonPropertyName("protocol")]
    public BridgeProtocolRangeDto Protocol { get; set; } = new();

    [JsonPropertyName("pairingOpen")]
    public bool PairingOpen { get; set; }

    [JsonPropertyName("bridgeVersion")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? BridgeVersion { get; set; }

    [JsonPropertyName("tagger")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public BridgeInfoTaggerDto? Tagger { get; set; }

    [JsonPropertyName("limits")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public BridgeInfoLimitsDto? Limits { get; set; }

    [JsonPropertyName("lease")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public BridgeInfoLeaseDto? Lease { get; set; }

    [JsonPropertyName("queue")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public BridgeInfoQueueDto? Queue { get; set; }

    [JsonPropertyName("backup")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public BridgeInfoBackupDto? Backup { get; set; }
}

public sealed class PairRequestDto
{
    [JsonPropertyName("deviceName")]
    public string DeviceName { get; set; } = string.Empty;

    [JsonPropertyName("platform")]
    public string Platform { get; set; } = string.Empty;

    [JsonPropertyName("appVersion")]
    public string AppVersion { get; set; } = string.Empty;

    [JsonPropertyName("clientNonce")]
    public string ClientNonce { get; set; } = string.Empty;

    [JsonPropertyName("proof")]
    public string Proof { get; set; } = string.Empty;
}

public sealed class PairResponseDto
{
    [JsonPropertyName("deviceId")]
    public string DeviceId { get; set; } = string.Empty;

    [JsonPropertyName("token")]
    public string Token { get; set; } = string.Empty;

    [JsonPropertyName("bridgeId")]
    public string BridgeId { get; set; } = string.Empty;

    [JsonPropertyName("bridgeName")]
    public string BridgeName { get; set; } = string.Empty;

    [JsonPropertyName("protocol")]
    public BridgeProtocolRangeDto Protocol { get; set; } = new();

    [JsonPropertyName("serverProof")]
    public string ServerProof { get; set; } = string.Empty;
}

public sealed class CreateJobSourceDto
{
    [JsonPropertyName("albumPath")]
    public string? AlbumPath { get; set; }

    [JsonPropertyName("albumName")]
    public string? AlbumName { get; set; }
}

public sealed class CreateJobOptionsDto
{
    [JsonPropertyName("profile")]
    public string Profile { get; set; } = "android";

    [JsonPropertyName("backup")]
    public bool Backup { get; set; }

    [JsonPropertyName("policy")]
    public string Policy { get; set; } = "merge";
}

public sealed class CreateJobItemDto
{
    [JsonPropertyName("itemKey")]
    public string ItemKey { get; set; } = string.Empty;

    [JsonPropertyName("ext")]
    public string Ext { get; set; } = string.Empty;

    [JsonPropertyName("origName")]
    public string OrigName { get; set; } = string.Empty;

    [JsonPropertyName("origBytes")]
    public long OrigBytes { get; set; }

    [JsonPropertyName("proxyBytes")]
    public long ProxyBytes { get; set; }

    [JsonPropertyName("width")]
    public int Width { get; set; }

    [JsonPropertyName("height")]
    public int Height { get; set; }
}

public sealed class CreateJobRequestDto
{
    [JsonPropertyName("clientJobId")]
    public string ClientJobId { get; set; } = string.Empty;

    [JsonPropertyName("source")]
    public CreateJobSourceDto? Source { get; set; }

    [JsonPropertyName("options")]
    public CreateJobOptionsDto? Options { get; set; }

    [JsonPropertyName("items")]
    public List<CreateJobItemDto> Items { get; set; } = [];
}

public sealed class CreateJobResponseItemDto
{
    [JsonPropertyName("itemKey")]
    public string ItemKey { get; set; } = string.Empty;

    [JsonPropertyName("state")]
    public string State { get; set; } = string.Empty;

    [JsonPropertyName("error")]
    public string? Error { get; set; }
}

public sealed class CreateJobResponseDto
{
    [JsonPropertyName("jobId")]
    public string JobId { get; set; } = string.Empty;

    [JsonPropertyName("state")]
    public string State { get; set; } = string.Empty;

    [JsonPropertyName("uploadChunkBytes")]
    public int UploadChunkBytes { get; set; }

    [JsonPropertyName("items")]
    public List<CreateJobResponseItemDto> Items { get; set; } = [];
}

public sealed class JobStatusCountsDto
{
    [JsonPropertyName("total")]
    public int Total { get; set; }

    [JsonPropertyName("uploaded")]
    public int Uploaded { get; set; }

    [JsonPropertyName("tagged")]
    public int Tagged { get; set; }

    [JsonPropertyName("failed")]
    public int Failed { get; set; }

    [JsonPropertyName("skipped")]
    public int Skipped { get; set; }
}

public sealed class JobStatusQueueDto
{
    [JsonPropertyName("position")]
    public int Position { get; set; }

    [JsonPropertyName("waitingFor")]
    public string? WaitingFor { get; set; }
}

public sealed class JobStatusResponseDto
{
    [JsonPropertyName("jobId")]
    public string JobId { get; set; } = string.Empty;

    [JsonPropertyName("state")]
    public string State { get; set; } = string.Empty;

    [JsonPropertyName("counts")]
    public JobStatusCountsDto Counts { get; set; } = new();

    [JsonPropertyName("queue")]
    public JobStatusQueueDto Queue { get; set; } = new();

    [JsonPropertyName("lastSeq")]
    public int LastSeq { get; set; }

    [JsonPropertyName("modelSig")]
    public string? ModelSig { get; set; }

    [JsonPropertyName("message")]
    public string? Message { get; set; }
}

public sealed class UploadProgressResponseDto
{
    [JsonPropertyName("offset")]
    public long Offset { get; set; }

    [JsonPropertyName("complete")]
    public bool Complete { get; set; }

    [JsonPropertyName("state")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? State { get; set; }

    [JsonPropertyName("deduplicated")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public bool? Deduplicated { get; set; }

    [JsonPropertyName("relPath")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? RelPath { get; set; }
}

public sealed class UploadConflictResponseDto
{
    [JsonPropertyName("offset")]
    public long Offset { get; set; }
}

public sealed class JobResultItemDto
{
    [JsonPropertyName("seq")]
    public int Seq { get; set; }

    [JsonPropertyName("itemKey")]
    public string ItemKey { get; set; } = string.Empty;

    [JsonPropertyName("status")]
    public string Status { get; set; } = string.Empty;

    [JsonPropertyName("sidecar")]
    public string? Sidecar { get; set; }

    [JsonPropertyName("tagCount")]
    public int? TagCount { get; set; }

    [JsonPropertyName("rating")]
    public string? Rating { get; set; }

    [JsonPropertyName("modelSig")]
    public string? ModelSig { get; set; }

    [JsonPropertyName("error")]
    public string? Error { get; set; }

    [JsonPropertyName("message")]
    public string? Message { get; set; }

    [JsonPropertyName("retryable")]
    public bool? Retryable { get; set; }
}

public sealed class JobResultsResponseDto
{
    [JsonPropertyName("lastSeq")]
    public int LastSeq { get; set; }

    [JsonPropertyName("done")]
    public bool Done { get; set; }

    [JsonPropertyName("results")]
    public List<JobResultItemDto> Results { get; set; } = [];
}

public sealed class AckResultsRequestDto
{
    [JsonPropertyName("upToSeq")]
    public int UpToSeq { get; set; }
}

public sealed class BridgeErrorDetailDto
{
    [JsonPropertyName("code")]
    public string Code { get; set; } = string.Empty;

    [JsonPropertyName("message")]
    public string Message { get; set; } = string.Empty;

    [JsonPropertyName("retryAfterSec")]
    public int? RetryAfterSec { get; set; }
}

public sealed class BridgeErrorResponseDto
{
    [JsonPropertyName("error")]
    public BridgeErrorDetailDto Error { get; set; } = new();
}
