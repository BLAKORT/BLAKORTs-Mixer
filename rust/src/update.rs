//! One-click update. The running mixer downloads and checks the new version, then starts the new AudioMixer.exe from the
//! temp folder with --apply-update. That copy waits until the mixer has closed, swaps the files (keeping the old ones
//! aside), starts the updated mixer, and puts the old files back if it does not come up.
//! Settings and recordings live elsewhere and are never touched.
//! The file names, arguments and events are those of the C# app's Updater.cs: that is how a C# mixer updates to this one.
use crate::config::{self, error, info};
use crate::engine::Shared;
use crate::sys;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io, thread};
use windows::Win32::Foundation::*;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PCWSTR, w};

const EXE: &str = "AudioMixer.exe";
const ZIP: &str = "BLAKORTs-Mixer-win-x64.zip";
const BACKUP: &str = "BLAKORTs-Mixer-old-version"; // it gets deleted: no folder of the user may have this name
const READY: PCWSTR = w!("AudioMixer-update-ready");
const STARTED: PCWSTR = w!("AudioMixer-update-started");
pub const PAGE: &str = "https://github.com/BLAKORT/BLAKORTs-Mixer/releases/latest";
// A build for tests asks a server on this PC instead; it is chosen when compiling, so nothing can redirect a real one.
const LATEST: &str = match option_env!("MIXER_UPDATE_TEST") { Some(url) => url, None => "https://api.github.com/repos/BLAKORT/BLAKORTs-Mixer/releases/latest" };
const DOWNLOADS: &str = match option_env!("MIXER_UPDATE_TEST") { Some(_) => "http://127.0.0.1:", None => "https://github.com/BLAKORT/BLAKORTs-Mixer/releases/download/" };

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub notes: String,
    zip: Option<Zip>, // None = nothing usable: update by hand
}

/// With the size and SHA-256 that GitHub reports for it.
#[derive(Clone, Debug, PartialEq)]
struct Zip {
    url: String,
    size: usize,
    sha256: String,
}

// ---- Looking for a new version. Sends nothing about the user ----

/// Asks at every start and once a day; after a failed check (no network yet at sign-in) again in 10 minutes. It never bothers the user.
pub fn watch(shared: Arc<Shared>) {
    thread::spawn(move || {
        loop {
            let latest = download(LATEST, |_| ()).ok().and_then(|json| parse(&json));
            let wait = if latest.is_some() { 24 * 60 } else { 10 };
            if let Some(release) = latest.filter(|r| is_newer(&r.tag, env!("CARGO_PKG_VERSION"))) {
                shared.state().update = Some(release);
            }
            thread::sleep(Duration::from_secs(wait * 60));
        }
    });
}

fn parse(json: &[u8]) -> Option<Release> {
    let json: serde_json::Value = serde_json::from_slice(json).ok()?;
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    // Only our own zip, and only with a checksum to verify it by.
    let zip = json["assets"].as_array()?.iter().find_map(|a| {
        let url = text(&a["browser_download_url"]);
        let sha256 = text(&a["digest"]).strip_prefix("sha256:")?.to_lowercase();
        (a["name"] == ZIP && url.starts_with(DOWNLOADS)).then(|| a["size"].as_u64().map(|size| Zip { url, size: size as usize, sha256 }))?
    });
    Some(Release { tag: json["tag_name"].as_str()?.into(), notes: text(&json["body"]), zip })
}

fn is_newer(tag: &str, now: &str) -> bool {
    let parts = |v: &str| v.trim_start_matches(['v', 'V']).split('.').map(|n| n.parse::<u32>().ok()).collect::<Option<Vec<_>>>();
    matches!((parts(tag), parts(now)), (Some(a), Some(b)) if a > b)
}

