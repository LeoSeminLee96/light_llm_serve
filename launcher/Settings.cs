using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml;

namespace LightLlmLauncher
{
    [DataContract]
    sealed class Settings
    {
        [DataMember(Name = "port")] public int Port;
        [DataMember(Name = "backend_dir", IsRequired = true)] public string RuntimeDir;
        [DataMember(Name = "backend_files", IsRequired = true)] public Dictionary<string, string> RuntimeFiles;
        [DataMember(Name = "models_dir", IsRequired = true)] public string ModelsDir;
        [DataMember(Name = "memory_budget_mib")] public int MemoryMiB;
        [DataMember(Name = "max_loaded")] public int MaxLoaded;
        [DataMember(Name = "models", IsRequired = true)] public List<Model> Models;

        public Settings() { SetDefaults(); }

        [OnDeserializing]
        void Initialize(StreamingContext context) { SetDefaults(); }

        void SetDefaults()
        {
            Port = 8040;
            RuntimeDir = "runtime";
            RuntimeFiles = new Dictionary<string, string>();
            ModelsDir = "models";
            MemoryMiB = 4096;
            MaxLoaded = 1;
            Models = new List<Model>();
        }

        static DataContractJsonSerializer Serializer()
        {
            return new DataContractJsonSerializer(typeof(Settings), new DataContractJsonSerializerSettings
            {
                UseSimpleDictionaryFormat = true,
                MaxItemsInObjectGraph = 16384
            });
        }

        public static Settings Read(string path)
        {
            using (var input = Artifacts.Open(path))
            {
                if (input.Length > 128 * 1024) throw new InvalidDataException("설정 파일이 128 KiB를 초과합니다.");
                var settings = (Settings)Serializer().ReadObject(input);
                if (settings == null || settings.RuntimeFiles == null || settings.Models == null ||
                    settings.Models.Exists(model => model == null || model.Weights == null))
                    throw new InvalidDataException("설정에 런타임 또는 모델 정보가 빠져 있습니다.");
                return settings;
            }
        }

        public void Write(string path)
        {
            using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            using (var writer = JsonReaderWriterFactory.CreateJsonWriter(output, new UTF8Encoding(false), false, true, "  "))
                Serializer().WriteObject(writer, this);
        }
    }

    [DataContract]
    sealed class Model
    {
        [DataMember(Name = "id", IsRequired = true)] public string Id;
        [DataMember(Name = "weights", IsRequired = true)] public Artifact Weights;
        [DataMember(Name = "projector", EmitDefaultValue = false)] public Artifact Projector;
        [DataMember(Name = "template", IsRequired = true)] public string Template;
        [DataMember(Name = "device")] public string Device;
        [DataMember(Name = "gpu_layers", EmitDefaultValue = false)] public int? GpuLayers;
        [DataMember(Name = "vram_reserve_mib", EmitDefaultValue = false)] public int? VramReserveMiB;
        [DataMember(Name = "kv_cache_on_cpu", EmitDefaultValue = false)] public bool CacheOnCpu;
        [DataMember(Name = "kv_cache")] public string Cache;
        [DataMember(Name = "context")] public int Context;
        [DataMember(Name = "threads")] public int Threads;
        [DataMember(Name = "overhead_mib")] public int Overhead;
        [DataMember(Name = "generation")] public Generation Generation;

        public Model() { SetDefaults(); }

        [OnDeserializing]
        void Initialize(StreamingContext context) { SetDefaults(); }

        void SetDefaults()
        {
            Template = "chatml";
            Device = "cpu";
            Cache = "f16";
            Context = 2048;
            Threads = 4;
            Overhead = 256;
            Generation = new Generation();
        }

        public override string ToString()
        {
            string placement = GpuLayers.HasValue ? Device + " (" + GpuLayers.Value + " GPU 레이어)" : Device;
            return Id + "   |   " + placement + "   |   " + Weights.File;
        }
    }

    [DataContract]
    sealed class Generation
    {
        [DataMember(Name = "max_tokens")] public int MaxTokens = 128;
        [DataMember(Name = "max_tokens_limit")] public int MaxTokensLimit = 2048;
        [DataMember(Name = "temperature", EmitDefaultValue = false)] public decimal? Temperature;
        [DataMember(Name = "top_p", EmitDefaultValue = false)] public decimal? TopP;

