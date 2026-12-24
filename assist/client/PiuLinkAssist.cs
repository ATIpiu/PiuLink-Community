using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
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

        private readonly object _procLock = new object();
        private Process _agentProcess;
        private string _tempDir;
        private bool _isConnected;

        [DllImport("iphlpapi.dll", SetLastError = true)]
        private static extern uint GetExtendedTcpTable(
            IntPtr pTcpTable,
            ref int dwOutBufLen,
            bool sort,
            int ipVersion,
            int tblClass,
            uint reserved);

        [StructLayout(LayoutKind.Sequential)]
        private struct MibTcpRowOwnerPid
        {
            public uint state;
            public uint localAddr;
            public uint localPort;
            public uint remoteAddr;
            public uint remotePort;
            public int owningPid;
        }

        private static string AssistServerDisplay()
        {
            string env = Environment.GetEnvironmentVariable("PIULINK_ASSIST_SERVER");
            return string.IsNullOrWhiteSpace(env) ? "piulink.atipiu.org" : env.Trim();
        }

        private static bool HasEstablishedRemoteTcp(int pid)
        {
            const int AF_INET = 2;
            const int TCP_TABLE_OWNER_PID_ALL = 5;
            const uint MIB_TCP_STATE_ESTAB = 5;
            if (pid <= 0) return false;

            int size = 0;
            GetExtendedTcpTable(IntPtr.Zero, ref size, false, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0);
            if (size < 4) return false;

            IntPtr buf = Marshal.AllocHGlobal(size);
            try
            {
                if (GetExtendedTcpTable(buf, ref size, false, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) != 0)
                {
                    return false;
                }
                int count = Marshal.ReadInt32(buf);
                int rowSize = Marshal.SizeOf(typeof(MibTcpRowOwnerPid));
                IntPtr rowPtr = IntPtr.Add(buf, 4);
                for (int i = 0; i < count; i++)
                {
                    var row = (MibTcpRowOwnerPid)Marshal.PtrToStructure(rowPtr, typeof(MibTcpRowOwnerPid));
                    if (row.owningPid == pid
                        && row.state == MIB_TCP_STATE_ESTAB
                        && row.remoteAddr != 0
                        && row.remoteAddr != 0x0100007Fu)
                    {
                        return true;
                    }
                    rowPtr = IntPtr.Add(rowPtr, rowSize);
                }
            }
            finally
            {
                Marshal.FreeHGlobal(buf);
            }
            return false;
        }

        private static string CreateProtectedSessionDir()
        {
            string baseRoot = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (string.IsNullOrWhiteSpace(baseRoot))
            {
                baseRoot = Path.GetTempPath();
            }
            string root = Path.Combine(baseRoot, "PiuLinkAssist");
            var sec = new DirectorySecurity();
            sec.SetAccessRuleProtection(true, false);
            var currentUser = WindowsIdentity.GetCurrent().User;
            if (currentUser != null)
            {
                sec.AddAccessRule(new FileSystemAccessRule(
                    currentUser,
                    FileSystemRights.FullControl,
                    InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                    PropagationFlags.None,
                    AccessControlType.Allow));
            }
            sec.AddAccessRule(new FileSystemAccessRule(
                new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null),
                FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None,
                AccessControlType.Allow));
            sec.AddAccessRule(new FileSystemAccessRule(
                new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
                FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None,
                AccessControlType.Allow));

            if (!Directory.Exists(root))
            {
                Directory.CreateDirectory(root, sec);
            }
            else
            {
                SweepStaleSessionDirs(root);
            }

            byte[] rnd = new byte[16];
            using (var rng = new RNGCryptoServiceProvider())
            {
                rng.GetBytes(rnd);
            }
            var sb = new StringBuilder(32);
            foreach (byte b in rnd) sb.Append(b.ToString("x2"));
            string sessionDir = Path.Combine(root, "session-" + sb.ToString());
            Directory.CreateDirectory(sessionDir, sec);
            return sessionDir;
        }

        private static void SweepStaleSessionDirs(string root)
        {
            try
            {
                DateTime cutoff = DateTime.UtcNow.AddHours(-24);
                foreach (string dir in Directory.GetDirectories(root, "session-*"))
                {
                    try
                    {
                        if (Directory.GetCreationTimeUtc(dir) < cutoff)
                        {
                            Directory.Delete(dir, true);
                        }
                    }
                    catch (Exception ex)
                    {
                        Trace.TraceWarning("Sweep stale assist dir {0} failed: {1}", dir, ex.Message);
                    }
                }
            }
            catch (Exception ex)
            {
                Trace.TraceWarning("Enumerate assist root {0} failed: {1}", root, ex.Message);
            }
        }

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
                Text = "服务器：" + AssistServerDisplay() + " (TLS 加密通道)",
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
            _statusDetail.Text = "正在初始化临时客户端并连接 " + AssistServerDisplay() + "...";

            try
            {
                string sessionDir = CreateProtectedSessionDir();
                lock (_procLock)
                {
                    _tempDir = sessionDir;
                }

                string agentPath = Path.Combine(sessionDir, "piulink-agent.exe");
                byte[] expectedHash;
                using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("meshagent64.exe"))
                {
                    if (stream == null) throw new InvalidOperationException("缺少内嵌组件 meshagent64.exe");
                    using (var sha = SHA256.Create())
                    using (var fs = new FileStream(agentPath, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    {
                        byte[] buf = new byte[81920];
                        int read;
                        while ((read = await stream.ReadAsync(buf, 0, buf.Length)) > 0)
                        {
                            sha.TransformBlock(buf, 0, read, null, 0);
                            await fs.WriteAsync(buf, 0, read);
                        }
                        sha.TransformFinalBlock(new byte[0], 0, 0);
                        expectedHash = sha.Hash;
                    }
                }

                byte[] actualHash;
                using (var sha = SHA256.Create())
                using (var verifyFs = new FileStream(agentPath, FileMode.Open, FileAccess.Read, FileShare.Read))
                {
                    actualHash = sha.ComputeHash(verifyFs);
                }
                if (!expectedHash.SequenceEqual(actualHash))
                {
                    throw new InvalidOperationException("临时组件完整性校验失败，已中止启动。");
                }

                var psi = new ProcessStartInfo
                {
                    FileName = agentPath,
                    Arguments = "connect",
                    WorkingDirectory = sessionDir,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    WindowStyle = ProcessWindowStyle.Hidden
                };

                Process proc = Process.Start(psi);
                if (proc == null)
                {
                    throw new InvalidOperationException("无法创建底层协助进程。");
                }
                proc.EnableRaisingEvents = true;
                proc.Exited += (s, e) =>
                {
                    int exitCode = 0;
                    try { exitCode = proc.ExitCode; } catch (Exception ex) { Trace.TraceWarning("Read agent exit code failed: {0}", ex.Message); }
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
                        catch (Exception ex)
                        {
                            Trace.TraceWarning("UI exit notification failed: {0}", ex.Message);
                        }
                    }
                };
                lock (_procLock)
                {
                    _agentProcess = proc;
                }

                int procPid = proc.Id;
                bool connected = false;
                for (int i = 0; i < 60; i++)
                {
                    if (proc.HasExited) break;
                    if (HasEstablishedRemoteTcp(procPid))
                    {
                        connected = true;
                        break;
                    }
                    await Task.Delay(300);
                }

                if (connected && !proc.HasExited)
                {
                    _isConnected = true;
                    _statusBadge.Text = "● 已连接 · 等待协助人员接入";
                    _statusBadge.ForeColor = Color.FromArgb(22, 163, 74);
                    _statusDetail.Text = "通道已就绪。协助方请求终端时将弹出授权确认窗口。";
                    _disconnectBtn.BackColor = Color.FromArgb(220, 38, 38);
                    _disconnectBtn.ForeColor = Color.White;
                }
                else if (!proc.HasExited)
                {
                    _statusBadge.Text = "● 正在等待远端握手...";
                    _statusDetail.Text = "暂未检测到有效 TCP 建连，仍在尝试连接 " + AssistServerDisplay() + "...";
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
            Process proc;
            string tempDir;
            lock (_procLock)
            {
                proc = _agentProcess;
                _agentProcess = null;
                tempDir = _tempDir;
                _tempDir = null;
            }

            if (proc != null)
            {
                try
                {
                    if (!proc.HasExited)
                    {
                        try
                        {
                            string sysDir = Environment.GetFolderPath(Environment.SpecialFolder.System);
                            var tk = new ProcessStartInfo
                            {
                                FileName = Path.Combine(sysDir, "taskkill.exe"),
                                Arguments = "/F /T /PID " + proc.Id,
                                UseShellExecute = false,
                                CreateNoWindow = true
                            };
                            using (var killProc = Process.Start(tk))
                            {
                                if (killProc != null) killProc.WaitForExit(2000);
                            }
                        }
                        catch (Exception ex)
                        {
                            Trace.TraceWarning("taskkill tree failed for PID {0}: {1}", proc.Id, ex.Message);
                        }
                        if (!proc.HasExited)
                        {
                            proc.Kill();
                        }
                        proc.WaitForExit(2000);
                    }
                }
                catch (Exception ex)
                {
                    Trace.TraceWarning("Cleanup agent process failed: {0}", ex.Message);
                }
                finally
                {
                    proc.Dispose();
                }
            }

            if (!string.IsNullOrEmpty(tempDir) && Directory.Exists(tempDir))
            {
                try
                {
                    Directory.Delete(tempDir, true);
                }
                catch (Exception ex)
                {
                    Trace.TraceWarning("Cleanup temp dir {0} failed: {1}", tempDir, ex.Message);
                }
            }
        }
    }
}
