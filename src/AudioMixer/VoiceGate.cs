using NAudio.Dsp;
using NAudio.Wave;

namespace AudioMixer;

// Mic gate, modelled on Voicemeeter's gate parameters (user manual: threshold -60..-10 dB, damping, band-pass
// sidechain 100-4000 Hz at 1.5 octave, attack / hold / release). Our own code.
// The knob (0..10) moves the threshold from -60 to -15 dB. The rest is fixed for speech:
// - listens only to a 1.5-octave band around 1 kHz, so fan rumble and hiss do not open it;
// - opens at the threshold, closes 6 dB below it (no fluttering on the edge);
// - opens in 1 ms, stays open 200 ms after the voice drops, then closes over 150 ms;
// - closed = -30 dB, not silence, so it never sounds like a switch.
public sealed class VoiceGate(ISampleProvider source) : ISampleProvider
{
    const float HysteresisDb = 6, DampingDb = -30, AttackMs = 1, HoldMs = 200, ReleaseMs = 150;
    // 1.5 octave band: Q = sqrt(2^1.5) / (2^1.5 - 1)
    readonly BiQuadFilter band = BiQuadFilter.BandPassFilterConstantPeakGain(source.WaveFormat.SampleRate, 1000, 0.92f);
    readonly int channels = source.WaveFormat.Channels;
    readonly float rate = source.WaveFormat.SampleRate;
    float envelope, gainDb;
    int holdLeft;
    bool open;

    public float Knob { get; set; } // 0 = off
    public WaveFormat WaveFormat => source.WaveFormat;
    public float ThresholdDb => -60 + 4.5f * Knob;

    public int Read(Span<float> buffer)
    {
        var read = source.Read(buffer);
        if (Knob <= 0) { gainDb = 0; open = true; return read; }

        var openAt = MathF.Pow(10, ThresholdDb / 20);
        var closeAt = openAt * MathF.Pow(10, -HysteresisDb / 20);
        var envRelease = MathF.Exp(-1 / (0.02f * rate));          // 20 ms level follower
        var up = -DampingDb / (AttackMs / 1000 * rate);     // dB per sample: straight glide in dB, so it really
        var down = -DampingDb / (ReleaseMs / 1000 * rate);  // is fully open / closed after the attack / release time
        var hold = (int)(HoldMs / 1000 * rate);

        for (var i = 0; i + channels <= read; i += channels)
        {
            float mono = 0;
            for (var c = 0; c < channels; c++) mono += buffer[i + c];
            var level = MathF.Abs(band.Transform(mono / channels));
            envelope = level > envelope ? level : envelope * envRelease + level * (1 - envRelease);

            if (envelope >= openAt) { open = true; holdLeft = hold; }
            else if (holdLeft > 0) holdLeft--;
            else if (envelope < closeAt) open = false;  // between the two thresholds: stay as is

            gainDb = open ? Math.Min(0, gainDb + up) : Math.Max(DampingDb, gainDb - down);
            var gain = gainDb == 0 ? 1 : MathF.Pow(10, gainDb / 20);
            for (var c = 0; c < channels; c++) buffer[i + c] *= gain;
        }
        return read;
    }
}