        [OnDeserializing]
        void Initialize(StreamingContext context)
        {
            MaxTokens = 128;
            MaxTokensLimit = 2048;
        }
    }

    [DataContract]
    sealed class Artifact
    {
        [DataMember(Name = "file", IsRequired = true)] public string File;
        [DataMember(Name = "sha256", IsRequired = true)] public string Hash;
    }

    static class RuntimeRelease
    {
        const int MaxResponseBytes = 256 * 1024;

        public static string Digest(string filename)
        {
            // https://github.com/ggml-org/llama.cpp/releases/expanded_assets/b12887
            switch (filename)
            {
                case "llama-b12887-bin-win-cpu-x64.zip":
                    return "540f7319af587d106f64de930eeb6707d3a32a08b87becfddeb08e6068f47c4e";
                case "llama-b12887-bin-win-cuda-13.5-x64.zip":
                    return "950ed8364637491be72ba39fcc0f701d978177670229d71665cd391e75a180af";
                case "llama-b12887-bin-win-vulkan-x64.zip":
                    return "5dfb1ec69c76bfdc967092fb48f9f6c320ddd04f487f5fa5cc89a272798f246e";
            }

            Match match = Regex.Match(filename, @"\Allama-(b[0-9]{1,10})-bin-win-[a-z0-9.-]{1,80}\.zip\z");
            if (!match.Success)
                throw new InvalidDataException("llama.cpp 공식 Windows 런타임 ZIP을 원래 파일 이름으로 선택하세요.");

            return PublishedDigest(match.Groups[1].Value, filename);
        }

        public static string CudaDigest(string tag, string filename)
        {
            if (tag == "b12887" && filename == "cudart-llama-bin-win-cuda-13.5-x64.zip")
                return "c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba";
            return PublishedDigest(tag, filename);
        }

        static string PublishedDigest(string tag, string filename)
        {
            Release release = ReadRelease(tag);
            if (release != null && release.Tag == tag && !release.Draft && release.Assets != null)
                foreach (var asset in release.Assets)
                    if (asset != null && asset.Name == filename && asset.State == "uploaded" &&
                        asset.Digest != null && Regex.IsMatch(asset.Digest, @"\Asha256:[0-9a-f]{64}\z"))
                        return asset.Digest.Substring("sha256:".Length);

            throw new InvalidDataException("공식 릴리스에서 이 런타임 ZIP의 무결성 정보를 찾을 수 없습니다.");
        }

        static Release ReadRelease(string tag)
        {
            var request = Artifacts.PublisherRequest(new Uri("https://api.github.com/repos/ggml-org/llama.cpp/releases/tags/" + tag));
            request.Accept = "application/vnd.github+json";
            try
            {
                using (var response = (HttpWebResponse)request.GetResponse())
                {
                    if (response.StatusCode != HttpStatusCode.OK || response.ContentLength > MaxResponseBytes)
                        throw new InvalidDataException("GitHub의 릴리스 응답을 확인할 수 없습니다.");
                    using (var input = response.GetResponseStream())
                    {
                        byte[] data = new byte[MaxResponseBytes + 1];
                        int length = 0;
                        while (length < data.Length)
                        {
                            int count = input.Read(data, length, data.Length - length);
                            if (count == 0) break;
                            length += count;
                        }
                        if (length > MaxResponseBytes)
                            throw new InvalidDataException("GitHub의 릴리스 응답이 너무 큽니다.");
                        var quotas = new XmlDictionaryReaderQuotas { MaxDepth = 24, MaxStringContentLength = MaxResponseBytes };
                        var serializer = new DataContractJsonSerializer(typeof(Release), new DataContractJsonSerializerSettings
                        {
                            MaxItemsInObjectGraph = 4096
                        });
                        using (var reader = JsonReaderWriterFactory.CreateJsonReader(data, 0, length, quotas))
                            return (Release)serializer.ReadObject(reader);
                    }
                }
            }
            catch (WebException error)
            {
                using (var response = error.Response as HttpWebResponse)
                    if (response != null && response.StatusCode == HttpStatusCode.NotFound)
                        throw new IOException("llama.cpp 공식 릴리스에서 해당 버전을 찾을 수 없습니다.", error);
                throw new IOException("GitHub에서 공식 배포 정보를 확인하지 못했습니다. 연결 상태를 확인하고 다시 시도하세요.", error);
            }
        }

