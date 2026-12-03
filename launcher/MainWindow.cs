using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;

namespace LightLlmLauncher
{
    sealed class MainWindow : Form
    {
        readonly string root = Path.GetFullPath(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "..", ".."));
        readonly ListBox models = new ListBox { Dock = DockStyle.Fill, IntegralHeight = false };
        readonly NumericUpDown port = Ui.Number(1024, 65535);
        readonly NumericUpDown memory = Ui.Number(128, 1048576);
        readonly NumericUpDown maxLoaded = Ui.Number(1, 8);
        readonly Label runtimePath = Ui.Label("");
        readonly TextBox apiUrl = new TextBox { ReadOnly = true, Dock = DockStyle.Fill, BorderStyle = BorderStyle.FixedSingle };
        readonly Label status = Ui.Label("런타임과 모델을 등록하거나 테스트 설정을 불러오세요.");
        readonly Button copyKey = Ui.Button("API 키 복사");
        readonly Button stop = Ui.Button("서버 종료");
        readonly Button edit = Ui.Button("편집");
        readonly Button remove = Ui.Button("제거");
        readonly Button demo = Ui.Button("테스트 설정 불러오기");
        readonly Button import = Ui.Button("런타임 ZIP 가져오기");
        readonly Button add = Ui.Button("모델 추가");
        readonly Button download = Ui.Button("모델 다운로드");
        readonly Button cancelDownload = Ui.Button("다운로드 취소");
        readonly Button save = Ui.Button("설정 저장");
        readonly TableLayoutPanel configuration = Ui.Layout(2);
        readonly System.Windows.Forms.Timer monitor = new System.Windows.Forms.Timer { Interval = 800 };
        Settings settings;
        Settings personalSettings;
        Process server;
        string serverKey;
        bool busy;
        bool closeWhenStopped;

        string ConfigPath { get { return Path.Combine(root, "serve.json"); } }
        string DemoPath { get { return Path.Combine(root, "target", "native-smoke", "serve.json"); } }
        string ServerExe { get { return Path.Combine(root, "target", "release", "light-llm-serve.exe"); } }

