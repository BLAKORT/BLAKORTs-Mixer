//! Settings (the same JSON files as the C# app), the log, and `State`: everything the window shows.
use crate::dsp::{Fx, MusicFx};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;
use std::{fs, io};

pub const NONE: &str = "(none)";
pub const EFFECTS: &str = "Mic effects"; // owners of pieces that belong to no strip
pub const TOP_BAR: &str = "Top bar";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct StripState {
    pub app: Option<String>,
    pub device: Option<String>, // mic: the chosen input; kept while it is unplugged
    pub volume: f32,
    pub mute: bool,
    pub send: bool,
    pub stream: bool,
    pub stream_volume: f32,
    pub duck: bool,
    pub duck_me: bool, // Auto-duck also while you talk
    pub duck_level: f32,
    pub noise_removal: bool,
    pub denoiser: Option<f32>,
    pub noise_strength: Option<f32>, // before 1.5: 0..3
    pub fx: Fx,
    pub music: MusicFx, // app strips: FX
}

impl Default for StripState {
    fn default() -> Self {
        Self {
            app: None, device: None, volume: 1.0, mute: false, send: false, stream: false, stream_volume: 1.0, duck: false, duck_me: false,
            duck_level: 0.3, noise_removal: true, denoiser: None, noise_strength: None, fx: Fx::default(), music: MusicFx::default(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Preset {
    pub noise_removal: bool,
    pub denoiser: f32,
    pub fx: Fx,
}

impl Default for Preset {
    fn default() -> Self {
        Self { noise_removal: true, denoiser: 5.0, fx: Fx::default() }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Sound {
    pub file: Option<PathBuf>,
    pub modifiers: u32,
    pub key: u32, // WPF's key number, see sys::WPF_KEYS
}

#[derive(Clone, PartialEq, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Piece {
    pub strip: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Layout {
    pub name: String,
    pub left: Option<i32>, // its corner, in screen pixels
    pub top: Option<i32>,
    pub folded: bool, // the soundboard
    pub scale: f64, // 0 = from before 1.7.1: 100%
    pub pieces: Vec<Piece>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Ui {
    pub scale: f64,
    pub strips: Option<Vec<String>>,
    pub hotkey_modifiers: u32,
    pub hotkey_key: u32,
    pub presets: BTreeMap<String, Preset>,
    pub sounds: Vec<Sound>,
    pub sound_volume: f32,
    pub soundboard_folded: bool,
    pub hidden: Vec<String>,
    pub layouts: Option<Vec<Layout>>,
    pub layout: Option<String>,
    pub edited_default: Option<Layout>,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub theme: String,
    pub theme_hue: f32, // "Your color": 0..360, kept while another theme is on
    pub theme_strength: f32,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            scale: 1.0, strips: None, hotkey_modifiers: 0, hotkey_key: 0, presets: BTreeMap::new(), sounds: vec![], sound_volume: 1.0,
            soundboard_folded: false, hidden: vec![], layouts: None, layout: None, edited_default: None, x: None, y: None,
            theme: "Purple".into(), theme_hue: 200.0, theme_strength: 1.0,
        }
    }
}

// ---- What the window shows and changes. The engine reads it, and writes what it finds out ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Mic,
    App,
    File,
}

#[derive(Clone)]
pub struct Strip {
    pub id: u64, // stays the same when renamed or moved
    pub kind: Kind,
    pub title: String,
    pub s: StripState,
    pub listen: bool,  // mic only; not saved: always starts off
    pub chosen: bool,  // fader or Mute was set by the user, so it goes to the app; else the app's own volume is taken over
    pub level: f32,    // meter, 0..1
}

impl Strip {
    pub fn app(&self) -> Option<&str> {
        self.s.app.as_deref().filter(|a| self.kind == Kind::App && *a != NONE)
    }
    pub fn is_discord(&self) -> bool {
        self.app().is_some_and(|a| a.eq_ignore_ascii_case("Discord"))
    }
    /// Discord is never sent back to Discord, so listeners do not hear themselves.
    pub fn can_send(&self) -> bool {
        self.kind != Kind::App || (self.app().is_some() && !self.is_discord())
    }
    /// Not Discord: your friends would reach you late, and Auto-duck would not hear them.
    pub fn has_fx(&self) -> bool {
        self.s.music.on && self.can_duck()
    }
    pub fn can_duck(&self) -> bool {
        self.app().is_some() && !self.is_discord()
    }
    /// Whether this app is quieter now.
    pub fn ducks(&self, friends_talk: bool, you_talk: bool) -> bool {
        self.s.duck && self.can_duck() && (friends_talk || (self.s.duck_me && you_talk))
    }
    pub fn has_source(&self) -> bool {
        self.kind != Kind::App || self.app().is_some()
    }
    pub fn max_volume(&self) -> f32 {
        if self.kind == Kind::App { 1.0 } else { 3.0 }
    }
    pub fn choose_app(&mut self, app: &str) {
        self.s.app = Some(app.into());
        self.chosen = false;
        self.s.send &= self.can_send();
        self.s.stream &= self.app().is_some();
    }
}

#[derive(Default)]
pub struct State {
    pub strips: Vec<Strip>, // Mic, app strips, File
    pub ui: Ui,
    pub apps: Vec<String>,
    pub mics: Vec<(String, String)>, // id, name
    pub mic: String,                 // the one in use
    pub outputs: Vec<(String, String)>,
    pub output: String,
    pub stream_choices: Vec<(String, String)>,
    pub stream: String, // "" = off
    pub shared_cable: bool,
    pub busy: Option<String>, // cover over the window while the audio is being (re)opened
    pub files: Vec<PathBuf>,
    pub file_label: String,
    pub playing: bool,
    pub sound: Option<usize>, // the one that plays
    pub recording: bool,
    pub last_recording: Option<PathBuf>,
    pub speakers: String,             // for the setup check: the name of Windows' output,
    pub mic_raw: f32,                 // the mic before any effect,
    pub discord: Option<Vec<String>>, // the inputs Discord records from (None = not running)
    pub update: Option<crate::update::Release>, // a newer version
    pub updating: Option<String>,               // how far it is
    pub notes: Vec<String>, // messages for the user, one window each
    next_id: u64,
}

impl State {
    pub fn load() -> Self {
        let ui: Ui = read_json("ui.json");
        let saved: serde_json::Map<String, serde_json::Value> = read_json("settings.json");
        // Strips renamed on 2026-12-16: settings saved under the old names still load.
        let old = |t: &str| match t { "Media1" => "Chrome", "Media2" => "Media", "Games" => "Game", _ => "" }.to_string();
        let find = |t: &str| saved.get(t).or_else(|| saved.get(&old(t))).and_then(|v| serde_json::from_value::<StripState>(v.clone()).ok());
        let mut state = State { file_label: "No file".into(), ..Default::default() };
        let mic = StripState { send: true, stream: false, denoiser: Some(5.0), ..find("Mic").unwrap_or_default() };
        let strength = find("Mic").and_then(|s| s.denoiser.or(s.noise_strength.map(|n| if n <= 1.0 { 2.0 * n } else { (2.0 + 4.0 * (n - 1.0)).min(10.0) })));
        state.add(Kind::Mic, "Mic", StripState { denoiser: strength.or(Some(5.0)), app: None, ..mic });
        let first = ["Discord", "Media1", "Media2", "Games"].map(String::from).to_vec();
        for title in ui.strips.as_ref().unwrap_or(&first) {
            let app = match title.as_str() { _ if ui.strips.is_some() => NONE, "Discord" => "Discord", "Media1" => "chrome", _ => NONE };
            let mut s = find(title).unwrap_or(StripState { app: Some(app.into()), ..Default::default() });
            s.app.get_or_insert(NONE.into());
            s.volume = s.volume.clamp(0.0, 1.0); // settings from older versions may hold up to 300%
            state.add(Kind::App, title, s);
        }
        state.add(Kind::File, "File", find("File").unwrap_or_default());
        for s in &mut state.strips {
            s.chosen = s.s.volume != 1.0 || s.s.mute; // 100% may just be the untouched default
            s.s.send &= s.can_send();
            s.s.stream &= s.has_source();
        }
        state.apps = std::iter::once(NONE.to_string()).chain(state.strips.iter().filter_map(|s| s.app().map(String::from))).collect();
        state.ui = ui;
        state.ui.sounds.resize_with(state.ui.sounds.len().max(3), Default::default);
        if state.ui.layouts.is_none() {
            state.ui.layouts = Some(vec![crate::layout::starter("TinyMixer", state.strips.iter().map(|s| s.title.as_str()))]);
        }
        state
    }

    fn add(&mut self, kind: Kind, title: &str, s: StripState) {
        self.next_id += 1;
        self.strips.push(Strip { id: self.next_id, kind, title: title.into(), s, listen: false, chosen: false, level: 0.0 });
    }

    pub fn add_app_strip(&mut self) -> String {
        let title = (1..).map(|n| format!("App {n}")).find(|t| !self.title_taken(t, 0)).unwrap();
        self.add(Kind::App, &title, StripState { app: Some(NONE.into()), ..Default::default() });
        let last = self.strips.len() - 1;
        self.strips.swap(last - 1, last); // before File
        info(&format!("Strip added: {title}"));
        title
    }

    pub fn title_taken(&self, title: &str, except: u64) -> bool {
        [EFFECTS, TOP_BAR].iter().any(|t| t.eq_ignore_ascii_case(title)) || self.strips.iter().any(|s| s.id != except && s.title.to_lowercase() == title.to_lowercase())
    }

    pub fn all_layouts(&mut self) -> impl Iterator<Item = &mut Layout> {
        self.ui.layouts.iter_mut().flatten().chain(self.ui.edited_default.as_mut())
    }

    pub fn strip(&mut self, id: u64) -> Option<&mut Strip> {
        self.strips.iter_mut().find(|s| s.id == id)
    }

    pub fn mic(&mut self) -> &mut Strip {
        &mut self.strips[0]
    }

    pub fn mic_preset(&self) -> Preset {
        let s = &self.strips[0].s;
        Preset { noise_removal: s.noise_removal, denoiser: s.denoiser.unwrap_or(5.0), fx: s.fx }
    }

    /// The two files' text, if it differs from what was saved last.
    pub fn to_save(&self, last: &mut [String; 2]) -> Vec<(&'static str, String)> {
        struct Strips<'a>(&'a [Strip]);
        impl Serialize for Strips<'_> {
            fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
                out.collect_map(self.0.iter().map(|s| (&s.title, &s.s)))
            }
        }
        let ui = Ui { strips: Some(self.strips.iter().filter(|s| s.kind == Kind::App).map(|s| s.title.clone()).collect()), ..self.ui.clone() };
        let now = [serde_json::to_string_pretty(&ui).unwrap(), serde_json::to_string_pretty(&Strips(&self.strips)).unwrap()];
        let mut changed = vec![];
        for ((name, text), last) in ["ui.json", "settings.json"].into_iter().zip(now).zip(last) {
            if *last != text {
                last.clone_from(&text);
                changed.push((name, text));
            }
        }
        changed
    }
}

/// For the window and the engine. A panic elsewhere must not take the settings with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- Files ----

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// `--data <folder>` for tests; else %APPDATA%\AudioMixer-rust, filled once from the C# app's settings, which stay as they are.
pub fn set_folder(chosen: Option<PathBuf>) {
    let roaming = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default());
    let folder = chosen.clone().unwrap_or(roaming.join("AudioMixer-rust"));
    let first = !folder.join("settings.json").exists();
    let made = fs::create_dir_all(&folder);
    if first && chosen.is_none() {
        for name in ["settings.json", "ui.json", "output.txt", "stream.txt"] {
            let _ = fs::copy(roaming.join("AudioMixer").join(name), folder.join(name)); // missing: starts with the defaults
        }
    }
    FOLDER.set(folder).ok();
    let log = file("log.txt");
    if fs::metadata(&log).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = fs::rename(&log, file("log.old.txt"));
    }
    info(&format!("--- BLAKORT's Mixer {} (Rust) ---", env!("CARGO_PKG_VERSION")));
    if let Err(e) = made {
        error(&format!("The settings folder could not be made: {e}"));
    }
}

