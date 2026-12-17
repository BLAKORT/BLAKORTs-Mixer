using System.Diagnostics;
using System.Runtime.InteropServices;
using NAudio.CoreAudioApi;
using NAudio.Wave;

namespace AudioMixer;

// Hears Discord's own sound (your friends' voices) for auto-duck, by capturing only Discord's audio.
// Windows' meter for Discord is not used: on a test PC it also moved with other apps' sound, so auto-duck ducked itself.
public sealed class VoiceDetector : IDisposable
{
    WasapiRecorder? recorder;
    int pid;
    bool starting;
    volatile float peak;

    // Loudest sample since the last call.
    public float TakePeak()
    {
        var p = peak;
        peak = 0;
        return p;
    }

    // Called every 2 s: starts listening when wanted and Discord runs, follows a Discord restart, stops when not wanted.
    public async void Check(bool wanted)
    {
        if (starting) return;
        var root = wanted ? Process.GetProcessesByName("Discord").OrderBy(Channel.StartTimeOrMax).FirstOrDefault() : null;
        if (root != null && root.Id == pid && recorder != null) return;
        Stop();
        if (root == null) return;
        starting = true;
        try
        {
            var r = await new WasapiRecorderBuilder().WithFormat(Mixer.Format)
                .WithProcessLoopback((uint)root.Id, ProcessLoopbackMode.IncludeTargetProcessTree).BuildAsync();
            r.DataAvailable += (data, flags, _, _) =>
            {
                if (flags.HasFlag(AudioClientBufferFlags.Silent)) return;
                float p = 0;
                foreach (var s in MemoryMarshal.Cast<byte, float>(data)) p = Math.Max(p, Math.Abs(s));
                if (p > peak) peak = p;
            };
            r.StartRecording();
            recorder = r;
            pid = root.Id;
        }
        catch (Exception ex) { Log.Error("Auto-duck: could not listen to Discord", ex); }
        finally { starting = false; }
    }

    public void Stop()
    {
        recorder?.Dispose();
        recorder = null;
        pid = 0;
    }

    public void Dispose() => Stop();
}
