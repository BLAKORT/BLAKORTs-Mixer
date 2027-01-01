//! The engine thread: owns every Windows audio object and makes them match `State`, 25 times a second.
//! The window only edits `State` and sends a few commands, so a slow device can never freeze it.
use crate::audio::*;
use crate::config::{self, Kind, NONE, State, Strip, error, info, lock};
use crate::dsp::{MusicFx, fader_gain, meter_height};
use crate::sys;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use wasapi::{DeviceEnumerator, DeviceEventCallbacks, DeviceEventRegistration, Direction, Role, WasapiError, initialize_mta};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::core::Interface;

pub enum Cmd {
    Output(String), // "Mixer sound to"
    Stream(String), // "Stream sound to", "" = off
    Open(PathBuf),  // a file for the File strip
    Play(bool),
    Sound(usize),
    StopSound(usize),
    Record(bool),
    Hotkey(usize),
    Device(String, &'static str),
    DefaultOutput(String),
    Lost(String),
    StreamLost(String),
    RecordingBroke(String),
    CheckDiscord,
    Save,
    Exit,
}

/// What the window, the tray and the sound threads share with the engine.
pub struct Shared {
    pub state: Mutex<State>,
    pub visible: AtomicBool,
    commands: Mutex<Sender<Cmd>>,
}

impl Shared {
    pub fn new(state: State, commands: Sender<Cmd>) -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(state), visible: true.into(), commands: Mutex::new(commands) })
    }
    pub fn send(&self, c: Cmd) {
        let _ = lock(&self.commands).send(c); // fails only while the app closes
    }
    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

const TICK: Duration = Duration::from_millis(40);

/// One Windows audio session of an app.
#[derive(Clone)]
struct Session {
    id: String, // of this one session, also when its app has more
    app: String,
    volume: ISimpleAudioVolume,
    meter: IAudioMeterInformation,
}

/// The engine's side of an app strip.
#[derive(Default)]
struct Link {
    app: String,
    sessions: Vec<Session>,
    full: (f32, bool), // the strip's volume and Mute, before ducking
    duck: Option<f32>, // None = full volume
    pushed: Option<(f32, bool)>,
    capture: Option<(u32, Capture, AppSound)>,
    fx: bool, // the app is at QUIET, and the mixer plays it to your headset
}

impl Link {
    fn push(&mut self, volume: f32, mute: bool) {
        self.pushed = Some((volume, mute));
        self.sessions.iter().for_each(|s| s.set(volume, mute));
    }
    /// Gives the app its own volume back: before switching apps, and on exit.
    fn unduck(&mut self) {
        if self.duck.take().is_some() | std::mem::take(&mut self.fx) {
            self.push(self.full.0, self.full.1);
        }
    }
    /// The app's sessions as they are now. A new one gets the strip's level. Only the first time in a run, and if the
    /// user chose no level, the strip takes over the one Windows has.
    fn update(&mut self, sessions: Vec<Session>, strip: &mut Strip) {
        let before = std::mem::replace(&mut self.sessions, sessions);
        if self.duck.is_some() || self.fx {
            // Closed while ducked or with FX: Windows would remember the low volume for the app's next start.
            before.iter().filter(|b| !self.sessions.iter().any(|s| s.id == b.id)).for_each(|s| s.set(self.full.0, self.full.1));
        }
        let Some(first) = self.sessions.iter().find(|s| !before.iter().any(|b| b.id == s.id)) else { return };
        if strip.chosen || self.pushed.is_some() {
            self.pushed = None; // pushed in follow_apps
        } else if let (Ok(volume), Ok(mute)) = unsafe { (first.volume.GetMasterVolume(), first.volume.GetMute()) } {
            if is_quiet(volume) {
                return; // the mixer was killed while FX was on: the strip still knows the real level, and follow_apps sets it
            }
            (strip.s.volume, strip.s.mute) = (volume, mute.as_bool());
            self.pushed = Some((volume, mute.as_bool()));
        }
    }
}

impl Session {
    fn set(&self, volume: f32, mute: bool) {
        let _ = unsafe { (self.volume.SetMasterVolume(volume, std::ptr::null()), self.volume.SetMute(mute, std::ptr::null())) }; // fails if it just closed
    }
}

fn is_quiet(volume: f32) -> bool {
    (volume - QUIET).abs() < QUIET / 10.0
}

/// Everything that is open while the devices are there.
struct Audio {
    speakers: String, // Windows' default output
    output: String,   // "Mixer sound to"
    cable_id: String,
    cable: Output,
    stream: Option<(String, Output, Instant)>,
    ears: Option<Output>, // plays Listen, files and sounds; open only while one of them does
    mic: Option<(String, Capture)>,
    mic_mix: Arc<Input>,
    mic_ears: Arc<Input>,
    file: Option<Playing>,
    sound: Option<(usize, Playing)>,
    recording: Option<Recording>,
    voices: Option<(u32, Capture)>,
    _events: Option<DeviceEventRegistration>,
}

pub struct Engine {
    shared: Arc<Shared>,
    devices: DeviceEnumerator,
    audio: Option<Audio>,
    retry: Instant,
    rebuild: Option<(Instant, String)>, // Windows sends several events per change: wait until it is quiet for 1 s
    stream_failures: u32,               // in a row, each soon after opening
    stream_picked: bool,
    links: HashMap<u64, Link>,
    managers: HashMap<String, IAudioSessionManager2>,
    control: Arc<MicControl>,
    mic_failures: u32, // in a row
    mic_opened: Instant,
    voice_peak: Arc<Level>,
    last_voice: Option<Instant>,
    last_talk: Option<Instant>, // the same for your own voice
    processes: Vec<(u32, String)>,
    saved: [String; 2],
    muted: bool,
    fresh: bool, // just (re)opened: look at everything now
}

const MAX_STREAM_FAILURES: u32 = 3;