struct Http(*mut c_void);
impl Drop for Http {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn download(url: &str, progress: impl Fn(usize)) -> Result<Vec<u8>> {
    let failed = |e: windows::core::Error| format!("The download did not work: {}", e.message());
    let open = |h: *mut c_void| if h.is_null() { Err(failed(windows::core::Error::from_thread())) } else { Ok(Http(h)) };
    let (secure, rest) = url.strip_prefix("https://").map(|r| (true, r)).or(url.strip_prefix("http://").map(|r| (false, r))).ok_or("Odd address")?;
    let (host, path) = rest.split_once('/').ok_or("Odd address")?;
    let (host, port) = host.split_once(':').map_or((host, if secure { 443 } else { 80 }), |(h, p)| (h, p.parse().unwrap_or(80)));
    unsafe {
        let session = open(WinHttpOpen(w!("BLAKORTs-Mixer"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 30_000).map_err(failed)?;
        let server = open(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let request = open(WinHttpOpenRequest(server.0, w!("GET"), &HSTRING::from(format!("/{path}")), None, None, std::ptr::null(), if secure { WINHTTP_FLAG_SECURE } else { Default::default() }))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(failed)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(failed)?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some((&raw mut status).cast()), &mut size, std::ptr::null_mut()).map_err(failed)?;
        if status != 200 {
            return Err(format!("The download did not work: the server answered {status}."));
        }
        let (mut all, mut part) = (vec![], vec![0u8; 128 * 1024]);
        loop {
            let mut n = 0;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut n).map_err(failed)?;
            if n == 0 {
                return Ok(all);
            }
            all.extend_from_slice(&part[..n as usize]);
            progress(all.len());
        }
    }
}

// ---- The running mixer ----

fn app_folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default()
}

fn temp() -> PathBuf {
    std::env::temp_dir().join("BLAKORTs-Mixer-update")
}

impl Release {
    /// False when there is no usable zip, or the mixer sits in a folder it may not change, e.g. Program Files.
    pub fn can_install(&self) -> bool {
        let probe = app_folder().join(".update-test");
        self.zip.is_some() && fs::write(&probe, "").and_then(|_| fs::remove_file(&probe)).is_ok()
    }
}

/// Downloads, checks, hands over to the new version and closes this one. When anything is off, nothing has changed.
pub fn install(shared: Arc<Shared>, release: Release) {
    thread::spawn(move || {
        let show = |text: String| shared.state().updating = Some(text);
        let new = fetch(&release, |percent| show(format!("Downloading {percent}%")));
        let done = new.and_then(|folder| {
            show("Restarting\u{2026}".into());
            hand_over(&folder)
        });
        match done {
            Ok(()) => {
                info(&format!("Updating to {}", release.tag));
                sys::exit();
            }
            Err(e) => {
                error(&format!("Update failed: {e}"));
                let mut state = shared.state();
                state.updating = None;
                state.notes.push(format!("The update did not work. Nothing was changed.\n{e}"));
            }
        }
    });
}

/// The folder with the new version.
fn fetch(release: &Release, progress: impl Fn(usize)) -> Result<PathBuf> {
    let zip = release.zip.as_ref().ok_or("There is nothing to download.")?;
    let data = download(&zip.url, |n| progress((n * 100 / zip.size.max(1)).min(100)))?;
    if data.len() != zip.size || sha256(&data) != zip.sha256 {
        return Err("The download is damaged. Please try again.".into());
    }
    let text = |e: io::Error| e.to_string();
    let folder = temp();
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(text)?;
    }
    let (file, new) = (folder.join("update.zip"), folder.join("new"));
    fs::create_dir_all(&new).map_err(text)?;
    fs::write(&file, data).map_err(text)?;
    // Windows' own tar also unpacks zips, and refuses entries that point outside the folder.
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()));
    let done = sys::quiet(&mut Command::new(windows.join("System32\\tar.exe"))).arg("-xf").arg(&file).arg("-C").arg(&new).status().map_err(text)?;
    if !done.success() {
        return Err("The download could not be unpacked.".into());
    }
    let found = files(&new).map_err(text)?.into_iter().find(|f| f.file_name().is_some_and(|n| n == EXE)).ok_or(format!("{EXE} is not in the download."))?;
    Ok(new.join(found).parent().unwrap().into())
}

