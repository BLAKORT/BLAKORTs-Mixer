# Map

| Rust | C# | Does |
|---|---|---|
| `src/dsp.rs` | MicFx, VoiceGate, NoiseFilter, SoftClip | sound maths, tested against the C# output |
| `src/audio.rs` | Mixer, AppCapture, parts of MainWindow | devices, captures, mixing, files, recording |
| `src/engine.rs` | MainWindow (timer), Mixer | one thread that makes the devices match the settings |
| `src/config.rs` | StripState, UiSettings, Log | settings, state, log |
| `src/layout.rs` | MainWindow.Layouts | rules for boxes and layouts |
| `src/ui.rs` | MainWindow, Dialogs, SetupCheck | the window |
| `src/theme.rs` | (new in Rust) | the colours of every theme, made from the purple one |
| `src/update.rs` | Updater, UpdateCheck | the one-click update; a C# mixer updates to this one with the same steps |
| `src/sys.rs` | Tray, Hotkeys, Autostart | tray, hotkeys, start with Windows, icons |

Build: `cargo build --release` gives `target/release/AudioMixer.exe`.
Tests: `cargo test`. With VB-CABLE and no mixer running, also `cargo test -- --ignored the_mic_chain`.
Try it without touching any settings: `AudioMixer.exe --data <empty folder>`.

Tested on real devices on 2026-12-22: app capture to CABLE and to a stream output, volume, soundboard, record, mic chain (with a tone), mute hotkey, tray, closing. On 2026-12-23: a real voice, mic replug (both by the user), switching the stream output without a gap.
Not tested yet: auto-duck with friends talking, unplugging the headset, sleep and wake, long running (hours).
