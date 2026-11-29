using PiuLink.Rendezvous;

namespace PiuLink.Host.Linux;

internal sealed class InviteRegistration(string directory)
{
    private string SecretPath => Path.Combine(directory, "invite.key");

    internal bool ConfirmSharing()
    {
        var preference = Path.Combine(directory, "invite-warning-dismissed");
        if (File.Exists(preference)) return true;
        Console.Error.WriteLine("反诈骗提醒：邀请链接用于连接这台电脑。只发给认识的人，勿发到群聊或按陌生客服要求共享。");
        // Preserve the invite command's stdout contract for scripts.
        if (Console.IsInputRedirected || Console.IsOutputRedirected) return true;
        Console.Error.Write("生成链接？[y] 本次继续 / [a] 继续且下次不再提示 / [Enter] 取消：");
        var answer = Console.ReadLine()?.Trim();
        if (string.Equals(answer, "a", StringComparison.OrdinalIgnoreCase))
        {
            Directory.CreateDirectory(directory);
            File.WriteAllText(preference, "1");
            return true;
        }
        return string.Equals(answer, "y", StringComparison.OrdinalIgnoreCase);
    }

    internal async Task<string> EnableAsync(CancellationToken token)
    {
        Directory.CreateDirectory(directory);
        if (!File.Exists(SecretPath))
        {
            var temp = SecretPath + "." + Guid.NewGuid().ToString("N");
            try
            {
                using (var file = new FileStream(temp, new FileStreamOptions {
                    Mode = FileMode.CreateNew, Access = FileAccess.Write,
                    UnixCreateMode = UnixFileMode.UserRead | UnixFileMode.UserWrite
                }))
                using (var writer = new StreamWriter(file))
                    writer.Write(InvitePublisher.NewOwner());
                try { File.Move(temp, SecretPath); }
                catch (IOException) when (File.Exists(SecretPath)) { }
            }
            finally { File.Delete(temp); }
        }
        return (await PublishAsync(token)).Link;
    }

    public void Disable() => File.Delete(SecretPath);

    private async Task<HostInvite> PublishAsync(CancellationToken token) =>
        await InvitePublisher.PublishAsync(await File.ReadAllTextAsync(SecretPath, token), token);

    internal async Task MaintainAsync(CancellationToken token)
    {
        while (!token.IsCancellationRequested)
        {
            if (File.Exists(SecretPath))
            {
                try { await PublishAsync(token); }
                catch (Exception) when (!token.IsCancellationRequested)
                { Console.Error.WriteLine("Invite registration failed. Retrying in 30 seconds."); }
            }
            await Task.Delay(TimeSpan.FromSeconds(30), token);
        }
    }
}
