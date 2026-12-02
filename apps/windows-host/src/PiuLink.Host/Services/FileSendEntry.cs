using System.IO;
using System.Text.Json;
using Microsoft.Win32;

namespace PiuLink.Host.Services;

internal static class FileSendEntry
{
    private static string QueuePath => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "PiuLink", "send-queue");
    public static void RemoveLegacyRegistration()
    {
        const string verb = @"Software\Classes\*\shell\PiuLink.Send";
        const string arguments = " --send \"%1\"";
        try
        {
            using var installed = Registry.LocalMachine.OpenSubKey(verb + @"\command");
            if (!string.Equals(installed?.GetValue(null) as string, $"\"{Environment.ProcessPath}\"{arguments}",
                    StringComparison.OrdinalIgnoreCase))
                return;

            using var legacy = Registry.CurrentUser.OpenSubKey(verb + @"\command");
            if (legacy?.GetValue(null) is string command &&
                command.EndsWith("\\PiuLink.Host.exe\"" + arguments, StringComparison.OrdinalIgnoreCase))
                Registry.CurrentUser.DeleteSubKeyTree(verb, throwOnMissingSubKey: false);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Security.SecurityException)
        {
            // The installed verb is still present if the user registry is read-only.
        }
    }
    public static void Enqueue(string[] paths)
    {
        Directory.CreateDirectory(QueuePath);
        var target = Path.Combine(QueuePath, Guid.NewGuid().ToString("N") + ".json");
        var temporary = target + ".tmp";
        try
        {
            File.WriteAllText(temporary, JsonSerializer.Serialize(paths));
            File.Move(temporary, target);
        }
        finally { if (File.Exists(temporary)) File.Delete(temporary); }
    }
    public static string[] Drain()
    {
        if (!Directory.Exists(QueuePath)) return [];
        var result = new List<string>();
        foreach (var file in Directory.GetFiles(QueuePath, "*.json"))
        {
            try { result.AddRange((JsonSerializer.Deserialize<string[]>(File.ReadAllText(file)) ?? []).Where(File.Exists)); File.Delete(file); }
            catch (IOException) { }
            catch (JsonException) { }
        }
        return result.ToArray();
    }
}
