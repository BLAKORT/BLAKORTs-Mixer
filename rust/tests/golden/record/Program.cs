// Records what the C# app's own sound code makes of a test voice. The Rust tests compare with these files.
// Run from this folder: dotnet run -c Release
using System.Runtime.InteropServices;
using AudioMixer;
using NAudio.Wave;

const int Seconds = 4;
void Save(string name, float[] s) => File.WriteAllBytes($"../{name}.f32", MemoryMarshal.AsBytes(s.AsSpan()).ToArray());
float[] Run(ISampleProvider p, int length, int block)
{
    var o = new float[length];
    for (var at = 0; at < length; at += block) p.Read(o.AsSpan(at, Math.Min(block, length - at)));
    return o;
}

// A made-up voice: words of a buzzing 120 Hz tone through moving formants, over fan noise.
var random = new Random(7);
var voice = new float[48000 * 2 * Seconds];
double phase = 0, fan = 0, f1 = 0, f2 = 0, b1 = 0, b2 = 0;
for (var i = 0; i < voice.Length / 2; i++)
{
    var t = i / 48000.0;
    var word = Math.Max(0, Math.Sin(2 * Math.PI * 1.1 * t)) * (t < 3.2 ? 1 : 0);
    phase += (110 + 25 * Math.Sin(2 * Math.PI * 0.7 * t)) / 48000;
    var buzz = (phase % 1) < 0.1 ? 1 : 0.0;
    var (h1, h2) = (500 + 250 * Math.Sin(2 * Math.PI * 2.3 * t), 1500 + 500 * Math.Sin(2 * Math.PI * 1.7 * t));
    b1 += 2 * Math.PI * h1 / 48000 * f1; f1 += 2 * Math.PI * h1 / 48000 * (buzz - b1 - 0.15 * f1);
    b2 += 2 * Math.PI * h2 / 48000 * f2; f2 += 2 * Math.PI * h2 / 48000 * (buzz - b2 - 0.1 * f2);
    fan = 0.97 * fan + 0.25 * (random.NextDouble() - 0.5);
    voice[2 * i] = voice[2 * i + 1] = (float)(0.35 * word * (0.6 * f1 + 0.3 * f2) + 0.02 * fan);
}
Save("voice", voice);

foreach (var (name, fx) in new (string, MicFx)[]
{
    ("off", new()), ("gate", new() { Gate = 5.47f }), ("comp", new() { Comp = 6 }), ("clarity", new() { Audibility = 7 }), ("delay", new() { Delay = 8 }),
    ("lo", new() { ToneX = -0.8f, Echo = 0.3f }), ("hi", new() { ToneX = 0.9f, Echo = 1 }), ("yours", new() { Gate = 5.4701037f, Comp = 1.0061706f, ToneX = -0.27443138f }),
}) Save(name, Run(fx.Apply(new Samples(voice)), voice.Length, 960));
Save("protect", Run(SoftClip.Protect(new Samples([.. voice.Select(v => v * SoftClip.FaderGain(3))])), voice.Length, 1920));
foreach (var (name, knob) in new[] { ("noise0", 0f), ("noise2", 2f), ("noise6", 6.483262f), ("noise10", 10f) })
{
    using var filter = new NoiseFilter();
    var o = new List<float>();
    for (var at = 0; at < voice.Length; at += 882) o.AddRange(filter.Process(voice.AsSpan(at, Math.Min(882, voice.Length - at)), knob));
    Save(name, [.. o]);
}
Console.WriteLine($"peak {voice.Max(Math.Abs):F2}");

sealed class Samples(float[] s) : ISampleProvider
{
    int at;
    public WaveFormat WaveFormat => Mixer.Format;
    public int Read(Span<float> b) { var n = Math.Min(b.Length, s.Length - at); s.AsSpan(at, n).CopyTo(b); at += n; return n; }
}

namespace AudioMixer { static class Mixer { public static readonly WaveFormat Format = WaveFormat.CreateIeeeFloatWaveFormat(48000, 2); } }
