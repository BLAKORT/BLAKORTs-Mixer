## BLAKORT's Mixer 1.5.1

Bug fixes only.

### Fixed

- 🎚️ **Fader and Mute work while an app is closed:** what you set on the strip is applied when the app opens. A strip you never touched still takes over the app's own Windows volume.
- 📡 **Send to Stream stays ticked** when the stream output is unplugged, missing or off.
- 🎙️ **A newly picked mic comes back** after you unplug it and plug it in again, without a restart.
- ⏺️ **Record:** clicking twice very fast no longer leaves a broken recording running.
- 📁 **Renamed recording folders** load on the File strip.
- 🔒 **Log file:** your Windows user folder is now written as `%USERPROFILE%`, also in older lines of `log.txt`. **Report a problem** now says what the log lists: audio devices, strip and app names, and errors, which can include file names.

### How to update

- **From 1.5.0:** click **Update available** in the mixer. It updates itself and restarts. Your settings stay.
- **From 1.4.5 or older:** download **`BLAKORTs-Mixer-win-x64.zip`** below, exit the mixer from the tray, then unzip over your old folder. Your settings stay.
