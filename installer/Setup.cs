using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

static class Setup
{
    const string Title = "my-devices · Virtual Kiyo";
    const string Com = @"SOFTWARE\Classes\CLSID\{E4BE680D-13F3-4B56-82C4-1579F268B902}";
    const string Server = Com + @"\InprocServer32";
    static readonly string Root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "my-devices");
    static readonly string Camera = Path.Combine(Root, "Camera");

    static Stream Resource(string name)
    {
        return Assembly.GetExecutingAssembly().GetManifestResourceStream(name);
    }

    static string Hash(Stream stream)
    {
        using (stream)
        using (var sha = SHA256.Create())
            return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "");
    }

    static void Extract(string name, string path)
    {
        using (var input = Resource(name))
        using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write))
            input.CopyTo(output);
        if (Hash(File.OpenRead(path)) != Hash(Resource(name)))
            throw new IOException("Ошибка проверки файла " + path);
    }

    static void DirectoryForSetup(string path)
    {
        Directory.CreateDirectory(path);
        if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
            throw new IOException("Папка установки перенаправлена: " + path);
    }

    static int Run(string path, string args, out string result)
    {
        var start = new ProcessStartInfo(path, args) {
            WorkingDirectory = Path.GetDirectoryName(path),
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true
        };
        using (var p = Process.Start(start)) {
            result = p.StandardOutput.ReadToEnd().Trim();
            p.WaitForExit();
            return p.ExitCode;
        }
    }

    static void Runtime(string stage)
    {
        string exe = Path.Combine(stage, "vc_redist.x64.exe");
        Extract("vc", exe);
        var wanted = Version.Parse(FileVersionInfo.GetVersionInfo(exe).FileVersion);
        bool ready = true;
        foreach (var lib in new [] {"msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"}) {
            var path = Path.Combine(Environment.SystemDirectory, lib);
            Version actual;
            if (!File.Exists(path) || !Version.TryParse(FileVersionInfo.GetVersionInfo(path).FileVersion, out actual)
                || actual < wanted) ready = false;
        }
        if (ready) return;
        string result;
        int code = Run(exe, "/install /passive /norestart", out result);
        if (code == 3010) throw new Exception("Перезагрузи Windows и запусти установщик ещё раз.");
        if (code != 0) throw new Exception("Установка Visual C++ завершилась с кодом " + code);
    }

    static string CurrentServer()
    {
        using (var cls = Registry.LocalMachine.OpenSubKey(Com)) {
            if (cls == null) return null;
            using (var key = cls.OpenSubKey("InprocServer32")) {
                string value = key == null ? null : key.GetValue("") as string;
                if (String.IsNullOrEmpty(value) ||
                    !String.Equals(Path.GetDirectoryName(value), Camera, StringComparison.OrdinalIgnoreCase) ||
                    !System.Text.RegularExpressions.Regex.IsMatch(Path.GetFileName(value), @"^kiyo-[0-9a-fA-F]{64}\.dll$") ||
                    (string)key.GetValue("ThreadingModel") != "Both")
                    throw new Exception("Неизвестная регистрация COM. Установка остановлена.");
                return value;
            }
        }
    }

    static void Register(string dll, string prior)
    {
        if (dll == null) {
            Registry.LocalMachine.DeleteSubKey(Server, false);
            Registry.LocalMachine.DeleteSubKey(Com, false);
            return;
        }
        using (var key = Registry.LocalMachine.CreateSubKey(Server)) {
            key.SetValue("ThreadingModel", "Both");
            if (prior == null) key.DeleteValue("Previous", false);
            else key.SetValue("Previous", prior);
            key.SetValue("", dll);
        }
    }

    static string Install(string stage)
    {
        string manager = Path.Combine(stage, "manage-camera.exe");
        Extract("manager", manager);
        string report;
        int check = Run(manager, "inspect", out report);
        if (check != 0 && check != 2)
            throw new Exception("Подключи одну Razer Kiyo (1532:0E03) и проверь доступ к камере в Windows.\n" + report);
        string old = CurrentServer();
        string previous = Registry.GetValue(@"HKEY_LOCAL_MACHINE\" + Server, "Previous", null) as string;
        string dll = Path.Combine(Camera, "kiyo-" + Hash(Resource("camera")) + ".dll");
        string app = Path.Combine(Root, "my-devices.exe");
        string pending = Path.Combine(stage, "my-devices.exe");
        string backup = Path.Combine(stage, "old.exe");
        bool changed = !String.Equals(old, dll, StringComparison.OrdinalIgnoreCase);
        Runtime(stage);
        Extract("app", pending);
        foreach (string name in new[] {"RVM", "MediaPipe", "UltraFace", "ORT"}) {
            var license = Path.Combine(Camera, "LICENSE-" + name + ".txt");
            if (!File.Exists(license)) Extract(name, license);
        }
        if (!File.Exists(dll)) {
            string source = Path.Combine(stage, "kiyo.dll");
            Extract("camera", source);
            File.Move(source, dll);
        }
        if ((File.GetAttributes(dll) & FileAttributes.ReparsePoint) != 0 ||
            Hash(File.OpenRead(dll)) != Hash(Resource("camera")))
            throw new IOException("Проверка DLL камеры не прошла.");
        return Commit(pending, app, backup, delegate {
            if (changed) Register(dll, old);
            int code = Run(manager, "setup", out report);
            if (code == 2) return "Windows ещё переключает интерфейс. Переподключи Kiyo в тот же порт и запусти my-devices.";
            if (code == 3) return "Сохранён прежний выбор оставить физическую Kiyo видимой.";
            if (code == 4) return "Категория камеры изменена, но привязка не завершена. Запусти my-devices для повтора и проверь три выхода.";
            if (code != 0) throw new Exception("Не удалось настроить Virtual Kiyo.\n" + report);
            return "Доступны Virtual Kiyo, Virtual Kiyo 2 и Virtual Kiyo 3.";
        }, delegate { if (changed) Register(old, previous); });
    }

    internal static string Commit(string pending, string app, string backup, Func<string> provision, Action rollback)
    {
        bool replace = File.Exists(app);
        if (replace && (File.GetAttributes(app) & FileAttributes.ReparsePoint) != 0)
            throw new IOException("Путь приложения перенаправлен.");
        if (replace) File.Replace(pending, app, backup);
        else File.Move(pending, app);
        try {
            return provision();
        } catch {
            try { rollback(); }
            finally {
                if (replace) File.Replace(backup, app, null);
                else File.Delete(app);
            }
            throw;
        }
    }

    [STAThread]
    static int Main(string[] args)
    {
        if (args.Length == 1 && args[0] == "--check") {
            foreach (var name in new [] {"manager","vc","app","camera"})
                using (var stream = Resource(name))
                    if (stream == null || stream.Length < 4096 || stream.ReadByte() != 'M' || stream.ReadByte() != 'Z') return 1;
            return 0;
        }
        try {
            var user = WindowsIdentity.GetCurrent();
            if (args.Length == 0) {
                if (MessageBox.Show("Закрой my-devices и видеопотоки. Подключи одну Razer Kiyo.\n\nУстановить my-devices, Visual C++ при необходимости и три выхода Virtual Kiyo для текущего пользователя?\n\nФизическая камера будет скрыта в обычных списках для всех пользователей ПК. Профили сохранятся.", Title,
                    MessageBoxButtons.OKCancel, MessageBoxIcon.Information) != DialogResult.OK) return 0;
                if (!new WindowsPrincipal(user).IsInRole(WindowsBuiltInRole.Administrator)) {
                    var start = new ProcessStartInfo(Application.ExecutablePath, user.User.Value) { UseShellExecute = true, Verb = "runas" };
                    using (var child = Process.Start(start)) { child.WaitForExit(); return child.ExitCode; }
                }
            } else if (args.Length != 1 || args[0] != user.User.Value || !new WindowsPrincipal(user).IsInRole(WindowsBuiltInRole.Administrator))
                throw new Exception("Запусти установку под своей учётной записью администратора.");
            bool first;
            using (var guard = new Mutex(false, @"Global\my-devices-setup", out first)) {
                if (!first) throw new Exception("Установка уже запущена.");
                Mutex dashboard;
                if (Mutex.TryOpenExisting(@"Local\my-devices-dashboard", out dashboard)) {
                    dashboard.Dispose();
                    throw new Exception("Выйди из my-devices через трей и повтори установку.");
                }
                DirectoryForSetup(Root);
                DirectoryForSetup(Camera);
                string stage = Path.Combine(Root, "setup-" + Guid.NewGuid().ToString("N"));
                DirectoryForSetup(stage);
                string message;
                try {
                    message = Install(stage);
                    File.Delete(Path.Combine(stage, "old.exe"));
                }
                finally {
                    foreach (var file in new [] {"manage-camera.exe","vc_redist.x64.exe","my-devices.exe","kiyo.dll"})
                        File.Delete(Path.Combine(stage, file));
                    if (!File.Exists(Path.Combine(stage,"old.exe"))) Directory.Delete(stage);
                }
                string app = Path.Combine(Root, "my-devices.exe");
                try {
                    dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
                    dynamic shortcut = shell.CreateShortcut(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "my-devices.lnk"));
                    shortcut.TargetPath = app;
                    shortcut.WorkingDirectory = Root;
                    shortcut.Save();
                } catch { message += "\nНе удалось создать ярлык в меню «Пуск»."; }
                MessageBox.Show(message + "\n\n" + app, Title);
            }
            return 0;
        } catch (Exception e) {
            MessageBox.Show(e.Message, Title, MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }
}