fn sha256(data: &[u8]) -> String {
    let mut hash = [0u8; 32];
    if unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) }.is_err() {
        return String::new(); // equals no checksum
    }
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Starts the new version as the helper. Ok once it runs and waits for this mixer to close.
fn hand_over(new: &Path) -> Result<()> {
    let ready = Event::new(READY)?;
    let mut helper = Command::new(new.join(EXE)).arg("--apply-update").arg(app_folder()).arg(std::process::id().to_string()).current_dir(new).spawn().map_err(|e| e.to_string())?;
    if ready.wait(20_000) {
        return Ok(());
    }
    let _ = helper.kill();
    Err("The new version did not start on this PC.".into())
}

struct Event(HANDLE);

impl Event {
    fn new(name: PCWSTR) -> Result<Self> {
        let e = unsafe { CreateEventW(None, true, false, name) }.map_err(|e| e.message())?;
        let _ = unsafe { ResetEvent(e) };
        Ok(Self(e))
    }
    /// Sets the event somebody waits for; nobody does = nothing happens.
    fn tell(name: PCWSTR) {
        if let Ok(e) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, name) } {
            let _ = unsafe { SetEvent(Self(e).0) };
        }
    }
    fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// ---- The helper: runs in the new version's own process, from the temp folder ----

/// Before anything else: the old mixer still runs and has not saved its settings yet.
pub fn wait_for_old(pid: u32) -> bool {
    Event::tell(READY);
    let Ok(old) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else { return true }; // already closed
    Event(old).wait(30_000)
}

pub fn apply(target: &Path, closed: bool) {
    let old_again = || {
        if target.join("AudioMixer.dll").exists() {
            // The C# app goes on with its own settings: the next try must copy them again, not use today's copy.
            let _ = fs::rename(config::file("settings.json"), config::file("settings.old.json"));
        }
        let _ = Command::new(target.join(EXE)).current_dir(target).spawn();
    };
    let failed = |e: String| {
        error(&format!("Update failed: {e}"));
        old_again();
        sys::ask(&format!("The update did not work, so the old version is still in place.\n{e}"), false);
    };
    if !closed {
        return failed("The old version did not close.".into());
    }
    let undo = match swap(&app_folder(), target) {
        Ok(undo) => undo,
        Err(e) => return failed(e.to_string()),
    };
    info("Update: files replaced");
    if start_and_wait(target) {
        return;
    }
    error("Update: the new version did not start, going back");
    undo.run();
    old_again();
    sys::ask("The new version did not start, so the old one is back. Your settings are unchanged.", false);
}

struct Undo {
    target: PathBuf,
    moved: Vec<PathBuf>,
    added: Vec<PathBuf>,
}

impl Undo {
    fn run(&self) {
        let backup = self.target.join(BACKUP);
        for f in &self.added {
            let _ = retry(|| fs::remove_file(self.target.join(f)).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) }));
        }
        for f in &self.moved {
            let _ = fs::create_dir_all(self.target.join(f).parent().unwrap());
            if let Err(e) = retry(|| fs::rename(backup.join(f), self.target.join(f))) {
                return error(&format!("Update: {} could not be put back, it is in {BACKUP}: {e}", f.display())); // keeps the rest there too
            }
        }
        let _ = fs::remove_dir_all(backup);
    }
}