        [STAThread]
        static void Main()
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            try { Application.Run(new MainWindow()); }
            catch (Exception exception) { MessageBox.Show(exception.Message, "Light LLM Serve", MessageBoxButtons.OK, MessageBoxIcon.Error); }
        }

        MainWindow()
        {
            Text = "Light LLM Serve";
            ClientSize = new Size(790, 555);
            MinimumSize = new Size(665, 515);
            StartPosition = FormStartPosition.CenterScreen;
            AutoScaleMode = AutoScaleMode.Dpi;
            Font = new Font("Malgun Gothic", 9f);
            BackColor = Color.White;

            var ui = Ui.Layout(1);
            ui.Padding = new Padding(22, 15, 22, 16);
            ui.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            ui.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
            ui.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            ui.RowStyles.Add(new RowStyle(SizeType.Absolute, 56));
            Controls.Add(ui);
            var heading = Ui.Label("Light LLM Serve");
            heading.Font = new Font(Font.FontFamily, 19f, FontStyle.Bold);
            heading.Margin = new Padding(0, 0, 0, 12);
            ui.Controls.Add(heading, 0, 0);

            configuration.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 125));
            configuration.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            for (int i = 0; i < 6; i++)
                configuration.RowStyles.Add(new RowStyle(i == 4 ? SizeType.Percent : SizeType.AutoSize, i == 4 ? 100 : 0));
            ui.Controls.Add(configuration, 0, 1);
            import.Click += (sender, args) => ShowRuntimeImport();
            runtimePath.MaximumSize = new Size(390, 0);
            AddSetting(0, "llama.cpp 런타임", Ui.Row(import, runtimePath));
            AddSetting(1, "서버 설정", Ui.Row(Ui.Label("포트"), port, Ui.Label("예산 MiB"), memory,
                Ui.Label("동시 로드"), maxLoaded));
            demo.Click += (sender, args) => Run(() => { ToggleDemo(); return Task.FromResult(0); });
            AddSetting(2, "테스트", Ui.Row(demo));
            add.Click += (sender, args) => ShowLocalModels();
            download.Click += (sender, args) => ShowModelDownloads();
            edit.Click += (sender, args) => { if (models.SelectedIndex >= 0) ShowModelEditor(models.SelectedIndex); };
            remove.Click += (sender, args) =>
            {
                int index = models.SelectedIndex;
                if (index < 0) return;
                settings.Models.RemoveAt(index);
                RefreshModels(Math.Min(index, settings.Models.Count - 1));
                SetStatus("모델 등록을 제거했습니다. 설정 저장을 누르면 디스크에 반영됩니다.");
            };
            AddSetting(3, "모델", Ui.Row(add, download, edit, remove));
            configuration.Controls.Add(models, 1, 4);
            models.SelectedIndexChanged += (sender, args) => RefreshActions();
            models.DoubleClick += (sender, args) => { if (edit.Enabled) ShowModelEditor(models.SelectedIndex); };
            save.Click += (sender, args) => Run(SaveSettings);
            var start = Ui.Button("서버 시작");
            start.BackColor = Color.FromArgb(220, 236, 251);
            start.Click += (sender, args) => Run(StartServer);
            configuration.Controls.Add(Ui.Row(save, start), 1, 5);

            var connection = Ui.Layout(4);
            connection.AutoSize = true;
            connection.Padding = new Padding(0, 8, 0, 0);
            connection.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 125));
            connection.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            connection.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            connection.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            connection.Controls.Add(Ui.Label("OpenAI API 주소"), 0, 0);
            apiUrl.Margin = new Padding(3, 8, 5, 3);
            connection.Controls.Add(apiUrl, 1, 0);
            copyKey.Click += (sender, args) => Run(() =>
            {
                if (serverKey != null) { Clipboard.SetText(serverKey); SetStatus("현재 서버의 API 키를 복사했습니다."); }
                return Task.FromResult(0);
            });
            stop.Click += (sender, args) => Run(StopServer);
            connection.Controls.Add(copyKey, 2, 0);
            connection.Controls.Add(stop, 3, 0);
            ui.Controls.Add(connection, 0, 2);
            status.AutoSize = false;
            status.Dock = DockStyle.Fill;
            status.Margin = new Padding(0, 12, 0, 0);
            var statusRow = Ui.Layout(2);
            statusRow.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            statusRow.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            statusRow.Controls.Add(status, 0, 0);
            cancelDownload.Visible = false;
            cancelDownload.Anchor = AnchorStyles.Right;
            statusRow.Controls.Add(cancelDownload, 1, 0);
            ui.Controls.Add(statusRow, 0, 3);

            port.ValueChanged += (sender, args) => UpdateUrl();
            FormClosing += OnClosing;
            monitor.Tick += (sender, args) =>
            {
                if (!busy && server != null && server.HasExited)
                {
                    FinishServer("서버가 종료되었습니다. 종료 코드 " + server.ExitCode);
                    if (closeWhenStopped) Close();
                }
            };
            FormClosed += (sender, args) => monitor.Dispose();
            monitor.Start();
            Apply(new Settings());
            if (File.Exists(ConfigPath))
            {
                try { Apply(Settings.Read(ConfigPath)); SetStatus("serve.json을 불러왔습니다."); }
                catch (Exception exception) { ShowError(exception); }
            }
        }

        void AddSetting(int row, string name, Control control)
        {
            configuration.Controls.Add(Ui.Label(name), 0, row);
            configuration.Controls.Add(control, 1, row);
        }

        void Apply(Settings value)
        {
            if (value.Port < port.Minimum || value.Port > port.Maximum || value.MemoryMiB < memory.Minimum ||
                value.MemoryMiB > memory.Maximum || value.MaxLoaded < maxLoaded.Minimum || value.MaxLoaded > maxLoaded.Maximum)
                throw new InvalidDataException("서버 설정 값이 허용 범위를 벗어났습니다.");
            settings = value;
            port.Value = settings.Port;
            memory.Value = settings.MemoryMiB;
            maxLoaded.Value = settings.MaxLoaded;
            runtimePath.Text = settings.RuntimeFiles.Count == 0 ? "등록된 런타임 없음" : settings.RuntimeDir;
            RefreshModels(-1);
            UpdateUrl();
        }

        void ToggleDemo()
        {
            if (personalSettings != null)
            {
                Apply(personalSettings);
                personalSettings = null;
                SetStatus("내 설정으로 돌아왔습니다.");
                return;
            }
            var value = Settings.Read(DemoPath);
            string prefix = Path.Combine("target", "native-smoke");
            value.RuntimeDir = Path.Combine(prefix, value.RuntimeDir);
            value.ModelsDir = Path.Combine(prefix, value.ModelsDir);
            Artifacts.Folder(root, value.RuntimeDir, false);
            Artifacts.Folder(root, value.ModelsDir, false);
            CaptureLimits();
            var previous = settings;
            Apply(value);
            personalSettings = previous;
            SetStatus("테스트 설정을 불러왔습니다. 서버 시작을 누르면 이 설정으로 실행합니다.");
        }

        void RefreshModels(int index)
        {
            models.BeginUpdate();
            try
            {
                models.Items.Clear();
                foreach (Model model in settings.Models) models.Items.Add(model);
                models.SelectedIndex = index;
            }
            finally { models.EndUpdate(); }
            RefreshActions();
        }

        void RefreshActions()
        {
            bool editable = !busy && server == null;
            bool personal = editable && personalSettings == null;
            configuration.Enabled = editable;
            import.Enabled = personal;
            add.Enabled = personal && settings.Models.Count < 32;
            download.Enabled = personal && settings.Models.Count < 32;
            save.Enabled = personal;
            edit.Enabled = personal && models.SelectedIndex >= 0;
            remove.Enabled = edit.Enabled;
            demo.Text = personalSettings == null ? "테스트 설정 불러오기" : "내 설정으로 돌아가기";
            demo.Enabled = editable && (personalSettings != null || File.Exists(DemoPath));
            copyKey.Enabled = !busy && server != null;
            stop.Enabled = copyKey.Enabled;
        }

        void UpdateUrl() { apiUrl.Text = "http://127.0.0.1:" + (int)port.Value + "/v1"; }
        void SetStatus(string text) { status.Text = text; }

        void ShowError(Exception exception)
        {
            SetStatus("작업이 완료되지 않았습니다.");
            MessageBox.Show(this, exception.Message, Text, MessageBoxButtons.OK, MessageBoxIcon.Error);
        }

        async void Run(Func<Task> action)
        {
            if (busy) return;
            busy = true;
            RefreshActions();
            try { await action(); }
            catch (Exception exception) { closeWhenStopped = false; ShowError(exception); }
            finally { busy = false; if (!IsDisposed) RefreshActions(); }
            if (closeWhenStopped && server == null && !IsDisposed) Close();
        }

        void ShowRuntimeImport()
        {
            using (var dialog = new OpenFileDialog
            {
                Title = "공식 llama.cpp 런타임 ZIP 선택 (필요 시 GitHub에서 확인)",
                Filter = "ZIP 파일 (*.zip)|*.zip",
                CheckFileExists = true,
                RestoreDirectory = true
            })
            {
                string downloads = Path.Combine(root, "llama");
                if (Directory.Exists(downloads)) dialog.InitialDirectory = downloads;
                if (dialog.ShowDialog(this) != DialogResult.OK) return;
                string path = dialog.FileName;
                Run(async () =>
                {
                    SetStatus("공식 배포 정보를 확인하고 런타임 ZIP을 가져오고 있습니다.");
                    await Task.Run(() =>
                    {
                        string relative;
                        settings.RuntimeFiles = Artifacts.ImportRuntime(path, root, out relative);
                        settings.RuntimeDir = relative;
                    });
                    runtimePath.Text = settings.RuntimeDir;
                    SetStatus("런타임을 등록했습니다.");
                });
            }
        }

        void ShowModelDownloads()
        {
            var selections = new List<ModelDownload>();
            using (var dialog = new Form())
            {
                var layout = Ui.Layout(1);
                Ui.SetupDialog(dialog, "GGUF 모델 다운로드", new Size(570, 250), layout);
                var choices = new CheckedListBox { Dock = DockStyle.Fill, CheckOnClick = true, IntegralHeight = false };
                choices.Items.AddRange(ModelDownload.Catalog);
                layout.RowStyles.Add(new RowStyle(SizeType.AutoSize));
                layout.RowStyles.Add(new RowStyle(SizeType.Percent, 100));
                layout.Controls.Add(Ui.Label("저사양용 GGUF 목록 (여러 개 선택 가능)"), 0, 0);
                layout.Controls.Add(choices, 0, 1);
                var confirm = Ui.AddDialogButtons(dialog, layout);
                confirm.Enabled = false;
                choices.ItemCheck += (sender, args) => confirm.Enabled =
                    choices.CheckedItems.Count + (args.NewValue == CheckState.Checked ? 1 : -1) > 0;
                if (dialog.ShowDialog(this) != DialogResult.OK) return;
                foreach (ModelDownload selected in choices.CheckedItems) selections.Add(selected);
            }

            Run(async () =>
            {
                string folder = Artifacts.Folder(root, settings.ModelsDir, true);
                int budget = (int)memory.Value;
                SetStatus("GGUF 다운로드 및 검증을 준비하고 있습니다.");
                using (var cancellation = new CancellationTokenSource())
                {
                    EventHandler cancel = (sender, args) => { cancelDownload.Enabled = false; cancellation.Cancel(); };
                    cancelDownload.Enabled = true;
                    cancelDownload.Visible = true;
                    cancelDownload.Click += cancel;
                    try
                    {
                        selections.RemoveAll(selected => settings.Models.Exists(selected.IsRegistered));
                        if (selections.Count == 0)
                        {
                            SetStatus("선택한 모델이 이미 등록되어 있습니다.");
                            return;
                        }
                        var ids = new HashSet<string>(StringComparer.Ordinal);
                        foreach (Model model in settings.Models) ids.Add(model.Id);
                        foreach (ModelDownload selected in selections)
                            if (!ids.Add(selected.Id))
                                throw new InvalidDataException("모델 ID가 이미 있습니다. 기존 모델의 ID를 바꾼 뒤 다시 시도하세요.\n" + selected.Id);
                        if (ids.Count > 32)
                            throw new InvalidDataException("모델은 최대 32개 등록할 수 있습니다.");

                        int completed = 0;
                        foreach (ModelDownload selected in selections)
                        {
                            cancellation.Token.ThrowIfCancellationRequested();
                            if (settings.Models.Exists(selected.IsRegistered)) continue;
                            SetStatus(selected.Id + " 다운로드를 준비하고 있습니다.");
                            var progress = new Progress<int>(percent =>
                            {
                                if (cancelDownload.Enabled && cancelDownload.Visible)
                                    SetStatus(selected.Id + " 다운로드 및 검증 중 (" + percent + "%)");
                            });
                            Model model = await Task.Run(() => selected.Fetch(folder, budget, progress, cancellation.Token));
                            settings.Models.Add(model);
                            completed++;
                            RefreshModels(settings.Models.Count - 1);
                        }
                        SetStatus(completed + "개 모델을 등록했습니다. 설정 저장을 누르면 디스크에 반영됩니다.");
                    }
                    catch (OperationCanceledException)
                    {
                        if (!cancellation.IsCancellationRequested) throw;
                            SetStatus("다운로드를 취소했습니다. 완료된 모델은 목록에서 확인할 수 있습니다.");
                    }
                    finally
                    {
                        cancelDownload.Click -= cancel;
                        cancelDownload.Visible = false;
                    }
                }
            });
        }

        void ShowLocalModels()
        {
            Run(async () =>
            {
                string folder = Artifacts.Folder(root, settings.ModelsDir, true);
                string[] paths;
                using (var dialog = new OpenFileDialog
                {
                    Title = "로컬 GGUF 모델 선택",
                    Filter = FileInput.GgufFilter,
                    InitialDirectory = folder,
                    Multiselect = true,
                    CheckFileExists = true,
                    RestoreDirectory = true
                })
                {
                    if (dialog.ShowDialog(this) != DialogResult.OK) return;
                    paths = dialog.FileNames;
                }
                if (paths.Length > 32 - settings.Models.Count)
                    throw new InvalidDataException("모델은 최대 32개 등록할 수 있습니다.");
                int budgetMiB = (int)memory.Value;
                foreach (string path in paths)
                {
                    string stem = Artifacts.ModelId(path);
                    string id = stem;
                    for (int suffix = 2; settings.Models.Exists(item => item.Id == id); suffix++)
                        id = stem + "-" + suffix;
                    var model = new Model { Id = id };
                    SetStatus(Path.GetFileName(path) + " 파일을 등록하고 있습니다.");
                    model.Weights = await Task.Run(() =>
                    {
                        long budget = ((long)budgetMiB - model.Overhead) * 1024 * 1024;
                        return Artifacts.ImportModel(path, null, folder, ref budget);
                    });
                    settings.Models.Add(model);
                    RefreshModels(settings.Models.Count - 1);
                }
                SetStatus(paths.Length + "개 모델을 등록했습니다. 편집에서 실행 장치와 응답 옵션을 바꿀 수 있습니다.");
            });
        }

        void ShowModelEditor(int index)
        {
            try
            {
                string modelFolder = Artifacts.Folder(root, settings.ModelsDir, true);
                using (var editor = new ModelEditor(settings.Models[index], modelFolder))
                {
                    if (editor.ShowDialog(this) != DialogResult.OK) return;
                    Model model = editor.ReadModel();
                    string weights = editor.Weights.Path.Text;
                    string weightsDigest = editor.Weights.RegisteredDigest;
                    string projector = editor.Projector.Path.Text;
                    string projectorDigest = editor.Projector.RegisteredDigest;
                    int budgetMiB = (int)memory.Value;
                    Run(async () =>
                    {
                        int existing = settings.Models.FindIndex(item => item.Id == model.Id);
                        if (!Artifacts.ValidName(model.Id) || (existing >= 0 && existing != index))
                            throw new InvalidDataException("모델 ID에 영문, 숫자, 점, 밑줄, 하이픈을 사용하세요. ID는 고유해야 합니다.");
                        SetStatus("GGUF 파일을 검증하고 있습니다.");
                        await Task.Run(() =>
                        {
                            long budget = ((long)budgetMiB - model.Overhead) * 1024 * 1024;
                            model.Weights = Artifacts.ImportModel(weights, weightsDigest, modelFolder, ref budget);
                            if (!String.IsNullOrWhiteSpace(projector))
                                model.Projector = Artifacts.ImportModel(projector, projectorDigest, modelFolder, ref budget);
                        });
                        settings.Models[index] = model;
                        RefreshModels(index);
                        SetStatus("모델을 등록했습니다. 설정 저장을 누르면 디스크에 반영됩니다.");
                    });
                }
            }
            catch (Exception exception) { ShowError(exception); }
        }

        void CaptureLimits()
        {
            settings.Port = (int)port.Value;
            settings.MemoryMiB = (int)memory.Value;
            settings.MaxLoaded = (int)maxLoaded.Value;
        }

        string StageConfig()
        {
            if (settings.Models.Count == 0 || !settings.RuntimeFiles.ContainsKey("llama-server.exe"))
                throw new InvalidOperationException("런타임과 모델을 먼저 등록하세요.");
            if (!File.Exists(ServerExe))
                throw new FileNotFoundException("Rust 실행 파일이 없습니다. 프로젝트 폴더에서 cargo build --release --locked를 실행해 주세요.");
            CaptureLimits();
            string path = Path.Combine(root, "serve." + Guid.NewGuid().ToString("N") + ".tmp");
            try { settings.Write(path); return path; }
            catch { File.Delete(path); throw; }
        }

        ProcessStartInfo ServerInfo(string arguments)
        {
            var info = new ProcessStartInfo(ServerExe, arguments)
            {
                WorkingDirectory = root, UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardOutput = true, RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8
            };
            info.EnvironmentVariables.Remove("LIGHT_LLM_API_KEY");
            return info;
        }

        async Task SaveSettings()
        {
            string path = StageConfig();
            try
            {
                SetStatus("런타임과 모델을 검증하고 있습니다. 큰 모델은 시간이 걸릴 수 있습니다.");
                await Task.Run(() =>
                {
                    using (var check = Process.Start(ServerInfo("--check \"" + path + "\"")))
                    {
                        var output = check.StandardOutput.ReadToEndAsync();
                        var error = check.StandardError.ReadToEndAsync();
                        check.WaitForExit();
                        Task.WaitAll(output, error);
                        if (check.ExitCode != 0) throw new InvalidDataException(error.Result.Trim());
                    }
                    if (File.Exists(ConfigPath))
                    {
                        Artifacts.CheckType(ConfigPath, false);
                        File.Replace(path, ConfigPath, null);
                    }
                    else File.Move(path, ConfigPath);
                });
                SetStatus("serve.json에 설정을 저장했습니다.");
            }
            finally { File.Delete(path); }
        }

        async Task StartServer()
        {
            string path = StageConfig();
            try
            {
                SetStatus("서버가 런타임을 검증하고 있습니다.");
                byte[] bytes = new byte[32];
                using (var rng = RandomNumberGenerator.Create()) rng.GetBytes(bytes);
                string key = Artifacts.Hex(bytes);
                int currentPort = settings.Port;
                server = await Task.Run(() => LaunchServer(path, key, currentPort));
                serverKey = key;
                SetStatus("서버가 실행 중입니다. 첫 채팅 요청에서 모델을 불러옵니다.");
            }
            finally { File.Delete(path); }
        }

        Process LaunchServer(string path, string key, int currentPort)
        {
            var info = ServerInfo("\"" + path + "\"");
            info.EnvironmentVariables["LIGHT_LLM_API_KEY"] = key;
            var process = new Process { StartInfo = info };
            var errors = new StringBuilder();
            var ready = new TaskCompletionSource<bool>();
            string expected = "Listening on http://127.0.0.1:" + currentPort + "/v1";
            process.ErrorDataReceived += (sender, args) =>
            {
                if (args.Data == expected) ready.TrySetResult(true);
                else if (args.Data == null) ready.TrySetResult(false);
                else lock (errors) { if (errors.Length < 4096) errors.AppendLine(args.Data); }
            };
            bool started = false;
            try
            {
                started = process.Start();
                if (!started) throw new IOException("서버 프로세스를 시작할 수 없습니다.");
                process.BeginErrorReadLine();
                process.BeginOutputReadLine();
                if (!ready.Task.Wait(TimeSpan.FromMinutes(2)) || !ready.Task.Result)
                {
                    lock (errors)
                        throw new IOException(errors.Length == 0 ? "서버가 준비되기 전에 종료되었거나 응답 시간이 초과되었습니다." : errors.ToString().Trim());
                }
                return process;
            }
            catch
            {
                try
                {
                    if (started && !process.HasExited) { process.Kill(); process.WaitForExit(); }
                }
                finally { process.Dispose(); }
                throw;
            }
            finally { info.EnvironmentVariables.Remove("LIGHT_LLM_API_KEY"); }
        }

        async Task StopServer()
        {
            Process running = server;
            if (running == null) return;
            SetStatus("서버와 모델 워커를 종료하고 있습니다.");
            string key = serverKey;
            int currentPort = settings.Port;
            bool exited = await Task.Run(() =>
            {
                try
                {
                    if (!running.HasExited)
                    {
                        var request = (HttpWebRequest)WebRequest.Create("http://127.0.0.1:" + currentPort + "/shutdown");
                        request.Proxy = null;
                        request.AllowAutoRedirect = false;
                        request.Timeout = 2500;
                        request.Method = "POST";
                        request.ContentLength = 0;
                        request.Headers[HttpRequestHeader.Authorization] = "Bearer " + key;
                        using (request.GetResponse()) { }
                    }
                }
                catch (WebException)
                {
                    if (!running.WaitForExit(1000)) throw;
                }
                return running.WaitForExit(2000);
            });
            if (exited) FinishServer("서버를 종료했습니다.");
            else SetStatus("서버가 남은 요청을 정리하는 중입니다.");
        }

        void FinishServer(string message)
        {
            server.Dispose();
            server = null;
            serverKey = null;
            RefreshActions();
            SetStatus(message);
        }

        void OnClosing(object sender, FormClosingEventArgs args)
        {
            if (args.CloseReason == CloseReason.WindowsShutDown) return;
            if (busy) { args.Cancel = true; return; }
            if (server == null) return;
            args.Cancel = true;
            closeWhenStopped = true;
            Run(StopServer);
        }
    }

    sealed class ModelEditor : Form
    {
        public readonly FileInput Weights = new FileInput("GGUF 모델");
        public readonly FileInput Projector = new FileInput("프로젝터 (선택)");
        readonly TextBox id = new TextBox { Width = 205, MaxLength = 160 };
        readonly ComboBox template = Ui.Choices("auto", "chatml", "llama2", "llama3", "gemma", "deepseek3", "phi3", "phi4", "mistral-v7", "smolvlm");
        readonly ComboBox device = Ui.Choices("CPU", "CPU + GPU 자동", "CPU + GPU 수동", "GPU 최대 사용");
        static readonly string[] Devices = { "cpu", "auto", "hybrid", "gpu" };
        readonly ComboBox cache = Ui.Choices("f16", "q8_0", "q4_0");
        readonly NumericUpDown context = Ui.Number(256, 32768);
        readonly NumericUpDown threads = Ui.Number(1, 64);
        readonly NumericUpDown overhead = Ui.Number(64, 1048575);
        readonly NumericUpDown gpuLayers = Ui.Number(1, 512);
        readonly NumericUpDown vramReserve = Ui.Number(0, 65536);
        readonly CheckBox cacheOnCpu = Option("KV 캐시를 RAM에 유지");
        readonly NumericUpDown maxTokens = Ui.Number(1, 8192);
        readonly NumericUpDown maxTokensLimit = Ui.Number(1, 8192);
        readonly CheckBox useTemperature = Option("온도 (temperature)");
        readonly NumericUpDown temperature = SamplingNumber(2);
        readonly CheckBox useTopP = Option("누적 확률 (top_p)");
        readonly NumericUpDown topP = SamplingNumber(1);

        public ModelEditor(Model model, string folder)
        {
            var layout = Ui.Layout(1);
            Ui.SetupDialog(this, "모델 설정", new Size(690, 505), layout);
            layout.Controls.Add(Ui.Row(Ui.Label("모델 ID"), id, Ui.Label("채팅 템플릿"), template), 0, 0);
            layout.Controls.Add(Weights.Panel, 0, 1);
            layout.Controls.Add(Projector.Panel, 0, 2);
            device.Width = 132;
            var hardware = Group(layout, "하드웨어 및 메모리");
            hardware.Controls.Add(Ui.Row(Ui.Label("실행 장치"), device, Ui.Label("KV 캐시 형식"), cache, cacheOnCpu));
            hardware.Controls.Add(Ui.Row(Ui.Label("GPU 레이어"), gpuLayers, Ui.Label("남겨 둘 VRAM (MiB)"), vramReserve));
            hardware.Controls.Add(Ui.Row(Ui.Label("컨텍스트"), context, Ui.Label("CPU 스레드"), threads,
                Ui.Label("추가 예산 (MiB)"), overhead));
            var placementHelp = Ui.Label("");
            hardware.Controls.Add(placementHelp);

            var generation = Group(layout, "응답 생성");
            generation.Controls.Add(Ui.Row(Ui.Label("기본 max_tokens"), maxTokens, Ui.Label("요청별 출력 상한"), maxTokensLimit));
            generation.Controls.Add(Ui.Row(useTemperature, temperature, useTopP, topP));
            generation.Controls.Add(Ui.Label("API 요청 값이 우선합니다. 체크를 끄면 온도는 0.1, top_p는 런타임 기본값을 사용합니다."));
            var validationError = Ui.Label("");
            validationError.ForeColor = Color.Firebrick;
            validationError.MaximumSize = new Size(650, 0);
            validationError.Visible = false;
            layout.Controls.Add(validationError);
            Ui.AddDialogButtons(this, layout);
            FormClosing += (sender, args) =>
            {
                if (DialogResult != DialogResult.OK) return;
                bool invalid = maxTokens.Value >= context.Value || maxTokens.Value > maxTokensLimit.Value;
                validationError.Text = "기본 max_tokens는 컨텍스트보다 작고 요청 상한 이하여야 합니다.";
                validationError.Visible = invalid;
                args.Cancel = invalid;
            };
            id.Text = model.Id;
            template.SelectedItem = model.Template;
            device.SelectedIndex = Array.IndexOf(Devices, model.Device);
            cache.SelectedItem = model.Cache;
            if (template.SelectedIndex < 0 || device.SelectedIndex < 0 || cache.SelectedIndex < 0)
                throw new InvalidDataException("지원하지 않는 템플릿, 장치 또는 KV 캐시 설정입니다.");
            context.Value = model.Context;
            threads.Value = model.Threads;
            overhead.Value = model.Overhead;
            gpuLayers.Value = model.GpuLayers ?? 8;
            vramReserve.Value = model.VramReserveMiB ?? 1024;
            cacheOnCpu.Checked = model.CacheOnCpu;
            Action updatePlacement = () =>
            {
                gpuLayers.Enabled = device.SelectedIndex == 2;
                vramReserve.Enabled = device.SelectedIndex == 1;
                cacheOnCpu.Enabled = device.SelectedIndex != 0;
                placementHelp.Text = new[]
                {
                    "CPU와 시스템 RAM을 사용합니다.",
                    "사용 가능한 VRAM에 맞춰 배치합니다. 시작에 실패하면 CPU로 다시 시도합니다.",
                    "지정한 수만큼 GPU에 올리고 나머지 레이어는 CPU에서 실행합니다.",
                    "가능한 모든 레이어를 GPU에 올리도록 요청합니다."
                }[device.SelectedIndex];
            };
            updatePlacement();
            device.SelectedIndexChanged += (sender, args) => updatePlacement();
            if (model.Generation == null) throw new InvalidDataException("응답 생성 설정이 올바르지 않습니다.");
            maxTokens.Value = model.Generation.MaxTokens;
            maxTokensLimit.Value = model.Generation.MaxTokensLimit;
            SetSampling(useTemperature, temperature, model.Generation.Temperature, 0.1m);
            SetSampling(useTopP, topP, model.Generation.TopP, 0.95m);
            Weights.Set(model.Weights, folder);
            Projector.Set(model.Projector, folder);
            Projector.AddClear();
        }

        public Model ReadModel()
        {
            return new Model
            {
                Id = id.Text.Trim(), Template = (string)template.SelectedItem, Device = Devices[device.SelectedIndex],
                GpuLayers = device.SelectedIndex == 2 ? (int?)gpuLayers.Value : null,
                VramReserveMiB = device.SelectedIndex == 1 ? (int?)vramReserve.Value : null,
                CacheOnCpu = device.SelectedIndex != 0 && cacheOnCpu.Checked,
                Cache = (string)cache.SelectedItem, Context = (int)context.Value,
                Threads = (int)threads.Value, Overhead = (int)overhead.Value,
                Generation = new Generation
                {
                    MaxTokens = (int)maxTokens.Value, MaxTokensLimit = (int)maxTokensLimit.Value,
                    Temperature = useTemperature.Checked ? (decimal?)temperature.Value : null,
                    TopP = useTopP.Checked ? (decimal?)topP.Value : null
                }
            };
        }

        static TableLayoutPanel Group(TableLayoutPanel parent, string title)
        {
            var content = Ui.Layout(1);
            content.AutoSize = true;
            var group = new GroupBox { Text = title, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Dock = DockStyle.Top };
            group.Controls.Add(content);
            parent.Controls.Add(group);
            return content;
        }

        static CheckBox Option(string label)
        {
            return new CheckBox { Text = label, AutoSize = true, Margin = new Padding(6, 9, 4, 4) };
        }

        static NumericUpDown SamplingNumber(int maximum)
        {
            var input = Ui.Number(0, maximum);
            input.DecimalPlaces = 3;
            input.Increment = 0.05m;
            return input;
        }

        static void SetSampling(CheckBox toggle, NumericUpDown input, decimal? value, decimal suggestion)
        {
            toggle.Checked = value.HasValue;
            input.Enabled = toggle.Checked;
            input.Value = value ?? suggestion;
            toggle.CheckedChanged += (sender, args) => input.Enabled = toggle.Checked;
        }
    }

    sealed class FileInput
    {
        public const string GgufFilter = "GGUF 파일 (*.gguf)|*.gguf";
        public readonly TableLayoutPanel Panel = Ui.Layout(4);
        public readonly TextBox Path = new TextBox { ReadOnly = true, Dock = DockStyle.Fill };
        public string RegisteredDigest { get; private set; }

        public FileInput(string label)
        {
            Panel.AutoSize = true;
            Panel.Margin = new Padding(0, 5, 0, 7);
            Panel.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 123));
            Panel.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            Panel.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            Panel.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            Panel.Controls.Add(Ui.Label(label), 0, 0);
            Panel.Controls.Add(Path, 1, 0);
            Path.Margin = new Padding(3, 8, 3, 3);
            var browse = Ui.Button("찾아보기");
            browse.Click += (sender, args) =>
            {
                using (var dialog = new OpenFileDialog { Filter = GgufFilter, CheckFileExists = true, RestoreDirectory = true })
                {
                    var owner = Panel.FindForm();
                    if (dialog.ShowDialog(owner) != DialogResult.OK ||
                        String.Equals(Path.Text, dialog.FileName, StringComparison.OrdinalIgnoreCase)) return;
                    RegisteredDigest = null;
                    Path.Text = dialog.FileName;
                }
            };
            Panel.Controls.Add(browse, 2, 0);
        }

        public void Set(Artifact artifact, string folder)
        {
            if (artifact == null) return;
            if (!Artifacts.ValidName(artifact.File)) throw new InvalidDataException("설정에 잘못된 GGUF 파일 이름이 있습니다.");
            Path.Text = System.IO.Path.Combine(folder, artifact.File);
            RegisteredDigest = artifact.Hash;
        }

        public void AddClear()
        {
            var clear = Ui.Button("비우기");
            clear.Click += (sender, args) => { Path.Clear(); RegisteredDigest = null; };
            Panel.Controls.Add(clear, 3, 0);
        }
    }

    static class Ui
    {
        public static TableLayoutPanel Layout(int columns)
        {
            return new TableLayoutPanel { ColumnCount = columns, Dock = DockStyle.Fill, Margin = Padding.Empty };
        }

        public static FlowLayoutPanel Row(params Control[] controls)
        {
            var row = new FlowLayoutPanel { AutoSize = true, Dock = DockStyle.Fill, WrapContents = false, Margin = Padding.Empty };
            row.Controls.AddRange(controls);
            return row;
        }

        public static Label Label(string text)
        {
            return new Label { Text = text, AutoSize = true, Margin = new Padding(2, 10, 5, 4) };
        }

        public static Button Button(string text)
        {
            return new Button { Text = text, AutoSize = true, Height = 31, Padding = new Padding(5, 0, 5, 0) };
        }

        public static NumericUpDown Number(int minimum, int maximum)
        {
            return new NumericUpDown { Minimum = minimum, Maximum = maximum, Width = 78, Margin = new Padding(3, 6, 8, 3) };
        }

        public static ComboBox Choices(params string[] choices)
        {
            var box = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Width = 99, Margin = new Padding(3, 6, 8, 3) };
            box.Items.AddRange(choices);
            return box;
        }

        public static void SetupDialog(Form dialog, string title, Size size, TableLayoutPanel layout)
        {
            dialog.Text = title;
            dialog.ClientSize = size;
            dialog.FormBorderStyle = FormBorderStyle.FixedDialog;
            dialog.StartPosition = FormStartPosition.CenterParent;
            dialog.AutoScaleMode = AutoScaleMode.Dpi;
            dialog.Font = new Font("Malgun Gothic", 9f);
            dialog.MinimizeBox = false;
            dialog.MaximizeBox = false;
            dialog.ShowInTaskbar = false;
            layout.Padding = new Padding(14);
            dialog.Controls.Add(layout);
        }

        public static Button AddDialogButtons(Form dialog, TableLayoutPanel layout)
        {
            var ok = Button("확인");
            var cancel = Button("취소");
            ok.DialogResult = DialogResult.OK;
            cancel.DialogResult = DialogResult.Cancel;
            dialog.AcceptButton = ok;
            dialog.CancelButton = cancel;
            var row = Row(cancel, ok);
            row.FlowDirection = FlowDirection.RightToLeft;
            row.Dock = DockStyle.Bottom;
            layout.Controls.Add(row);
            return ok;
        }
    }
}
