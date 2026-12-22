using System.ComponentModel;
using System.IO;
using System.Runtime.CompilerServices;
using System.Windows;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;

namespace AudioMixer;

// The File strip: plays a file, or all tracks of a recording mixed together, to your speakers and,
// with "Send to Mic" / "Send to Stream" ticked, into those mixes.
// shortcut: speakers and Discord each read their own copy of the files, started together; they can drift apart
// by a few ms over a long file. Use one reader split to two outputs if that is ever audible.
public sealed class FilePlayer : INotifyPropertyChanged, IStrip
{
    Mixer mixer; // swapped by Reattach after a device change
    string[] files = [];
    string label = "No file";
    WasapiPlayer? speakers;
    List<AudioFileReader> speakerReaders = [], mixReaders = [], streamReaders = [];
    VolumeSampleProvider? speakerGain, mixGain, streamGain;
    PeakMeter? meter;
    float volume = 1, streamVolume = 1;
    bool mute, send, stream;

    public FilePlayer(Mixer mixer) => this.mixer = mixer;

    public Action<string>? OnError { get; init; } // instead of a message box (soundboard)

    bool recording;
    // The Record button, in every layout. The window starts and stops the recording when this changes.
    public bool IsRecording { get => recording; set { if (recording == value) return; recording = value; Notify(); Notify(nameof(RecordLabel)); } }
    bool canRecord = true;
    public bool CanRecord { get => canRecord; set { canRecord = value; Notify(); } }
    public string RecordLabel => recording ? "\u25A0 Stop" : "\u25CF Record";

    public string Title => "File";
    bool hidden;
    public bool Hidden { get => hidden; set { hidden = value; Notify(); Notify(nameof(Shown)); } }
    public Visibility Shown => hidden ? Visibility.Collapsed : Visibility.Visible;
    public string FileName => label;
    public string FileList => files.Length == 0 ? label : string.Join("\n", files.Select(Path.GetFileName));
    public bool HasFile => files.Length > 0;

    public float Volume { get => volume; set { volume = value; ApplyGain(); Notify(); } }
    public double MaxVolume => 3; // played by the mixer itself, so it can boost
    public const string BoostTip = "100% = normal, double-click to reset. 200% = +10 dB (about twice as loud), 300% = +20 dB.";
    public string FaderTip => BoostTip;
    public bool Mute { get => mute; set { mute = value; ApplyGain(); Notify(); } }

    public bool Send
    {
        get => send;
        set
        {
            send = value;
            Notify();
            if (IsPlaying && send) StartMix();
            else StopMix();
        }
    }

    public bool CanStream => mixer.Stream != null;
    public float StreamVolume { get => streamVolume; set { streamVolume = value; Notify(); ApplyGain(); } }
    public Visibility StreamVisibility => mixer.Stream != null ? Visibility.Visible : Visibility.Collapsed;

    public bool Stream
    {
        get => stream;
        set
        {
            stream = value;
            Notify();
            if (IsPlaying && stream) StartStream();
            else StopStream();
        }
    }

    public bool IsPlaying
    {
        get => speakers != null;
        set { if (value) Play(); else Stop(); }
    }

    // After a device change: same file and settings, new audio engine. Playback stopped (Dispose) before.
    public void Reattach(Mixer newMixer)
    {
        mixer = newMixer;
        Notify(nameof(IsPlaying));
        Notify(nameof(CanStream));
        Notify(nameof(StreamVisibility));
    }

    public void Open(string file) => SetFiles([file], Path.GetFileName(file));

    // Loads every track of a recording folder. Waits up to 5 s for the files to be readable
    // (shows "Loading…" meanwhile), in case a file is still being closed or scanned.
    public async Task OpenRecordingAsync(string folder)
    {
        SetFiles([], "Loading recording…");
        var deadline = DateTime.Now.AddSeconds(5);
        while (true)
        {
            var tracks = Directory.Exists(folder)
                ? Directory.GetFiles(folder, "*.wav").Where(f => new FileInfo(f).Length > 58).Order().ToArray() // 58 = empty WAV header
                : [];
            if (tracks.Length > 0 && tracks.All(CanOpen))
            {
                SetFiles(tracks, $"Last recording {RecordingName(folder)} ({tracks.Length} track{(tracks.Length == 1 ? "" : "s")})");
                return;
            }
            if (DateTime.Now > deadline)
            {
                SetFiles([], "Recording not ready");
                return;
            }
            await Task.Delay(250);
        }
    }

    // "2026-12-22 01-10-21" -> "01-10-21"; a folder the user renamed keeps its whole name.
    internal static string RecordingName(string folder) =>
        Path.GetFileName(folder) is var name && DateTime.TryParseExact(name, Mixer.RecordingFormat, null, default, out _) ? name[11..] : name;

