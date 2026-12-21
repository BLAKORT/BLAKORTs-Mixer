using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Net.Http;
using System.Security.Cryptography;
using System.Windows;

namespace AudioMixer;

// One-click update. The running mixer downloads and checks the new version, then starts the new AudioMixer.exe from the
// temp folder with --apply-update. That copy waits until the mixer has closed, swaps the files (keeping the old ones
// aside), starts the updated mixer, and puts the old files back if it does not come up.
// Settings and recordings live elsewhere and are never touched.
public static class Updater
{
    const string Exe = "AudioMixer.exe", BackupName = "old-version";
    const string ReadyEvent = "AudioMixer-update-ready", StartedEvent = "AudioMixer-update-started";
    static readonly string Temp = Path.Combine(Path.GetTempPath(), "BLAKORTs-Mixer-update");
    static string AppFolder => Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);

    // False when the mixer sits in a folder it may not change, e.g. Program Files.
    public static bool CanWriteAppFolder()
    {
        try
        {
            var probe = Path.Combine(AppFolder, ".update-test");
            File.WriteAllText(probe, "");
            File.Delete(probe);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { return false; }
    }

    // Downloads, checks and unpacks the release. Returns the folder with the new version. Throws when anything is off.
    public static async Task<string> DownloadAsync(Release release, IProgress<int> progress)
    {
        if (Directory.Exists(Temp)) Directory.Delete(Temp, recursive: true);
        Directory.CreateDirectory(Temp);
        var zip = Path.Combine(Temp, "update.zip");
        using var http = new HttpClient { Timeout = TimeSpan.FromMinutes(30) };
        http.DefaultRequestHeaders.UserAgent.ParseAdd("BLAKORTs-Mixer");
        using (var response = await http.GetAsync(release.ZipUrl, HttpCompletionOption.ResponseHeadersRead))
        {
            response.EnsureSuccessStatusCode();
            await using var from = await response.Content.ReadAsStreamAsync();
            await using var to = File.Create(zip);
            var buffer = new byte[128 * 1024];
            long done = 0;
            for (int n; (n = await from.ReadAsync(buffer)) > 0;)
            {
                await to.WriteAsync(buffer.AsMemory(0, n));
                done += n;
                progress.Report((int)(done * 100 / Math.Max(1, release.Size)));
            }
        }
        return await Task.Run(() => Unpack(zip, release, Path.Combine(Temp, "new")));
    }

    static string Unpack(string zip, Release release, string folder)
    {
        using (var file = File.OpenRead(zip))
        {
            if (file.Length != release.Size || !Convert.ToHexString(SHA256.HashData(file)).Equals(release.Sha256, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("The download is damaged. Please try again.");
        }
        ZipFile.ExtractToDirectory(zip, folder); // refuses entries that point outside the folder
        var exe = Directory.GetFiles(folder, Exe, SearchOption.AllDirectories).FirstOrDefault()
                  ?? throw new InvalidDataException($"{Exe} is not in the download.");
        if (UpdateCheck.IsNewer(release.Tag, new Version(FileVersionInfo.GetVersionInfo(exe).FileVersion ?? "0.0")))
            throw new InvalidDataException("The download holds an older version than expected.");
        return Path.GetDirectoryName(exe)!;
    }

    // Starts the new version as the helper. True once it runs and waits for this mixer to close; false = nothing changed.
    public static async Task<bool> HandOverAsync(string newFolder)
    {
        using var ready = new EventWaitHandle(false, EventResetMode.ManualReset, ReadyEvent);
        ready.Reset();
        using var helper = Process.Start(new ProcessStartInfo(Path.Combine(newFolder, Exe)) { ArgumentList = { "--apply-update", AppFolder, Environment.ProcessId.ToString() } })!;
        if (await Task.Run(() => ready.WaitOne(TimeSpan.FromSeconds(20)))) return true;
        try { helper.Kill(); } catch (InvalidOperationException) { } // it ended by itself
        return false;
    }

    // ---- The helper: runs in the new version's own process, from the temp folder ----

    public static void Apply(string target, int oldProcess)
    {
        using (var ready = new EventWaitHandle(false, EventResetMode.ManualReset, ReadyEvent)) ready.Set();
        try
        {
            try
            {
                using var old = Process.GetProcessById(oldProcess);
                if (!old.WaitForExit(TimeSpan.FromSeconds(30))) throw new IOException("The old version did not close.");
            }
            catch (ArgumentException) { } // already closed

            var undo = Swap(AppFolder, target);
            Log.Info($"Update: files replaced in {target}");
            if (StartAndWait(target)) return;
            Log.Error("Update: the new version did not start, going back");
            undo();
            Process.Start(Path.Combine(target, Exe));
            Tell("The new version did not start, so the old one is back. Your settings are unchanged.");
        }
        catch (Exception ex)
        {
            Log.Error("Update failed", ex);
            if (File.Exists(Path.Combine(target, Exe))) Process.Start(Path.Combine(target, Exe));
            Tell($"The update did not work, so the old version is still in place.\n{ex.Message}");
        }

        static void Tell(string message) => MessageBox.Show(message, "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
    }

    // Copies every file of the new version over the target, moving the ones it replaces to target\old-version.
    // Only files that belong to the new version are touched: people unzip the mixer next to other things.
    // Undoes itself when a step fails; otherwise returns the undo.
    static Action Swap(string source, string target)
    {
        var backup = Path.Combine(target, BackupName);
        if (Directory.Exists(backup)) Directory.Delete(backup, recursive: true);
        var moved = new List<string>();
        var added = new List<string>();

        void Undo()
        {
            foreach (var f in added) Retry(() => File.Delete(Path.Combine(target, f)));
            foreach (var f in moved) Retry(() => File.Move(Path.Combine(backup, f), Path.Combine(target, f), overwrite: true));
            if (Directory.Exists(backup)) Directory.Delete(backup, recursive: true);
        }

        try
        {
            foreach (var path in Directory.GetFiles(source, "*", SearchOption.AllDirectories))
            {
                var f = Path.GetRelativePath(source, path);
                var to = Path.Combine(target, f);
                if (File.Exists(to))
                {
                    Directory.CreateDirectory(Path.GetDirectoryName(Path.Combine(backup, f))!);
                    Retry(() => File.Move(to, Path.Combine(backup, f)));
                    moved.Add(f);
                }
                Directory.CreateDirectory(Path.GetDirectoryName(to)!);
                added.Add(f); // before the copy, so a half-written file is undone too
                Retry(() => File.Copy(path, to, overwrite: true));
            }
            return Undo;
        }
        catch
        {
            Undo();
            throw;
        }
    }

    // Antivirus and closing programs hold files for a moment: try for up to 10 s.
    static void Retry(Action step)
    {
        for (var i = 0; ; i++)
        {
            try { step(); return; }
            catch (Exception ex) when (i < 40 && (ex is IOException or UnauthorizedAccessException)) { Thread.Sleep(250); }
        }
    }

    static bool StartAndWait(string target)
    {
        using var started = new EventWaitHandle(false, EventResetMode.ManualReset, StartedEvent);
        started.Reset();
        try
        {
            using var app = Process.Start(new ProcessStartInfo(Path.Combine(target, Exe)) { ArgumentList = { "--updated" }, WorkingDirectory = target })!;
            for (var i = 0; i < 120; i++)
            {
                if (started.WaitOne(250)) return true;
                if (app.HasExited) return false;
            }
            app.Kill();
            app.WaitForExit();
        }
        catch (System.ComponentModel.Win32Exception ex) { Log.Error("Update: could not start the new version", ex); }
        return false;
    }

    // ---- The updated mixer ----

    // Tells the helper that this version runs.
    public static void ReportStarted()
    {
        if (EventWaitHandle.TryOpenExisting(StartedEvent, out var started)) using (started) started.Set();
    }

    // Removes what an update left behind, once its helper has ended. Runs at every start; usually there is nothing.
    public static async Task CleanUpAsync()
    {
        await Task.Delay(TimeSpan.FromSeconds(15));
        foreach (var folder in new[] { Temp, Path.Combine(AppFolder, BackupName) })
        {
            try { if (Directory.Exists(folder)) await Task.Run(() => Directory.Delete(folder, recursive: true)); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { } // next start tries again
        }
    }

    // Self-check (Debug builds, at startup): replaces only its own files, and undo brings everything back.
    [Conditional("DEBUG")]
    public static void SelfCheck()
    {
        var root = Path.Combine(Path.GetTempPath(), $"mixer-update-check-{Environment.ProcessId}");
        string source = Path.Combine(root, "new"), target = Path.Combine(root, "app");
        Directory.CreateDirectory(Path.Combine(source, "sub"));
        Directory.CreateDirectory(target);
        File.WriteAllText(Path.Combine(source, "a.dll"), "new");
        File.WriteAllText(Path.Combine(source, "sub", "b.dll"), "new");
        File.WriteAllText(Path.Combine(target, "a.dll"), "old");
        File.WriteAllText(Path.Combine(target, "holiday.jpg"), "mine");
        try
        {
            var undo = Swap(source, target);
            Debug.Assert(File.ReadAllText(Path.Combine(target, "a.dll")) == "new" && File.Exists(Path.Combine(target, "sub", "b.dll")), "Updater: files not replaced");
            Debug.Assert(File.ReadAllText(Path.Combine(target, "holiday.jpg")) == "mine", "Updater: touched a file that is not ours");
            undo();
            Debug.Assert(File.ReadAllText(Path.Combine(target, "a.dll")) == "old" && !File.Exists(Path.Combine(target, "sub", "b.dll")), "Updater: undo incomplete");
        }
        finally { Directory.Delete(root, recursive: true); }
    }
}