pub fn run(shared: Arc<Shared>, commands: Receiver<Cmd>) {
    let _ = initialize_mta();
    let devices = match DeviceEnumerator::new() {
        Ok(d) => d,
        Err(e) => return error(&format!("Windows audio is not available: {e}")),
    };
    let now = Instant::now();
    let mut e = Engine {
        shared, devices, audio: None, retry: now, rebuild: None, stream_failures: 0, stream_picked: false, links: HashMap::new(), managers: HashMap::new(), control: Arc::default(),
        mic_failures: 0, mic_opened: now, voice_peak: Arc::default(), last_voice: None, last_talk: None, processes: vec![], saved: Default::default(), muted: false, fresh: false,
    };
    if let Some(folder) = latest_recording() {
        e.load_recording(folder);
    }
    let (mut next, mut ticks) = (now, 0u64);
    loop {
        match commands.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Cmd::Exit) => break,
            Ok(c) => e.command(c),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                e.tick(ticks);
                ticks += 1;
                next = (next + TICK).max(Instant::now()); // after a slow device: go on from now
            }
        }
    }
    e.save();
    e.close();
    info("Closed");
}

impl Engine {
    fn tell(&self, text: &str) {
        info(text);
        sys::tell(text);
    }
    fn note(&self, text: String) {
        error(&text);
        if self.shared.visible.load(Relaxed) { self.shared.state().notes.push(text) } else { sys::tell(&text) }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Output(id) => {
                let _ = config::write("output.txt", &id);
                self.reconnect("Mixer sound to changed");
            }
            Cmd::Stream(id) => {
                let _ = config::write("stream.txt", &id);
                self.stream_failures = 0;
                self.stream_picked = true;
                self.change_stream();
            }
            Cmd::Open(file) => {
                let label = config::file_name(&file);
                self.set_files(vec![file], label);
            }
            Cmd::Play(on) => self.play(on),
            Cmd::Sound(i) => self.toggle_sound(i),
            Cmd::StopSound(i) => {
                if self.shared.state().sound == Some(i) {
                    self.stop_sound();
                }
            }
            Cmd::Record(on) => self.record(on),
            Cmd::Hotkey(0) => {
                let muted = {
                    let mut state = self.shared.state();
                    let mic = state.mic();
                    mic.s.mute = !mic.s.mute;
                    mic.s.mute
                };
                info(if muted { "Mic muted (hotkey)" } else { "Mic unmuted (hotkey)" });
                self.gains(); // now, not at the next tick
                sys::beep(muted);
            }
            Cmd::Hotkey(i) => self.toggle_sound(i - 1),
            Cmd::Device(id, what) => {
                let state = self.shared.state();
                let used = [&state.mic, &state.output, &state.stream, state.strips[0].s.device.as_ref().unwrap_or(&state.mic)].contains(&&id)
                    || self.audio.as_ref().is_some_and(|a| a.speakers == id || a.cable_id == id)
                    || [config::read_line("output.txt"), config::read_line("stream.txt")].contains(&id);
                drop(state);
                if used {
                    self.rebuild_soon(format!("{what}: {id}"));
                }
            }
            Cmd::DefaultOutput(id) => {
                if self.audio.as_ref().is_some_and(|a| a.speakers != id) {
                    self.rebuild_soon("default output changed".into());
                }
            }
            Cmd::Lost(e) => {
                error(&format!("Audio device lost: {e}"));
                self.rebuild_soon("audio device lost".into());
            }
            Cmd::StreamLost(e) => {
                error(&format!("Stream output lost: {e}"));
                let soon = self.audio.as_ref().and_then(|a| a.stream.as_ref()).is_some_and(|s| s.2.elapsed().as_secs() < 10);
                self.stream_failures = if soon { self.stream_failures + 1 } else { 0 }; // else it would reconnect forever
                self.rebuild_soon("stream output lost".into());
            }
            Cmd::RecordingBroke(e) => {
                if self.audio.as_ref().is_some_and(|a| a.recording.is_some()) {
                    error(&format!("Recording stopped: {e}"));
                    self.record(false);
                    sys::tell("Recording stopped: the disk is full, or the file reached its limit of about 3 hours. What you recorded so far is saved.");
                }
            }
            Cmd::CheckDiscord => {
                let found = self.discord_inputs();
                self.shared.state().discord = found;
            }
            Cmd::Save => self.save(),
            Cmd::Exit => {}
        }
    }

    fn save(&mut self) {
        let changed = self.shared.state().to_save(&mut self.saved);
        for (name, text) in changed {
            if let Err(e) = config::write(name, &text) {
                error(&format!("Saving {name} failed: {e}"));
                self.saved = Default::default(); // try again next time
            }
        }
    }

    fn tick(&mut self, ticks: u64) {
        if ticks % 75 == 74 {
            self.save(); // every 3 s if something changed, so a crash or power cut keeps your settings
        }
        if let Some((_, why)) = self.rebuild.take_if(|r| r.0.elapsed().as_secs() >= 1) {
            self.reconnect(&why);
        }
        if self.audio.is_none() {
            if self.retry <= Instant::now() {
                self.open();
            }
            return;
        }
        let slow = ticks % 50 == 0 || std::mem::take(&mut self.fresh); // every 2 s
        if slow {
            self.processes = sys::processes();
            self.find_sessions();
        }
        self.duck(slow);
        self.follow_apps(slow);
        self.follow_mic(slow);
        self.playback();
        self.gains();
        self.meters();
    }

    // ---- Devices ----

    fn rebuild_soon(&mut self, why: String) {
        self.rebuild = Some((Instant::now(), why));
    }

    fn reconnect(&mut self, why: &str) {
        info(&format!("Reconnecting audio: {why}"));
        if self.audio.as_ref().is_some_and(|a| a.recording.is_some()) {
            self.record(false);
            self.tell("Recording stopped because an audio device changed. What you recorded so far is saved.");
        }
        self.shared.state().busy = Some("Reconnecting audio\u{2026}".into());
        self.save();
        self.close();
        self.rebuild = None;
        self.open();
    }

    /// Stops capture and playback; the strips and their settings stay.
    fn close(&mut self) {
        self.links.values_mut().for_each(Link::unduck);
        self.links.clear();
        self.managers.clear();
        self.audio = None; // closes everything in it
        let mut state = self.shared.state();
        (state.playing, state.sound, state.recording) = (false, None, false);
    }

    fn open(&mut self) {
        let (busy, why) = match self.try_open() {
            Ok(audio) => {
                info(&format!("Devices: output={}, stream={}, cable {}", name_of(&self.shared.state().outputs, &audio.output),
                    if audio.stream.is_some() { "on" } else { "off" }, if audio.cable.exclusive { "exclusive" } else { "shared" }));
                self.audio = Some(audio);
                self.fresh = true;
                self.shared.state().busy = None;
                self.check_stream();
                return;
            }
            Err(Failed::NoCable) => ("VB-CABLE is missing. Waiting for it\u{2026}", "VB-CABLE missing".into()),
            Err(Failed::Busy) => ("Another app is using CABLE Input. Waiting for it\u{2026}", "CABLE Input is in use".into()),
            Err(Failed::Other(e)) => ("Waiting for your audio devices\u{2026}", e),
        };
        error(&format!("Could not open the audio: {why}"));
        self.shared.state().busy = Some(busy.into());
        self.retry = Instant::now() + Duration::from_secs(2);
    }

    /// A stream output that cannot be opened must never stop the mixer: it just stays off.
    fn open_stream(&mut self, outputs: &[(String, String)], cable: &str, output: &str) -> Option<(String, Output, Instant)> {
        let wanted = config::read_line("stream.txt");
        if self.stream_failures >= MAX_STREAM_FAILURES || wanted == cable || wanted == output || !outputs.iter().any(|d| d.0 == wanted) {
            return None;
        }
        let shared = self.shared.clone();
        match Output::open(&wanted, false, 20, move |e| shared.send(Cmd::StreamLost(e))) {
            Ok(o) => return Some((wanted, o, Instant::now())),
            Err(OpenError::NoAnswer) => {
                self.stream_failures = MAX_STREAM_FAILURES;
                error("The stream output does not answer");
            }
            Err(OpenError::Busy) => error("The stream output is used by another app"),
            Err(OpenError::Other(e)) => error(&format!("The stream output could not be opened: {e}")),
        }
        None
    }

    /// Says so when the stream output the user wants is not open.
    fn check_stream(&mut self) {
        let picked = std::mem::take(&mut self.stream_picked);
        if config::read_line("stream.txt").is_empty() || self.audio.as_ref().is_none_or(|a| a.stream.is_some()) {
            return;
        }
        if picked {
            let _ = config::write("stream.txt", ""); // as the picker shows
            self.note("That output could not be opened, so Stream sound is Off.\n\nAnother app may be using it, or its driver does not answer. Close the other app or pick a different output.".into());
        } else if self.stream_failures == MAX_STREAM_FAILURES {
            self.stream_failures += 1; // tell it once
            self.tell("The stream output keeps failing, so Stream sound is off. Pick an output again to turn it back on.");
        }
    }

    /// Only the stream output changes: your voice, the apps and a recording go on without a gap.
    fn change_stream(&mut self) {
        let Some(audio) = &mut self.audio else { return }; // used when the audio opens
        audio.stream = None; // closes the old one
        let (cable, output) = (audio.cable_id.clone(), audio.output.clone());
        let outputs = list(&self.devices, Direction::Render).unwrap_or_default();
        let stream = self.open_stream(&outputs, &cable, &output);
        info(&format!("Stream sound to: {}", stream.as_ref().map_or("off", |s| name_of(&outputs, &s.0))));
        let audio = self.audio.as_mut().unwrap();
        if let Some(s) = &stream {
            let files = audio.file.iter().map(|p| &p.stream);
            lock(&s.1.inputs).extend(self.links.values().filter_map(|l| l.capture.as_ref()).map(|c| &c.2.stream).chain(files).cloned());
        }
        self.shared.state().stream = stream.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        audio.stream = stream;
        self.check_stream();
    }

    fn try_open(&mut self) -> Result<Audio, Failed> {
        let id_of_default = |d| self.devices.get_default_device_for_role(d, Role::Multimedia).and_then(|d| d.get_id());
        let speakers = id_of_default(Direction::Render)?;
        let mic_default = id_of_default(Direction::Capture).unwrap_or_default();
        let outputs = list(&self.devices, Direction::Render)?;
        let mics = list(&self.devices, Direction::Capture)?;
        let (cable_id, _) = outputs.iter().find(|d| d.1.starts_with("CABLE Input")).cloned().ok_or(Failed::NoCable)?;
        let output = pick_output(&outputs, &config::read_line("output.txt"), &speakers);

        let shared = self.shared.clone();
        let cable = Output::open(&cable_id, true, 20, move |e| shared.send(Cmd::Lost(e))).map_err(|e| match e {
            OpenError::Busy => Failed::Busy,
            OpenError::NoAnswer => Failed::Other("CABLE Input does not answer".into()),
            OpenError::Other(e) => Failed::Other(e),
        })?;

        let stream = self.open_stream(&outputs, &cable_id, &output);

        let (mic_mix, mic_ears) = (Input::mic(), Input::listen());
        mic_mix.gain.set(1.0);
        mic_ears.gain.set(1.0);
        lock(&cable.inputs).push(mic_mix.clone());

        let mut events = DeviceEventCallbacks::new();
        let shared = self.shared.clone();
        events.set_device_state_callback(move |id, _| shared.send(Cmd::Device(id, "device plugged in or out")));
        let shared = self.shared.clone();
        events.set_device_removed_callback(move |id| shared.send(Cmd::Device(id, "device removed")));
        let shared = self.shared.clone();
        events.set_default_device_callback(move |d, role, id| {
            if d == Direction::Render && role == Role::Multimedia {
                shared.send(Cmd::DefaultOutput(id.unwrap_or_default()));
            }
        });

        let mut state = self.shared.state();
        state.mic = pick_mic(&mics, &mic_default);
        state.stream_choices = std::iter::once((String::new(), "Off".into()))
            .chain(outputs.iter().filter(|d| d.0 != cable_id && d.0 != output && d.0 != speakers && !d.1.starts_with("CABLE In 16ch")).cloned()).collect();
        state.speakers = name_of(&outputs, &speakers).into();
        state.outputs = outputs.into_iter().filter(|d| !d.1.starts_with("CABLE") || d.0 == output).collect();
        state.output.clone_from(&output);
        state.stream = stream.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        state.shared_cable = !cable.exclusive;
        drop(state);
        self.mic_failures = 0;
        Ok(Audio { speakers, output, cable_id, cable, stream, ears: None, mic: None, mic_mix, mic_ears, file: None, sound: None, recording: None, voices: None, _events: self.devices.register_notification_callback(events).ok() })
    }

    // ---- Apps ----

    /// Every app's audio sessions, on every output: an app may play to any of them.
    fn find_sessions(&mut self) {
        let mut found = vec![];
        let speakers = &self.audio.as_ref().unwrap().speakers;
        let mut outputs = list(&self.devices, Direction::Render).unwrap_or_default();
        outputs.sort_by_key(|d| d.0 != *speakers);
        self.managers.retain(|id, _| outputs.iter().any(|d| d.0 == *id));
        for (id, _) in &outputs {
            let mut look = || -> Res<()> {
                if !self.managers.contains_key(id) {
                    let device = self.devices.get_device(id)?;
                    self.managers.insert(id.clone(), unsafe { device.as_immdevice().Activate(CLSCTX_ALL, None)? });
                }
                found.append(&mut sessions(&self.managers[id], &self.processes)?);
                Ok(())
            };
            if look().is_err() {
                self.managers.remove(id); // unplugged just now: open it again next time
            }
        }

        let mut state = self.shared.state();
        for s in &found {
            if !state.apps.iter().any(|a| a.eq_ignore_ascii_case(&s.app)) {
                state.apps.push(s.app.clone());
            }
        }
        for strip in state.strips.iter_mut().filter(|s| s.kind == Kind::App) {
            let app = strip.app().unwrap_or(NONE).to_string();
            let link = self.links.entry(strip.id).or_default();
            if link.app != app {
                link.unduck();
                *link = Link { app, ..Default::default() };
            }
            let sessions = found.iter().filter(|s| s.app.eq_ignore_ascii_case(&link.app)).cloned().collect();
            link.update(sessions, strip);
        }
        let ids: Vec<_> = state.strips.iter().map(|s| s.id).collect();
        drop(state);
        self.links.retain(|id, link| {
            let stays = ids.contains(id);
            if !stays {
                link.unduck();
            }
            stays
        });
    }

    /// Names of the inputs Discord records from right now. None = it is not running.
    fn discord_inputs(&self) -> Option<Vec<String>> {
        let running = sys::processes();
        sys::root(&running, "Discord")?;
        let records = |id: &str| -> Res<bool> {
            unsafe {
                let manager: IAudioSessionManager2 = self.devices.get_device(id)?.as_immdevice().Activate(CLSCTX_ALL, None)?;
                let all = manager.GetSessionEnumerator()?;
                for i in 0..all.GetCount()? {
                    let s = all.GetSession(i)?;
                    let pid = s.cast::<IAudioSessionControl2>()?.GetProcessId().unwrap_or(0);
                    if s.GetState()? == AudioSessionStateActive && running.iter().any(|p| p.0 == pid && p.1.eq_ignore_ascii_case("Discord")) {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        };
        Some(list(&self.devices, Direction::Capture).unwrap_or_default().into_iter().filter(|d| records(&d.0).unwrap_or(false)).map(|d| d.1).collect())
    }

    /// While friends talk in Discord (or you do, with Me on), apps with Auto-duck drop to their duck level, then come back.
    fn duck(&mut self, slow: bool) {
        if slow {
            let wanted = self.shared.state().strips.iter().any(|s| s.s.duck && s.can_duck());
            let discord = wanted.then(|| sys::root(&self.processes, "Discord")).flatten();
            let audio = self.audio.as_mut().unwrap();
            if let Some(e) = audio.voices.as_ref().and_then(|v| lock(&v.1.failed).take()) {
                error(&format!("Auto-duck: could not listen to Discord: {e}"));
                audio.voices = None;
            }
            if audio.voices.as_ref().map(|v| v.0) != discord {
                audio.voices = discord.map(|pid| (pid, voices(pid, self.voice_peak.clone())));
            }
        }
        for (peak, last) in [(&*self.voice_peak, &mut self.last_voice), (&self.control.talk, &mut self.last_talk)] {
            if peak.take() > 0.02 {
                *last = Some(Instant::now()); // about -34 dB: a voice, not silence
            }
        }
    }

    fn follow_apps(&mut self, slow: bool) {
        let mine = |s: &&Strip| s.kind == Kind::App;
        if self.shared.state().strips.iter().filter(mine).any(|s| self.links.get(&s.id).map(|l| l.app.as_str()) != Some(s.app().unwrap_or(NONE))) {
            self.processes = sys::processes(); // a strip was added, or got another app: do not wait for the 2 s
            self.find_sessions();
        }
        let strips: Vec<_> = self.shared.state().strips.iter().filter(mine).cloned().collect(); // after it: it takes over levels
        let [friends, you] = [self.last_voice, self.last_talk].map(|t| t.is_some_and(|t| t.elapsed().as_millis() < 800)); // hold: no pumping between words
        let audio = self.audio.as_mut().unwrap();
        let mut failed = vec![];
        for strip in &strips {
            let Some(link) = self.links.get_mut(&strip.id) else { continue };
            let target = if strip.ducks(friends, you) { strip.s.duck_level } else { 1.0 };
            let duck = link.duck.unwrap_or(1.0);
            let duck = if target < duck { target.max(duck - 0.1) } else { target.min(duck + 0.03) }; // down fast, back up slowly
            link.duck = (duck < 1.0).then_some(duck);
            link.full = (strip.s.volume, strip.s.mute);
            link.fx = strip.has_fx() && link.capture.is_some();
            let quiet = link.fx && !link.sessions.is_empty() && link.sessions.iter().all(|s| unsafe { s.volume.GetMasterVolume() }.is_ok_and(is_quiet));
            if let Some((.., to)) = &link.capture {
                to.quiet.store(quiet, Relaxed);
                *lock(&to.fx) = MusicFx { on: link.fx, ..strip.s.music };
            }
            let want = (if link.fx { QUIET } else { strip.s.volume * duck }, strip.s.mute);
            if !link.sessions.is_empty() && (link.pushed != Some(want) || link.fx && !quiet) {
                link.push(want.0, want.1);
            }

            let wanted = strip.app().is_some() && (strip.s.send || strip.has_fx() || (strip.s.stream && audio.stream.is_some()));
            if let Some((pid, capture, ..)) = &link.capture {
                let gone = slow && !self.processes.iter().any(|p| p.0 == *pid && p.1.eq_ignore_ascii_case(&link.app));
                let broke = lock(&capture.failed).take();
                if let Some(e) = &broke {
                    let running = sys::root(&sys::processes(), &link.app).is_some();
                    if running {
                        failed.push((strip.id, format!("{}: could not capture.\n{e}", strip.title)));
                    }
                } else if gone {
                    info(&format!("{}: {} closed, waiting for it", strip.title, link.app));
                }
                if !wanted || gone || broke.is_some() {
                    link.capture = None;
                }
            }
            if wanted && link.capture.is_none() && failed.last().is_none_or(|f| f.0 != strip.id) {
                // Not open yet: tried again every 2 s, with the fresh list of processes.
                if let Some(pid) = sys::root(&self.processes, &link.app) {
                    let to = AppSound::new();
                    lock(&audio.cable.inputs).push(to.mix.clone());
                    if let Some(s) = &audio.stream {
                        lock(&s.1.inputs).push(to.stream.clone());
                    }
                    link.capture = Some((pid, app(pid, to.clone()), to));
                }
            }
        }
        // Outputs forget the inputs of captures that ended.
        let live: Vec<_> = self.links.values().filter_map(|l| l.capture.as_ref()).flat_map(|c| [&c.2.mix, &c.2.stream]).collect();
        let keep = |i: &Arc<Input>, extra: &[&Arc<Input>]| live.iter().chain(extra).any(|l| Arc::ptr_eq(l, i));
        let playing = |f: fn(&Playing) -> &Arc<Input>| audio.file.iter().chain(audio.sound.iter().map(|s| &s.1)).map(f).collect::<Vec<_>>();
        let extra = [playing(|p| &p.mix), vec![&audio.mic_mix]].concat();
        lock(&audio.cable.inputs).retain(|i| keep(i, &extra));
        if let Some(s) = &audio.stream {
            lock(&s.1.inputs).retain(|i| keep(i, &playing(|p| &p.stream)));
        }
        for (id, text) in failed {
            if let Some(s) = self.shared.state().strip(id) {
                (s.s.send, s.s.stream, s.s.music.on) = (false, false, false);
            }
            self.note(text);
        }
    }

    // ---- Mic ----

    fn follow_mic(&mut self, slow: bool) {
        let audio = self.audio.as_mut().unwrap();
        if slow {
            let mics = list(&self.devices, Direction::Capture).unwrap_or_default();
            // "Microphone (fifine SC3)" -> "fifine SC3": every Windows mic name starts the same, and the strip is narrow.
            let short = |n: &str| n.strip_prefix("Microphone (").and_then(|n| n.strip_suffix(')')).unwrap_or(n).to_string();
            self.shared.state().mics = mics.iter().filter(|m| !m.1.starts_with("CABLE")).map(|m| (m.0.clone(), short(&m.1))).collect();
        }
        let mut state = self.shared.state();
        let wanted = state.strips[0].s.device.clone().filter(|id| state.mics.iter().any(|m| m.0 == *id)); // unplugged: keep the current mic
        if let Some(id) = wanted {
            state.mic = id;
        }
        if state.mic.is_empty() {
            state.mic = state.mics.first().map(|m| m.0.clone()).unwrap_or_default(); // there was none; one was plugged in
        }
        let id = state.mic.clone();
        if !id.is_empty() {
            state.mic().s.device.get_or_insert_with(|| id.clone()); // the mic in use counts as chosen: it comes back after a replug
        }
        drop(state);

        if let Some(e) = audio.mic.as_ref().and_then(|m| lock(&m.1.failed).take()) {
            audio.mic = None;
            // Another app or Windows changed the mic: opening it again is enough, and nobody needs to know.
            self.mic_failures = if self.mic_opened.elapsed().as_secs() > 10 { 1 } else { self.mic_failures + 1 };
            if self.mic_failures <= 3 {
                error(&format!("Mic: {e}. Opening it again"));
            }
            if self.mic_failures == 3 { // not at the second: changing a setting and putting it back stops the mic twice
                self.shared.state().mic().listen = false;
                self.note(format!("Mic: could not capture. The mixer keeps trying.\n{e}"));
            }
            return;
        }
        if audio.mic.as_ref().is_some_and(|m| m.0 != id) {
            audio.mic = None;
            self.mic_failures = 0;
        }
        if audio.mic.is_none() && !id.is_empty() && (slow || self.mic_failures == 0) {
            if self.mic_failures <= 2 {
                info(&format!("Mic: {}", name_of(&self.shared.state().mics, &id))); // for the log people send
            }
            self.mic_opened = Instant::now();
            audio.mic = Some((id.clone(), mic(id, self.control.clone(), audio.mic_mix.clone(), audio.mic_ears.clone())));
        }
    }

    /// Faders, Mute and the send switches, for everything that plays.
    fn gains(&mut self) {
        let Some(audio) = &self.audio else { return };
        let state = self.shared.state();
        let mic = &state.strips[0];
        *lock(&self.control.knobs) = (mic.s.noise_removal.then_some(mic.s.denoiser.unwrap_or(5.0)), mic.s.fx);
        self.control.gain.set(fader_gain(if mic.s.mute { 0.0 } else { mic.s.volume }));
        self.control.listening.store(mic.listen, Relaxed);
        audio.mic_mix.gain.set(if mic.listen { 0.0 } else { 1.0 }); // while you Listen only you hear yourself
        for s in &state.strips {
            if let Some((link, (.., to))) = self.links.get(&s.id).and_then(|l| Some((l, l.capture.as_ref()?))) {
                // Windows already applied the app's volume and mute before the capture, but not with FX on.
                let quiet = to.quiet.load(Relaxed);
                let level = if !quiet { 1.0 } else if s.s.mute { 0.0 } else { s.s.volume * link.duck.unwrap_or(1.0) };
                to.ears.gain.set(if quiet { level } else { 0.0 });
                to.mix.gain.set(if s.s.send { level } else { 0.0 });
                to.stream.gain.set(if s.s.stream { level * fader_gain(s.s.stream_volume) } else { 0.0 });
            }
        }
        if let (Some(p), Some(f)) = (&audio.file, state.strips.last()) {
            let volume = if f.s.mute { 0.0 } else { fader_gain(f.s.volume) };
            p.ears.gain.set(volume);
            p.mix.gain.set(if f.s.send { volume } else { 0.0 });
            p.stream.gain.set(if f.s.stream { volume * fader_gain(f.s.stream_volume) } else { 0.0 });
        }
        if let Some((_, p)) = &audio.sound {
            // Not to the stream: stream apps already hear it through CABLE Output.
            p.ears.gain.set(fader_gain(state.ui.sound_volume));
            p.mix.gain.set(fader_gain(state.ui.sound_volume));
        }
        let muted = mic.s.mute;
        drop(state);
        if std::mem::replace(&mut self.muted, muted) != muted {
            sys::show_muted(muted);
        }
    }

    fn meters(&mut self) {
        if !self.shared.visible.load(Relaxed) {
            return; // hidden in the tray: nobody is looking
        }
        let audio = self.audio.as_ref().unwrap();
        let app_peak = |id| self.links.get(id).map_or(0.0, |l: &Link| match &l.capture {
            Some((.., to)) if l.fx => to.ears.peak.take(),
            _ => l.sessions.iter().filter_map(|s| unsafe { s.meter.GetPeakValue() }.ok()).fold(0.0, f32::max),
        });
        let mut state = self.shared.state();
        state.mic_raw = self.control.raw.take();
        for s in &mut state.strips {
            let peak = match s.kind {
                Kind::Mic => self.control.peak.take(),
                Kind::App => app_peak(&s.id),
                Kind::File => audio.file.as_ref().map_or(0.0, |f| f.ears.peak.take()),
            };
            s.level = meter_height(peak).max(s.level - 0.03); // rises at once, falls slowly
        }
    }

    // ---- Files, sounds, recording ----

    fn set_files(&mut self, files: Vec<PathBuf>, label: String) {
        self.play(false);
        let mut state = self.shared.state();
        (state.files, state.file_label) = (files, label);
    }

    fn play(&mut self, on: bool) {
        let files = self.shared.state().files.clone();
        let Some(audio) = &mut self.audio else { return };
        audio.file = (on && !files.is_empty()).then(|| Playing::start(files));
        self.shared.state().playing = audio.file.is_some();
        if let Some(p) = &audio.file {
            connect(audio, p);
        }
        self.gains();
    }

    fn stop_sound(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.sound = None;
        }
        self.shared.state().sound = None;
    }

    /// Same sound while it plays: stop. Another one: switch to it.
    fn toggle_sound(&mut self, i: usize) {
        let mut state = self.shared.state();
        let Some(file) = state.ui.sounds.get(i).and_then(|s| s.file.clone()) else { return };
        let same = state.sound == Some(i);
        let Some(audio) = &mut self.audio else { return };
        audio.sound = (!same).then(|| (i, Playing::start(vec![file])));
        state.sound = (!same).then_some(i);
        drop(state);
        if let Some((_, p)) = &audio.sound {
            connect(audio, p);
        }
        self.gains();
    }

    /// Opens the headset output when something needs it, and notices when a file has ended.
    fn playback(&mut self) {
        let audio = self.audio.as_mut().unwrap();
        let (mut notes, mut tells) = (vec![], vec![]);
        if let Some(end) = audio.file.as_ref().and_then(Playing::ended) {
            audio.file = None;
            let mut state = self.shared.state();
            state.playing = false;
            if let Err(e) = end {
                notes.push(format!("Could not play {}.\n{e}", state.file_label));
            }
        }
        if let Some((i, end)) = audio.sound.as_ref().and_then(|s| Some((s.0, s.1.ended()?))) {
            audio.sound = None;
            let mut state = self.shared.state();
            state.sound = None;
            if let (Err(e), Some(file)) = (end, &state.ui.sounds[i].file) {
                tells.push(format!("Could not play {}. {e}", config::file_name(file))); // no window: sounds are played from inside a game
            }
        }
        let listen = self.shared.state().mic().listen;
        let wanted: Vec<_> = audio.file.iter().chain(audio.sound.iter().map(|s| &s.1)).map(|p| p.ears.clone()).chain(listen.then(|| audio.mic_ears.clone()))
            .chain(self.links.values().filter(|l| l.fx).filter_map(|l| Some(l.capture.as_ref()?.2.ears.clone()))).collect();
        if wanted.is_empty() && audio.recording.is_none() {
            audio.ears = None;
        } else if audio.ears.is_none() {
            let shared = self.shared.clone();
            match Output::open(&audio.output, false, 40, move |e| shared.send(Cmd::Lost(e))) {
                Ok(o) => audio.ears = Some(o),
                Err(_) => {
                    (audio.file, audio.sound) = (None, None);
                    let mut state = self.shared.state();
                    (state.playing, state.sound, state.mic().listen) = (false, None, false);
                    state.strips.iter_mut().for_each(|s| s.s.music.on = false); // else you would not hear the app at all
                    notes.push("Could not play to your speakers. Pick another output at \"Mixer sound to\".".into());
                }
            }
        }
        if let Some(ears) = &audio.ears {
            *lock(&ears.inputs) = wanted;
        }
        if let Some(e) = audio.recording.as_ref().and_then(Recording::failed) {
            self.shared.send(Cmd::RecordingBroke(e));
        }
        notes.into_iter().for_each(|n| self.note(n));
        tells.into_iter().for_each(|t| self.tell(&t));
    }

    fn record(&mut self, on: bool) {
        let Some(audio) = &mut self.audio else { return };
        if !on {
            let Some(done) = audio.recording.take() else { return };
            let folder = done.folder.clone();
            drop(done); // closes the files
            self.shared.state().recording = false;
            self.load_recording(folder);
            return;
        }
        if audio.recording.is_some() {
            return;
        }
        let shared = self.shared.clone();
        let folder = recordings().join(sys::now("-", "-"));
        // While it runs, the headset output stays open and plays silence: loopback brings nothing while an output is
        // idle, which would cut gaps out of the file.
        match Recording::start(folder, &audio.output, audio.cable.tap.clone(), move |e| shared.send(Cmd::RecordingBroke(e))) {
            Ok(r) => {
                audio.recording = Some(r);
                self.shared.state().recording = true;
            }
            Err(e) => self.note(format!("Could not start recording.\n{e}")),
        }
    }

    /// Puts all tracks of a recording on the File strip, ready to play.
    fn load_recording(&mut self, folder: PathBuf) {
        let mut tracks: Vec<_> = wavs(&folder).collect();
        tracks.sort();
        let name = config::file_name(&folder);
        let label = format!("Last recording {} ({} track{})", recording_name(&name), tracks.len(), if tracks.len() == 1 { "" } else { "s" });
        self.shared.state().last_recording = Some(folder);
        if tracks.is_empty() { self.set_files(vec![], "Recording not ready".into()) } else { self.set_files(tracks, label) }
    }
}

enum Failed {
    NoCable,
    Busy,
    Other(String),
}

impl From<WasapiError> for Failed {
    fn from(e: WasapiError) -> Self {
        Self::Other(e.to_string())
    }
}

fn connect(audio: &Audio, p: &Playing) {
    lock(&audio.cable.inputs).push(p.mix.clone());
    if let Some(s) = &audio.stream {
        lock(&s.1.inputs).push(p.stream.clone());
    }
}

/// Id and name of every active device.
fn list(devices: &DeviceEnumerator, direction: Direction) -> Result<Vec<(String, String)>, WasapiError> {
    let all = devices.get_device_collection(direction)?;
    Ok(all.into_iter().filter_map(|d| d.ok().and_then(|d| Some((d.get_id().ok()?, d.get_friendlyname().ok()?)))).collect())
}

fn name_of<'a>(list: &'a [(String, String)], id: &str) -> &'a str {
    list.iter().find(|d| d.0 == id).map_or("?", |d| &d.1)
}

