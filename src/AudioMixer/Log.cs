using System.IO;

namespace AudioMixer;

// %APPDATA%\AudioMixer\log.txt: what happened, so a user can attach it to a bug report.
// Holds no audio: only events and errors, with device, strip, app and file names. People post it publicly, so the
// user folder (often a real name) is written as %USERPROFILE%. Over 1 MB at start, it becomes log.old.txt.
public static class Log
{
    public static readonly string FilePath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "AudioMixer", "log.txt");
    static readonly object gate = new();

    public static void Start()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
            if (File.Exists(FilePath) && new FileInfo(FilePath).Length > 1_000_000)
                File.Move(FilePath, Path.ChangeExtension(FilePath, ".old.txt"), overwrite: true);
            else if (File.Exists(FilePath) && File.ReadAllText(FilePath) is var old && Clean(old) is var clean && clean != old)
                File.WriteAllText(FilePath, clean); // written by 1.5.0 or older
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        Info($"--- BLAKORT's Mixer {UpdateCheck.Current.ToString(3)} on Windows {Environment.OSVersion.Version} ---");
    }

    public static void Info(string message) => Write("INFO ", message);
    public static void Error(string message, Exception? ex = null) => Write("ERROR", ex == null ? message : $"{message}: {ex}");

    static readonly string UserFolder = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    static string Clean(string text) => UserFolder == "" ? text : text.Replace(UserFolder, "%USERPROFILE%", StringComparison.OrdinalIgnoreCase);

    static void Write(string level, string message)
    {
        lock (gate)
        {
            try { File.AppendAllText(FilePath, $"{DateTime.Now:yyyy-MM-dd HH:mm:ss} {level} {Clean(message)}{Environment.NewLine}"); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { } // logging must never break the mixer
        }
    }
}
