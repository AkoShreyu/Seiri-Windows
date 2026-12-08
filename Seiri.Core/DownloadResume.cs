namespace Seiri.Core;

public enum DownloadResumeAction
{
    Append,
    Truncate,
    Complete,
    Restart
}

public readonly record struct DownloadResumeDecision(DownloadResumeAction Action, long ReceivedBase, long? Total);

/// <summary>
/// How to apply an HTTP response to a partial model download.
/// A 200 is the whole object (truncate). A 206 is appended only when Content-Range starts
/// at the bytes already on disk. A 416 whose total length matches the partial is finished.
/// </summary>
public static class DownloadResume
{
    public const int Ok = 200;
    public const int PartialContent = 206;
    public const int RangeNotSatisfiable = 416;

    public static DownloadResumeDecision Decide(
        int statusCode,
        long existingBytes,
        long? contentRangeFrom,
        long? contentRangeLength,
        long? contentLength)
    {
        if (statusCode == RangeNotSatisfiable)
        {
            if (existingBytes > 0 && contentRangeLength == existingBytes)
            {
                return new DownloadResumeDecision(DownloadResumeAction.Complete, existingBytes, contentRangeLength);
            }

            return new DownloadResumeDecision(DownloadResumeAction.Restart, 0, null);
        }

        if (statusCode == Ok)
        {
            return new DownloadResumeDecision(DownloadResumeAction.Truncate, 0, contentLength);
        }

        if (statusCode == PartialContent && contentRangeFrom == existingBytes)
        {
            long? total = contentRangeLength;
            if (total is null && contentLength is long remaining)
            {
                total = existingBytes + remaining;
            }

            return new DownloadResumeDecision(DownloadResumeAction.Append, existingBytes, total);
        }

        return new DownloadResumeDecision(DownloadResumeAction.Restart, 0, null);
    }
}
