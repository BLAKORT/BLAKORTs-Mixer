using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Windows;
using NAudio.CoreAudioApi;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;

namespace AudioMixer;

// One strip: the mic, or one app.
// App: volume/mute = the app's Windows session volume (max 100%). That sets what you hear, and process loopback
// captures after it (measured), so Discord gets the same level with no extra gain stage.
public sealed class Channel : INotifyPropertyChanged, IStrip
{
    public const string None = "(none)";

    // Shared by all app pickers. Updated in place so existing selections survive a refresh.
    public static ObservableCollection<string> Apps { get; } = [None];

    Mixer mixer; // swapped by Reattach after a device change
    readonly bool isMic;
    WasapiRecorder? recorder;
    VolumeSampleProvider? input;
    PeakMeter? meter;
    ISampleProvider? mixed;                // what this strip adds to the Discord mix
    VolumeSampleProvider? discordGate;     // mic: silent while not sent (capture may run for Listen only)
    BufferedWaveProvider? monitorBuffer;   // mic: copy of the processed voice for Listen
    VolumeSampleProvider? streamGate;      // the stream mix's copy: silent while not sent to the stream
    WasapiPlayer? monitor;
    NoiseFilter? filter;
    uint capturedPid;                      // app: the process being captured, to notice when the app restarts
    List<AudioSessionControl> sessions = []; // the app's Windows audio sessions, see AppSessions
    long sessionsAt = long.MinValue / 2;
    const int SessionAge = 2500;           // ms: FollowApp brings a fresh list every 2 s
    bool appOpen;                          // the app had a session at the last look
    string appName = None;
    float volume = 1, streamVolume = 1, duckGain = 1, duckLevel = DefaultDuckLevel;
    bool mute, send, stream, listen, starting, duck;
    volatile bool noiseRemoval;
    volatile float denoiser = NoiseFilter.DefaultKnob;

    public Channel(Mixer mixer, string title, bool isMic = false, string? app = null)
    {
        this.mixer = mixer;
        this.isMic = isMic;
        this.title = title;
        if (isMic)
        {
            micDevice = mixer.Mic;
            RefreshMics();
            send = true; // the mic always goes to Discord (Mute or Listen silence it)
            UpdateCapture();
        }
        if (app == null) return;
        // Running but silent apps have no audio session yet, so add them by process name.
        if (!Apps.Contains(app, StringComparer.OrdinalIgnoreCase) && Process.GetProcessesByName(app).Length > 0) Apps.Add(app);
        var listed = Apps.FirstOrDefault(a => a.Equals(app, StringComparison.OrdinalIgnoreCase));
        if (listed != null) AppName = listed;
    }

    string title;
    public string Title { get => title; set { title = value; Notify(); } } // app strips can be renamed
    bool hidden;
    public bool Hidden { get => hidden; set { hidden = value; Notify(); Notify(nameof(Shown)); } }
    public Visibility Shown => hidden ? Visibility.Collapsed : Visibility.Visible;
    public Visibility EditVisibility => isMic ? Visibility.Collapsed : Visibility.Visible;
    public bool IsMic => isMic;
    public bool IsAppRunning => appName != None && Process.GetProcessesByName(appName).Length > 0;
    public string? DeviceName => null;
    // Mic: our own gain, so it can boost to 300%. Apps: Windows app volume, which stops at 100%.
    public double MaxVolume => isMic ? 3 : 1;
    public string FaderTip => isMic ? FilePlayer.BoostTip : "The app's Windows volume, 0-100%. Double-click to reset to 100%.";
    public Visibility PickerVisibility => isMic ? Visibility.Collapsed : Visibility.Visible;
    public Visibility MicOnlyVisibility => isMic ? Visibility.Visible : Visibility.Collapsed;
    public Visibility SendVisibility => isMic ? Visibility.Collapsed : Visibility.Visible;

    // Mic only: which input to use. Every input except the virtual cables (those carry the mixer's own output).
    MMDevice? micDevice;
    string? wantedMic; // the mic the user chose; kept while it is unplugged, so it comes back when plugged in
    public string? WantedMicId => wantedMic ?? micDevice?.ID;
    public ObservableCollection<KeyValuePair<string, string>> MicList { get; } = [];

