using System.Drawing;
using System.Drawing.Imaging;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text.Json;
using Seiri.Core.Models;

namespace Seiri.Bridge.Tests;

public class BridgeEndpointsTests : IDisposable
{
    private readonly string _tempDir = Path.Combine(Path.GetTempPath(), $"seiri-http-{Guid.NewGuid():N}");

    public BridgeEndpointsTests()
    {
        Directory.CreateDirectory(_tempDir);
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_tempDir, recursive: true);
        }
        catch
        {
        }
    }

    private static string FakeWorkerPath()
    {
        var path = Path.Combine(AppContext.BaseDirectory, "Seiri.Tagging.FakeWorker.exe");
        Assert.True(File.Exists(path), $"Fake worker missing at {path}");
        return path;
    }

    private static byte[] MakeValidPng(int width = 64, int height = 64, Color? color = null)
    {
        using var bmp = new Bitmap(width, height, PixelFormat.Format24bppRgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.Clear(color ?? Color.CornflowerBlue);
        }

        using var ms = new MemoryStream();
        bmp.Save(ms, ImageFormat.Png);
        return ms.ToArray();
    }

    private sealed class TestServerFixture : IAsyncDisposable
    {
        public HomeResolver Home { get; }
        public BridgeSettingsStore SettingsStore { get; }
        public CertStore Cert { get; }
        public JobStore Store { get; }
        public SpoolManager Spool { get; }
        public BridgeTaggerHost TaggerHost { get; }
        public JobEngine Engine { get; }
        public PairingService Pairing { get; }
        public BridgeHost Host { get; }

        private TestServerFixture(string root, string workerExe)
        {
            Home = new HomeResolver(root);
            Home.EnsureCreated();

            var modelDir = Path.Combine(Home.ModelsDirectory, "wd-eva02-large-tagger-v3");
            Directory.CreateDirectory(modelDir);
            File.WriteAllBytes(Path.Combine(modelDir, "model.onnx"), [1, 2, 3]);
            File.WriteAllText(Path.Combine(modelDir, "selected_tags.csv"), "tag_id,name,category,count\n1,1girl,0,1\n");

            var appSettings = new AppSettings
            {
                ExecutionProvider = "CPU",
                EnabledModelIds = ["wd-eva02-large-tagger-v3"],
                MaxTags = 32
            };
            File.WriteAllText(
                Home.SettingsPath,
                JsonSerializer.Serialize(appSettings, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase }));

            SettingsStore = new BridgeSettingsStore(Home);
            var settings = SettingsStore.Load();
            settings.Enabled = true;
            settings.PauseOnFullscreen = false;
            SettingsStore.Save(settings);

            var reader = new BridgeAppSettingsReader(Home);
            Cert = CertStore.LoadOrCreate(Home);
            Store = new JobStore(Home.BridgeDbPath);
            Spool = new SpoolManager(Home.ResolveSpoolDirectory(settings));
            TaggerHost = new BridgeTaggerHost(Home, SettingsStore, reader, workerExe);
            Engine = new JobEngine(Home, SettingsStore, Store, Spool, TaggerHost);
            Pairing = new PairingService(Cert, Store, SettingsStore);
            Host = new BridgeHost(Home, SettingsStore, Cert, Store, Spool, Engine, Pairing);
        }

        public static async Task<TestServerFixture> StartAsync(string root, string workerExe)
        {
            var f = new TestServerFixture(root, workerExe);
            await f.Engine.StartAsync();
            await f.Host.StartAsync(portOverride: 0);
            return f;
        }

        public HttpClient CreatePinnedClient()
        {
            var expectedSpki = Cert.SpkiSha256;
            var handler = new SocketsHttpHandler
            {
                SslOptions = new System.Net.Security.SslClientAuthenticationOptions
                {
                    RemoteCertificateValidationCallback = (_, certObj, _, _) =>
                    {
                        if (certObj is not X509Certificate2 leaf)
                        {
                            return false;
                        }

                        var actual = SHA256.HashData(leaf.PublicKey.ExportSubjectPublicKeyInfo());
                        return CryptographicOperations.FixedTimeEquals(actual, expectedSpki);
                    }
                }
            };

            var client = new HttpClient(handler)
            {
                BaseAddress = new Uri($"https://127.0.0.1:{Host.ActualPort}")
            };
            client.DefaultRequestHeaders.Add("X-Seiri-Protocol", "1");
            return client;
        }

        public async ValueTask DisposeAsync()
        {
            await Host.DisposeAsync();
            await Engine.DisposeAsync();
            Cert.Dispose();
        }
    }

    private static async Task<PairResponseDto> PairPhoneAsync(
        HttpClient client,
        PairingService pairing,
        CertStore cert,
        string name)
    {
        var win = pairing.StartPairingWindow();
        var nonce = RandomNumberGenerator.GetBytes(16);
        var req = new PairRequestDto
        {
            DeviceName = name,
            Platform = "android",
            AppVersion = "1.0.0",
            ClientNonce = Convert.ToBase64String(nonce),
            Proof = Convert.ToBase64String(PairingService.ComputeProof(win.Code, "cli", nonce, cert.SpkiSha256))
        };

        var resp = await client.PostAsJsonAsync("/v1/pair", req, BridgeJson.Options);
        resp.EnsureSuccessStatusCode();
        var pair = await resp.Content.ReadFromJsonAsync<PairResponseDto>(BridgeJson.Options);
        Assert.NotNull(pair);
        return pair!;
    }

    [Fact]
    public async Task FakePhone_end_to_end_pair_chunked_upload_resume_results_ack_and_dedupe()
    {
        await using var fx = await TestServerFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client = fx.CreatePinnedClient();

        // 1. Public /v1/info omits authenticated fields.
        var publicInfo = await client.GetFromJsonAsync<BridgeInfoResponseDto>("/v1/info", BridgeJson.Options);
        Assert.NotNull(publicInfo);
        Assert.Null(publicInfo!.Tagger);
        Assert.False(publicInfo.PairingOpen);

        // 2. Pair FakePhone.
        var pair = await PairPhoneAsync(client, fx.Pairing, fx.Cert, "moto g45");
        client.DefaultRequestHeaders.Authorization =
            new AuthenticationHeaderValue("Bearer", $"{pair.DeviceId}.{pair.Token}");

        // 3. Authenticated /v1/info includes tagger & limits.
        var authInfo = await client.GetFromJsonAsync<BridgeInfoResponseDto>("/v1/info", BridgeJson.Options);
        Assert.NotNull(authInfo?.Tagger);
        Assert.Equal("0.6.0", authInfo!.BridgeVersion);
        Assert.True(authInfo.Tagger!.Ready);
        Assert.Equal(448, authInfo.Limits!.TagInputEdge);

        // 4. Create job with 1 valid PNG (uploaded in 2 chunks) + 1 invalid itemKey.
        var png1 = MakeValidPng(64, 64, Color.Red);
        var key1 = Convert.ToHexStringLower(SHA256.HashData(png1));
        var clientJobId = Guid.NewGuid().ToString("D");

        var createReq = new CreateJobRequestDto
        {
            ClientJobId = clientJobId,
            Source = new CreateJobSourceDto { AlbumPath = "Pictures/Test", AlbumName = "Test" },
            Options = new CreateJobOptionsDto { Profile = "android", Backup = false, Policy = "merge" },
            Items =
            [
                new CreateJobItemDto { ItemKey = key1, Ext = "png", OrigName = "a.png", OrigBytes = png1.Length, ProxyBytes = png1.Length, Width = 64, Height = 64 },
                new CreateJobItemDto { ItemKey = key1, Ext = "png", OrigName = "a_dup.png", OrigBytes = png1.Length, ProxyBytes = png1.Length, Width = 64, Height = 64 },
                new CreateJobItemDto { ItemKey = "../bad", Ext = "png", OrigName = "evil.png", OrigBytes = 10, ProxyBytes = 10, Width = 1, Height = 1 }
            ]
        };

        var createResp1 = await client.PostAsJsonAsync("/v1/jobs", createReq, BridgeJson.Options);
        Assert.Equal(HttpStatusCode.Created, createResp1.StatusCode);
        var created = await createResp1.Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);
        Assert.NotNull(created);
        Assert.Equal("needUpload", created!.Items[0].State);
        Assert.Equal("needUpload", created.Items[1].State);
        Assert.Equal("rejected", created.Items[2].State);

        // Idempotent retry returns 200 with same jobId.
        var createResp2 = await client.PostAsJsonAsync("/v1/jobs", createReq, BridgeJson.Options);
        Assert.Equal(HttpStatusCode.OK, createResp2.StatusCode);
        var createdAgain = await createResp2.Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);
        Assert.Equal(created.JobId, createdAgain!.JobId);

        // 5. Upload chunk 1 (half), hit 409 on wrong offset, HEAD for Upload-Offset, upload chunk 2.
        var split = png1.Length / 2;
        using (var c1 = new ByteArrayContent(png1[..split]))
        {
            var r1 = await client.PutAsync($"/v1/jobs/{created.JobId}/items/{key1}/proxy?offset=0", c1);
            r1.EnsureSuccessStatusCode();
            var p1 = await r1.Content.ReadFromJsonAsync<UploadProgressResponseDto>(BridgeJson.Options);
            Assert.False(p1!.Complete);
            Assert.Equal(split, p1.Offset);
        }

        using (var wrong = new ByteArrayContent(png1[split..]))
        {
            var rConflict = await client.PutAsync($"/v1/jobs/{created.JobId}/items/{key1}/proxy?offset=0", wrong);
            Assert.Equal(HttpStatusCode.Conflict, rConflict.StatusCode);
            var conflictBody = await rConflict.Content.ReadFromJsonAsync<UploadConflictResponseDto>(BridgeJson.Options);
            Assert.Equal(split, conflictBody!.Offset);
        }

        var headResp = await client.SendAsync(new HttpRequestMessage(HttpMethod.Head, $"/v1/jobs/{created.JobId}/items/{key1}/proxy"));
        headResp.EnsureSuccessStatusCode();
        Assert.Equal(split.ToString(), headResp.Headers.GetValues("Upload-Offset").Single());

        using (var c2 = new ByteArrayContent(png1[split..]))
        {
            c2.Headers.Add("X-Content-SHA256", key1);
            var r2 = await client.PutAsync($"/v1/jobs/{created.JobId}/items/{key1}/proxy?offset={split}", c2);
            r2.EnsureSuccessStatusCode();
            var p2 = await r2.Content.ReadFromJsonAsync<UploadProgressResponseDto>(BridgeJson.Options);
            Assert.True(p2!.Complete);
            Assert.Equal(png1.Length, p2.Offset);
        }

        // 6. Poll until completed.
        JobStatusResponseDto? jobStatus = null;
        for (var i = 0; i < 60; i++)
        {
            jobStatus = await client.GetFromJsonAsync<JobStatusResponseDto>($"/v1/jobs/{created.JobId}", BridgeJson.Options);
            if (jobStatus is not null && JobStates.IsTerminal(jobStatus.State))
            {
                break;
            }

            await Task.Delay(50);
        }
        Assert.Equal(JobStates.Completed, jobStatus!.State);
        Assert.Equal(1, jobStatus.Counts.Tagged);

        // 7. Fetch results & ack -> spool folder cleaned.
        var results = await client.GetFromJsonAsync<JobResultsResponseDto>($"/v1/jobs/{created.JobId}/results?after=0&limit=500", BridgeJson.Options);
        Assert.NotNull(results);
        Assert.True(results!.Done);
        Assert.Single(results.Results);
        Assert.Equal("tagged", results.Results[0].Status);
        Assert.Contains("rating: general\n", results.Results[0].Sidecar);

        var ack = await client.PostAsJsonAsync($"/v1/jobs/{created.JobId}/ack", new AckResultsRequestDto { UpToSeq = results.LastSeq }, BridgeJson.Options);
        Assert.Equal(HttpStatusCode.NoContent, ack.StatusCode);
        Assert.False(Directory.Exists(fx.Spool.GetJobDirectory(created.JobId)));

        // 8. Second job with same key1 hits result cache immediately (haveResult).
        var secondReq = new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Items = [new CreateJobItemDto { ItemKey = key1, Ext = "png", OrigName = "b.png", OrigBytes = png1.Length, ProxyBytes = png1.Length, Width = 64, Height = 64 }]
        };
        var secondResp = await client.PostAsJsonAsync("/v1/jobs", secondReq, BridgeJson.Options);
        var secondCreated = await secondResp.Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);
        Assert.Equal("haveResult", secondCreated!.Items[0].State);
        Assert.Equal(JobStates.Completed, secondCreated.State);
    }

    [Fact]
    public async Task Security_checks_auth_revocation_rate_limit_hash_type_isolation_and_cancel()
    {
        await using var fx = await TestServerFixture.StartAsync(_tempDir, FakeWorkerPath());
        using var client1 = fx.CreatePinnedClient();
        using var client2 = fx.CreatePinnedClient();

        // Missing auth -> 401
        var unauth = await client1.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto(), BridgeJson.Options);
        Assert.Equal(HttpStatusCode.Unauthorized, unauth.StatusCode);

        // Unsupported protocol header -> 400
        using (var protoClient = fx.CreatePinnedClient())
        {
            protoClient.DefaultRequestHeaders.Remove("X-Seiri-Protocol");
            protoClient.DefaultRequestHeaders.Add("X-Seiri-Protocol", "99");
            var badProto = await protoClient.GetAsync("/v1/info");
            Assert.Equal(HttpStatusCode.BadRequest, badProto.StatusCode);
        }

        // Pair 2 devices
        var p1 = await PairPhoneAsync(client1, fx.Pairing, fx.Cert, "Phone 1");
        var p2 = await PairPhoneAsync(client2, fx.Pairing, fx.Cert, "Phone 2");
        client1.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{p1.DeviceId}.{p1.Token}");
        client2.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", $"{p2.DeviceId}.{p2.Token}");

        var png = MakeValidPng(32, 32, Color.Green);
        var keyPng = Convert.ToHexStringLower(SHA256.HashData(png));
        var badBytes = System.Text.Encoding.UTF8.GetBytes("not-a-png-payload");
        var keyBad = Convert.ToHexStringLower(SHA256.HashData(badBytes));

        var create = await client1.PostAsJsonAsync("/v1/jobs", new CreateJobRequestDto
        {
            ClientJobId = Guid.NewGuid().ToString("D"),
            Items =
            [
                new CreateJobItemDto { ItemKey = keyPng, Ext = "png", OrigName = "a.png", OrigBytes = png.Length, ProxyBytes = png.Length },
                new CreateJobItemDto { ItemKey = keyBad, Ext = "png", OrigName = "bad.png", OrigBytes = badBytes.Length, ProxyBytes = badBytes.Length }
            ]
        }, BridgeJson.Options);
        var job = await create.Content.ReadFromJsonAsync<CreateJobResponseDto>(BridgeJson.Options);

        // Cross-device isolation: client2 cannot inspect client1's job -> 404.
        var crossGet = await client2.GetAsync($"/v1/jobs/{job!.JobId}");
        Assert.Equal(HttpStatusCode.NotFound, crossGet.StatusCode);

        // Path traversal itemKey -> 400
        using (var badKeyContent = new ByteArrayContent(png))
        {
            var trav = await client1.PutAsync($"/v1/jobs/{job.JobId}/items/..%2Fevil/proxy?offset=0", badKeyContent);
            Assert.Equal(HttpStatusCode.BadRequest, trav.StatusCode);
        }

        // Wrong SHA-256 bytes -> 400 hash_mismatch
        var wrongBytes = MakeValidPng(32, 32, Color.Yellow);
        if (wrongBytes.Length == png.Length)
        {
            using var mismatchContent = new ByteArrayContent(wrongBytes);
            var mismatch = await client1.PutAsync($"/v1/jobs/{job.JobId}/items/{keyPng}/proxy?offset=0", mismatchContent);
            Assert.Equal(HttpStatusCode.BadRequest, mismatch.StatusCode);
            var err = await mismatch.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
            Assert.Equal("hash_mismatch", err!.Error.Code);
        }

        // Non-PNG/JPEG with matching SHA-256 -> 400 unsupported_type
        using (var badTypeContent = new ByteArrayContent(badBytes))
        {
            var badType = await client1.PutAsync($"/v1/jobs/{job.JobId}/items/{keyBad}/proxy?offset=0", badTypeContent);
            Assert.Equal(HttpStatusCode.BadRequest, badType.StatusCode);
            var err = await badType.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
            Assert.Equal("unsupported_type", err!.Error.Code);
        }

        // Cancel & Delete job
        var cancel = await client1.PostAsync($"/v1/jobs/{job.JobId}/cancel", null);
        Assert.Equal(HttpStatusCode.NoContent, cancel.StatusCode);
        var delJob = await client1.DeleteAsync($"/v1/jobs/{job.JobId}");
        Assert.Equal(HttpStatusCode.NoContent, delJob.StatusCode);

        // Self unpair (DELETE /v1/devices/me) -> next request gets 401 device_revoked
        var unpair = await client2.DeleteAsync("/v1/devices/me");
        Assert.Equal(HttpStatusCode.NoContent, unpair.StatusCode);
        var afterRevoke = await client2.GetAsync("/v1/info");
        Assert.Equal(HttpStatusCode.Unauthorized, afterRevoke.StatusCode);
        var revokeErr = await afterRevoke.Content.ReadFromJsonAsync<BridgeErrorResponseDto>(BridgeJson.Options);
        Assert.Equal("device_revoked", revokeErr!.Error.Code);

        // 10 auth failures trigger 429 backoff
        using var attacker = fx.CreatePinnedClient();
        attacker.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", "fake.invalid");
        HttpResponseMessage? lastResp = null;
        for (var i = 0; i < 10; i++)
        {
            lastResp = await attacker.GetAsync("/v1/info");
        }
        Assert.Equal(HttpStatusCode.TooManyRequests, lastResp!.StatusCode);
    }
}
