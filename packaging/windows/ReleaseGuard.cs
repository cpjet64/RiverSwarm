using System;
using System.IO;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;
using Microsoft.Win32;

internal static class ReleaseGuard
{
    private static readonly Regex Release = new Regex(
        @"\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\z");
    private static readonly string[] RootFiles = {
        "riverswarm.exe", "riverswarm-desktop.exe", "riverswarm-package.json", "riverswarm-package.cat"
    };
    private static readonly string[] UpdaterFiles = { "riverswarm-update.exe" };

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool IsWow64Process2(IntPtr process, out ushort processMachine, out ushort nativeMachine);

    private static bool IsNativeX64()
    {
        ushort processMachine, nativeMachine;
        using (Process self = Process.GetCurrentProcess())
            return IsWow64Process2(self.Handle, out processMachine, out nativeMachine) && nativeMachine == 0x8664;
    }

    private static Match Parse(string version)
    {
        Match match = Release.Match(version);
        if (!match.Success || version.Length > 100) throw new InvalidDataException();
        foreach (string part in match.Groups[4].Value.Split('.'))
            if (Regex.IsMatch(part, @"\A0[0-9]+\z")) throw new InvalidDataException();
        return match;
    }

    private static int IdentifierOrder(string left, string right)
    {
        bool a = Regex.IsMatch(left, @"\A[0-9]+\z");
        bool b = Regex.IsMatch(right, @"\A[0-9]+\z");
        if (a != b) return a ? -1 : 1;
        if (a && left.Length != right.Length) return left.Length.CompareTo(right.Length);
        return String.CompareOrdinal(left, right);
    }

    internal static int Compare(string left, string right)
    {
        Match a = Parse(left), b = Parse(right);
        for (int i = 1; i <= 3; ++i) {
            int order = IdentifierOrder(a.Groups[i].Value, b.Groups[i].Value);
            if (order != 0) return order;
        }
        if (a.Groups[4].Success != b.Groups[4].Success) return a.Groups[4].Success ? -1 : 1;
        string[] parts = a.Groups[4].Value.Split('.'), other = b.Groups[4].Value.Split('.');
        for (int i = 0; i < Math.Min(parts.Length, other.Length); ++i) {
            int order = IdentifierOrder(parts[i], other[i]);
            if (order != 0) return order;
        }
        return parts.Length.CompareTo(other.Length);
    }

    private static bool CheckPath(string path)
    {
        FileAttributes attributes;
        try { attributes = File.GetAttributes(path); }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
        if ((attributes & FileAttributes.ReparsePoint) != 0) throw new IOException();
        return true;
    }

    private static void CheckOwnedFile(string path, bool fresh)
    {
        if (!CheckPath(path)) return;
        if (fresh) throw new IOException();
        if (path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
            using (File.Open(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) {}
    }

    private static void CheckDestination(string directory, bool fresh)
    {
        for (DirectoryInfo d = new DirectoryInfo(directory); d != null; d = d.Parent) CheckPath(d.FullName);
        string updater = Path.Combine(directory, "updater");
        CheckPath(updater);
        foreach (string name in RootFiles)
            CheckOwnedFile(Path.Combine(directory, name), fresh);
        foreach (string name in UpdaterFiles)
            CheckOwnedFile(Path.Combine(updater, name), fresh);
        string menu = Environment.GetFolderPath(Environment.SpecialFolder.Programs);
        if (fresh && CheckPath(Path.Combine(menu, "RiverSwarm.lnk"))) throw new IOException();
    }

    private static void Begin(RegistryKey hive, string path, string directory, string version, string mode)
    {
        using (RegistryKey key = hive.CreateSubKey(path)) {
            string previous = key.GetValue("Version") as string;
            string registered = key.GetValue("Directory") as string;
            bool existing = previous != null && registered != null;
            if ((previous != null || registered != null) && !existing) throw new InvalidDataException();
            if (existing && !DirectoryEquals(registered, directory)) throw new InvalidDataException();
            if (mode == "install" && existing && Compare(version, previous) <= 0 && version != previous)
                throw new InvalidDataException();
            if (mode == "maintain" && (!existing || version != previous)) throw new InvalidDataException();
            CheckDestination(directory, !existing);
            using (RegistryKey flag = key.CreateSubKey("Maintenance", RegistryKeyPermissionCheck.ReadWriteSubTree,
                       RegistryOptions.Volatile)) flag.SetValue("Directory", directory);
        }
        string session = Path.Combine(directory, ".riverswarm-session.lock");
        if (CheckPath(session)) using (File.Open(session, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) {}
    }

    private static bool DirectoryEquals(string left, string right)
    {
        return String.Equals(Path.GetFullPath(left).TrimEnd('\\'), Path.GetFullPath(right).TrimEnd('\\'),
                             StringComparison.OrdinalIgnoreCase);
    }

    private static void End(RegistryKey hive, string path)
    {
        using (RegistryKey key = hive.OpenSubKey(path, true)) {
            if (key == null) return;
            key.DeleteSubKey("Maintenance", false);
            if (key.ValueCount != 0 || key.SubKeyCount != 0) return;
        }
        hive.DeleteSubKey(path, false);
    }

    private static int Main(string[] args)
    {
        try {
            if (args.Length < 2 || args[1] != @"Software\RiverSwarm\Installer")
                return 1;
            using (RegistryKey hive = RegistryKey.OpenBaseKey(RegistryHive.CurrentUser, RegistryView.Registry64)) {
                if (args[0] == "end" && args.Length == 2) End(hive, args[1]);
                else if ((args[0] == "install" || args[0] == "maintain") && args.Length == 5) {
                    string baseDir = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                    string intended = Path.Combine(baseDir, "Programs", args[2]);
                    if (!DirectoryEquals(intended, args[3])) return 1;
                    if (args[0] == "install" && !IsNativeX64()) return 1;
                    Parse(args[4]);
                    Begin(hive, args[1], intended, args[4], args[0]);
                } else return 1;
            }
            return 0;
        } catch { return 1; }
    }
}