    static bool CanOpen(string file)
    {
        try { using var reader = new AudioFileReader(file); return true; }
        catch (IOException) { return false; } // still locked
    }

    void SetFiles(string[] newFiles, string newLabel)
    {
        Stop();
        files = newFiles;
        label = newLabel;
        Notify(nameof(FileName));
        Notify(nameof(FileList));
        Notify(nameof(HasFile));
    }

    void Play()
    {
        Stop();
        if (files.Length == 0) return;
        try
        {
            (speakerReaders, speakerGain) = Load();
            var player = speakers = new WasapiPlayerBuilder().WithDevice(mixer.Output).WithLatency(50).Build();
            meter = new PeakMeter(speakerGain);
            player.Init(SoftClip.Protect(meter).ToWaveProvider()); // fader can boost to 300%
            // End of file. Raised later on the UI thread, so ignore it if a newer Play already replaced this player.
            player.PlaybackStopped += (_, _) => { if (speakers == player) Stop(); };
            player.Play();
            if (send) StartMix();
            if (stream) StartStream();
        }
        catch (Exception ex)
        {
            Stop();
            Log.Error($"Could not play {label}", ex);
            if (OnError != null) OnError($"Could not play {label}. {ex.Message}");
            else MessageBox.Show($"Could not play {label}.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        Notify(nameof(IsPlaying));
    }

    void Stop()
    {
        StopMix();
        StopStream();
        var player = speakers;
        speakers = null; // first, so PlaybackStopped from Stop() below does nothing
        player?.Stop();
        player?.Dispose();
        speakerReaders.ForEach(r => r.Dispose());
        speakerReaders = [];
        speakerGain = null;
        meter = null;
        Notify(nameof(IsPlaying));
    }

    void StartMix()
    {
        if (mixGain != null || speakerReaders.Count == 0) return;
        (mixReaders, mixGain) = Load();
        for (var i = 0; i < mixReaders.Count; i++) mixReaders[i].CurrentTime = speakerReaders[i].CurrentTime; // ticked mid-song: join at the same point
        mixer.Add(mixGain, Title);
    }

    void StopMix()
    {
        if (mixGain != null) mixer.Remove(mixGain);
        mixGain = null;
        mixReaders.ForEach(r => r.Dispose());
        mixReaders = [];
    }

    void StartStream()
    {
        if (streamGain != null || speakerReaders.Count == 0 || mixer.Stream == null) return;
        (streamReaders, streamGain) = Load();
        for (var i = 0; i < streamReaders.Count; i++) streamReaders[i].CurrentTime = speakerReaders[i].CurrentTime;
        ApplyGain();
        mixer.AddToStream(streamGain);
    }

    void StopStream()
    {
        if (streamGain != null) mixer.RemoveFromStream(streamGain);
        streamGain = null;
        streamReaders.ForEach(r => r.Dispose());
        streamReaders = [];
    }

    // Any files Windows can decode (wav, mp3, m4a, flac, ...), converted to Mixer.Format and mixed together.
    (List<AudioFileReader>, VolumeSampleProvider) Load()
    {
        var readers = new List<AudioFileReader>();
        var mix = new MixingSampleProvider(Mixer.Format); // ends when the longest track ends
        try
        {
            foreach (var file in files)
            {
                var reader = new AudioFileReader(file);
                readers.Add(reader);
                ISampleProvider source = reader.WaveFormat.Channels switch
                {
                    1 => new MonoToStereoSampleProvider(reader),
                    2 => reader,
                    _ => throw new NotSupportedException($"{Path.GetFileName(file)}: only mono and stereo files are supported."),
                };
                if (source.WaveFormat.SampleRate != Mixer.Format.SampleRate)
                    source = new WdlResamplingSampleProvider(source, Mixer.Format.SampleRate);
                mix.AddMixerInput(source);
            }
        }
        catch
        {
            readers.ForEach(r => r.Dispose());
            throw;
        }
        return (readers, new VolumeSampleProvider(mix) { Volume = mute ? 0 : SoftClip.FaderGain(volume) });
    }

    public double Level { get; private set; }
    public double LevelOff => 1 - Level;

    public void PollLevel()
    {
        Level = PeakMeter.Smooth(Level, PeakMeter.ToDisplay(meter?.TakePeak() ?? 0));
        Notify(nameof(Level));
        Notify(nameof(LevelOff));
    }

    void ApplyGain()
    {
        var v = mute ? 0 : SoftClip.FaderGain(volume);
        if (speakerGain != null) speakerGain.Volume = v;
        if (mixGain != null) mixGain.Volume = v;
        if (streamGain != null) streamGain.Volume = v * SoftClip.FaderGain(streamVolume);
    }

    public void Dispose() => Stop();

    public event PropertyChangedEventHandler? PropertyChanged;
    void Notify([CallerMemberName] string? name = null) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}
