using System.Globalization;

namespace Seiri.Core;

/// <summary>
/// Semantic version parser and comparer supporting optional v-prefix, +build metadata, and SemVer 2.0 pre-release ordering.
/// </summary>
public readonly struct SemVer : IComparable<SemVer>, IEquatable<SemVer>
{
    public SemVer(int major, int minor, int patch, string? preRelease = null)
    {
        Major = major;
        Minor = minor;
        Patch = patch;
        PreRelease = string.IsNullOrWhiteSpace(preRelease) ? null : preRelease;
    }

    public int Major { get; }
    public int Minor { get; }
    public int Patch { get; }
    public string? PreRelease { get; }

    public bool IsPreRelease => PreRelease is not null;

    public static bool TryParse(string? raw, out SemVer version)
    {
        version = default;
        if (string.IsNullOrWhiteSpace(raw))
        {
            return false;
        }

        var span = raw.Trim().AsSpan();
        if (span.Length > 0 && (span[0] == 'v' || span[0] == 'V'))
        {
            span = span[1..];
        }

        var plusIdx = span.IndexOf('+');
        if (plusIdx >= 0)
        {
            span = span[..plusIdx];
        }

        string? pre = null;
        var dashIdx = span.IndexOf('-');
        if (dashIdx >= 0)
        {
            var preSpan = span[(dashIdx + 1)..];
            if (preSpan.IsEmpty)
            {
                return false;
            }

            foreach (var part in preSpan.ToString().Split('.'))
            {
                if (string.IsNullOrEmpty(part))
                {
                    return false;
                }
            }

            pre = preSpan.ToString();
            span = span[..dashIdx];
        }

        var coreParts = span.ToString().Split('.');
        if (coreParts.Length != 3
            || !int.TryParse(coreParts[0], NumberStyles.None, CultureInfo.InvariantCulture, out var major)
            || !int.TryParse(coreParts[1], NumberStyles.None, CultureInfo.InvariantCulture, out var minor)
            || !int.TryParse(coreParts[2], NumberStyles.None, CultureInfo.InvariantCulture, out var patch))
        {
            return false;
        }

        version = new SemVer(major, minor, patch, pre);
        return true;
    }

    public int CompareTo(SemVer other)
    {
        var cmp = Major.CompareTo(other.Major);
        if (cmp != 0) return cmp;
        cmp = Minor.CompareTo(other.Minor);
        if (cmp != 0) return cmp;
        cmp = Patch.CompareTo(other.Patch);
        if (cmp != 0) return cmp;

        if (PreRelease is null && other.PreRelease is null) return 0;
        if (PreRelease is null) return 1;
        if (other.PreRelease is null) return -1;

        var left = PreRelease.Split('.');
        var right = other.PreRelease.Split('.');
        var len = Math.Min(left.Length, right.Length);
        for (var i = 0; i < len; i++)
        {
            var l = left[i];
            var r = right[i];
            var lNum = int.TryParse(l, NumberStyles.None, CultureInfo.InvariantCulture, out var li);
            var rNum = int.TryParse(r, NumberStyles.None, CultureInfo.InvariantCulture, out var ri);

            if (lNum && rNum)
            {
                cmp = li.CompareTo(ri);
            }
            else if (lNum != rNum)
            {
                // Numeric identifiers always have lower precedence than non-numeric identifiers.
                cmp = lNum ? -1 : 1;
            }
            else
            {
                cmp = string.CompareOrdinal(l, r);
            }

            if (cmp != 0) return cmp;
        }

        return left.Length.CompareTo(right.Length);
    }

    public bool Equals(SemVer other) =>
        Major == other.Major
        && Minor == other.Minor
        && Patch == other.Patch
        && string.Equals(PreRelease, other.PreRelease, StringComparison.Ordinal);

    public override bool Equals(object? obj) => obj is SemVer other && Equals(other);
    public override int GetHashCode() => HashCode.Combine(Major, Minor, Patch, PreRelease);

    public static bool operator <(SemVer left, SemVer right) => left.CompareTo(right) < 0;
    public static bool operator >(SemVer left, SemVer right) => left.CompareTo(right) > 0;
    public static bool operator <=(SemVer left, SemVer right) => left.CompareTo(right) <= 0;
    public static bool operator >=(SemVer left, SemVer right) => left.CompareTo(right) >= 0;
    public static bool operator ==(SemVer left, SemVer right) => left.Equals(right);
    public static bool operator !=(SemVer left, SemVer right) => !left.Equals(right);

    public override string ToString() =>
        PreRelease is null ? $"{Major}.{Minor}.{Patch}" : $"{Major}.{Minor}.{Patch}-{PreRelease}";
}
