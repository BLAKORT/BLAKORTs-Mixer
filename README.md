<div align="center">

<img src="docs/icon.png" width="96" alt="BLAKORT's Mixer icon">

# BLAKORT's Mixer

**Choose exactly what your Discord friends hear from your PC, one app at a time.**
A free, lightweight audio mixer for Windows with mic effects and noise removal.

**[الدليل بالعربي](docs/README.ar.md)**

[![Download](https://img.shields.io/badge/Download-Windows%20x64-6857AE?style=for-the-badge&logo=windows)](https://github.com/BLAKORT/BLAKORTs-Mixer/releases/latest)

[![Latest release](https://img.shields.io/github/v/release/BLAKORT/BLAKORTs-Mixer?color=6857AE)](https://github.com/BLAKORT/BLAKORTs-Mixer/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/BLAKORT/BLAKORTs-Mixer/total?color=324494)](https://github.com/BLAKORT/BLAKORTs-Mixer/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-324494)](LICENSE)
![Windows 11](https://img.shields.io/badge/Windows-11-5C4AA0)

<img src="docs/screenshot.png" width="860" alt="BLAKORT's Mixer window">

</div>

## Why

Sharing music or a video on a Discord call usually means sharing *everything*: notifications, game sounds, other tabs.
BLAKORT's Mixer gives every app its own strip, so you tick **Send to Mic** only on what you want to share.

## Features

| | |
|---|---|
| 🎚️ **A strip per app** | Each with a fader, Mute and a live level meter. **+ Add strip** for more apps, **Edit strips** to move, rename or remove them. Right-click a strip to hide it: it keeps working. A strip keeps its settings while its app is closed and picks it up again when it opens. |
| 🧩 **Your own layouts** | **Layout** switches between Default, a small **TinyMixer** and layouts you make. Move, resize, hide or add every button and strip, with undo (Ctrl+Z). Each layout keeps its own window size and place. |
| 🎨 **Themes** | More → Theme: Purple, Midnight blue, Deep teal, Ember, Rose, Black, or **Your color** with your own color and strength. |
| 📤 **Send to Mic** | Tick any app to play it into your virtual mic, so your Discord call (or any app using that mic) hears it. Discord is never sent back to itself, so nobody hears an echo. |
| 🔴 **Send to Stream** | A separate mix for TikTok LIVE Studio, OBS and other stream apps: put Discord voices and the game on stream, keep music or videos just for you. Each app strip has its own **Stream level** (0-200%), so a loud game can be turned down for viewers only. |
| 🦆 **Auto-duck** | Tick **Auto-duck** on an app strip and it gets quieter while your friends talk in Discord, then fades back. Click **Me** next to it and it also gets quieter while you talk. **Duck to** sets how quiet (30% to start with). Great for music or a loud game. |
| ✨ **Music effects** | Click **FX** next to an app's fader to give it an echo and change its tone. With **Send to Mic** on, your friends hear it too; *Send to Stream* stays clean. While FX is on you hear the app slightly late, so it is made for music, not for games or videos. |
| 🔊 **Soundboard** | Three sounds on the Mic strip, each with its own hotkey, also inside games. They play into your mic, even while you're muted, with one volume slider. Same key again stops the sound. The small arrow folds it away. |
| 🎙️ **Mic up to 300%** | With a limiter, so it never clips harshly. |
| 🔇 **Noise removal** | RNNoise AI noise removal with a strength control: keyboard, fans and room noise disappear. |
| ✨ **Mic effects** | Gate with hold and soft close, compressor with auto make-up, clarity, delay, and a Color pad: Lo/Hi tone, brightness, and a small echo. |
| 💾 **Mic presets** | Save your mic effects under a name (Discord, Stream, Night) and switch with one click. |
| ⌨️ **Mute hotkey** | Pick your own keys (More → Mute hotkey) to mute and unmute your mic from anywhere, also inside games. A short, soft sound confirms, and the taskbar button and tray icon show when you're muted. |
| 🎙️ **Mic picker** | Choose which microphone to use, right on the Mic strip. Your mic always goes to Discord; **Mute** silences it. |
| 🎧 **Listen** | Hear your own mic with all effects. While on, Discord and the stream don't hear you, so you can test your sound privately. |
| ⏺️ **Record** | One click records everything you hear plus your mic, as WAV files. Play reloads the last recording. |
| 📂 **Play files** | Play any audio file to yourself and to your call, up to 300%. |
| 🌙 **Tray app** | Dark theme, remembers your settings, can start with Windows. Drag the window edge to make everything bigger or smaller. |
| 🔌 **Device recovery** | Unplug your headset, change the default output, or wake the PC: the mixer reconnects its audio by itself in about a second. |
| 🔔 **One-click update** | **Update available** shows in the top bar when a new version is out. Click it: the mixer downloads and checks the update, then restarts. If the new version doesn't start, the old one comes back. |
| ✅ **Setup check** | More → Setup check tests VB-CABLE, your mic and Discord's input, and says how to fix what is wrong. |
| 🐞 **Report a problem** | More → Report a problem opens a GitHub issue with your version filled in, plus the folder with `log.txt` to attach. |

**Light and safe:** one small program (a 4 MB download), no driver of its own and nothing injected into games. It only uses Windows' built-in audio features, plus the free VB-CABLE virtual microphone.

## Make it fit

<div align="center">
<img src="docs/layouts.png" width="648" alt="TinyMixer in use, and the same layout while editing">
</div>

Click **Layout** → **TinyMixer** for a small window that fits beside Discord. Click **Edit layout** to change it:

- **Move:** drag a piece. Drag a strip's name or background to move the whole strip.
- **Resize:** drag the lower right corner.
- **Hide:** click ✕. **+ Add** brings it back.
- **Undo:** press **Ctrl+Z** or click **Undo**.

**Default** can be edited too: **Layout** → **Edit Default**. **Reset default** brings the original back, and **Save as new** keeps your version as its own layout.

<div align="center">
<img src="docs/themes.png" width="860" alt="The six ready-made themes: Purple, Midnight blue, Deep teal, Ember, Rose and Black">
</div>

Pick a look under **More** → **Theme**. You see it right away, and **Cancel** goes back to the old one.

## Quick start

**1. Install VB-CABLE (free, once)**
Download `VBCABLE_Driver_Pack` from [vb-audio.com/Cable](https://vb-audio.com/Cable/), unzip it, right-click `VBCABLE_Setup_x64.exe` → **Run as administrator** → **Install Driver**, then restart Windows.

**2. Get the mixer**
Download `BLAKORTs-Mixer-win-x64.zip` from [**Releases**](https://github.com/BLAKORT/BLAKORTs-Mixer/releases/latest), unzip it anywhere and run `AudioMixer.exe`.
Nothing else to install.

> Windows may say **"Windows protected your PC"** because the app is not code-signed (signing costs money). Click **More info** → **Run anyway**.

**3. Set up Discord (once)**
Discord → **User Settings** → **Voice & Video**:

- **Input Device:** `CABLE Output (VB-Audio Virtual Cable)`
- **Noise Suppression:** None (the mixer already removes noise; Discord's filter would cut the music you share)
- **Output Device:** leave it on your headset or speakers

Done. Your mic now reaches Discord through the mixer. Tick **Send to Mic** on any app to share it.

## Streaming (optional)

Give your stream its own mix, separate from Discord.

> **You need a spare, silent output for this.** The stream mix plays to a real output device, so it must be one you don't listen to: an unused jack, a digital (S/PDIF) output, or a monitor without speakers. If your PC has none, you can buy an extra virtual cable instead: **VB-Cable A+B** from VB-Audio (paid, licensed per PC). Once installed, its *CABLE-A Input* shows up in **Stream sound to**.

1. In the mixer's top bar, set **Stream sound to** a spare output nobody listens to (for example *Realtek Digital Output*, an unused jack, or a monitor without speakers). Each strip gets a **Send to Stream** toggle.
2. In your stream app, capture that same device as speaker / desktop audio:
   - **TikTok LIVE Studio:** Audio mixer → Speaker → Device settings → pick that device. Remove or mute your normal speakers there.
   - **OBS:** add *Audio Output Capture* and pick that device; mute *Desktop Audio*.
3. Tick **Send to Stream** on the apps viewers should hear, and set each strip's **Stream level** to balance them (game quieter, for example). It changes only the stream, not what you hear or Discord.
4. **Your voice:** set the stream app's microphone to `CABLE Output (VB-Audio Virtual Cable)`. It carries your mic with noise removal and effects; use the stream app's own slider for your voice level. Note: anything with **Send to Mic** on is in that source too.
5. Use no other speaker or microphone sources in the stream app, so nothing gets in that the mixer does not control.

## FAQ

<details>
<summary><b>Windows says "Windows protected your PC". Is it safe?</b></summary>

That is Microsoft Defender SmartScreen. It warns about every app that is new and not code-signed (a signing certificate costs money every year), not because it found anything. Click **More info** → **Run anyway**. It asks once per version.

Want to check first? The code is all here, and the zip is built from it. You can also right-click the zip → **Scan with Microsoft Defender**.
</details>

<details>
<summary><b>Friends hear my voice twice when I share my whole screen in Discord</b></summary>

The mixer prevents this by taking CABLE Input for itself (Windows "exclusive mode"), so Discord's screen share can't record it. If Windows doesn't allow that, the top bar shows **⚠ Screen share may double your voice**. To fix it:

1. Press **Win + R**, type `mmsys.cpl`, press Enter.
2. **Playback** tab: double-click **CABLE Input**.
3. **Advanced** tab: tick **Allow applications to take exclusive control of this device**, then OK.
4. Close the mixer from the tray (**Exit**) and start it again.

Sharing a single window instead of the whole screen also avoids it.
</details>

<details>
<summary><b>Is it safe with anti-cheat games?</b></summary>

The mixer never touches game files or memory and adds no driver of its own. It listens to an app's sound through Windows' own audio API (the same one recording tools use). VB-CABLE is a signed driver from VB-Audio, widely used for streaming.
</details>

<details>
<summary><b>Why do app faders stop at 100%?</b></summary>

Windows allows an app's volume up to 100%. The mic and file player are played by the mixer itself, so they can go to 300%.
</details>

<details>
<summary><b>Does it work on Windows 10?</b></summary>

No. Capturing one app's sound needs Windows build 20348 or newer, which means Windows 11.
</details>

<details>
<summary><b>My friends can't hear me.</b></summary>

Click **More → Setup check** first: it finds most problems by itself. Or check that Discord's Input Device is `CABLE Output`, the right mic is picked on the Mic strip, and **Mute** and **Listen** are off.
</details>

<details>
<summary><b>A strip or button is gone.</b></summary>

In the Default layout, click **Hidden** in the top bar. In your own layout, click **Edit layout** → **+ Add**. To get the original look back, click **Layout** → **Default**, and if you changed Default: **Edit layout** → **Reset default**.
</details>

<details>
<summary><b>How do I close it?</b></summary>

The X button hides it to the tray. Right-click the tray icon → **Exit** to quit.
</details>

<details>
<summary><b>Where are my recordings and settings?</b></summary>

Recordings: `Music\Audio Mixer` (or click **See recordings**). Settings: `%APPDATA%\AudioMixer-rust`. Versions before 1.7.0 used `%APPDATA%\AudioMixer`; the first start of 1.7.0 copies them and leaves the old ones as they are.
</details>

<details>
<summary><b>How do I update?</b></summary>

When **Update available** shows in the top bar, click it and say yes. The mixer updates itself and restarts. Your settings stay.

**From version 1.4.5 or older**, update by hand one last time: download the new zip, right-click the tray icon → **Exit**, then unzip over your old folder.
</details>

## Build from source

Needs [Rust](https://rustup.rs) with the Visual Studio C++ build tools, which its installer offers.

```powershell
cd rust
cargo build --release
```

The program is then `rust\target\release\AudioMixer.exe`. The code is explained in [rust/MAP.md](rust/MAP.md).

The folder `src` holds the old C# version (up to 1.6.1). The sound tests of the Rust version compare with it.

## Feedback

Found a bug or have an idea? [Open an issue](https://github.com/BLAKORT/BLAKORTs-Mixer/issues). Stars ⭐ help others find the project.

## Credits

Built by BLAKORT with the help of [Claude](https://claude.ai) (AI).

## License

[MIT](LICENSE). Third-party licenses: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
VB-CABLE is made by VB-Audio Software and is not included.