        [DataContract]
        sealed class Release
        {
            [DataMember(Name = "tag_name", IsRequired = true)] public string Tag { get; set; }
            [DataMember(Name = "draft", IsRequired = true)] public bool Draft { get; set; }
            [DataMember(Name = "assets", IsRequired = true)] public ReleaseAsset[] Assets { get; set; }
        }

        [DataContract]
        sealed class ReleaseAsset
        {
            [DataMember(Name = "name")] public string Name { get; set; }
            [DataMember(Name = "state")] public string State { get; set; }
            [DataMember(Name = "digest")] public string Digest { get; set; }
        }
    }

    static class Artifacts
    {
        const long MiB = 1024 * 1024;
        const long GiB = 1024L * 1024 * 1024;

        public static void CheckType(string path, bool directory)
        {
            var attributes = File.GetAttributes(path);
            if ((attributes & FileAttributes.ReparsePoint) != 0 ||
                ((attributes & FileAttributes.Directory) != 0) != directory)
                throw new IOException("일반 파일 또는 폴더가 필요합니다. 링크는 지원하지 않습니다.\n" + path);
        }

        public static FileStream Open(string path)
        {
            CheckType(path, false);
            return new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        }

        public static string Folder(string root, string relative, bool create)
        {
            if (String.IsNullOrWhiteSpace(relative) || Path.IsPathRooted(relative))
                throw new IOException("아티팩트 폴더는 프로젝트 안에 있어야 합니다.");
            string current = root;
            foreach (string part in relative.Split('\\', '/'))
            {
                if (part.Length == 0 || part == "." || part == ".." || part.EndsWith(".") ||
                    part.EndsWith(" ") || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                    throw new IOException("아티팩트 폴더 경로가 올바르지 않습니다.");
                current = Path.Combine(current, part);
                if (create && !Directory.Exists(current)) Directory.CreateDirectory(current);
                CheckType(current, true);
            }
            return current;
        }

        public static bool ValidName(string name)
        {
            return name != null && Regex.IsMatch(name, @"\A[A-Za-z0-9_-][A-Za-z0-9._-]{0,159}\z") &&
                !name.EndsWith(".") && !Regex.IsMatch(name.Split('.')[0], @"\A(con|nul|prn|aux|com[1-9]|lpt[1-9])\z", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
        }

        public static string ModelId(string path)
        {
            string stem = Regex.Replace(Path.GetFileNameWithoutExtension(path), @"[^A-Za-z0-9._-]+", "-").Trim('.');
            if (stem.Length > 130) stem = stem.Substring(0, 130).TrimEnd('.');
            return ValidName(stem) && stem != "-" ? stem : "model";
        }

        public static HttpWebRequest PublisherRequest(Uri address)
        {
            ServicePointManager.SecurityProtocol = SecurityProtocolType.Tls12;
            var request = (HttpWebRequest)WebRequest.Create(address);
            request.AllowAutoRedirect = false;
            request.UserAgent = "light-llm-serve";
            request.Timeout = 10000;
            request.ReadWriteTimeout = 5000;
            return request;
        }

        public static string Hex(byte[] bytes) { return BitConverter.ToString(bytes).Replace("-", "").ToLowerInvariant(); }

        internal static string CopyAndHash(Stream input, Stream output, long length, Action<long> progress = null)
        {
            using (var sha = SHA256.Create())
            {
                byte[] buffer = new byte[64 * 1024];
                while (length > 0)
                {
                    int count = input.Read(buffer, 0, (int)Math.Min(length, buffer.Length));
                    if (count == 0) throw new InvalidDataException("파일이 예상보다 짧습니다.");
                    sha.TransformBlock(buffer, 0, count, buffer, 0);
                    if (output != null) output.Write(buffer, 0, count);
                    length -= count;
                    if (progress != null) progress(length);
                }
                if (input.ReadByte() != -1) throw new InvalidDataException("파일이 예상보다 깁니다.");
                sha.TransformFinalBlock(buffer, 0, 0);
                return Hex(sha.Hash);
            }
        }

        public static Dictionary<string, string> ImportRuntime(string zipPath, string root, out string relative)
        {
            string filename = Path.GetFileName(zipPath);
            string expected = RuntimeRelease.Digest(filename);
            Match cuda = Regex.Match(filename, @"\Allama-(b[0-9]{1,10})-(bin-win-cuda-[0-9.]+-(?:x64|arm64)\.zip)\z");
            string companion = cuda.Success ? "cudart-llama-" + cuda.Groups[2].Value : null;
            string companionPath = companion == null ? null : Path.Combine(Path.GetDirectoryName(zipPath), companion);
            if (companionPath != null && !File.Exists(companionPath))
                throw new FileNotFoundException("CUDA 런타임 ZIP과 같은 폴더에 공식 CUDA DLL ZIP을 두세요.\n" + companion);

            relative = Path.Combine("runtime", "launcher-" + Guid.NewGuid().ToString("N"));
            string outputDir = Folder(root, relative, true);
            var created = new List<string>();
            var manifest = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            long remaining = 4 * GiB;
            try
            {
                ExtractRuntime(zipPath, expected, RuntimeFile, outputDir, created, manifest, ref remaining);
                if (!manifest.ContainsKey("llama-server.exe"))
                    throw new InvalidDataException("ZIP에서 llama-server.exe를 찾을 수 없습니다.");
                if (companionPath != null)
                {
                    string digest = RuntimeRelease.CudaDigest(cuda.Groups[1].Value, companion);
                    ExtractRuntime(companionPath, digest, CudaFile, outputDir, created, manifest, ref remaining);
                }
                return manifest;
            }
            catch
            {
                foreach (string path in created) File.Delete(path);
                Directory.Delete(outputDir);
                throw;
            }
        }

        static void ExtractRuntime(string zipPath, string expected, Predicate<string> include, string outputDir,
            List<string> created, Dictionary<string, string> manifest, ref long remaining)
        {
            using (var input = Open(zipPath))
            {
                if (input.Length == 0 || input.Length > 4 * GiB)
                    throw new InvalidDataException("런타임 ZIP의 크기가 지원 범위를 벗어났습니다.");
                if (CopyAndHash(input, null, input.Length) != expected)
                    throw new InvalidDataException("런타임 ZIP의 SHA-256이 일치하지 않습니다.\n" + Path.GetFileName(zipPath));
                input.Position = 0;
                using (var zip = new ZipArchive(input, ZipArchiveMode.Read, false))
                {
                    if (zip.Entries.Count > 4096) throw new InvalidDataException("런타임 ZIP에 항목이 너무 많습니다.");
                    foreach (var entry in zip.Entries)
                    {
                        string name = entry.Name;
                        if (!include(name)) continue;
                        if (!ValidName(name) || entry.Length < 1 || entry.Length > Math.Min(remaining, 2 * GiB) ||
                            manifest.Count >= 64 || manifest.ContainsKey(name))
                            throw new InvalidDataException("런타임 ZIP에 중복되거나 지원하지 않는 파일이 있습니다.");
                        if (name.Equals("llama-server.exe", StringComparison.OrdinalIgnoreCase)) name = "llama-server.exe";
                        string path = Path.Combine(outputDir, name);
                        using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                        {
                            created.Add(path);
                            using (var contents = entry.Open())
                                manifest.Add(name, CopyAndHash(contents, output, entry.Length));
                        }
                        remaining -= entry.Length;
                    }
                }
            }
        }

        static bool CudaFile(string name)
        {
            return Regex.IsMatch(name, @"\A(?:cublas64|cublasLt64|cudart64)_[0-9]+\.dll\z",
                RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
        }

        static bool RuntimeFile(string name)
        {
            name = name.ToLowerInvariant();
            if (name == "llama-server.exe" || name == "llama-common.dll" || name == "llama-server-impl.dll")
                return true;
            return name.EndsWith(".dll") && !name.StartsWith("llama-") && !name.Contains("rpc");
        }

        static string ModelDigest(string source, string name, string registeredDigest)
        {
            if (registeredDigest != null)
            {
                if (!Regex.IsMatch(registeredDigest, @"\A[0-9a-f]{64}\z"))
                    throw new InvalidDataException("설정에 저장된 GGUF 무결성 정보가 올바르지 않습니다.");
                return registeredDigest;
            }
            if (!File.Exists(source + ".sha256"))
                return ModelDownload.PinnedDigest(name);
            using (var input = Open(source + ".sha256"))
            {
                if (input.Length > 1024) throw new InvalidDataException("GGUF 체크섬 파일이 너무 큽니다.");
                using (var reader = new StreamReader(input))
                {
                    Match checksum = Regex.Match(reader.ReadToEnd().Trim(),
                        @"\A([A-Fa-f0-9]{64})(?:[ \t]+\*?" + Regex.Escape(name) + @")?\z");
                    if (checksum.Success) return checksum.Groups[1].Value.ToLowerInvariant();
                }
            }
            throw new InvalidDataException("배포자가 제공한 GGUF 체크섬 파일을 확인하세요.");
        }

        public static Artifact ImportModel(string source, string registeredDigest, string directory, ref long budget)
        {
            string original = Path.GetFileName(source);
            if (!original.EndsWith(".gguf", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("확장자가 .gguf인 모델 파일을 선택하세요.");
            string name = ValidName(original) && original.EndsWith(".gguf", StringComparison.Ordinal)
                ? original : ModelId(source) + ".gguf";
            string target = Path.Combine(directory, name);
            using (var input = Open(source))
            {
                long length = input.Length;
                if (length > budget)
                    throw new InvalidDataException(original + " 파일 (" + ((length - 1) / MiB + 1) +
                        " MiB)이 모델에 남은 예산 (" + (Math.Max(0, budget) / MiB) + " MiB)을 초과합니다. 예산 MiB를 확인하세요.");
                CheckGgufHeader(input);
                string expected = ModelDigest(source, original, registeredDigest);
                string hash = null;
                bool copy = true;
                if (File.Exists(target))
                {
                    hash = CopyAndHash(input, null, length);
                    CheckModelDigest(hash, expected);
                    input.Position = 0;
                    if (String.Equals(source, target, StringComparison.OrdinalIgnoreCase) || SameModel(target, length, hash))
                        copy = false;
                    else
                    {
                        name = ModelId(source) + "-" + hash.Substring(0, 16) + ".gguf";
                        target = Path.Combine(directory, name);
                        if (File.Exists(target))
                        {
                            if (!SameModel(target, length, hash))
                                throw new IOException("모델 폴더에 내용이 다른 같은 이름의 파일이 있습니다.");
                            copy = false;
                        }
                    }
                }
                if (copy)
                {
                    string temp = Path.Combine(directory, ".import-" + Guid.NewGuid().ToString("N") + ".tmp");
                    bool created = false;
                    try
                    {
                        using (var output = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                        {
                            created = true;
                            string copied = CopyAndHash(input, output, length);
                            CheckModelDigest(copied, hash ?? expected);
                            hash = copied;
                        }
                        File.Move(temp, target);
                        created = false;
                    }
                    finally { if (created) File.Delete(temp); }
                }
                budget -= length;
                return new Artifact { File = name, Hash = hash };
            }
        }

        static void CheckGgufHeader(Stream input)
        {
            using (var reader = new BinaryReader(input, Encoding.UTF8, true))
                if (input.Length < 24 || reader.ReadUInt32() != 0x46554747 || reader.ReadUInt32() != 3)
                    throw new InvalidDataException("GGUF v3 형식의 모델 파일을 선택하세요.");
            input.Position = 0;
        }

        static void CheckModelDigest(string hash, string expected)
        {
            if (expected != null && hash != expected)
                throw new InvalidDataException("GGUF 파일이 기존에 기록된 무결성 정보와 일치하지 않습니다.");
        }

        static bool SameModel(string target, long length, string hash)
        {
            using (var existing = Open(target))
                return existing.Length == length && CopyAndHash(existing, null, length) == hash;
        }
    }
}
