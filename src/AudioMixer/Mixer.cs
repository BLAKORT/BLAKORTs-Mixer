using System.IO;
using NAudio.CoreAudioApi;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;

namespace AudioMixer;

// VB-CABLE (free, by VB-Audio) is the virtual mic Discord listens to. Its license does not allow bundling it,
// so each user installs it once; the app explains how on first start.
public sealed class CableMissingException() : Exception("VB-CABLE is not installed.")
{
    public const string DownloadPage = "https://vb-audio.com/Cable/";
}

// The Discord mix: every channel with "Send to Mic" ticked is summed and played into VB-Cable, which apps use as the mic.
// The stream mix: every channel with "Send to Stream" ticked, played to a spare output the stream app captures
// (e.g. TikTok LIVE Studio or OBS set to that speaker device). Off until the user picks a device.
// Also the recorder: everything you hear, plus your mic.
public sealed class Mixer : IDisposable
{
    // One format everywhere: Windows shared mode converts to it, so no resampling code is needed.
    public static readonly WaveFormat Format = WaveFormat.CreateIeeeFloatWaveFormat(48000, 2);

    readonly MMDeviceEnumerator enumerator = new();
    readonly MixingSampleProvider mix = new(Format) { ReadFully = true }; // keeps playing silence with no inputs
    readonly WasapiPlayer player;
    readonly MixingSampleProvider streamMix = new(Format) { ReadFully = true };
    readonly WasapiPlayer? streamPlayer;
    readonly Dictionary<ISampleProvider, RecordingTap> taps = [];
    WasapiRecorder? everything;
    WaveFileWriter? everythingWriter;
    WasapiPlayer? keepAlive;

    public MMDevice Speakers { get; }   // Windows default output: where normal apps play and their volumes live
    public MMDevice Output { get; }     // "Mixer sound to": where the mixer plays what you hear (Listen, File)
    public MMDevice Mic { get; }
    public MMDevice Cable { get; }
    public MMDevice? Stream { get; }    // "Stream sound to", or null when streaming is off
    public string? RecordingFolder { get; private set; }

