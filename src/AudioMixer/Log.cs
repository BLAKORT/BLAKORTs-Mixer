using System.IO;

namespace AudioMixer;

// %APPDATA%\AudioMixer\log.txt: what happened, so a user can attach it to a bug report.
// Holds no audio and no settings, only events and errors. Over 1 MB at start, it becomes log.old.txt.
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
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        Info($"--- BLAKORT's Mixer {UpdateCheck.Current.ToString(3)} on Windows {Environment.OSVersion.Version} ---");
    }

    public static void Info(string message) => Write("INFO ", message);
    public static void Error(string message, Exception? ex = null) => Write("ERROR", ex == null ? message : $"{message}: {ex}");

    static void Write(string level, string message)
    {
        lock (gate)
        {
            try { File.AppendAllText(FilePath, $"{DateTime.Now:yyyy-MM-dd HH:mm:ss} {level} {message}{Environment.NewLine}"); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { } // logging must never break the mixer
        }
    }
}
