using System.Diagnostics;
using NAudio.Effects;
using NAudio.Wave;

namespace AudioMixer;

// Keeps boosted audio (faders above 100%) inside the legal range without harsh clipping:
// untouched below 0.8, then a smooth curve that never exceeds 1.0.
public sealed class SoftClip(ISampleProvider source) : ISampleProvider
{
    const float Knee = 0.8f;

    public WaveFormat WaveFormat => source.WaveFormat;

    public int Read(Span<float> buffer)
    {
        var read = source.Read(buffer);
        for (var i = 0; i < read; i++) buffer[i] = Shape(buffer[i]);
        return read;
    }

    // Fader position to gain. Up to 100%: plain volume. Above: decibels, so each extra 100% is a clear step louder
    // (200% = +10 dB, about twice as loud to the ear; 300% = +20 dB, about four times). The limiter keeps it clean.
    public static float FaderGain(float fader) => fader <= 1 ? fader : MathF.Pow(10, (fader - 1) * 10 / 20);

    // Output protection for anything a fader can boost: a look-ahead limiter turns loud peaks down smoothly
    // (no distortion), holding them under the soft clipper's knee, which then only acts as a last safety net. Adds 5 ms.
    public static ISampleProvider Protect(ISampleProvider source) =>
        new SoftClip(new EffectChain(source).Add(new LimiterEffect { CeilingDb = -2.5f, ReleaseMs = 80 }));

    public static float Shape(float x)
    {
        var a = Math.Abs(x);
        if (a <= Knee) return x;
        return Math.Sign(x) * (Knee + (1 - Knee) * MathF.Tanh((a - Knee) / (1 - Knee)));
    }

    // Self-check (Debug builds, at startup): unchanged below the knee, never above 1, always rising.
    [Conditional("DEBUG")]
    public static void SelfCheck()
    {
        var previous = -1f;
        for (var x = 0f; x <= 10f; x += 0.001f)
        {
            var y = Shape(x);
            Debug.Assert(x > Knee || y == x, $"SoftClip changed {x} below the knee");
            Debug.Assert(y <= 1f && y >= previous, $"SoftClip out of range or not rising at {x}");
            Debug.Assert(Shape(-x) == -y, "SoftClip not symmetric");
            previous = y;
        }
        Debug.Assert(FaderGain(0.5f) == 0.5f && FaderGain(1) == 1, "FaderGain below 100% must be plain volume");
        Debug.Assert(Math.Abs(FaderGain(2) - 3.1623f) < 0.001f && Math.Abs(FaderGain(3) - 10) < 0.001f, "FaderGain should be +10 dB at 200%, +20 dB at 300%");

        // 300% boost of a loud tone through the protection: peaks held under the knee (limiter did the work, no clipping).
        var tone = Enumerable.Range(0, 96000).Select(i => 0.8f * FaderGain(3) * MathF.Sin(2 * MathF.PI * 200 * (i / 2) / 48000f)).ToArray();
        var output = new float[tone.Length];
        var p = Protect(new Source(tone));
        for (var pos = 0; pos < output.Length;) pos += p.Read(output.AsSpan(pos, Math.Min(960, output.Length - pos)));
        var peak = output.Skip(48000).Max(Math.Abs);
        Debug.Assert(peak < Knee && peak > 0.6f, $"Protect should hold a 300% boost just under the knee, got peak {peak:F3}");
    }

    sealed class Source(float[] samples) : ISampleProvider
    {
        int position;
        public WaveFormat WaveFormat { get; } = Mixer.Format;
        public int Read(Span<float> buffer)
        {
            var n = Math.Min(buffer.Length, samples.Length - position);
            samples.AsSpan(position, n).CopyTo(buffer);
            position += n;
            return n;
        }
    }
}
