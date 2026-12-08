namespace Seiri.Core;

/// <summary>
/// Moves an image together with its sidecar and thumbnail, and puts them back if a later step fails.
/// A move with <see cref="Move.Copy"/> copies the file and deletes that copy on rollback.
/// </summary>
public static class MediaRename
{
    public readonly record struct Move(string Source, string Destination, bool Copy = false);

    public static bool DestinationOccupied(string? source, string? destination)
    {
        if (string.IsNullOrEmpty(destination) || !File.Exists(destination))
        {
            return false;
        }

        if (string.IsNullOrEmpty(source))
        {
            return true;
        }

        // Ordinal on purpose: a case-only rename finds its own file here and stays blocked, as before.
        return !string.Equals(
            Path.GetFullPath(source),
            Path.GetFullPath(destination),
            StringComparison.Ordinal);
    }

    public static async Task ApplyAsync(IReadOnlyList<Move> moves, Func<Task> afterMoved)
    {
        ArgumentNullException.ThrowIfNull(moves);
        ArgumentNullException.ThrowIfNull(afterMoved);

        var done = new List<Move>();
        try
        {
            foreach (var move in moves)
            {
                if (TryMove(move) is { } completed)
                {
                    done.Add(completed);
                }
            }

            await afterMoved().ConfigureAwait(false);
        }
        catch
        {
            Rollback(done);
            throw;
        }
    }

    private static void Rollback(IReadOnlyList<Move> completed)
    {
        for (var i = completed.Count - 1; i >= 0; i--)
        {
            var move = completed[i];
            try
            {
                if (move.Copy)
                {
                    if (File.Exists(move.Destination)
                        && !string.Equals(
                            Path.GetFullPath(move.Destination),
                            Path.GetFullPath(move.Source),
                            StringComparison.OrdinalIgnoreCase))
                    {
                        File.Delete(move.Destination);
                    }

                    continue;
                }

                if (!File.Exists(move.Destination) || File.Exists(move.Source))
                {
                    continue;
                }

                var dir = Path.GetDirectoryName(move.Source);
                if (!string.IsNullOrEmpty(dir))
                {
                    Directory.CreateDirectory(dir);
                }

                File.Move(move.Destination, move.Source, overwrite: false);
            }
            catch (Exception ex)
            {
                AppLog.Error($"Rename rollback {move.Destination}", ex);
            }
        }
    }

    private static Move? TryMove(Move move)
    {
        if (string.IsNullOrEmpty(move.Source) || string.IsNullOrEmpty(move.Destination) || !File.Exists(move.Source))
        {
            return null;
        }

        var source = Path.GetFullPath(move.Source);
        var destination = Path.GetFullPath(move.Destination);
        if (string.Equals(source, destination, StringComparison.OrdinalIgnoreCase))
        {
            return null;
        }

        var dir = Path.GetDirectoryName(destination);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        if (move.Copy)
        {
            File.Copy(source, destination, overwrite: false);
        }
        else
        {
            File.Move(source, destination, overwrite: false);
        }

        return new Move(source, destination, move.Copy);
    }
}
