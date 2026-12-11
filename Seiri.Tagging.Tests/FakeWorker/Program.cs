using System.Text;
using Seiri.Core.Models;
using Seiri.Core.Tagging;

namespace Seiri.Tagging.FakeWorker;

internal static class Program
{
    private static async Task<int> Main(string[] args)
    {
        Console.InputEncoding = new UTF8Encoding(false);
        Console.OutputEncoding = new UTF8Encoding(false);
        using var stdout = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false))
        {
            AutoFlush = true,
            NewLine = "\n"
        };
        using var stdin = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false));

        string appHome = Path.GetTempPath();
        var sawHello = false;

        while (await stdin.ReadLineAsync().ConfigureAwait(false) is { } line)
        {
            if (!TaggerProtocol.TryRead(line, out var op, out var json))
            {
                continue;
            }

            if (!sawHello)
            {
                if (!op.Equals(TaggerProtocol.Hello, StringComparison.OrdinalIgnoreCase))
                {
                    await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerFatal { Message = "Expected hello." }));
                    return 1;
                }

                var hello = TaggerProtocol.Deserialize<TaggerHello>(json);
                appHome = string.IsNullOrWhiteSpace(hello.AppHome) ? appHome : hello.AppHome;
                Directory.CreateDirectory(appHome);

                if (hello.Provider.Equals("FatalOnHello", StringComparison.OrdinalIgnoreCase))
                {
                    File.AppendAllText(Path.Combine(appHome, "fatal-hello-starts.log"), "1\n");
                    await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerFatal { Message = "Simulated hello failure" }));
                    return 2;
                }

                if (hello.Provider.Equals("SlowHello", StringComparison.OrdinalIgnoreCase))
                {
                    await Task.Delay(700).ConfigureAwait(false);
                }

                var ready = new TaggerReady
                {
                    Pid = Environment.ProcessId,
                    Models =
                    [
                        .. hello.Models.Select(m => new TaggerReadyModel
                        {
                            Id = m.Id,
                            Provider = hello.Provider
                        })
                    ]
                };
                await stdout.WriteLineAsync(TaggerProtocol.Write(ready));
                sawHello = true;
                continue;
            }

            if (op.Equals(TaggerProtocol.Bye, StringComparison.OrdinalIgnoreCase)
                || op.Equals(TaggerProtocol.Cancel, StringComparison.OrdinalIgnoreCase))
            {
                break;
            }

            if (op.Equals(TaggerProtocol.Tag, StringComparison.OrdinalIgnoreCase))
            {
                var tag = TaggerProtocol.Deserialize<TaggerTag>(json);
                var action = Path.GetFileName(tag.Path.Replace('\\', '/'));
                if (File.Exists(tag.Path) && new FileInfo(tag.Path).Length <= 256)
                {
                    var content = (await File.ReadAllTextAsync(tag.Path)).Trim();
                    if (!string.IsNullOrEmpty(content))
                    {
                        action = content;
                    }
                }

                if (action.StartsWith("hang", StringComparison.OrdinalIgnoreCase))
                {
                    await Task.Delay(Timeout.InfiniteTimeSpan).ConfigureAwait(false);
                    continue;
                }

                if (action.StartsWith("crash-always", StringComparison.OrdinalIgnoreCase))
                {
                    return 42;
                }

                if (action.StartsWith("crash-once", StringComparison.OrdinalIgnoreCase))
                {
                    var marker = Path.Combine(appHome, $"crashed-{tag.Id}.flag");
                    if (!File.Exists(marker))
                    {
                        await File.WriteAllTextAsync(marker, "1");
                        return 42;
                    }
                }

                if (action.StartsWith("retryable-once", StringComparison.OrdinalIgnoreCase))
                {
                    var marker = Path.Combine(appHome, $"retried-{tag.Id}.flag");
                    if (!File.Exists(marker))
                    {
                        await File.WriteAllTextAsync(marker, "1");
                        await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerFail
                        {
                            Id = tag.Id,
                            Message = "Transient GPU error",
                            Retryable = true
                        }));
                        continue;
                    }
                }

                if (action.StartsWith("retryable-always", StringComparison.OrdinalIgnoreCase))
                {
                    await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerFail
                    {
                        Id = tag.Id,
                        Message = "Persistent GPU error",
                        Retryable = true
                    }));
                    continue;
                }

                if (action.StartsWith("fail-perm", StringComparison.OrdinalIgnoreCase))
                {
                    await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerFail
                    {
                        Id = tag.Id,
                        Message = "Decode failed",
                        Retryable = false
                    }));
                    continue;
                }

                if (action.StartsWith("fatal-on-tag", StringComparison.OrdinalIgnoreCase))
                {
                    await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerFatal
                    {
                        Message = "Fatal worker failure"
                    }));
                    return 3;
                }

                await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerDecoded
                {
                    Id = tag.Id,
                    Width = 448,
                    Height = 336
                }));
                await stdout.WriteLineAsync(TaggerProtocol.Write(new TaggerOk
                {
                    Id = tag.Id,
                    FileName = action,
                    Rating = new RatingScore { Name = "general", Score = 0.95f, ModelId = "fake" },
                    Tags =
                    [
                        new ScoredTag { Name = "1girl", Category = "general", Score = 0.90f, ModelId = "fake" }
                    ]
                }));
            }
        }

        return 0;
    }
}