/// Copies every file of the new version over the target, moving the ones it replaces to BACKUP, and the C# app's files too.
/// Nothing else is touched: people unzip the mixer next to other things. Undoes itself when a step fails.
fn swap(source: &Path, target: &Path) -> io::Result<Undo> {
    let backup = target.join(BACKUP);
    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }
    let new = files(source)?;
    let mut old: Vec<_> = new.iter().filter(|f| target.join(f).exists()).cloned().collect();
    old.extend(csharp_files(target).into_iter().filter(|f| !new.contains(f)));
    let mut undo = Undo { target: target.into(), moved: vec![], added: vec![] };
    let run = || {
        for f in old {
            fs::create_dir_all(backup.join(&f).parent().unwrap())?;
            retry(|| fs::rename(target.join(&f), backup.join(&f)))?;
            let _ = fs::remove_dir(target.join(&f).parent().unwrap()); // only works on an empty folder
            undo.moved.push(f);
        }
        for f in new {
            fs::create_dir_all(target.join(&f).parent().unwrap())?;
            undo.added.push(f.clone()); // before the copy, so a half-written file is undone too
            retry(|| fs::copy(source.join(&f), target.join(&f)))?;
        }
        Ok(())
    };
    match run() {
        Ok(()) => Ok(undo),
        Err(e) => {
            undo.run();
            Err(e)
        }
    }
}

/// What the C# app installed (about 480 files with .NET), from its own list of them.
fn csharp_files(target: &Path) -> Vec<PathBuf> {
    let Ok(list) = fs::read(target.join("AudioMixer.deps.json")) else { return vec![] };
    let list: serde_json::Value = serde_json::from_slice(&list).unwrap_or_default();
    let mut found: Vec<PathBuf> = ["AudioMixer.dll", "AudioMixer.pdb", "AudioMixer.deps.json", "AudioMixer.runtimeconfig.json"].map(Into::into).into();
    let packages = list["targets"].as_object().into_iter().flat_map(|t| t.values()).filter_map(|t| t.as_object()).flat_map(|t| t.values());
    for (_, files) in packages.filter_map(|p| p.as_object()).flatten().filter(|p| ["runtime", "native"].contains(&p.0.as_str())) {
        found.extend(files.as_object().into_iter().flat_map(|f| f.keys()).filter_map(|path| path.rsplit('/').next()).map(PathBuf::from)); // installed flat
    }
    // The list leaves out .NET's translations: de\X.resources.dll belongs to X.dll.
    let folders = fs::read_dir(target).into_iter().flatten().flatten().filter(|d| d.path().is_dir()).map(|d| d.file_name());
    let translations: Vec<_> = folders.flat_map(|d| found.iter().map(move |f| Path::new(&d).join(f.with_extension("resources.dll"))).collect::<Vec<_>>()).collect();
    found.extend(translations);
    found.sort();
    found.dedup();
    found.retain(|f| target.join(f).is_file());
    found
}

/// Every file below, relative to the folder.
fn files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fn add(folder: &Path, below: &Path, all: &mut Vec<PathBuf>) -> io::Result<()> {
        for entry in fs::read_dir(folder.join(below))? {
            let entry = entry?;
            let path = below.join(entry.file_name());
            if entry.file_type()?.is_dir() { add(folder, &path, all)? } else { all.push(path) }
        }
        Ok(())
    }
    let mut all = vec![];
    add(folder, Path::new(""), &mut all)?;
    Ok(all)
}

/// Antivirus and closing programs hold files for a moment: tries for up to 10 s.
fn retry<T>(step: impl Fn() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..40 {
        if let Ok(done) = step() {
            return Ok(done);
        }
        thread::sleep(Duration::from_millis(250));
    }
    step()
}

fn start_and_wait(target: &Path) -> bool {
    let Ok(started) = Event::new(STARTED) else { return false };
    let mut app: Child = match Command::new(target.join(EXE)).arg("--updated").current_dir(target).spawn() {
        Ok(app) => app,
        Err(e) => {
            error(&format!("Update: could not start the new version: {e}"));
            return false;
        }
    };
    for _ in 0..120 {
        if started.wait(250) {
            return true;
        }
        if app.try_wait().is_ok_and(|e| e.is_some()) {
            return false;
        }
    }
    let _ = (app.kill(), app.wait());
    false
}

// ---- The updated mixer ----

