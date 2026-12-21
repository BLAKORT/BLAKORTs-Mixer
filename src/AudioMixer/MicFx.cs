using System.ComponentModel;
using System.Diagnostics;
using NAudio.Effects;
using NAudio.Wave;

namespace AudioMixer;

// Mic effects panel (all NAudio built-in effects). Knobs are 0..10, 0 = off.
// Color pad, works like Voicemeeter's Color Panel ("3 frequency bands and a tiny reverb on the half top", user manual):
// ToneX -1 (Lo) .. +1 (Hi) tilts 3 bands; Echo 0..1 is the pad height: the lower half adds brightness, the upper half
// keeps full brightness and fades in a small reverb.
// Saved as-is in settings.json. The UI thread only writes these numbers; the audio thread applies them.
public sealed class MicFx : INotifyPropertyChanged
{
    public float Gate { get; set; }
    public float Comp { get; set; }
    public float Audibility { get; set; }
    public float Delay { get; set; }
    public float ToneX { get; set; }
    public float Echo { get; set; }

    public void CopyFrom(MicFx o)
    {
        (Gate, Comp, Audibility, Delay, ToneX, Echo) = o.Values;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(null)); // the sliders follow a loaded preset
    }

    (float, float, float, float, float, float) Values => (Gate, Comp, Audibility, Delay, ToneX, Echo);
    public bool SameAs(MicFx o) => Values == o.Values;
    public event PropertyChangedEventHandler? PropertyChanged;

    public ISampleProvider Apply(ISampleProvider source) => new Processor(source, this);

    // Order: gate (cut room noise between words), compressor (even out loud/quiet), tone + brightness + clarity EQ,
    // then the time effects: delay, reverb. These are added on top of the full voice (like an aux send),
    // not crossfaded, so turning them up never makes the voice itself quieter.
    sealed class Processor : ISampleProvider
    {
        readonly MicFx fx;
        readonly EffectChain chain;
        readonly VoiceGate gate;
        readonly CompressorEffect comp = new() { KneeDb = 10, AttackMs = 8, ReleaseMs = 150 };
        readonly EqualizerBand low = EqualizerBand.LowShelf(220, 0, 1), mid = EqualizerBand.Peaking(3500, 0.7f, 0),
                               high = EqualizerBand.HighShelf(4000, 0, 1),                       // Lo .. Hi tone
                               bright = EqualizerBand.Peaking(4500, 1, 0), air = EqualizerBand.HighShelf(10000, 0, 1), // brightness
                               clarity = EqualizerBand.Peaking(3000, 1, 0);
        readonly Equalizer eq;
        readonly DelayEffect delay = new() { DelayMs = 350, Damping = 0.4f, Mix = 1 };
        readonly ReverbEffect reverb = new() { Damping = 0.5f, Mix = 1 };
        float delaySend, reverbSend;
        float[] scratch = [];
        (float, float, float, float, float, float)? applied;

        public Processor(ISampleProvider source, MicFx fx)
        {
            this.fx = fx;
            eq = new Equalizer([low, mid, high, bright, air, clarity]);
            gate = new VoiceGate(source);
            chain = new EffectChain(gate).Add(comp).Add(eq);
            foreach (var e in new AudioEffect[] { delay, reverb }) e.Configure(source.WaveFormat);
        }

        public WaveFormat WaveFormat => chain.WaveFormat;

        public int Read(Span<float> buffer)
        {
            var now = (fx.Gate, fx.Comp, fx.Audibility, fx.Delay, fx.ToneX, fx.Echo);
            if (applied != now) { Configure(now); applied = now; } // on the audio thread, only when a knob moved
            var read = chain.Read(buffer);
            var voice = buffer[..read];
            Send(delay, delaySend, voice);
            Send(reverb, reverbSend, voice);
            return read;
        }

        // Runs the effect on a copy of the voice and adds its output on top. Always runs (even at 0), so tails stay continuous.
        void Send(AudioEffect effect, float amount, Span<float> voice)
        {
            if (scratch.Length < voice.Length) scratch = new float[voice.Length];
            var wet = scratch.AsSpan(0, voice.Length);
            voice.CopyTo(wet);
            effect.Process(wet);
            if (amount <= 0) return;
            for (var i = 0; i < voice.Length; i++) voice[i] += amount * wet[i];
        }

        void Configure((float g, float c, float a, float d, float x, float e) k)
        {
            gate.Knob = k.g;                       // threshold -60 dB (1 = -55.5) .. -15 dB (10), see VoiceGate
            comp.Bypass = k.c <= 0;
            comp.Ratio = 1 + 0.7f * k.c;           // up to 8:1 (Voicemeeter's ratio range is 1..8)
            comp.ThresholdDb = -6 - 2.4f * k.c;    // down to -30 dB
            comp.MakeUpGainDb = 0.6f * -comp.ThresholdDb * (1 - 1 / comp.Ratio); // auto make-up: louder and denser as it goes up
            // Lo .. Hi, a best guess at Voicemeeter's Color Panel feel (its curves are not published):
            // Lo = warm and full but still clear; Hi = bright and present, not thin. Most of Hi's lift is at 3-6 kHz.
            low.GainDb = k.x < 0 ? -8 * k.x : -6 * k.x;    // Lo: +8 dB body, Hi: -6 dB
            mid.GainDb = k.x > 0 ? 5 * k.x : 2 * k.x;      // Hi: +5 dB presence at 3.5 kHz, Lo: -2 dB
            high.GainDb = k.x > 0 ? 7 * k.x : 5 * k.x;     // Hi: +7 dB top, Lo: -5 dB
            var brightness = Math.Min(1, 2 * k.e); // lower half of the pad
            bright.GainDb = 8 * brightness;        // presence, where a voice cuts through
            air.GainDb = 8 * brightness;           // air on top
            clarity.GainDb = 1.2f * k.a;           // up to +12 dB around 3 kHz, where speech is understood
            eq.Update();
            delaySend = 0.08f * k.d;               // up to 80%
            delay.Feedback = 0.25f + 0.035f * k.d; // more repeats as it goes up (0.6 at 10)
            var top = Math.Max(0, 2 * k.e - 1);    // upper half of the pad: the tiny reverb
            reverbSend = 0.3f * top;
            reverb.RoomSize = 0.35f + 0.25f * top; // small room, never a hall
        }
    }

    // Self-check (Debug builds, at startup).
    [Conditional("DEBUG")]
    public static void SelfCheck()
    {
        const int n = 48000 * 2; // 1 s stereo
        static float[] Tone(float amp) => [.. Enumerable.Range(0, n).Select(i => amp * (float)Math.Sin(2 * Math.PI * 300 * (i / 2) / 48000.0))];
        static float[] Run(MicFx fx, float[] input)
        {
            var output = new float[input.Length];
            var p = fx.Apply(new ArraySource(input));
            for (var pos = 0; pos < output.Length;) { var r = p.Read(output.AsSpan(pos, Math.Min(960, output.Length - pos))); if (r == 0) break; pos += r; }
            return output;
        }
        static double Rms(ReadOnlySpan<float> s) { double sum = 0; foreach (var v in s) sum += v * v; return Math.Sqrt(sum / s.Length); }

        var quiet = Tone(0.003f); // -50 dB: room noise level
        Debug.Assert(Math.Abs(Rms(Run(new MicFx(), quiet).AsSpan(n / 2)) - Rms(quiet.AsSpan(n / 2))) < 1e-4, "MicFx all off should pass audio unchanged");
        Debug.Assert(Rms(Run(new MicFx { Gate = 10 }, quiet).AsSpan(n / 2)) < Rms(quiet) * 0.1, "MicFx gate 10 should turn -50 dB noise down");
        var speech = Tone(0.1f); // -20 dB
        Debug.Assert(Rms(Run(new MicFx { Gate = 4 }, speech).AsSpan(n / 2)) > Rms(speech) * 0.95, "MicFx gate 4 must stay open for a -20 dB voice");
        var words = Tone(0.1f); quiet.AsSpan(n / 2).CopyTo(words.AsSpan(n / 2)); // voice, then room noise
        var gated = Run(new MicFx { Gate = 4 }, words);
        Debug.Assert(Rms(gated.AsSpan(n / 2 + 9600, 2400)) > Rms(quiet) * 0.9, "MicFx gate must hold open 100 ms after the voice stops");
        Debug.Assert(Rms(gated.AsSpan(n / 2 + 38400, 2400)) < Rms(quiet) * 0.1, "MicFx gate must close 400 ms after the voice stops");

        var loud = Tone(0.9f);
        Debug.Assert(Rms(Run(new MicFx { Comp = 10 }, loud).AsSpan(n / 2)) < Rms(loud) * 0.8, "MicFx comp 10 should turn a loud tone down");

        var burst = Tone(0.5f); Array.Clear(burst, n / 2, n / 2); // half a second of sound, then silence
        var tail = Rms(Run(new MicFx { Echo = 1 }, burst).AsSpan(n / 2 + 4800, 9600));
        Debug.Assert(tail > Rms(burst.AsSpan(0, n / 2)) * 0.02, $"MicFx pad echo (reverb) at top: tail too weak: {tail:F4}");
        var dry = Run(new MicFx(), burst);
        var withDelay = Run(new MicFx { Delay = 10 }, burst);
        Debug.Assert(Rms(withDelay.AsSpan(0, n / 2)) >= Rms(dry.AsSpan(0, n / 2)) * 0.95, "MicFx delay must not make the voice quieter");
    }

    sealed class ArraySource(float[] samples) : ISampleProvider
    {
        int position;
        public WaveFormat WaveFormat { get; } = Mixer.Format;
        public int Read(Span<float> buffer)
        {
            var r = Math.Min(buffer.Length, samples.Length - position);
            samples.AsSpan(position, r).CopyTo(buffer);
            position += r;
            return r;
        }
    }
}
