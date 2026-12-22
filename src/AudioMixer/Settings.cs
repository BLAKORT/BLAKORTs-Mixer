using System.IO;
using System.Text.Json;
using System.Windows.Input;
using Microsoft.Win32;

namespace AudioMixer;

// One strip's saved state, keyed by strip title in settings.json.
public sealed class StripState
{
    public string? App { get; set; }
    public string? Device { get; set; } // mic: the chosen input device's ID
    public float Volume { get; set; } = 1;
    public bool Mute { get; set; }
    public bool Send { get; set; }
    public bool Stream { get; set; }
    public float StreamVolume { get; set; } = 1;
    public bool Duck { get; set; }
    public float DuckLevel { get; set; } = Channel.DefaultDuckLevel;
    public bool NoiseRemoval { get; set; } = true;
    public float? Denoiser { get; set; }      // 0..10; null = not saved yet (older version or new install)
    public float? NoiseStrength { get; set; } // before 1.5: 0..3, read once to fill Denoiser
    public MicFx Fx { get; set; } = new();
}

// Everything on the Mic effects panel, saved under a name.
public sealed class MicPreset
{
    public bool NoiseRemoval { get; set; } = true;
    public float Denoiser { get; set; } = NoiseFilter.DefaultKnob;
    public MicFx Fx { get; set; } = new();
}

// Window-wide settings in ui.json: size, which app strips exist (in order), the mute hotkey, mic presets, soundboard.
public sealed class UiSettings
{
    public double Scale { get; set; } = 1;
    public List<string>? Strips { get; set; } // app strip titles, left to right; null = the defaults
    public ModifierKeys HotkeyModifiers { get; set; }
    public Key HotkeyKey { get; set; }        // Key.None = no hotkey
    public SortedDictionary<string, MicPreset> Presets { get; set; } = [];
    public List<SoundSlot> Sounds { get; set; } = [];
    public float SoundVolume { get; set; } = 1;
    public bool SoundboardFolded { get; set; }
    public List<string> Hidden { get; set; } = []; // strips not shown in the Default layout; they keep working
    public List<CustomLayout>? Layouts { get; set; } // the user's own; null = never made, so TinyMixer gets added
    public string? Layout { get; set; }              // the one in use; null = Default
    public CustomLayout? EditedDefault { get; set; } // Default as the user changed it; null = the original
    public int? X { get; set; }                      // Default layout: window corner in screen pixels
    public int? Y { get; set; }
}

// %APPDATA%\AudioMixer\settings.json, plus the "Start with Windows" entry in the registry.
public static class Settings
{
    static readonly string FilePath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "AudioMixer", "settings.json");

    public static Dictionary<string, StripState> Load()
    {
        try { return JsonSerializer.Deserialize<Dictionary<string, StripState>>(File.ReadAllText(FilePath)) ?? []; }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException) { return []; } // missing or damaged: start with defaults
    }

    static string? lastSaved;

    // Writes only when something changed since the last save.
    public static void SaveIfChanged(Dictionary<string, StripState> strips)
    {
        var json = JsonSerializer.Serialize(strips, new JsonSerializerOptions { WriteIndented = true });
        if (json == lastSaved) return;
        Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
        var temp = FilePath + ".tmp";
        File.WriteAllText(temp, json);
        File.Move(temp, FilePath, overwrite: true); // never leaves a half-written settings file
        lastSaved = json;
    }

    // "Mixer sound to": device ID of the output the mixer plays to; null = Windows default. Read once at start.
    static readonly string OutputPath = Path.Combine(Path.GetDirectoryName(FilePath)!, "output.txt");
    public static string? Output
    {
        get { try { return File.ReadAllText(OutputPath).Trim(); } catch (IOException) { return null; } }
        set { Directory.CreateDirectory(Path.GetDirectoryName(OutputPath)!); File.WriteAllText(OutputPath, value ?? ""); }
    }

    // "Stream sound to": device ID the stream mix plays to (a spare output the stream app captures); empty = off.
    static readonly string StreamPath = Path.Combine(Path.GetDirectoryName(FilePath)!, "stream.txt");
    public static string? StreamOutput
    {
        get { try { return File.ReadAllText(StreamPath).Trim(); } catch (IOException) { return null; } }
        set { Directory.CreateDirectory(Path.GetDirectoryName(StreamPath)!); File.WriteAllText(StreamPath, value ?? ""); }
    }

    static readonly string UiPath = Path.Combine(Path.GetDirectoryName(FilePath)!, "ui.json");
    static string? lastUi;

    public static UiSettings LoadUi()
    {
        try { return JsonSerializer.Deserialize<UiSettings>(lastUi = File.ReadAllText(UiPath)) ?? new(); }
        catch (Exception ex) when (ex is IOException or JsonException or UnauthorizedAccessException) { return new(); }
    }

    public static void SaveUiIfChanged(UiSettings ui)
    {
        var json = JsonSerializer.Serialize(ui, new JsonSerializerOptions { WriteIndented = true });
        if (json == lastUi) return;
        Directory.CreateDirectory(Path.GetDirectoryName(UiPath)!);
        File.WriteAllText(UiPath + ".tmp", json);
        File.Move(UiPath + ".tmp", UiPath, overwrite: true);
        lastUi = json;
    }

    const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    const string RunName = "AudioMixer";
    static string RunCommand => $"\"{Environment.ProcessPath}\" --tray";

    // True only if the entry starts this exact copy of the app.
    public static bool StartWithWindows
    {
        get
        {
            using var key = Registry.CurrentUser.OpenSubKey(RunKey);
            return key?.GetValue(RunName) as string == RunCommand;
        }
        set
        {
            using var key = Registry.CurrentUser.CreateSubKey(RunKey);
            if (value) key.SetValue(RunName, RunCommand);
            else key.DeleteValue(RunName, throwOnMissingValue: false);
        }
    }
}
