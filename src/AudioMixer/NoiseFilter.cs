using System.Diagnostics;
using System.Runtime.InteropServices;

namespace AudioMixer;

// RNNoise on the mic. Takes interleaved stereo float (Mixer.Format), denoises the left channel
// (the mic is mono, Windows duplicates it) in 480-sample frames, and writes it to both channels. 10 ms delay.
// Knob 0..10, like Voicemeeter's Denoiser knob:
//   0..2  blends the original into RNNoise (2 = full RNNoise, the old "100%").
//   2..10 also turns the leftover noise down between words, using RNNoise's own voice detector, up to 30 dB at 10.
// This replaces the old stacked passes (each added 10 ms and only a little cleaning).
public sealed partial class NoiseFilter : IDisposable
{
    const int FrameSize = 480;          // RNNoise fixed frame: 10 ms at 48 kHz
    const float Scale = 32768f;         // RNNoise expects 16-bit sample range
    public const float MaxKnob = 10;
    public const float DefaultKnob = 5;

    const float VoiceOn = 0.6f;         // RNNoise voice probability that counts as talking
    const int HoldFrames = 25;          // keep open 250 ms after the last voiced frame, so word endings stay
    const float ReleaseDbPerFrame = 2;  // then close by 2 dB per 10 ms (smooth, no switch sound)

    readonly IntPtr state = rnnoise_create(IntPtr.Zero);
    readonly float[] input = new float[FrameSize], denoised = new float[FrameSize], previous = new float[FrameSize];
    int filled, hold;
    float closedDb;                     // current extra reduction between words, 0 = open

    // Old settings stored 0..3 (100% = 1, 300% = 3). Same sound at the same place: 100% -> 2, 250% -> 8, 300% -> 10.
    public static float KnobFromOldStrength(float s) => s <= 1 ? 2 * s : Math.Min(MaxKnob, 2 + 4 * (s - 1));

    // Returns the stereo samples ready so far (may be empty, never more than input + one frame).
    public float[] Process(ReadOnlySpan<float> stereo, float knob = DefaultKnob)
    {
        knob = Math.Clamp(knob, 0, MaxKnob);
        var mix = Math.Min(1, knob / 2);                         // RNNoise vs original
        var maxDb = knob <= 2 ? 0 : 30 * (knob - 2) / 8;         // extra reduction between words

        var output = new List<float>(stereo.Length + FrameSize * 2);
        for (var i = 0; i < stereo.Length; i += 2)
        {
            input[filled++] = stereo[i] * Scale;
            if (filled < FrameSize) continue;

            // The voice probability is for this input frame; the denoised output lags it by one frame (measured),
            // so the detector sees speech 10 ms before it plays: words open on time.
            var voice = rnnoise_process_frame(state, denoised, input);
            if (voice >= VoiceOn) hold = HoldFrames;
            var startDb = closedDb;
            closedDb = hold > 0 ? 0 : Math.Min(maxDb, closedDb + ReleaseDbPerFrame);
            if (hold > 0) hold--;

            for (var j = 0; j < FrameSize; j++)
            {
                var db = startDb + (closedDb - startDb) * j / FrameSize;  // glide across the frame, no clicks
                var gain = MathF.Pow(10, -db / 20);
                var v = gain * (mix * denoised[j] + (1 - mix) * previous[j]) / Scale; // original taken one frame late to line up
                output.Add(v);
                output.Add(v);
            }
            Array.Copy(input, previous, FrameSize);
            filled = 0;
        }
        return output.ToArray();
    }

    public void Dispose() => rnnoise_destroy(state);

    [LibraryImport("rnnoise")] private static partial IntPtr rnnoise_create(IntPtr model);
    [LibraryImport("rnnoise")] private static partial void rnnoise_destroy(IntPtr state);
    [LibraryImport("rnnoise")] private static partial float rnnoise_process_frame(IntPtr state, [Out] float[] output, float[] input);

    // Self-check (Debug builds, at startup): framing keeps every sample and fan-like noise is strongly reduced.
    // Uses low-passed noise: RNNoise barely touches synthetic white noise (measured -1 to -6 dB), real fan/hum gets -40 dB.
    [Conditional("DEBUG")]
    public static void SelfCheck()
    {
        var random = new Random(1);
        var input = new float[48000 * 2]; // 1 s stereo
        var fan = 0.0;
        for (var i = 0; i < input.Length; i += 2)
        {
            fan = 0.97 * fan + 0.25 * (random.NextDouble() - 0.5);
            input[i] = input[i + 1] = (float)(fan * 0.1);
        }
        static double Rms(IEnumerable<float> s) => Math.Sqrt(s.Average(x => (double)x * x));

        using (var filter = new NoiseFilter())
        {
            var output = new List<float>();
            for (var pos = 0; pos < input.Length;)
            {
                var chunk = Math.Min(input.Length - pos, 2 * random.Next(1, 700)); // odd capture sizes, like WASAPI
                output.AddRange(filter.Process(input.AsSpan(pos, chunk), 2));
                pos += chunk;
            }
            Debug.Assert(output.Count == input.Length, $"NoiseFilter lost samples: {output.Count} of {input.Length}");
        }

        double FanLeft(float knob)
        {
            using var f = new NoiseFilter();
            var o = f.Process(input, knob);
            Debug.Assert(o.Length == input.Length, "NoiseFilter lost samples at knob " + knob);
            return Rms(o.Skip(o.Length / 2)) / Rms(input); // second half: past warm-up and the release glide
        }
        var (at2, at10) = (FanLeft(2), FanLeft(10));
        Debug.Assert(at2 < 0.1, $"NoiseFilter did not reduce fan noise (ratio {at2:F2})");
        Debug.Assert(at10 < at2 * 0.1, $"NoiseFilter knob 10 is not 20 dB+ stronger than 2 between words ({at10:F5} vs {at2:F5})");

        // Knob 0 must be the original mic, delayed by exactly one frame (960 stereo samples).
        using var passThrough = new NoiseFilter();
        var dry = passThrough.Process(input, 0);
        for (var i = FrameSize * 2; i < dry.Length; i++)
            Debug.Assert(Math.Abs(dry[i] - input[i - FrameSize * 2]) < 1e-6, $"NoiseFilter knob 0 is not the delayed original at {i}");

        Debug.Assert(KnobFromOldStrength(1) == 2 && KnobFromOldStrength(2.5f) == 8 && KnobFromOldStrength(3) == 10, "NoiseFilter old strength mapping");
        Debug.WriteLine($"NoiseFilter self-check ok: fan left at 2 = {at2:F4}, at 10 = {at10:F5}");
    }
}
