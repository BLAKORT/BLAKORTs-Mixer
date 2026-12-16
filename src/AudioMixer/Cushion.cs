using System.Diagnostics;
using NAudio.Wave;

namespace AudioMixer;

// Sits between a capture buffer and a headset player running on another device's clock.
// Waits for a small cushion before playing, so short bursts and gaps in delivery never run the player dry (the crackle),
// and trims back to the cushion when the source clock runs faster, so the delay never grows.
public sealed class Cushion(BufferedWaveProvider source, int targetMs = 40, int maxMs = 120) : ISampleProvider
{
    readonly int target = source.WaveFormat.AverageBytesPerSecond / 1000 * targetMs;
    readonly int max = source.WaveFormat.AverageBytesPerSecond / 1000 * maxMs;
    bool primed;

    public WaveFormat WaveFormat { get; } = WaveFormat.CreateIeeeFloatWaveFormat(source.WaveFormat.SampleRate, source.WaveFormat.Channels);

    public int Read(Span<float> buffer)
    {
        var want = buffer.Length * 4;
        if (!primed && source.BufferedBytes < target + want) { buffer.Clear(); return buffer.Length; }
        primed = true;
        if (source.BufferedBytes > max + want) Skip(source.BufferedBytes - target - want);
        if (source.BufferedBytes < want) primed = false; // ran dry: wait for a new cushion instead of stuttering
        source.Read(System.Runtime.InteropServices.MemoryMarshal.AsBytes(buffer)); // ReadFully source: zero-filled if short
        return buffer.Length;
    }

    void Skip(int bytes)
    {
        bytes -= bytes % source.WaveFormat.BlockAlign;
        source.Read(new byte[bytes]);
    }

    public static void SelfCheck()
    {
        var f = Mixer.Format;
        var src = new BufferedWaveProvider(f, TimeSpan.FromSeconds(1)) { ReadFully = true, DiscardOnBufferOverflow = true };
        var c = new Cushion(src);
        var ones = new float[f.SampleRate / 100 * 2]; Array.Fill(ones, 1f); // 10 ms of 1.0
        void Feed(int ms) { for (var i = 0; i < ms / 10; i++) src.AddSamples(System.Runtime.InteropServices.MemoryMarshal.AsBytes(ones.AsSpan()).ToArray(), 0, ones.Length * 4); }
        var outBuf = new float[ones.Length];
        Feed(20); c.Read(outBuf);
        Debug.Assert(outBuf[0] == 0, "Cushion: plays before the cushion is filled");
        Feed(40); c.Read(outBuf);
        Debug.Assert(outBuf[0] == 1, "Cushion: does not play once filled");
        Feed(300); c.Read(outBuf);
        Debug.Assert(src.BufferedDuration.TotalMilliseconds <= 60, "Cushion: does not trim a growing delay");
    }
}
