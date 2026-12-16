using System.Diagnostics;
using System.Runtime.InteropServices;

namespace AudioMixer;

// RNNoise on the mic. Takes interleaved stereo float (Mixer.Format), denoises the left channel
// (the mic is mono, Windows duplicates it) in 480-sample frames, and writes it to both channels.
// Strength 100% = one RNNoise pass (10 ms delay). Above 100%, extra passes run on the result (200% = 2, 300% = 3);
// each adds 10 ms. Measured extra removal at 200%: fan/hum 6-20 dB, keyboard clicks 7-14 dB; 300% adds 0-2 dB
// more on most noise. A voice-like signal kept its full level at every strength.
public sealed partial class NoiseFilter : IDisposable
{
    const int FrameSize = 480;          // RNNoise fixed frame: 10 ms at 48 kHz
    const float Scale = 32768f;         // RNNoise expects 16-bit sample range

    public const int MaxPasses = 3;

    // All passes always run, so each one's state is warm when the slider reaches it.
    readonly IntPtr[] states = [.. Enumerable.Range(0, MaxPasses).Select(_ => rnnoise_create(IntPtr.Zero))];
    readonly float[][] stage = [.. Enumerable.Range(0, MaxPasses + 1).Select(_ => new float[FrameSize])];  // [0] original, [k] after k passes
    readonly float[][] previous = [.. Enumerable.Range(0, MaxPasses).Select(_ => new float[FrameSize])];   // last frame of stage 0..2
    int filled;

    // strength 0..3. Between whole numbers it blends stage k-1 and stage k. Each pass lags its input by exactly
    // one frame (measured), so stage k-1 is taken one frame late to line up (no hollow sound).
    // Returns the stereo samples ready so far (may be empty, never more than input + one frame).
    public float[] Process(ReadOnlySpan<float> stereo, float strength = 1)
    {
        strength = Math.Clamp(strength, 0, MaxPasses);
        var pass = Math.Max(1, (int)MathF.Ceiling(strength));  // stage blended toward
        var mix = strength - (pass - 1);                         // 0..1

        var output = new List<float>(stereo.Length + FrameSize * 2);
        for (var i = 0; i < stereo.Length; i += 2)
        {
            stage[0][filled++] = stereo[i] * Scale;
            if (filled < FrameSize) continue;

            for (var k = 1; k <= MaxPasses; k++) rnnoise_process_frame(states[k - 1], stage[k], stage[k - 1]);
            for (var j = 0; j < FrameSize; j++)
            {
                var v = (mix * stage[pass][j] + (1 - mix) * previous[pass - 1][j]) / Scale;
                output.Add(v);
                output.Add(v);
            }
            for (var k = 0; k < MaxPasses; k++) Array.Copy(stage[k], previous[k], FrameSize);
            filled = 0;
        }
        return output.ToArray();
    }

    public void Dispose()
    {
        foreach (var s in states) rnnoise_destroy(s);
    }

    [LibraryImport("rnnoise")] private static partial IntPtr rnnoise_create(IntPtr model);
    [LibraryImport("rnnoise")] private static partial void rnnoise_destroy(IntPtr state);
    [LibraryImport("rnnoise")] private static partial float rnnoise_process_frame(IntPtr state, [Out] float[] output, float[] input);

    // Self-check (Debug builds, at startup): framing keeps every sample and fan-like noise is strongly reduced.
    // Uses low-passed noise: RNNoise barely touches synthetic white noise (measured -1 to -6 dB), real fan/hum gets -40 dB.
    [Conditional("DEBUG")]
    public static void SelfCheck()
    {
        using var filter = new NoiseFilter();
        var random = new Random(1);
        var input = new float[48000 * 2]; // 1 s stereo
        var fan = 0.0;
        for (var i = 0; i < input.Length; i += 2)
        {
            fan = 0.97 * fan + 0.25 * (random.NextDouble() - 0.5);
            input[i] = input[i + 1] = (float)(fan * 0.1);
        }

        var output = new List<float>();
        for (var pos = 0; pos < input.Length;)
        {
            var chunk = Math.Min(input.Length - pos, 2 * random.Next(1, 700)); // odd capture sizes, like WASAPI
            output.AddRange(filter.Process(input.AsSpan(pos, chunk)));
            pos += chunk;
        }

        Debug.Assert(output.Count == input.Length, $"NoiseFilter lost samples: {output.Count} of {input.Length}");
        static double Rms(IEnumerable<float> s) => Math.Sqrt(s.Average(x => (double)x * x));
        var reduction = Rms(output.Skip(output.Count / 2)) / Rms(input); // second half: past RNNoise warm-up
        Debug.Assert(reduction < 0.1, $"NoiseFilter did not reduce fan noise (ratio {reduction:F2})");

        // Fan noise: 300% must leave clearly less than 100% (measured 6-20 dB less). Not hiss: RNNoise treats it erratically.
        double FanLeft(float strength)
        {
            using var f = new NoiseFilter();
            var o = f.Process(input, strength);
            Debug.Assert(o.Length == input.Length, "NoiseFilter lost samples at strength " + strength);
            return Rms(o.Skip(o.Length / 2)) / Rms(input);
        }
        var (at100, at300) = (FanLeft(1), FanLeft(3));
        Debug.Assert(at300 < at100 * 0.6, $"NoiseFilter 300% is not stronger than 100% ({at300:F4} vs {at100:F4})");

        // Strength 0 must be the original mic, delayed by exactly one frame (960 stereo samples).
        using var passThrough = new NoiseFilter();
        var dry = passThrough.Process(input, strength: 0);
        for (var i = FrameSize * 2; i < dry.Length; i++)
            Debug.Assert(Math.Abs(dry[i] - input[i - FrameSize * 2]) < 1e-6, $"NoiseFilter strength 0 is not the delayed original at {i}");
        Debug.WriteLine($"NoiseFilter self-check ok: noise ratio {reduction:F3}");
    }
}
