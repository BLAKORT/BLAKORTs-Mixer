# BLAKORT's Mixer

A small, free audio mixer for Windows. Pick what Discord hears from your PC, one app at a time, with mic effects and noise removal. No virtual-driver of its own, nothing injected into games.

![BLAKORT's Mixer](docs/screenshot.png)

## Features

- **A strip per app:** Discord, two media apps (for example Chrome, Spotify) and a game. Each has a volume fader, Mute and a live level meter.
- **Send to Discord:** tick an app to let your Discord call hear it. Discord itself is never sent back to Discord, so nobody hears an echo of themselves.
- **Mic:** fader up to 300%, noise removal (RNNoise) with a strength control, and an effects panel: gate, compressor, clarity, delay, a warm/bright tone and echo pad.
- **Listen:** hear your own mic with all effects, exactly as Discord gets it.
- **Record:** one click records everything you hear plus your mic (WAV, in `Music\Audio Mixer`). Play reloads the last recording. Open any audio file and play it to yourself and to Discord, up to 300%.
- **Tray app:** starts with Windows if you want, remembers all settings, dark theme.

## Requirements

- **Windows 11.** Capturing one app's sound needs Windows build 20348 or newer; Windows 10 is not supported.
- **VB-CABLE** (free, by VB-Audio). It is the virtual microphone Discord listens to. The app tells you how to get it on first start.

## Install

1. Install VB-CABLE: download `VBCABLE_Driver_Pack` from https://vb-audio.com/Cable/, unzip it, right-click `VBCABLE_Setup_x64.exe`, **Run as administrator**, **Install Driver**, then restart Windows.
2. Download `BLAKORTs-Mixer-win-x64.zip` from the [Releases](../../releases) page and unzip it anywhere, for example `%LOCALAPPDATA%\Programs\BLAKORTs Mixer`.
3. Run `AudioMixer.exe`. Windows may show "Windows protected your PC" because the app is not code-signed: click **More info**, then **Run anyway**.
4. Optional: tick **Start with Windows** in the app.

No .NET install is needed: the release includes it.

## Set up Discord (once)

In Discord, **User Settings, Voice & Video**:

1. **Input Device:** `CABLE Output (VB-Audio Virtual Cable)`.
2. **Noise Suppression:** None (the mixer already removes noise; Discord's own filter would cut music and game sound you send).
3. Leave **Output Device** on your headset or speakers.

Your mic now reaches Discord through the mixer. Tick **Send to Discord** on any strip to add that app.

## Notes

- **App faders stop at 100%**, the most Windows allows for one app. Mic and File go to 300% (+20 dB) with a limiter, so they never clip harshly.
- **Mixer sound to** (top bar) picks where you hear the mixer's own sound: Listen and File. Apps keep playing to Windows' output.
- To quit, right-click the tray icon and choose **Exit**. The X button only hides the window.
- Settings are in `%APPDATA%\AudioMixer`.

## Build from source

Needs the .NET 10 SDK.

```powershell
dotnet build src/AudioMixer
dotnet publish src/AudioMixer -c Release -r win-x64 --self-contained true -o release
```

## License

MIT, see [LICENSE](LICENSE). Third-party licenses: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
