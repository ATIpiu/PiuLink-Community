using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Threading.Tasks;
using System.Windows.Forms;

namespace PiuLinkRemoteAssist
{
    static class Program
    {
        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();

        [STAThread]
        static void Main()
        {
            SetProcessDPIAware();
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.SetUnhandledExceptionMode(UnhandledExceptionMode.CatchException);
            Application.ThreadException += (s, e) =>
            {
                MessageBox.Show("界面运行异常：\r\n" + e.Exception.ToString(), "PiuLink 远程协助错误", MessageBoxButtons.OK, MessageBoxIcon.Error);
            };
            AppDomain.CurrentDomain.UnhandledException += (s, e) =>
            {
                MessageBox.Show("程序未处理异常：\r\n" + Convert.ToString(e.ExceptionObject), "PiuLink 远程协助错误", MessageBoxButtons.OK, MessageBoxIcon.Error);
            };
            Application.Run(new MainForm());
        }
    }

    public class MainForm : Form
    {
        private readonly Label _statusBadge;
        private readonly Label _statusDetail;
        private readonly Label _hostLabel;
        private readonly Button _connectBtn;
        private readonly Button _disconnectBtn;

        private Process _agentProcess;
        private string _tempDir;
        private bool _isConnected;

        public MainForm()
        {
            Text = "PiuLink 远程终端协助";
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            ClientSize = new Size(480, 390);
            BackColor = Color.FromArgb(245, 247, 250);
            Font = new Font("Microsoft YaHei UI", 9.5f, FontStyle.Regular);

            // Header panel
            var header = new Panel
            {
                Dock = DockStyle.Top,
                Height = 76,
                BackColor = Color.FromArgb(18, 28, 45)
            };

            var title = new Label
            {
                Text = "PiuLink 远程终端协助",
                ForeColor = Color.White,
                Font = new Font("Microsoft YaHei UI", 14f, FontStyle.Bold),
                AutoSize = true,
                Location = new Point(24, 14)
            };

            var subtitle = new Label
            {
                Text = "临时交互式终端通道 · 退出即销毁 · 不安装后台服务",
                ForeColor = Color.FromArgb(170, 185, 205),
                Font = new Font("Microsoft YaHei UI", 8.8f, FontStyle.Regular),
                AutoSize = true,
                Location = new Point(26, 44)
            };

            header.Controls.Add(title);
            header.Controls.Add(subtitle);
            Controls.Add(header);

            // Status card
            var statusCard = new Panel
            {
                Location = new Point(24, 94),
                Size = new Size(432, 92),
                BackColor = Color.White
            };
            statusCard.Paint += (s, e) =>
            {
                using (var pen = new Pen(Color.FromArgb(226, 232, 240)))
                {
                    e.Graphics.DrawRectangle(pen, 0, 0, statusCard.Width - 1, statusCard.Height - 1);
                }
            };

            _statusBadge = new Label
            {
                Text = "● 未连接",
                ForeColor = Color.FromArgb(100, 116, 139),
                Font = new Font("Microsoft YaHei UI", 10.5f, FontStyle.Bold),
                AutoSize = true,
                Location = new Point(16, 14)
            };

            bool isAdmin = IsAdministrator();
            _hostLabel = new Label
            {
                Text = string.Format("本机：{0}   |   客户端：{1}（终端为桌面用户权限）",
                    Environment.MachineName,
                    isAdmin ? "UAC 已提权" : "标准用户"),
                ForeColor = Color.FromArgb(71, 85, 105),
                Font = new Font("Microsoft YaHei UI", 8.5f),
                AutoSize = true,
                Location = new Point(16, 42)
            };

            _statusDetail = new Label
            {
                Text = "服务器：47.93.41.226 (TLS 加密通道)",
                ForeColor = Color.FromArgb(100, 116, 139),
                Font = new Font("Microsoft YaHei UI", 8.5f),
                AutoSize = true,
                Location = new Point(16, 64)
            };

            statusCard.Controls.Add(_statusBadge);
            statusCard.Controls.Add(_hostLabel);
            statusCard.Controls.Add(_statusDetail);
            Controls.Add(statusCard);

            // Notice card
            var noticeCard = new Panel
            {
                Location = new Point(24, 200),
                Size = new Size(432, 108),
                BackColor = Color.FromArgb(255, 251, 235)
            };
            noticeCard.Paint += (s, e) =>
            {
                using (var pen = new Pen(Color.FromArgb(253, 230, 138)))
                {
                    e.Graphics.DrawRectangle(pen, 0, 0, noticeCard.Width - 1, noticeCard.Height - 1);
                }
            };

            var noticeTitle = new Label
            {
                Text = "安全与授权说明",
                ForeColor = Color.FromArgb(146, 64, 14),
                Font = new Font("Microsoft YaHei UI", 9.5f, FontStyle.Bold),
                AutoSize = true,
                Location = new Point(14, 10)
            };

            var noticeBody = new Label
            {
                Text = "1. 远程终端（PowerShell / CMD）可查看系统数据并修改系统配置。\r\n" +
                       "2. 点击“开始远程协助”仅建立通道，协助方每次打开终端前，\r\n" +
                       "   本机都会弹出中文确认框，需由您手动点击允许。\r\n" +
                       "3. 点击“立即断开并退出”或关闭窗口后，会话立即终止且不留驻留。",
                ForeColor = Color.FromArgb(120, 53, 15),
                Font = new Font("Microsoft YaHei UI", 8.5f),
                AutoSize = true,
                Location = new Point(14, 34)
            };

            noticeCard.Controls.Add(noticeTitle);
            noticeCard.Controls.Add(noticeBody);
            Controls.Add(noticeCard);

            // Buttons
            _connectBtn = new Button
            {
                Text = "开始远程协助",
                Location = new Point(24, 326),
                Size = new Size(210, 42),
                FlatStyle = FlatStyle.Flat,
                BackColor = Color.FromArgb(37, 99, 235),
                ForeColor = Color.White,
                Font = new Font("Microsoft YaHei UI", 10f, FontStyle.Bold),
                Cursor = Cursors.Hand
            };
            _connectBtn.FlatAppearance.BorderSize = 0;
            _connectBtn.Click += async (s, e) => await StartAssistAsync();

            _disconnectBtn = new Button
            {
                Text = "立即断开并退出",
                Location = new Point(246, 326),
                Size = new Size(210, 42),
                FlatStyle = FlatStyle.Flat,
                BackColor = Color.FromArgb(226, 232, 240),
                ForeColor = Color.FromArgb(51, 65, 85),
                Font = new Font("Microsoft YaHei UI", 10f, FontStyle.Bold),
                Cursor = Cursors.Hand
            };
            _disconnectBtn.FlatAppearance.BorderSize = 0;
            _disconnectBtn.Click += (s, e) =>
            {
                CleanupAgent();
                Close();
            };

            Controls.Add(_connectBtn);
            Controls.Add(_disconnectBtn);

            FormClosing += (s, e) => CleanupAgent();
        }