pub fn file(name: &str) -> PathBuf {
    FOLDER.get().map_or_else(PathBuf::new, |f| f.join(name))
}

fn read_json<T: Default + serde::de::DeserializeOwned>(name: &str) -> T {
    let Ok(text) = fs::read_to_string(file(name)) else { return T::default() };
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
        error(&format!("{name} is damaged, starting with the defaults. The old file is kept as {name}.bad: {e}"));
        let _ = fs::copy(file(name), file(&format!("{name}.bad")));
        T::default()
    })
}

/// Never leaves a half-written file.
pub fn write(name: &str, text: &str) -> io::Result<()> {
    let temp = file(&format!("{name}.tmp"));
    {
        let mut f = fs::File::create(&temp)?;
        io::Write::write_all(&mut f, text.as_bytes())?;
        f.sync_all()?; // on the disk before it replaces the old one: a power cut must not leave it empty
    }
    fs::rename(temp, file(name))
}

/// A one-line setting: output.txt and stream.txt.
pub fn read_line(name: &str) -> String {
    fs::read_to_string(file(name)).unwrap_or_default().trim().into()
}

// ---- Log: people post it publicly, so the user folder (often a real name) is hidden ----

pub fn info(text: &str) {
    log("INFO ", text);
}

/// The same error at most once a minute: some come back many times a second.
pub fn error(text: &str) {
    static RECENT: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
    let last = lock(&RECENT).insert(text.into(), Instant::now());
    if let Some(at) = last.filter(|t| t.elapsed().as_secs() < 60) {
        lock(&RECENT).insert(text.into(), at);
        return;
    }
    log("ERROR", text);
}

