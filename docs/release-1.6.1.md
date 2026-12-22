## BLAKORT's Mixer 1.6.1

Bug fixes only. Thanks to the two users who sent their log files.

### Fixed

- 🔊 **Soundboard:** choosing another file for a sound that already has one no longer closes the mixer.
- 📡 **Stream sound to:** if the output you pick can't be opened, the mixer keeps running with the stream off and tells you. Before, it got stuck on "Waiting for your audio devices…", and then didn't start again.
- 🧊 **Frozen mixer:** if the mixer doesn't answer and you start it again, it offers to close the frozen one.
- 💬 If another app is holding CABLE Input, the mixer now says so while it waits.

### How to update

- **From 1.5.0 or newer:** click **Update available** in the mixer. It updates itself and restarts. Your settings stay.
- **From 1.4.5 or older:** download **`BLAKORTs-Mixer-win-x64.zip`** below. Right-click the tray icon → **Exit** first (the X button only hides the mixer), then unzip over your old folder. Your settings stay.

**The mixer doesn't start at all?** Press **Win + R**, open `%APPDATA%\AudioMixer`, delete `stream.txt`, start the mixer and update.
