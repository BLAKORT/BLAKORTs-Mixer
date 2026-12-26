# Decisions: where the Rust version differs from the C# app, and why

The rule was: same behaviour as the C# app 1.6.2. Every known difference is listed here.

- **No rust-anything bridge.** That tool swaps static methods one by one and keeps the C# window. Here the window is Rust too, so its principles were used instead: record the original's output first (`tests/golden`), then fix the port and never the recording.
- **Noise removal** uses `nnnoiseless`, a Rust port of the same RNNoise network, not the same build. The difference is 31-38 dB below the sound overall (mostly the first 0.4 s) and 55-75 dB after that. The test accepts 30 dB or better. The other effects and the limiter are identical to the C# output.
- **Own settings folder**, `%APPDATA%\AudioMixer-rust`. The first start copies the C# app's settings and never writes to them. "Start with Windows" uses the C# app's entry, so it goes on working after an update.
- **Not in this version:** the question that offers to replace a frozen mixer.
- **The updater** keeps the C# app's file names, arguments and events, so a C# mixer (1.5.0 or newer) updates to this one by itself. For that the program is called `AudioMixer.exe`. It also removes the C# app's own .NET files, and nothing else. A version that does not start is undone.
- **Layout and Edit layout** are normal pieces of an own layout and keep their place. The row above the pieces shows only while editing, or when a layout has no such buttons.
- **One view for all layouts.** Default is drawn by the same code as your own layouts.
- **File strip** takes over nothing from Windows; app strips at exactly 100 % take over the volume Windows remembers for the app, as in the C# app.
- **"Stream sound to" changes only the stream output.** The C# app restarts all audio for it; here your voice, the apps and a recording go on.
- **The mic comes back by itself.** The C# app does not notice when Windows or another app stops its mic recording; it stays silent until a restart. Here the mic is opened again within a few seconds, also when it only stops sending. The log names the mic.
- **Own layouts zoom with the window**, like Default (since 1.7.1). In the C# app a bigger window only had more empty space. While editing, the window size only gives room.
- **The Soundboard folds in own layouts too**, and the strips and the window follow, as in Default. Each layout remembers it. While editing everything shows.
- **Without a real mic there is no mic.** The C# app then uses CABLE Output, which carries its own mix: an echo. A mic that is plugged in later is used at once.
- **The mixer never plays into the cable.** When the chosen output is unplugged and Windows moves its default to a CABLE device, the mixer takes a real output instead. The C# app follows Windows there.
- **The "Reconnecting" cover** shows only when a reconnect takes longer than half a second.
- **Themes** (More > Theme) are new. Purple is the default and looks as before. The app icon, the red mute dot and the warnings keep their colours.
- **Soft movement** is new: buttons fade, and the sounds slide out from under their title. The window itself changes size in one step, because resizing it in steps stutters. Windows' "Animation effects" setting turns all of it off.
- **`MIXER_UI_TEST`** exists only in debug builds: it shows the window without VB-CABLE.

`THIRD-PARTY-NOTICES.md` is made by `python licences.py`. Run it after changing a package, and put the file and `LICENSE` in the release zip.
