using System.Diagnostics;
using NAudio.Effects;
using NAudio.Wave;

namespace AudioMixer;

// Mic effects panel (all NAudio built-in effects). Knobs are 0..10, 0 = off.
// Tone/echo pad: ToneX -1 (low/warm) .. +1 (high/bright), Echo 0..1 (labelled "Echo", it is the reverb: amount and room size).
// Saved as-is in settings.json. The UI thread only writes these numbers; the audio thread applies them.
public sealed class MicFx
{
    public float Gate { get; set; }
    public float Comp { get; set; }
    public float Audibility { get; set; }
    public float Delay { get; set; }
    public float ToneX { get; set; }
    public float Echo { get; set; }

    public void CopyFrom(MicFx o) => (Gate, Comp, Audibility, Delay, ToneX, Echo) = (o.Gate, o.Comp, o.Audibility, o.Delay, o.ToneX, o.Echo);

    public ISampleProvider Apply(ISampleProvider source) => new Processor(source, this);

    // Order: gate (cut room noise between words), compressor (even out loud/quiet), tone + audibility EQ,
    // then the time effects: delay, reverb. These are added on top of the full voice (like an aux send),
    // not crossfaded, so turning them up never makes the voice itself quieter.
    sealed class Processor : ISampleProvider
    {
        readonly MicFx fx;
        readonly EffectChain chain;
        readonly GateEffect gate = new() { RangeDb = -60 };
        readonly CompressorEffect comp = new() { KneeDb = 6, AttackMs = 5, ReleaseMs = 120 };
        readonly EqualizerBand low = EqualizerBand.LowShelf(250, 0, 1), high = EqualizerBand.HighShelf(4000, 0, 1),
                               presence = EqualizerBand.Peaking(3000, 1, 0);
        readonly Equalizer eq;
        readonly DelayEffect delay = new() { DelayMs = 350, Damping = 0.4f, Mix = 1 };
        readonly ReverbEffect reverb = new() { Damping = 0.4f, Mix = 1 };
        float delaySend, reverbSend;
        float[] scratch = [];
        (float, float, float, float, float, float)? applied;

        public Processor(ISampleProvider source, MicFx fx)
        {
            this.fx = fx;
            eq = new Equalizer([low, high, presence]);
            chain = new EffectChain(source).Add(gate).Add(comp).Add(eq);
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
            gate.Bypass = k.g <= 0;
            gate.ThresholdDb = -65 + 4 * k.g;      // 1 = -61 dB (barely), 10 = -25 dB (only clear, close speech opens it)
            comp.Bypass = k.c <= 0;
            comp.Ratio = 1 + 0.9f * k.c;           // up to 10:1 (radio-style, very even)
            comp.ThresholdDb = -8 - 3.2f * k.c;    // down to -40 dB
            comp.MakeUpGainDb = 0.6f * -comp.ThresholdDb * (1 - 1 / comp.Ratio); // louder and denser as it goes up (limiter catches peaks)
            low.GainDb = -12 * k.x;                // pad left: warmer (more lows, fewer highs), right: brighter. Up to 12 dB.
            high.GainDb = 12 * k.x;
            presence.GainDb = 1.2f * k.a;          // clarity: up to +12 dB around 3 kHz, where speech is understood
            eq.Update();
            delaySend = 0.08f * k.d;               // up to 80%
            delay.Feedback = 0.25f + 0.035f * k.d; // more repeats as it goes up (0.6 at 10)
            reverbSend = k.e;                      // pad height: reverb up to 100% of the voice level
            reverb.RoomSize = 0.5f + 0.45f * k.e;  // and a bigger room as it goes up (0.95 at the top)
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
        Debug.Assert(Rms(Run(new MicFx { Gate = 10 }, quiet).AsSpan(n / 2)) < Rms(quiet) * 0.1, "MicFx gate 10 should silence -50 dB noise");

        var loud = Tone(0.9f);
        Debug.Assert(Rms(Run(new MicFx { Comp = 10 }, loud).AsSpan(n / 2)) < Rms(loud) * 0.8, "MicFx comp 10 should turn a loud tone down");

        var burst = Tone(0.5f); Array.Clear(burst, n / 2, n / 2); // half a second of sound, then silence
        var tail = Rms(Run(new MicFx { Echo = 1 }, burst).AsSpan(n / 2 + 4800, 9600));
        Debug.Assert(tail > Rms(burst.AsSpan(0, n / 2)) * 0.1, $"MicFx pad echo (reverb) at top: tail too weak: {tail:F4}");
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
