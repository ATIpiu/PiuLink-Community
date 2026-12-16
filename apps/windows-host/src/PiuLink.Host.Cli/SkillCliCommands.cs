using System.Reflection;
using System.Text;
using System.Text.Json;

internal static class SkillCliCommands
{
    private const string ResourceName = "piulink-diagnose.SKILL.md";
    private const string SkillFolderName = "piulink-diagnose";
    private const string SkillFileName = "SKILL.md";

    private static readonly (string Name, string RelativeDir)[] AgentTargets =
    [
        ("agents", Path.Combine(".agents", "skills")),
        ("claude", Path.Combine(".claude", "skills")),
        ("codex", Path.Combine(".codex", "skills")),
        ("cursor", Path.Combine(".cursor", "skills")),
    ];

    public static int Run(string[] args)
    {
        var json = args.Any(a => string.Equals(a, "--json", StringComparison.OrdinalIgnoreCase));
        var positional = args.Where(a => !a.StartsWith('-')).ToArray();
        var sub = positional.Length > 0 ? positional[0].ToLowerInvariant() : "show";

        return sub switch
        {
            "show" => Show(),
            "status" => Status(json),
            "install" => Install(args, json),
            _ => InvalidUsage(),
        };
    }

    private static int InvalidUsage()
    {
        Console.Error.WriteLine("Usage: piulink-host skill <show|status|install> [--agent claude|codex|cursor|agents|all] [--path DIR] [--json]");
        return 64;
    }

    private static string LoadEmbeddedSkill()
    {
        using var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream(ResourceName)
            ?? throw new InvalidOperationException($"Embedded skill resource '{ResourceName}' not found.");
        using var reader = new StreamReader(stream, Encoding.UTF8);
        return reader.ReadToEnd();
    }

    private static int Show()
    {
        Console.Write(LoadEmbeddedSkill());
        return 0;
    }

    private static int Status(bool json)
    {
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        var embedded = LoadEmbeddedSkill();
        var items = AgentTargets.Select(t =>
        {
            var path = Path.Combine(home, t.RelativeDir, SkillFolderName, SkillFileName);
            var exists = File.Exists(path);
            var upToDate = exists && string.Equals(File.ReadAllText(path, Encoding.UTF8), embedded, StringComparison.Ordinal);
            return new { agent = t.Name, path, installed = exists, upToDate };
        }).ToArray();

        if (json)
        {
            Console.WriteLine(JsonSerializer.Serialize(new { skill = SkillFolderName, targets = items }, new JsonSerializerOptions { WriteIndented = true }));
        }
        else
        {
            foreach (var item in items)
            {
                var state = !item.installed ? "not-installed" : item.upToDate ? "up-to-date" : "outdated";
                Console.WriteLine($"{item.agent}\t{state}\t{item.path}");
            }
        }
        return 0;
    }

    private static int Install(string[] args, bool json)
    {
        string? agentFilter = null;
        string? customPath = null;

        for (var i = 0; i < args.Length; i++)
        {
            if (string.Equals(args[i], "--agent", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length)
            {
                agentFilter = args[++i].ToLowerInvariant();
            }
            else if (string.Equals(args[i], "--path", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length)
            {
                customPath = args[++i];
            }
        }

        var content = LoadEmbeddedSkill();
        var targets = new List<(string Agent, string Path)>();

        if (!string.IsNullOrWhiteSpace(customPath))
        {
            targets.Add(("custom", Path.Combine(customPath, SkillFolderName, SkillFileName)));
        }
        else
        {
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            var selected = string.IsNullOrWhiteSpace(agentFilter) || agentFilter == "all"
                ? AgentTargets
                : AgentTargets.Where(t => t.Name == agentFilter).ToArray();

            if (selected.Length == 0)
            {
                return InvalidUsage();
            }

            foreach (var t in selected)
            {
                targets.Add((t.Name, Path.Combine(home, t.RelativeDir, SkillFolderName, SkillFileName)));
            }
        }

        var installed = new List<object>();
        foreach (var (agent, path) in targets)
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, content, new UTF8Encoding(false));
            installed.Add(new { agent, path });
        }

        if (json)
        {
            Console.WriteLine(JsonSerializer.Serialize(new { skill = SkillFolderName, installed }, new JsonSerializerOptions { WriteIndented = true }));
        }
        else
        {
            foreach (var item in targets)
            {
                Console.WriteLine($"Installed {SkillFolderName} ({item.Agent}) -> {item.Path}");
            }
        }
        return 0;
    }
}