/// Tells the helper that this version runs, and later removes what an update left behind.
pub fn started() {
    Event::tell(STARTED);
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(15)); // the helper has ended by then
        for folder in [temp(), app_folder().join(BACKUP)] {
            let _ = fs::remove_dir_all(folder); // usually not there; if it fails, the next start tries again
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_release_with_our_own_checked_zip() {
        for (tag, now, newer) in [("v1.2.0", "1.1.0", true), ("v1.1.1", "1.1.0", true), ("v1.10.0", "1.9.9", true), ("v1.1.0", "1.1.0", false), ("v1.0.0", "1.1.0", false), ("nightly", "1.1.0", false), ("", "1.1.0", false)] {
            assert_eq!(is_newer(tag, now), newer, "{tag} {now}");
        }
        let from = |url: &str, digest: &str| parse(format!(r#"{{"tag_name":"v2.0.0","body":"x","assets":[{{"name":"other.zip"}},{{"name":"{ZIP}","size":5,"browser_download_url":"{url}","digest":"{digest}"}}]}}"#).as_bytes()).unwrap().zip;
        let ours = format!("{DOWNLOADS}v2.0.0/{ZIP}");
        assert_eq!(from(&ours, "sha256:AB"), Some(Zip { url: ours.clone(), size: 5, sha256: "ab".into() }));
        assert_eq!(from("https://example.com/x.zip", "sha256:ab"), None);
        assert_eq!(from(&ours, ""), None);
        assert_eq!(parse(b"not json"), None);
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    #[ignore = "downloads the latest release from GitHub"]
    fn the_real_release_downloads_and_unpacks() {
        let release = parse(&download(LATEST, |_| ()).unwrap()).unwrap();
        assert!(fetch(&release, |_| ()).unwrap().join(EXE).exists(), "{}", release.tag);
        fs::remove_dir_all(temp()).unwrap();
    }

    #[test]
    fn a_swap_touches_only_its_own_files_and_can_be_undone() {
        let root = std::env::temp_dir().join(format!("mixer-swap-{}", std::process::id()));
        let (source, target) = (root.join("new"), root.join("app"));
        let write = |f: PathBuf, text: &str| {
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, text).unwrap();
        };
        let all = |folder: &Path| {
            let mut all: Vec<_> = files(folder).unwrap().into_iter().map(|f| (f.clone(), fs::read_to_string(folder.join(f)).unwrap())).collect();
            all.sort();
            all
        };
        write(source.join(EXE), "new");
        write(source.join("sub/notes.txt"), "new");
        write(target.join(EXE), "old");
        write(target.join("holiday.jpg"), "mine");
        write(target.join("old-version/photo.jpg"), "mine");
        write(target.join("de/mine.txt"), "mine");
        write(target.join("de/WindowsBase.resources.dll"), "old");
        write(target.join("fr/WindowsBase.resources.dll"), "old");
        write(target.join("NAudio.Core.dll"), "old");
        write(target.join("WindowsBase.dll"), "old");
        write(target.join("AudioMixer.deps.json"), r#"{"targets":{"net":{"a":{"runtime":{"lib/net9.0/NAudio.Core.dll":{},"lib/gone.dll":{},"WindowsBase.dll":{}}}}}}"#);
        let before = all(&target);
        let undo = swap(&source, &target).unwrap();
        let left: Vec<_> = all(&target).into_iter().filter(|f| !f.0.starts_with(BACKUP)).collect();
        let want: Vec<(PathBuf, String)> = [(EXE, "new"), ("de/mine.txt", "mine"), ("holiday.jpg", "mine"), ("old-version/photo.jpg", "mine"), ("sub/notes.txt", "new")].map(|(f, t)| (f.into(), t.into())).into();
        assert_eq!(left, want);
        assert!(!target.join("fr").exists(), "no empty folders left behind");
        undo.run();
        assert_eq!(all(&target), before);
        fs::remove_dir_all(root).unwrap();
    }
}
