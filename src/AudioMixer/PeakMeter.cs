using System.Diagnostics;
using NAudio.Wave;

namespace AudioMixer;

// Level meters: passes audio through and remembers the loudest sample since the meter last looked.
public sealed class PeakMeter(ISampleProvider source) : ISampleProvider
{
    float peak;

    public WaveFormat WaveFormat => source.WaveFormat;

    public int Read(Span<float> buffer)
    {
        var read = source.Read(buffer);
        var max = 0f;
        foreach (var s in buffer[..read]) max = Math.Max(max, Math.Abs(s));
        if (max > peak) peak = max; // a lost race only drops one 10 ms peak from the display
        return read;
    }

    public float TakePeak() => Interlocked.Exchange(ref peak, 0);

    // Linear peak to meter height 0..1 on a -60..0 dB scale, which matches how loud things sound.
    public static double ToDisplay(float peak) => peak <= 0.001f ? 0 : Math.Clamp((20 * Math.Log10(peak) + 60) / 60, 0, 1);

    // Rises at once, falls about 0.75 per second, so short peaks stay visible.
    public static double Smooth(double shown, double now) => Math.Max(now, shown - 0.03);

    [Conditional("DEBUG")]
    public static void SelfCheck()
    {
        Debug.Assert(ToDisplay(0) == 0 && ToDisplay(1) == 1 && ToDisplay(3) == 1, "PeakMeter ends wrong");
        Debug.Assert(Math.Abs(ToDisplay(0.1f) - 2 / 3.0) < 1e-6, "PeakMeter -20 dB should be 2/3 height");
        Debug.Assert(Smooth(0.5, 0.9) == 0.9 && Math.Abs(Smooth(0.5, 0) - 0.47) < 1e-9, "PeakMeter smoothing wrong");
    }
}