pub fn recordings() -> PathBuf {
    // tests keep theirs in their own folder
    if std::env::args().any(|a| a == "--data") {
        return config::file("recordings");
    }
    sys::music_folder().join("Audio Mixer")
}

fn wavs(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files.filter(|f| f.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) && f.metadata().is_ok_and(|m| m.len() > 58)).map(|f| f.path())
}

/// Newest recording folder. Not by name: folders get renamed.
fn latest_recording() -> Option<PathBuf> {
    let folders = std::fs::read_dir(recordings()).ok()?.flatten().filter(|f| wavs(&f.path()).next().is_some());
    folders.max_by_key(|f| f.metadata().and_then(|m| m.created()).ok()).map(|f| f.path())
}

/// "2026-12-22 01-10-21" -> "01-10-21"; a folder the user renamed keeps its whole name.
fn recording_name(folder: &str) -> &str {
    let made = folder.len() == 19 && folder.bytes().enumerate().all(|(i, b)| match i { 4 | 7 | 13 | 16 => b == b'-', 10 => b == b' ', _ => b.is_ascii_digit() });
    if made { &folder[11..] } else { folder }
}

/// Every app's sessions on one output.
fn sessions(manager: &IAudioSessionManager2, processes: &[(u32, String)]) -> Res<Vec<Session>> {
    let (mut found, me) = (vec![], std::process::id());
    unsafe {
        let all = manager.GetSessionEnumerator()?;
        for i in 0..all.GetCount()? {
            let control: IAudioSessionControl2 = all.GetSession(i)?.cast()?;
            let pid = control.GetProcessId().unwrap_or(0);
            // Not the mixer's own: sending it into itself would echo. 0 = system sounds.
            let Some((_, app)) = processes.iter().find(|p| p.0 == pid && pid != me && pid != 0) else { continue };
            let Ok(name) = control.GetSessionInstanceIdentifier() else { continue };
            let id = name.to_string().unwrap_or_default();
            CoTaskMemFree(Some(name.0.cast()));
            found.push(Session { id, app: app.clone(), volume: control.cast()?, meter: control.cast()? });
        }
    }
    Ok(found)
}