    public Mixer()
    {
        Speakers = enumerator.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
        // The Windows default mic may be CABLE Output, which carries this very mix: using it would echo forever.
        Mic = PickMic(enumerator.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Multimedia),
                      enumerator.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active), d => d.FriendlyName);
        Cable = enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active)
                    .FirstOrDefault(d => d.FriendlyName.StartsWith("CABLE Input"))
                ?? throw new CableMissingException();
        var outputs = enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active).ToList();
        Output = outputs.FirstOrDefault(d => d.ID == Settings.Output) ?? Speakers;
        RefreshOutputs();

        player = CablePlayer();
        player.PlaybackStopped += (_, e) => { if (e.Exception != null) DeviceLost?.Invoke(e.Exception); };
        player.Play();
        // A stream output that cannot be opened must never stop the mixer: it just stays off. Throwing here would also
        // leave CABLE Input held by the player above, and every new try would fail on that.
        if (!StreamGaveUp && outputs.FirstOrDefault(d => d.ID == Settings.StreamOutput && d.ID != Cable.ID && d.ID != Output.ID) is MMDevice wanted
            && (streamPlayer = OpenStream(wanted)) != null) Stream = wanted;
        Log.Info($"Devices: speakers={Speakers.FriendlyName}, output={Output.FriendlyName}, stream={Stream?.FriendlyName ?? "off"}, cable={Cable.FriendlyName} ({(CableExclusive ? "exclusive" : "shared")})");
    }

    static int streamFailures; // in a row, each soon after opening
    const int MaxStreamFailures = 3;
    static readonly TimeSpan StreamTimeout = TimeSpan.FromSeconds(4);

    // The stream output keeps failing or does not answer: left alone until the user picks an output again.
    public static bool StreamGaveUp => streamFailures >= MaxStreamFailures;
    public static void AllowStream() => streamFailures = 0;

    // Null if it cannot be opened, e.g. another app has it for itself. On its own thread with a time limit:
    // some drivers never answer, and that would freeze the window.
    WasapiPlayer? OpenStream(MMDevice device)
    {
        var name = device.FriendlyName;
        var open = Task.Run(() =>
        {
            var p = new WasapiPlayerBuilder().WithDevice(device).WithLatency(20).Build();
            try
            {
                p.Init(SoftClip.Protect(streamMix).ToWaveProvider());
                var started = Environment.TickCount64;
                p.PlaybackStopped += (_, e) =>
                {
                    if (e.Exception == null) return;
                    streamFailures = Environment.TickCount64 - started < 10_000 ? streamFailures + 1 : 0; // else it would reconnect forever
                    DeviceLost?.Invoke(e.Exception);
                };
                p.Play();
                return p;
            }
            catch { p.Dispose(); throw; }
        });
        try
        {
            if (open.Wait(StreamTimeout)) return open.Result;
            Log.Error($"Stream output {name} does not answer");
            streamFailures = MaxStreamFailures;
            open.ContinueWith(late => late.Result.Dispose(), TaskContinuationOptions.OnlyOnRanToCompletion);
        }
        catch (AggregateException ex) { Log.Error($"Stream output {name} could not be opened", ex.InnerException); }
        return null;
    }

    static T PickMic<T>(T windowsDefault, IEnumerable<T> all, Func<T, string> name) =>
        all.Prepend(windowsDefault).FirstOrDefault(d => !name(d).StartsWith("CABLE")) ?? windowsDefault;

    public static void SelfCheck()
    {
        System.Diagnostics.Debug.Assert(PickMic("Mic A", ["CABLE Output", "Mic B"], n => n) == "Mic A", "Mixer: ignores the default mic");
        System.Diagnostics.Debug.Assert(PickMic("CABLE Output", ["CABLE Output", "Mic B"], n => n) == "Mic B", "Mixer: picks CABLE as the mic");
        System.Diagnostics.Debug.Assert(PickMic("CABLE Output", ["CABLE Output"], n => n) == "CABLE Output", "Mixer: no mic at all must not crash");
        System.Diagnostics.Debug.Assert(FilePlayer.RecordingName(@"C:\x\2026-12-22 01-10-21") == "01-10-21" && FilePlayer.RecordingName(@"C:\x\Funny") == "Funny", "Mixer: recording folder name");
    }

    // Every active output, Windows' default first: an app may play to any of them. Same objects while a device stays,
    // so their session managers are opened only once. Called every 2 s.
    public IReadOnlyList<MMDevice> Outputs { get; private set; } = [];
    public void RefreshOutputs() =>
        Outputs = [.. enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active)
            .Select(d => Outputs.FirstOrDefault(o => o.ID == d.ID) ?? d).OrderBy(d => d.ID == Speakers.ID ? 0 : 1)];
    public void ForgetOutput(MMDevice device) => Outputs = [.. Outputs.Where(o => o != device)]; // went away: open it again next time

    // True when the Discord mix owns CABLE Input in exclusive mode.
    public bool CableExclusive { get; private set; }

    // Exclusive mode skips the Windows mixer, so Discord's full-screen share (which records every app through
    // that mixer) does not pick up your voice a second time. Falls back to shared mode if Windows refuses,
    // e.g. "Allow applications to take exclusive control" is off for CABLE Input.
    WasapiPlayer CablePlayer()
    {
        WasapiPlayer? p = null;
        try
        {
            p = new WasapiPlayerBuilder().WithDevice(Cable).WithExclusiveMode().WithLatency(20).Build();
            p.Init(SoftClip.Protect(mix).ToWaveProvider()); // boosted channels must not clip harshly in Discord
            CableExclusive = true;
            return p;
        }
        catch (Exception e)
        {
            p?.Dispose();
            Log.Info($"CABLE Input exclusive mode refused, using shared: {e.Message}");
        }
        p = new WasapiPlayerBuilder().WithDevice(Cable).WithLatency(20).Build();
        try { p.Init(SoftClip.Protect(mix).ToWaveProvider()); }
        catch { p.Dispose(); throw; }
        return p;
    }

    // A player stopped with an error (its device was unplugged or reset). Raised on an audio thread.
    public event Action<Exception>? DeviceLost;

    public void AddToStream(ISampleProvider input) => streamMix.AddMixerInput(input);
    public void RemoveFromStream(ISampleProvider input) => streamMix.RemoveMixerInput(input);

    // record: also write this input to <name>.wav while recording (used for the mic, which "Everything I hear" lacks).
    public void Add(ISampleProvider input, string name, bool record = false)
    {
        var tap = new RecordingTap(input, record ? name : null);
        lock (taps)
        {
            taps[input] = tap;
            if (RecordingFolder != null) tap.Start(RecordingFolder);
        }
        mix.AddMixerInput(tap);
    }

    public void Remove(ISampleProvider input)
    {
        RecordingTap? tap;
        lock (taps)
            if (!taps.Remove(input, out tap)) return;
        mix.RemoveMixerInput(tap);
        tap.Stop();
    }

    internal const string RecordingFormat = "yyyy-MM-dd HH-mm-ss";
    public static string RecordingsRoot => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyMusic), "Audio Mixer");

    // Newest recording folder, or null if there is none yet.
    public static string? LatestRecording() =>
        Directory.Exists(RecordingsRoot)
            ? Directory.GetDirectories(RecordingsRoot).Where(d => Directory.GetFiles(d, "*.wav").Length > 0).OrderByDescending(Directory.GetCreationTime).FirstOrDefault() // not by name: folders get renamed
            : null;

    // Music\Audio Mixer\<date time>\ gets "Everything I hear.wav" (speakers loopback) and "Mic.wav" (mic as sent to Discord).
    public async Task StartRecordingAsync()
    {
        var folder = Path.Combine(RecordingsRoot, DateTime.Now.ToString(RecordingFormat));
        Directory.CreateDirectory(folder);

        // Loopback delivers no packets while the speakers are silent, which would cut gaps out of the file
        // and put it out of step with Mic.wav. Playing silence keeps the stream running.
        keepAlive = new WasapiPlayerBuilder().WithDevice(Output).Build();
        keepAlive.Init(new SilenceProvider(Format));
        keepAlive.Play();

        var writer = everythingWriter = new WaveFileWriter(Path.Combine(folder, "Everything I hear.wav"), Format);
        var recorder = await new WasapiRecorderBuilder().WithDevice(Output).WithLoopbackCapture().WithFormat(Format).BuildAsync();
        if (everythingWriter != writer) { recorder.Dispose(); return; } // stopped while starting
        everything = recorder;
        everything.DataAvailable += (data, flags, _, _) =>
        {
            lock (writer) writer.Write(flags.HasFlag(AudioClientBufferFlags.Silent) ? new byte[data.Length] : data);
        };

        lock (taps)
        {
            RecordingFolder = folder;
            foreach (var tap in taps.Values) tap.Start(folder);
        }
        everything.StartRecording();
    }

    // Returns the folder that was recorded to; every file in it is complete when this returns.
    public string? StopRecording()
    {
        var folder = RecordingFolder;
        everything?.Dispose(); // stops the capture thread, so nothing writes after this
        everything = null;
        everythingWriter?.Dispose();
        everythingWriter = null;
        keepAlive?.Dispose();
        keepAlive = null;
        lock (taps)
        {
            RecordingFolder = null;
            foreach (var tap in taps.Values) tap.Stop();
        }
        return folder;
    }

    public void Dispose()
    {
        StopRecording();
        player.Stop();
        player.Dispose();
        if (streamPlayer == null || Task.Run(streamPlayer.Dispose).Wait(StreamTimeout)) return;
        Log.Error("Stream output did not close in time");
        streamFailures = MaxStreamFailures;
    }

    // Passes audio through to the mix and, while recording, writes the same samples to a WAV file.
    // shortcut: the file is written on the audio thread; move to a queue + writer thread if a slow disk ever causes dropouts.
    sealed class RecordingTap(ISampleProvider source, string? name) : ISampleProvider
    {
        WaveFileWriter? writer;

        public WaveFormat WaveFormat => source.WaveFormat;

        public int Read(Span<float> buffer)
        {
            var read = source.Read(buffer);
            lock (this) writer?.Write(System.Runtime.InteropServices.MemoryMarshal.AsBytes(buffer[..read]));
            return read;
        }

        public void Start(string folder)
        {
            lock (this)
            {
                if (writer != null || name == null) return;
                var path = Path.Combine(folder, name + ".wav");
                for (var n = 2; File.Exists(path); n++) path = Path.Combine(folder, $"{name} ({n}).wav"); // channel re-sent mid-recording
                writer = new WaveFileWriter(path, WaveFormat);
            }
        }

        public void Stop()
        {
            lock (this)
            {
                writer?.Dispose(); // writes the WAV header sizes
                writer = null;
            }
        }
    }
}
