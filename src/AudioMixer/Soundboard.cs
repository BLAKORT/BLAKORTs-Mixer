using System.ComponentModel;
using System.IO;
using System.Text.Json.Serialization;
using System.Windows.Input;

namespace AudioMixer;

// The soundboard on the Mic strip: three sounds, each with its own hotkey. A sound always goes to the mic (CABLE Output)
// and to your ears, also while you are muted. Not to the stream mix: stream apps already hear it through CABLE Output.
public sealed class Soundboard : INotifyPropertyChanged, IDisposable
{
    public const int Count = 3;

    readonly FilePlayer player; // its own, so a sound never replaces the file loaded on the File strip
    SoundSlot? current;

    public List<SoundSlot> Slots { get; }

    // onError: no message box, sounds are played from inside a game.
    public Soundboard(Mixer mixer, List<SoundSlot> slots, float volume, Action<string> onError)
    {
        Slots = slots;
        while (slots.Count < Count) slots.Add(new());
        player = new FilePlayer(mixer) { Send = true, Volume = volume, OnError = onError };
        player.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(FilePlayer.IsPlaying)) return;
            foreach (var s in Slots) s.IsPlaying = player.IsPlaying && s == current;
        };
    }

    public float Volume { get => player.Volume; set { player.Volume = value; PropertyChanged?.Invoke(this, new(nameof(Volume))); } }

    // The arrow on the Mic strip folds the sounds away. Hotkeys keep working.
    bool folded;
    public bool Folded { get => folded; set { folded = value; PropertyChanged?.Invoke(this, new(null)); } }
    public string FoldLabel => folded ? "Soundboard \u25B8" : "Soundboard \u25BE";
    public System.Windows.Visibility SoundsShown => folded ? System.Windows.Visibility.Collapsed : System.Windows.Visibility.Visible;

    // Same sound while it plays: stop. Another one: switch to it.
    public void Toggle(SoundSlot slot)
    {
        if (slot.File == null) return;
        var stop = slot.IsPlaying;
        player.IsPlaying = false;
        if (stop) return;
        current = slot;
        player.Open(slot.File);
        player.IsPlaying = true;
    }

    public void Stop(SoundSlot slot) { if (slot.IsPlaying) player.IsPlaying = false; }

    public void Reattach(Mixer newMixer) => player.Reattach(newMixer);
    public void Dispose() => player.Dispose();
    public event PropertyChangedEventHandler? PropertyChanged;
}

// One sound: a file and the keys that play it. Saved in ui.json.
public sealed class SoundSlot : INotifyPropertyChanged
{
    string? file;
    ModifierKeys modifiers;
    Key key;
    bool playing;

    public string? File { get => file; set { file = value; Refresh(); } }
    public ModifierKeys Modifiers { get => modifiers; set { modifiers = value; Refresh(); } }
    public Key Key { get => key; set { key = value; Refresh(); } }

    [JsonIgnore] public bool IsPlaying { get => playing; set { if (playing == value) return; playing = value; Refresh(); } }
    [JsonIgnore] public string Label => file == null ? "+ Add sound" : (playing ? "\u25A0 " : "\u25B6 ") + Path.GetFileNameWithoutExtension(file);
    [JsonIgnore] public string KeysLabel => key == Key.None ? "no hotkey" : Hotkey.Describe(modifiers, key);
    [JsonIgnore] public string Tip => file == null ? "Pick a sound to play into your mic with a hotkey" : $"{Path.GetFileName(file)}\nClick or press the hotkey to play, again to stop.";

    public event PropertyChangedEventHandler? PropertyChanged;
    void Refresh() => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(null)); // all of them: they depend on each other
}
