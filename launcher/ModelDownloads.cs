using System;
using System.IO;
using System.Net;
using System.Threading;

namespace LightLlmLauncher
{
    sealed class ModelDownload
    {
        // File sizes and SHA-256 digests are from the pinned revisions' Hugging Face LFS records.
        public static readonly ModelDownload[] Catalog =
        {
            new ModelDownload("Qwen3 4B", "qwen3-4b-iq2-m", "IQ2_M", "bartowski/Qwen_Qwen3-4B-GGUF",
                "cb76885dc66d50759b207c5a48c4e78dfa00c638", "Qwen_Qwen3-4B-IQ2_M.gguf",
                1512984000, "0aa56060b35246fb4f826e9242843b7f2faae20e771c193e0b7216c63f4dff9d"),
            new ModelDownload("DeepSeek R1 Distill Qwen 7B", "deepseek-r1-distill-qwen-7b-iq2-m", "IQ2_M",
                "bartowski/DeepSeek-R1-Distill-Qwen-7B-GGUF", "361004151d4f4f6b446dc5e6d46fbf4422a80d5f",
                "DeepSeek-R1-Distill-Qwen-7B-IQ2_M.gguf",
                2780342240, "f1f4aeac22ffb5a076e1a7e7b2c472445e213ec559a8b8fe91284881ed5aafec"),
            new ModelDownload("DeepSeek R1 0528 Qwen3 8B", "deepseek-r1-0528-qwen3-8b-iq2-m", "IQ2_M",
                "bartowski/deepseek-ai_DeepSeek-R1-0528-Qwen3-8B-GGUF", "75b8e3d4ecafa21b1f9a06209712f726d0ed77bc",
                "deepseek-ai_DeepSeek-R1-0528-Qwen3-8B-IQ2_M.gguf",
                3051913600, "8aaa12ea8ffa4a8ed3702af0a07e6f0422ba9252625e56d64d41c9415495d717"),
            new ModelDownload("Qwen3.5 9B", "qwen3.5-9b-ud-iq2-m", "UD-IQ2_M", "unsloth/Qwen3.5-9B-GGUF",
                "3885219b6810b007914f3a7950a8d1b469d598a5", "Qwen3.5-9B-UD-IQ2_M.gguf",
                3649365216, "a31b6b4c603ddd66b5496ee065c9dd13b2b6de77dce9e5d59609aef8d39868e7")
        };

        const long MiB = 1024 * 1024;
        const int OverheadMiB = 512;
        readonly string label, id, quantization, filename, digest;
        readonly Uri source;
        readonly long size;

        ModelDownload(string label, string id, string quantization, string repository, string revision,
            string filename, long size, string digest)
        {
            this.label = label;
            this.id = id;
            this.quantization = quantization;
            this.filename = filename;
            this.size = size;
            this.digest = digest;
            source = new Uri("https://huggingface.co/" + repository + "/resolve/" + revision + "/" + filename + "?download=true");
        }

        public override string ToString()
        {
            return String.Format("{0}  |  {1}  |  {2:F2} GB", label, quantization, size / 1000000000.0);
        }

        public string Id { get { return id; } }
        public bool IsRegistered(Model model) { return model.Weights.Hash == digest; }

        public static string PinnedDigest(string filename)
        {
            var match = Array.Find(Catalog, model => model.filename == filename);
            return match == null ? null : match.digest;
        }

        public Model Fetch(string folder, int budgetMiB, IProgress<int> progress, CancellationToken cancellation)
        {
            long required = (size - 1) / MiB + 1 + OverheadMiB;
            if (budgetMiB < required)
                throw new InvalidDataException("이 모델은 서버 예산이 최소 " + required + " MiB여야 합니다.");

            int lastPercent = -1;
            Action<long> report = remaining =>
            {
                cancellation.ThrowIfCancellationRequested();
                int percent = (int)((size - remaining) * 100 / size);
                if (percent == lastPercent) return;
                lastPercent = percent;
                progress.Report(percent);
            };

            report(size);
            string target = Path.Combine(folder, filename);
            if (File.Exists(target))
            {
                using (var existing = Artifacts.Open(target))
                    Verify(existing, null, report);
            }
            else
            {
                if (new DriveInfo(Path.GetPathRoot(folder)).AvailableFreeSpace < size)
                    throw new IOException("GGUF를 저장할 디스크 공간이 부족합니다.");
                string temp = Path.Combine(folder, ".download-" + Guid.NewGuid().ToString("N") + ".tmp");
                bool created = false;
                try
                {
                    using (var output = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    {
                        created = true;
                        Download(output, report, cancellation);
                    }
                    cancellation.ThrowIfCancellationRequested();
                    File.Move(temp, target);
                    created = false;
                }
                finally { if (created) File.Delete(temp); }
            }

            return new Model { Id = id, Weights = new Artifact { File = filename, Hash = digest }, Overhead = OverheadMiB };
        }

        void Verify(Stream input, Stream output, Action<long> report)
        {
            if ((input.CanSeek && input.Length != size) || Artifacts.CopyAndHash(input, output, size, report) != digest)
                throw new InvalidDataException("GGUF 파일이 고정된 배포본의 크기 또는 SHA-256과 일치하지 않습니다.");
        }

        void Download(Stream output, Action<long> report, CancellationToken cancellation)
        {
            Uri url = source;
            try
            {
                for (int redirects = 0; redirects <= 3; redirects++)
                {
                    cancellation.ThrowIfCancellationRequested();
                    var request = Artifacts.PublisherRequest(url);
                    request.Timeout = 30000;
                    request.ReadWriteTimeout = 30000;
                    using (cancellation.Register(request.Abort))
                    using (var response = (HttpWebResponse)request.GetResponse())
                    {
                        if (response.StatusCode == HttpStatusCode.OK)
                        {
                            if (response.ContentLength >= 0 && response.ContentLength != size)
                                throw new InvalidDataException("다운로드 크기가 고정된 배포본과 일치하지 않습니다.");
                            using (var input = response.GetResponseStream())
                                Verify(input, output, report);
                            return;
                        }
                        if (redirects == 3 || ((int)response.StatusCode != 302 && (int)response.StatusCode != 303 &&
                            (int)response.StatusCode != 307 && (int)response.StatusCode != 308))
                            break;
                        Uri next;
                        if (!Uri.TryCreate(response.Headers["Location"], UriKind.Absolute, out next) ||
                            next.Scheme != Uri.UriSchemeHttps || !next.IsDefaultPort || next.UserInfo.Length != 0 ||
                            !IsDownloadHost(next.Host))
                            break;
                        url = next;
                    }
                }
                throw new IOException("Hugging Face 다운로드 주소를 검증하지 못했습니다.");
            }
            catch (WebException error)
            {
                if (error.Response != null) error.Response.Dispose();
                cancellation.ThrowIfCancellationRequested();
                throw new IOException("Hugging Face에 연결하지 못했거나 전송이 중단되었습니다. 연결을 확인하고 다시 시도하세요.", error);
            }
            catch (IOException)
            {
                cancellation.ThrowIfCancellationRequested();
                throw;
            }
        }

        static bool IsDownloadHost(string host)
        {
            return host == "cdn-lfs.huggingface.co" || host == "cdn-lfs.hf.co" ||
                host.StartsWith("cdn-lfs-", StringComparison.Ordinal) && host.EndsWith(".hf.co", StringComparison.Ordinal) ||
                host.EndsWith(".aws.cdn.hf.co", StringComparison.Ordinal) ||
                host.EndsWith(".xethub.hf.co", StringComparison.Ordinal);
        }
    }
}