        private static bool IsAdministrator()
        {
            using (var identity = WindowsIdentity.GetCurrent())
            {
                var principal = new WindowsPrincipal(identity);
                return principal.IsInRole(WindowsBuiltInRole.Administrator);
            }
        }

        private async Task StartAssistAsync()
        {
            if (_isConnected) return;

            _connectBtn.Enabled = false;
            _connectBtn.BackColor = Color.FromArgb(148, 163, 184);
            _statusBadge.Text = "● 正在建立加密通道...";
            _statusBadge.ForeColor = Color.FromArgb(217, 119, 6);
            _statusDetail.Text = "正在初始化临时客户端并连接 47.93.41.226...";

            try
            {
                _tempDir = Path.Combine(Path.GetTempPath(), "PiuLinkAssist-" + Guid.NewGuid().ToString("N").Substring(0, 8));
                Directory.CreateDirectory(_tempDir);

                string agentPath = Path.Combine(_tempDir, "piulink-agent.exe");
                using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("meshagent64.exe"))
                {
                    if (stream == null) throw new InvalidOperationException("缺少内嵌组件 meshagent64.exe");
                    using (var fs = new FileStream(agentPath, FileMode.Create, FileAccess.Write))
                    {
                        await stream.CopyToAsync(fs);
                    }
                }

                var psi = new ProcessStartInfo
                {
                    FileName = agentPath,
                    Arguments = "connect",
                    WorkingDirectory = _tempDir,
                    UseShellExecute = true,
                    WindowStyle = ProcessWindowStyle.Hidden
                };

                _agentProcess = Process.Start(psi);
                _agentProcess.EnableRaisingEvents = true;
                _agentProcess.Exited += (s, e) =>
                {
                    int exitCode = 0;
                    try { exitCode = _agentProcess != null ? _agentProcess.ExitCode : 0; } catch { }
                    if (IsHandleCreated && !IsDisposed)
                    {
                        try
                        {
                            BeginInvoke((Action)(() =>
                            {
                                _isConnected = false;
                                _statusBadge.Text = "● 已断开";
                                _statusBadge.ForeColor = Color.FromArgb(220, 38, 38);
                                _statusDetail.Text = exitCode == 0
                                    ? "协助通道已关闭，未保留任何后台驻留。"
                                    : string.Format("底层通道异常退出（退出码：{0}），未保留任何后台驻留。", exitCode);
                                _connectBtn.Enabled = true;
                                _connectBtn.BackColor = Color.FromArgb(37, 99, 235);
                            }));
                        }
                        catch { }
                    }
                };

                await Task.Delay(3500);
                if (_agentProcess != null && !_agentProcess.HasExited)
                {
                    _isConnected = true;
                    _statusBadge.Text = "● 已连接 · 等待协助人员接入";
                    _statusBadge.ForeColor = Color.FromArgb(22, 163, 74);
                    _statusDetail.Text = "通道已就绪。协助方请求终端时将弹出授权确认窗口。";
                    _disconnectBtn.BackColor = Color.FromArgb(220, 38, 38);
                    _disconnectBtn.ForeColor = Color.White;
                }
            }
            catch (Exception ex)
            {
                _statusBadge.Text = "● 启动失败";
                _statusBadge.ForeColor = Color.FromArgb(220, 38, 38);
                _statusDetail.Text = ex.Message;
                _connectBtn.Enabled = true;
                _connectBtn.BackColor = Color.FromArgb(37, 99, 235);
                CleanupAgent();
            }
        }

        private void CleanupAgent()
        {
            try
            {
                if (_agentProcess != null && !_agentProcess.HasExited)
                {
                    _agentProcess.Kill();
                    _agentProcess.WaitForExit(2000);
                }
            }
            catch { }
            finally
            {
                _agentProcess = null;
            }

            if (!string.IsNullOrEmpty(_tempDir) && Directory.Exists(_tempDir))
            {
                try { Directory.Delete(_tempDir, true); } catch { }
            }
        }
    }
}