/// The Windows default mic, else any real one, else none ("").
/// Never CABLE Output, which carries this very mix: using it would echo forever.
fn pick_mic(mics: &[(String, String)], default: &str) -> String {
    mics.iter().filter(|m| !m.1.starts_with("CABLE")).min_by_key(|m| m.0 != default).map(|m| m.0.clone()).unwrap_or_default()
}

/// The chosen output, else the Windows default. Unplugging a headset can make the cable the default: friends would hear what plays there.
fn pick_output(outputs: &[(String, String)], chosen: &str, speakers: &str) -> String {
    let real = outputs.iter().filter(|d| !d.1.starts_with("CABLE"));
    real.min_by_key(|d| if d.0 == chosen { 0 } else if d.0 == speakers { 1 } else { 2 }).map_or(speakers, |d| &d.0).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_plays_into_the_cable() {
        let all = [("a", "CABLE In 16ch"), ("b", "CABLE Input"), ("c", "Monitor"), ("d", "Headset")].map(|d| (d.0.to_string(), d.1.to_string()));
        assert_eq!(pick_output(&all, "d", "c"), "d");
        assert_eq!(pick_output(&all, "", "d"), "d", "nothing chosen: the Windows default");
        assert_eq!(pick_output(&all[..3], "d", "a"), "c", "headset out, and Windows moved to the cable");
        assert_eq!(pick_output(&all, "a", "d"), "d");
        assert_eq!(pick_output(&all[..2], "d", "a"), "a", "nothing else there");
    }

    #[test]
    fn never_listens_to_the_cable() {
        let all = [("a", "CABLE Output"), ("b", "Webcam"), ("c", "Headset")].map(|d| (d.0.to_string(), d.1.to_string()));
        assert_eq!(pick_mic(&all, "c"), "c");
        assert_eq!(pick_mic(&all, "a"), "b", "Windows' default is the cable");
        assert_eq!(pick_mic(&all[..1], "a"), "", "no real mic: none, or it would echo");
    }

    #[test]
    fn ducking_gives_the_full_volume_back() {
        for low in [0.0, 0.3] {
            let mut link = Link { full: (0.8, true), duck: Some(low), pushed: Some((0.8 * low, true)), ..Default::default() };
            link.unduck();
            assert_eq!((link.pushed, link.duck), (Some((0.8, true)), None));
        }
    }

    /// With real Windows sessions: a copy of PowerShell that plays silence.
    #[test]
    #[ignore = "plays silence on the default output"]
    fn an_app_gets_the_level_of_its_strip() {
        let _ = initialize_mta();
        let folder = std::env::temp_dir().join(format!("mixer-app-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (wav, name) = (folder.join("silence.wav"), "powershell");
        let mut w = b"RIFF".to_vec(); // 20 s, 16-bit mono at 8 kHz
        w.extend(320_036u32.to_le_bytes());
        w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1F\0\0\x80\x3E\0\0\x02\0\x10\0data");
        w.extend(320_000u32.to_le_bytes());
        w.resize(w.len() + 320_000, 0);
        std::fs::write(&wav, w).unwrap();
        let play = || sys::quiet(&mut std::process::Command::new(name)).args(["-NoProfile", "-Command", &format!("(New-Object Media.SoundPlayer '{}').PlaySync()", wav.display())]).spawn().unwrap();
        let device = DeviceEnumerator::new().unwrap().get_default_device_for_role(Direction::Render, Role::Multimedia).unwrap();
        let manager: IAudioSessionManager2 = unsafe { device.as_immdevice().Activate(CLSCTX_ALL, None).unwrap() };
        // Only the sessions of the programs started here.
        let of = |pids: &[u32], many: usize| {
            for _ in 0..100 {
                let running: Vec<_> = sys::processes().into_iter().filter(|p| pids.contains(&p.0)).collect();
                let found = sessions(&manager, &running).unwrap();
                if found.len() == many {
                    return found;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            panic!("no {many} sessions");
        };
        let level = |s: &Session| unsafe { (s.volume.GetMasterVolume().unwrap(), s.volume.GetMute().unwrap().as_bool()) };
        let mut strip = Strip { id: 1, kind: Kind::App, title: name.into(), s: Default::default(), listen: false, chosen: false, level: 0.0 };
        let mut link = Link::default();

        let mut one = play();
        let now = of(&[one.id()], 1);
        let original = level(&now[0]);
        now[0].set(0.9, false);
        link.update(now, &mut strip);
        assert_eq!((strip.s.volume, strip.s.mute), (0.9, false), "takes over the level Windows has");

        (link.full, link.duck) = ((0.9, false), Some(0.2)); // friends talk
        link.push(0.9 * 0.2, false);
        let mut two = play(); // a second session of the same app
        link.update(of(&[one.id(), two.id()], 2), &mut strip);
        assert_eq!(link.pushed, None, "follow_apps sets the new one too");
        link.push(0.9 * 0.2, false);

        for app in [&mut one, &mut two] {
            app.kill().unwrap();
            app.wait().unwrap();
        }
        link.update(vec![], &mut strip); // closed while ducked
        std::thread::sleep(Duration::from_millis(500));
        let mut three = play();
        let now = of(&[three.id()], 1);
        let remembered = level(&now[0]);
        link.update(now.clone(), &mut strip);

        // The mixer was killed while FX was on: the app is still at QUIET, the strip keeps the real level.
        now[0].set(QUIET, false);
        assert!(is_quiet(level(&now[0]).0));
        let mut after = Link::default();
        after.update(now.clone(), &mut strip);
        assert_eq!((strip.s.volume, after.pushed), (0.9, None));
        (after.full, after.fx) = ((0.9, false), true); // FX on, then the mixer exits
        after.unduck();
        assert!((level(&now[0]).0 - 0.9).abs() < 0.01 && !after.fx);
        now[0].set(original.0, original.1);
        three.kill().unwrap();
        three.wait().unwrap();
        std::fs::remove_dir_all(folder).unwrap();
        assert!((remembered.0 - 0.9).abs() < 0.01, "Windows remembers {remembered:?}");
        assert_eq!((strip.s.volume, link.pushed), (0.9, None), "the strip keeps its level, and sends it");
    }

    #[test]
    fn recording_names() {
        assert_eq!([recording_name("2026-12-22 01-10-21"), recording_name("Funny"), recording_name(&sys::now("-", "-")[..10])], ["01-10-21", "Funny", &sys::now("-", "-")[..10]]);
    }
}