    public void RefreshMics()
    {
        foreach (var d in new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active))
            if (!d.FriendlyName.StartsWith("CABLE") && !MicList.Any(m => m.Key == d.ID)) MicList.Add(new(d.ID, ShortName(d.FriendlyName)));
    }

    // "Microphone (fifine SC3)" -> "fifine SC3": every Windows mic name starts the same, and the strip is narrow.
    static string ShortName(string name) => name.StartsWith("Microphone (") && name.EndsWith(')') ? name[12..^1] : name;

    public string? MicId
    {
        get => micDevice?.ID;
        set
        {
            if (!isMic || value == null || value == micDevice?.ID) return;
            wantedMic = value;
            var device = new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active).FirstOrDefault(d => d.ID == value);
            if (device == null) return; // unplugged since it was saved: keep the current mic
            micDevice = device;
            Notify();
            StopCapture();
            UpdateCapture();
        }
    }

    // Mic only: RNNoise, applied in the capture callback.
    public bool NoiseRemoval { get => noiseRemoval; set { noiseRemoval = value; Notify(); } } // Notify: a preset changes them too
    public float Denoiser { get => denoiser; set { denoiser = value; Notify(); } } // 0..10

    public MicFx Fx { get; } = new(); // mic effects panel (gate, comp, clarity, delay, tone/echo pad)
    public ObservableCollection<string> AppList => Apps;

    // Discord is never sent back to Discord, so listeners do not hear themselves.
    // The stream may hear Discord voices: the stream is not Discord, so nobody hears an echo.
    // Mic: not here. Stream apps take the voice from CABLE Output (the Discord mix) as their microphone,
    // with their own level slider for it.
    public bool CanStream => mixer.Stream != null && !isMic && appName != None;
    public Visibility StreamVisibility => mixer.Stream != null && !isMic ? Visibility.Visible : Visibility.Collapsed;

    public bool IsDiscord => appName.Equals("Discord", StringComparison.OrdinalIgnoreCase);
    public bool CanSend => isMic || (appName != None && !IsDiscord);

    // Auto-duck: while friends talk in Discord, this app drops to DuckLevel of its volume, then comes back.
    // It lowers the app's Windows volume, so you, your call and your stream all hear it quieter.
    public const float DefaultDuckLevel = 0.3f;
    public float DuckLevel { get => duckLevel; set { duckLevel = Math.Clamp(value, 0, 1); Notify(); } }
    public bool CanDuck => !isMic && appName != None && !IsDiscord;
    public Visibility DuckVisibility => isMic ? Visibility.Collapsed : Visibility.Visible;
    public bool Duck
    {
        get => duck;
        set { duck = value; Notify(); }
    }

    // Called ~25 times a second with whether a Discord voice is heard. Fades down fast, back up slowly.
    public void UpdateDuck(bool talking)
    {
        var target = duck && talking && CanDuck ? DuckLevel : 1f;
        if (duckGain == target) return;
        duckGain = target < duckGain ? Math.Max(target, duckGain - 0.1f) : Math.Min(target, duckGain + 0.03f);
        SetSessions(s => s.Volume = volume * duckGain, SessionAge);
    }

    // Puts the app's volume back if it is ducked (before switching apps, and on exit or reconnect).
    void Unduck()
    {
        if (duckGain == 1 || isMic) return;
        duckGain = 1;
        SetSessions(s => s.Volume = volume);
    }

    public string AppName
    {
        get => appName;
        set
        {
            if (value == null || value == appName) return;
            Unduck();
            appName = value;
            Notify();
            Notify(nameof(CanSend));
            Notify(nameof(CanStream));
            Notify(nameof(CanDuck));
            sessionsAt = long.MinValue / 2; // find the new app's sessions
            LevelChosen = appOpen = false;
            AppSessions(0); // takes over the app's current volume and mute
            StopCapture();
            if (!CanSend) SetSend(false);
            if (appName == None) { stream = false; Notify(nameof(Stream)); }
            UpdateCapture();
        }
    }

    public float Volume
    {
        get => volume;
        set
        {
            volume = (float)Math.Min(value, MaxVolume); // settings from older versions may hold up to 300%
            LevelChosen = true;
            if (!isMic) SetSessions(s => s.Volume = volume * duckGain, maxAge: 250);
            ApplyGain();
            Notify(); // the same fader exists in every layout
        }
    }

    public bool Mute
    {
        get => mute;
        set
        {
            mute = value;
            LevelChosen = true;
            Notify(); // the hotkey changes it too: the Mute button must follow
            if (!isMic) SetSessions(s => s.Mute = value);
            ApplyGain();
        }
    }

    public bool Send
    {
        get => send;
        set
        {
            if (value == send || isMic) return; // mic: always sent
            SetSend(value);
            UpdateCapture();
            ApplyGain();
        }
    }

    public bool Stream
    {
        get => stream;
        set
        {
            if (value == stream) return;
            stream = value;
            Notify();
            UpdateCapture();
            ApplyGain();
        }
    }

    // The stream's own level for this strip (0-200%), on top of the fader: turn the game down on stream
    // without changing what you hear or what Discord gets.
    public float StreamVolume
    {
        get => streamVolume;
        set { streamVolume = value; Notify(); ApplyGain(); } // Notify: the "Stream level" label follows
    }

    // Mic only: hear yourself in the headset with noise removal and effects, exactly as Discord gets it.
    // Not saved: always starts off.
    public bool Listen
    {
        get => listen;
        set
        {
            if (value == listen) return;
            listen = value;
            Notify();
            UpdateCapture();
            UpdateMonitor();
            ApplyGain(); // Listen mutes you for Discord and the stream
        }
    }

    // Captured while sent to Discord or the stream, or listened to (mic). The stream tick stays on while its output is away.
    bool CaptureWanted => send || (stream && mixer.Stream != null) || listen;

    void UpdateCapture()
    {
        if (CaptureWanted && recorder == null && !starting) _ = StartCaptureAsync();
        else if (!CaptureWanted && recorder != null) StopCapture();
    }

    // Called every 2 s with every app's sessions (SessionsOf). Send to Mic / Stream stay on while the app is closed;
    // this starts the capture when the app opens, and moves it to the new process when the app was restarted.
    public void FollowApp(List<(string name, AudioSessionControl session)> all)
    {
        if (isMic || appName == None) return;
        UseSessions(all);
        if (starting || !CaptureWanted) return;
        if (recorder != null && !appName.Equals(ProcessName(capturedPid), StringComparison.OrdinalIgnoreCase))
        {
            Log.Info($"{Title}: {appName} closed, waiting for it");
            StopCapture();
        }
        UpdateCapture();
    }

    void UpdateMonitor()
    {
        var wanted = listen && monitorBuffer != null;
        if (wanted && monitor == null)
        {
            try
            {
                monitorBuffer!.ClearBuffer(); // drop what piled up while not listening, so it starts with no extra delay
                monitor = new WasapiPlayerBuilder().WithDevice(mixer.Output).WithLatency(40).Build();
                monitor.Init(SoftClip.Protect(new Cushion(monitorBuffer)).ToWaveProvider());
                monitor.Play();
            }
            catch (Exception ex)
            {
                StopMonitor();
                listen = false;
                Notify(nameof(Listen));
                Log.Error($"{Title}: could not play to the speakers", ex);
                MessageBox.Show($"{Title}: could not play to the speakers.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
            }
        }
        else if (!wanted) StopMonitor();
    }

    void StopMonitor()
    {
        monitor?.Dispose();
        monitor = null;
    }

    // Adds apps that currently have a Windows audio session on any output.
    public static void RefreshApps(Mixer mixer)
    {
        foreach (var name in SessionsOf(mixer).Select(s => s.name).Distinct(StringComparer.OrdinalIgnoreCase))
            if (!Apps.Contains(name, StringComparer.OrdinalIgnoreCase)) Apps.Add(name);
    }

    async Task StartCaptureAsync()
    {
        starting = true;
        try
        {
            var builder = new WasapiRecorderBuilder().WithFormat(Mixer.Format).WithBufferLength(20);
            if (isMic)
                recorder = builder.WithDevice(micDevice ?? mixer.Mic).Build();
            else
            {
                // shortcut: the oldest process with this name is taken as the app's root (true for Chrome/Discord/Spotify),
                // switch to a real parent-PID lookup if an app ever starts a helper before its main process.
                var root = Process.GetProcessesByName(appName).OrderBy(StartTimeOrMax).FirstOrDefault();
                if (root == null) return; // not open yet: FollowApp tries again
                capturedPid = (uint)root.Id;
                recorder = await builder.WithProcessLoopback((uint)root.Id, ProcessLoopbackMode.IncludeTargetProcessTree).BuildAsync();
                if (!CaptureWanted) { StopCapture(); return; } // unticked while starting
            }

            var buffer = new BufferedWaveProvider(Mixer.Format, TimeSpan.FromMilliseconds(200)) // caps added delay if clocks drift
            {
                DiscardOnBufferOverflow = true,
                ReadFully = true, // silence while the source has no data
            };
            if (isMic)
            {
                filter = new NoiseFilter();
                monitorBuffer = new BufferedWaveProvider(Mixer.Format, TimeSpan.FromMilliseconds(500)) { DiscardOnBufferOverflow = true, ReadFully = true };
            }
            recorder.DataAvailable += (data, flags, _, _) =>
            {
                // WASAPI may hand over garbage bytes with the Silent flag set: use zeros then.
                var bytes = flags.HasFlag(AudioClientBufferFlags.Silent) ? new byte[data.Length] : data.ToArray();
                if (!isMic)
                {
                    buffer.AddSamples(bytes, 0, bytes.Length); // Cushion below keeps its delay in check
                    return;
                }
                // Mic: clocks of different devices drift apart: drop a packet instead of letting the delay grow.
                if (buffer.BufferedDuration > MaxBuffered) return;
                if (noiseRemoval && filter != null)
                    bytes = MemoryMarshal.AsBytes(filter.Process(MemoryMarshal.Cast<byte, float>(bytes), denoiser).AsSpan()).ToArray();
                buffer.AddSamples(bytes, 0, bytes.Length);
            };

            // Apps: VB-Cable takes audio in uneven bursts, so a cushion instead of dropping packets (that crackled).
            // Mic stays direct: lowest delay for your voice.
            ISampleProvider source = isMic ? Fx.Apply(buffer.ToSampleProvider()) : new Cushion(buffer, 30, 150);
            input = new VolumeSampleProvider(source);
            meter = new PeakMeter(input);
            // Copies split off after the fader: Listen (mic) and the stream mix, each read on its own device clock
            // through a buffer. The Discord copy passes its gate.
            BufferedWaveProvider? streamBuffer = null;
            if (mixer.Stream != null && !isMic)
            {
                streamBuffer = new BufferedWaveProvider(Mixer.Format, TimeSpan.FromMilliseconds(500)) { DiscardOnBufferOverflow = true, ReadFully = true };
                streamGate = new VolumeSampleProvider(new Cushion(streamBuffer, 30, 150));
            }
            mixed = discordGate = new VolumeSampleProvider(new Tee(meter, monitorBuffer, streamBuffer));
            ApplyGain();
            mixer.Add(mixed, Title, record: isMic); // apps are already in "Everything I hear"
            if (streamGate != null) mixer.AddToStream(streamGate);
            recorder.StartRecording();
            UpdateMonitor();
        }
        catch (Exception ex)
        {
            StopCapture();
            if (!isMic && !IsAppRunning) return; // closed while starting: FollowApp tries again
            if (!isMic) SetSend(false);
            listen = false;
            Notify(nameof(Listen));
            stream = false;
            Notify(nameof(Stream));
            Log.Error($"{Title}: could not capture", ex);
            MessageBox.Show($"{Title}: could not capture.\n{ex.Message}", "BLAKORT's Mixer", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        finally { starting = false; }
    }

    static readonly TimeSpan MaxBuffered = TimeSpan.FromMilliseconds(80);

    void StopCapture()
    {
        StopMonitor();
        if (mixed != null) mixer.Remove(mixed);
        mixed = null;
        if (streamGate != null) mixer.RemoveFromStream(streamGate);
        streamGate = null;
        discordGate = null;
        monitorBuffer = null;
        meter = null;
        input = null;
        recorder?.Dispose();
        recorder = null;
        filter?.Dispose(); // after the recorder, so no callback is still using it
        filter = null;
    }

    // Mic: plain gain up to 300%; the mix output has a soft limiter, so boosting cannot clip harshly.
    // Apps: Windows already applied the app volume and mute before the capture.
    void ApplyGain()
    {
        if (input == null) return;
        input.Volume = isMic ? SoftClip.FaderGain(mute ? 0 : volume) : 1;
        // Mic: always sent, except while you Listen: then only you hear yourself.
        if (discordGate != null) discordGate.Volume = (isMic ? !listen : send) ? 1 : 0;
        if (streamGate != null) streamGate.Volume = stream ? SoftClip.FaderGain(streamVolume) : 0;
    }

    // The fader or Mute was set by the user (or saved), so it goes to the app when it opens.
    // Otherwise the strip takes over the volume Windows has for the app: no sudden 100%.
    public bool LevelChosen { get; set; }

    void AppOpened()
    {
        if (LevelChosen) { SetSessions(s => { s.Volume = volume * duckGain; s.Mute = mute; }, SessionAge); return; }
        try
        {
            var first = sessions[0].SimpleAudioVolume;
            volume = first.Volume;
            mute = first.Mute;
        }
        catch (COMException) { return; } // closed again already
        Notify(nameof(Volume));
        Notify(nameof(Mute));
    }

    // Meter height 0..1, and the unlit part above it (the window draws the meter as a dark cover over a gradient).
    public double Level { get; private set; }
    public double LevelOff => 1 - Level;

    // Called by the window ~25 times a second.
    // Mic: what goes to Discord (after noise removal and fader), or the raw mic while not sent.
    // Apps: the Windows meter of the app's audio, which works whether or not it is sent.
    public void PollLevel()
    {
        float peak;
        if (isMic)
            peak = meter?.TakePeak() ?? 0;
        else
        {
            peak = 0;
            foreach (var s in AppSessions(SessionAge))
            {
                try { peak = Math.Max(peak, s.AudioMeterInformation.MasterPeakValue); }
                catch (COMException) { sessionsAt = long.MinValue / 2; } // session ended: refresh next time
            }
        }
        Level = PeakMeter.Smooth(Level, PeakMeter.ToDisplay(peak));
        Notify(nameof(Level));
        Notify(nameof(LevelOff));
    }

    void SetSessions(Action<SimpleAudioVolume> change, int maxAge = 0)
    {
        foreach (var s in AppSessions(maxAge))
        {
            try { change(s.SimpleAudioVolume); }
            catch (COMException) { sessionsAt = long.MinValue / 2; } // session ended
        }
    }

    // This app's sessions on every output, looked up again when the list is older than maxAge ms.
    List<AudioSessionControl> AppSessions(int maxAge)
    {
        if (appName == None) return [];
        if (Environment.TickCount64 - sessionsAt > maxAge) UseSessions(SessionsOf(mixer));
        return sessions;
    }

    void UseSessions(List<(string name, AudioSessionControl session)> all)
    {
        sessionsAt = Environment.TickCount64;
        sessions = [.. all.Where(s => s.name.Equals(appName, StringComparison.OrdinalIgnoreCase)).Select(s => s.session)];
        var opened = !appOpen && sessions.Count > 0;
        appOpen = sessions.Count > 0;
        if (opened) AppOpened();
    }

    // Not the mixer's own sessions: sending the mixer into itself would echo.
    public static List<(string name, AudioSessionControl session)> SessionsOf(Mixer mixer)
    {
        var found = new List<(string, AudioSessionControl)>();
        foreach (var device in mixer.Outputs)
        {
            try
            {
                var manager = device.AudioSessionManager;
                manager.RefreshSessions();
                for (var i = 0; i < manager.Sessions.Count; i++)
                {
                    var session = manager.Sessions[i];
                    var pid = session.GetProcessID;
                    if (pid != Environment.ProcessId && ProcessName(pid) is string name) found.Add((name, session));
                }
            }
            catch (COMException) { mixer.ForgetOutput(device); } // unplugged just now
        }
        return found;
    }

    internal static string? ProcessName(uint pid)
    {
        if (pid == 0) return null; // system sounds
        try { return Process.GetProcessById((int)pid).ProcessName; }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException) { return null; } // process already exited
    }

    internal static DateTime StartTimeOrMax(Process p)
    {
        try { return p.StartTime; }
        catch (Exception) { return DateTime.MaxValue; } // protected process (e.g. anti-cheat): no access
    }

    void SetSend(bool value)
    {
        send = value;
        Notify(nameof(Send));
    }

    // shortcut: a crash while ducked leaves the app at 30% in Windows; moving its fader fixes it.
    public void Dispose()
    {
        Unduck();
        StopCapture();
    }

    // After a device change: same strip and settings, new audio engine. Call Dispose (stops capture) on the old one first.
    public void Reattach(Mixer newMixer)
    {
        mixer = newMixer;
        if (isMic)
        {
            wantedMic ??= micDevice?.ID; // the mic in use counts as chosen: it must come back after a replug
            micDevice = new MMDeviceEnumerator().EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active)
                .FirstOrDefault(d => d.ID == WantedMicId) ?? newMixer.Mic; // the chosen mic if it is plugged in
            RefreshMics();
            Notify(nameof(MicId));
        }
        Notify(nameof(CanStream));
        Notify(nameof(StreamVisibility));
        UpdateCapture(); // captures again whatever was sent or listened to
    }

    // Passes audio through unchanged and copies it into buffers (Listen and the stream mix read them on their own device clocks).
    sealed class Tee(ISampleProvider source, params BufferedWaveProvider?[] copies) : ISampleProvider
    {
        public WaveFormat WaveFormat => source.WaveFormat;

        public int Read(Span<float> buffer)
        {
            var read = source.Read(buffer);
            if (copies.All(c => c == null)) return read;
            var bytes = MemoryMarshal.AsBytes(buffer[..read]).ToArray();
            foreach (var copy in copies) copy?.AddSamples(bytes, 0, bytes.Length);
            return read;
        }
    }

    public event PropertyChangedEventHandler? PropertyChanged;
    void Notify([CallerMemberName] string? name = null) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}