fn log(level: &str, text: &str) {
    let user = std::env::var("USERPROFILE").unwrap_or_default();
    let text = if user.is_empty() { text.into() } else { text.replace(&user, "%USERPROFILE%") };
    let line = format!("{} {level} {text}\r\n", crate::sys::now("-", ":"));
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(file("log.txt")) {
        let _ = io::Write::write_all(&mut f, line.as_bytes());
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_the_original_survive_a_round_trip() {
        let folder = std::env::temp_dir().join(format!("mixer-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let settings = r#"{"Mic":{"App":null,"Device":"mic-1","Volume":1.25,"Send":true,"DuckLevel":0.3,"NoiseRemoval":true,"Denoiser":6.483262,"Fx":{"Gate":5.4701037,"ToneX":-0.27443138}},
            "Chrome":{"App":"chrome","Volume":0.51,"Send":true,"DuckLevel":0.5},"Discord":{"App":"Discord","Volume":0.6,"Send":true}}"#;
        fs::write(folder.join("settings.json"), settings).unwrap();
        fs::write(folder.join("ui.json"), r#"{"Scale":0.889,"Strips":["Discord","Chrome"],"HotkeyModifiers":3,"HotkeyKey":56,"Layout":"BB","Layouts":[{"Name":"BB","Width":304,"Pieces":[{"Strip":"Mic","Kind":"card","X":4.0}]}]}"#).unwrap();
        set_folder(Some(folder.clone()));
        let mut state = State::load();
        assert_eq!(state.strips.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Mic", "Discord", "Chrome", "File"]);
        assert!(!state.strips[1].s.send, "Discord must never be sent to itself");
        assert!(state.strips[2].s.send && state.strips[2].chosen && state.strips[2].s.volume == 0.51);
        assert_eq!(state.mic().s.denoiser, Some(6.483262));
        assert_eq!((state.ui.hotkey_modifiers, state.ui.hotkey_key, state.ui.layout.as_deref()), (3, 56, Some("BB")));
        let mut last = Default::default();
        for (name, text) in state.to_save(&mut last) {
            write(name, &text).unwrap();
        }
        assert!(state.to_save(&mut last).is_empty(), "nothing changed");
        assert!(fs::read_to_string(folder.join("settings.json")).unwrap().contains("\"Volume\": 0.51,"), "no rounding noise");
        assert_eq!(State::load().to_save(&mut Default::default())[1].1, last[1]);
        fs::write(folder.join("ui.json"), "{ half").unwrap();
        assert_eq!(State::load().strips.len(), 6, "a damaged file must start with the defaults");
        assert_eq!(state.add_app_strip(), "App 1");
        assert_eq!(state.strips.last().unwrap().kind, Kind::File);
        fs::remove_dir_all(folder).unwrap();
    }
}
