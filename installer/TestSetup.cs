using System;
using System.IO;

static class TestSetup
{
    static void Main()
    {
        var root = Directory.CreateDirectory(Path.Combine("target", "test-install-" + Guid.NewGuid().ToString("N"))).FullName;
        var pending = Path.Combine(root, "pending");
        var app = Path.Combine(root, "app");
        var backup = Path.Combine(root, "backup");
        try {
            foreach (bool update in new[] { false, true }) {
                foreach (bool fail in new[] { true, false }) {
                    if (update) File.WriteAllText(app, "old");
                    File.WriteAllText(pending, "new");
                    string registration = "old";
                    try {
                        Setup.Commit(pending, app, backup, delegate {
                            if (File.ReadAllText(app) != "new") throw new Exception("Missing new app");
                            registration = "new";
                            if (fail) throw new InvalidOperationException("Simulated camera failure");
                            return "ok";
                        }, delegate { registration = "old"; });
                        if (fail) throw new Exception("Missing failure");
                    } catch (InvalidOperationException) { if (!fail) throw; }
                    if (File.Exists(app) != (!fail || update) ||
                        (File.Exists(app) && File.ReadAllText(app) != registration) ||
                        registration != (fail ? "old" : "new")) throw new Exception("Incorrect rollback");
                    File.Delete(app);
                    File.Delete(backup);
                }
            }
            Console.WriteLine("Install and update, success and rollback: OK");
        } finally {
            File.Delete(app);
            File.Delete(backup);
            File.Delete(pending);
            Directory.Delete(root);
        }
    }
}
