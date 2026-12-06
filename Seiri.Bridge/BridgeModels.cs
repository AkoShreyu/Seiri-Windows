using Seiri.Core.Models;

namespace Seiri.Bridge;

public static class JobStates
{
    public const string Created = "created";
    public const string AwaitingApproval = "awaitingApproval";
    public const string Uploading = "uploading";
    public const string Queued = "queued";
    public const string Running = "running";
    public const string Completed = "completed";
    public const string CompletedWithErrors = "completedWithErrors";
    public const string Cancelled = "cancelled";
    public const string Failed = "failed";
    public const string Expired = "expired";

    public static bool IsTerminal(string state) =>
        state is Completed or CompletedWithErrors or Cancelled or Failed or Expired;
}

public static class ItemStates
{
    public const string Declared = "declared";
    public const string Uploading = "uploading";
    public const string Queued = "queued";
    public const string Tagging = "tagging";
    public const string Tagged = "tagged";
    public const string Failed = "failed";
    public const string Skipped = "skipped";
    public const string Rejected = "rejected";
}

public sealed record JobSourceSpec(string? AlbumPath, string? AlbumName);

public sealed record JobOptionsSpec(string Profile = "android", bool Backup = false, string Policy = "merge");

public sealed record JobItemInput(
    string ItemKey,
    string Ext,
    string OrigName,
    long OrigBytes,
    long ProxyBytes,
    int Width,
    int Height,
    string? LocalSourcePath = null);

public sealed record CreateJobItemResult(string ItemKey, string State, string? Error = null);

public sealed record CreateJobOutcome(
    string JobId,
    string State,
    int UploadChunkBytes,
    bool IsExisting,
    IReadOnlyList<CreateJobItemResult> Items);

public sealed record JobCounts(int Total, int Uploaded, int Tagged, int Failed, int Skipped);

public sealed record JobQueueInfo(int Position, string? WaitingFor);

public sealed record JobStatusInfo(
    string JobId,
    string DeviceId,
    string State,
    JobCounts Counts,
    JobQueueInfo Queue,
    int LastSeq,
    string? ModelSig,
    string? Message);

public sealed class CachedTagResult
{
    public string? Rating { get; set; }
    public List<ScoredTag> Tags { get; set; } = [];
    public string ModelSig { get; set; } = string.Empty;
}

public sealed class BridgeItemResult
{
    public int Seq { get; set; }
    public string ItemKey { get; set; } = string.Empty;
    public string Status { get; set; } = string.Empty;
    public string? Sidecar { get; set; }
    public int? TagCount { get; set; }
    public string? Rating { get; set; }
    public string? ModelSig { get; set; }
    public string? Error { get; set; }
    public string? Message { get; set; }
    public bool? Retryable { get; set; }
}

public sealed record JobResultsPage(int LastSeq, bool Done, IReadOnlyList<BridgeItemResult> Results);

public sealed record QueuedWorkItem(
    string JobId,
    string DeviceId,
    string ItemKey,
    string Profile,
    string SpoolPath);

public sealed record DeviceRecord(
    string DeviceId,
    string Name,
    string Platform,
    DateTimeOffset CreatedAt,
    DateTimeOffset? LastSeenAt,
    string? LastIp,
    DateTimeOffset? RevokedAt,
    bool AllowBackup,
    bool RequireApproval);

public enum AuthFailureKind
{
    None,
    MissingOrMalformed,
    InvalidCredentials,
    DeviceRevoked
}

public sealed record AuthResult(
    bool Succeeded,
    AuthFailureKind FailureKind,
    DeviceRecord? Device);

public sealed record JobSummaryRow(
    string JobId,
    string DeviceId,
    string DeviceName,
    string AlbumName,
    string State,
    int Total,
    int Tagged,
    int Failed,
    int Skipped,
    DateTimeOffset CreatedAt,
    DateTimeOffset UpdatedAt,
    string? Message);

public sealed record UploadItemInfo(
    string JobId,
    string DeviceId,
    string State,
    string Ext,
    long ProxyBytes,
    string? SpoolPath);

public sealed class ModelMissingException(string message) : Exception(message);
