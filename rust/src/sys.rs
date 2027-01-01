//! Windows itself: tray icon, hotkeys (RegisterHotKey, no keyboard hook), processes, start-up entry, title bar colours.
use crate::config::{self, lock};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// "2026-12-22 01:10:21", with the separators asked for.
pub fn now(date: &str, time: &str) -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}{date}{:02}{date}{:02} {:02}{time}{:02}{time}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

fn text(chars: &[u16]) -> String {
    String::from_utf16_lossy(&chars[..chars.iter().position(|c| *c == 0).unwrap_or(chars.len())])
}

// ---- Processes ----

/// Every running program: process id, and its name without ".exe".
pub fn processes() -> Vec<(u32, String)> {
    let mut found = vec![];
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all, &mut p).is_ok();
        while more {
            let name = text(&p.szExeFile);
            let end = if name.to_lowercase().ends_with(".exe") { name.len() - 4 } else { name.len() };
            found.push((p.th32ProcessID, name[..end].into()));
            more = Process32NextW(all, &mut p).is_ok();
        }
        let _ = CloseHandle(all);
    }
    found
}

/// The oldest process with this name: an app's first one, which its helpers belong to.
/// shortcut: use a real parent lookup if an app ever starts a helper before its main process.
pub fn root(all: &[(u32, String)], name: &str) -> Option<u32> {
    let started = |pid: u32| unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return u64::MAX }; // protected, e.g. anti-cheat
        let (mut at, mut a, mut b, mut c) = Default::default();
        let ok = GetProcessTimes(h, &mut at, &mut a, &mut b, &mut c).is_ok();
        let _ = CloseHandle(h);
        if ok { ((at.dwHighDateTime as u64) << 32) | at.dwLowDateTime as u64 } else { u64::MAX }
    };
    all.iter().filter(|p| p.1.eq_ignore_ascii_case(name)).map(|p| p.0).min_by_key(|pid| started(*pid))
}

/// Tells Windows this thread plays sound, so a busy game does not make it crackle.
pub fn audio_thread() {
    let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0) };
}

/// No black window flashes up for a command line program.
pub fn quiet(c: &mut std::process::Command) -> &mut std::process::Command {
    c.creation_flags(CREATE_NO_WINDOW.0)
}

pub fn explore(folder: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(folder).spawn();
}

pub fn explore_file(file: &Path) {
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", file.display())).spawn();
}

pub fn browse(url: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
}

pub fn music_folder() -> std::path::PathBuf {
    unsafe {
        let Ok(path) = SHGetKnownFolderPath(&FOLDERID_Music, KF_FLAG_DEFAULT, None) else { return Default::default() };
        let folder = path.to_string().unwrap_or_default();
        CoTaskMemFree(Some(path.0.cast()));
        folder.into()
    }
}

/// Only before the mixer's own window exists.
pub fn ask(message: &str, yes_no: bool) -> bool {
    let style = if yes_no { MB_YESNO } else { MB_OK } | MB_ICONINFORMATION | MB_SETFOREGROUND;
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("BLAKORT's Mixer"), style) == IDYES }
}

// ---- Start with Windows. The C# app's entry goes on working after an update from it ----

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: PCWSTR = w!("AudioMixer");

fn run_command() -> String {
    format!("\"{}\" --tray", std::env::current_exe().unwrap_or_default().display())
}

/// True only if the entry starts this exact copy of the app.
pub fn starts_with_windows() -> bool {
    let mut value = [0u16; 1024];
    let mut size = size_of_val(&value) as u32;
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, RUN_NAME, RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut size)) }.is_ok();
    ok && text(&value) == run_command()
}

pub fn start_with_windows(on: bool) -> windows::core::Result<()> {
    let value: Vec<u16> = run_command().encode_utf16().chain([0]).collect();
    unsafe {
        if on {
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, RUN_NAME, REG_SZ.0, Some(value.as_ptr().cast()), value.len() as u32 * 2).ok()
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, RUN_NAME).ok()
        }
    }
}

// ---- The main window ----

static WINDOW: AtomicIsize = AtomicIsize::new(0);

fn window() -> HWND {
    HWND(WINDOW.load(Relaxed) as *mut _)
}

/// Title bar and border in the theme's colours, 0xRRGGBB (Windows 11; Windows 10 ignores it).
pub fn title_bar(caption: u32, border: u32, text: u32) {
    for (attribute, value) in [(20, 1), (35, caption.swap_bytes() >> 8), (34, border.swap_bytes() >> 8), (36, text.swap_bytes() >> 8)] {
        // 20 = dark mode; Windows wants 0x00BBGGRR
        let _ = unsafe { DwmSetWindowAttribute(window(), DWMWINDOWATTRIBUTE(attribute), (&raw const value).cast(), 4) };
    }
}

/// Windows Settings > Accessibility > Visual effects > Animation effects.
pub fn animations() -> bool {
    let mut on = windows::core::BOOL(1);
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), Default::default()) };
    on.as_bool()
}

/// Remembers the main window, and gives it the app's icon.
pub fn dress(hwnd: isize) {
    WINDOW.store(hwnd, Relaxed);
    for (kind, size) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        unsafe { SendMessageW(window(), WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon(size).0 as isize))) };
    }
}

pub fn window_rect() -> Option<(i32, i32)> {
    let mut r = RECT::default();
    let normal = unsafe { IsWindowVisible(window()).as_bool() && !IsIconic(window()).as_bool() && !IsZoomed(window()).as_bool() };
    (normal && unsafe { GetWindowRect(window(), &mut r) }.is_ok()).then_some((r.left, r.top))
}

/// The window library always shows the window after its first picture. For a start in the tray, Windows keeps that one unseen.
pub fn cloak(on: bool) {
    let on = windows::core::BOOL::from(on);
    let _ = unsafe { DwmSetWindowAttribute(window(), DWMWA_CLOAK, (&raw const on).cast(), 4) };
}

/// Only if its title bar would still be on a screen: monitors get unplugged.
pub fn place_window(x: Option<i32>, y: Option<i32>) {
    let (Some(x), Some(y)) = (x, y) else { return };
    unsafe {
        if !MonitorFromPoint(POINT { x: x + 60, y: y + 15 }, MONITOR_DEFAULTTONULL).is_invalid() {
            let _ = SetWindowPos(window(), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// The free part of the screen the window is on, in pixels.
pub fn work_area() -> (f32, f32) {
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(window(), MONITOR_DEFAULTTOPRIMARY), &mut m) };
    ((m.rcWork.right - m.rcWork.left) as f32, (m.rcWork.bottom - m.rcWork.top) as f32)
}

pub fn mouse_down() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 }
}

// ---- Icons ----

fn icon(size: SYSTEM_METRICS_INDEX) -> HICON {
    unsafe {
        let n = GetSystemMetrics(size);
        let module = GetModuleHandleW(None).unwrap_or_default();
        LoadImageW(Some(module.into()), PCWSTR(1 as _), IMAGE_ICON, n, n, LR_SHARED).map(|h| HICON(h.0)).unwrap_or_default()
    }
}

/// An icon from what `paint` returns for each pixel: 0xAARRGGBB.
fn draw_icon(size: i32, paint: impl Fn(f32, f32) -> u32) -> HICON {
    let pixels: Vec<u32> = (0..size * size).map(|i| paint((i % size) as f32 + 0.5, (i / size) as f32 + 0.5)).collect();
    unsafe {
        let color = CreateBitmap(size, size, 1, 32, Some(pixels.as_ptr().cast()));
        let mask = CreateBitmap(size, size, 1, 1, Some(vec![0u8; (size * size) as usize].as_ptr().cast()));
        let made = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() });
        let _ = (DeleteObject(color.into()), DeleteObject(mask.into()));
        made.unwrap_or_default()
    }
}

fn icon_pixels(icon: HICON, size: i32) -> Vec<u32> {
    let mut pixels = vec![0u32; (size * size) as usize];
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info).is_ok() {
            let dc = GetDC(None);
            let header = BITMAPINFOHEADER { biSize: 40, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() };
            GetDIBits(dc, info.hbmColor, 0, size as u32, Some(pixels.as_mut_ptr().cast()), &mut BITMAPINFO { bmiHeader: header, ..Default::default() }, DIB_RGB_COLORS);
            ReleaseDC(None, dc);
            let _ = (DeleteObject(info.hbmColor.into()), DeleteObject(info.hbmMask.into()));
        }
    }
    pixels
}

/// The app icon with a red dot, for the tray while the mic is muted.
fn muted_icon() -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let under = icon_pixels(icon(SM_CXSMICON), size);
    let r = size as f32 * 0.3;
    draw_icon(size, |x, y| {
        let away = (x - (size as f32 - r)).hypot(y - (size as f32 - r));
        if away < r - 0.5 { 0xFFE81123 } else if away < r + 0.5 { 0xFFFFFFFF } else { under[(y as i32 * size + x as i32) as usize] }
    })
}

/// A badge on the taskbar button while the mic is muted: red disc, white bar.
pub fn taskbar_badge(muted: bool) {
    static BADGE: OnceLock<isize> = OnceLock::new();
    let badge = *BADGE.get_or_init(|| {
        draw_icon(32, |x, y| {
            let (dx, dy) = (x - 16.0, y - 16.0);
            if dx.hypot(dy) > 15.5 { 0 } else if dx.abs() < 9.0 && dy.abs() < 3.0 { 0xFFFFFFFF } else { 0xFFE81123 }
        })
        .0 as isize
    });
    unsafe {
        let Ok(bar) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_ALL) else { return };
        let _ = bar.SetOverlayIcon(window(), if muted { HICON(badge as *mut _) } else { HICON::default() }, w!("Mic muted"));
    }
}

// ---- Tray and hotkeys: one hidden window on its own thread ----

pub enum Event {
    Open,
    Exit,
    Hotkey(usize), // 0 = mic mute, 1.. = the soundboard
    HotkeyTaken(String),
}

const TRAY: u32 = WM_APP;
const SHOW: u32 = WM_APP + 1; // also from a second start of the app
const MUTED: u32 = WM_APP + 2;
const TELL: u32 = WM_APP + 3;
const HOTKEYS: u32 = WM_APP + 4;
const REMOVE: u32 = WM_APP + 5;

type Handler = Box<dyn Fn(Event) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();
static HELPER: AtomicIsize = AtomicIsize::new(0);
static MESSAGES: Mutex<Vec<String>> = Mutex::new(vec![]);
pub static KEYS: Mutex<Vec<(u32, u32)>> = Mutex::new(vec![]);

fn emit(e: Event) {
    if let Some(handler) = HANDLER.get() {
        handler(e);
    }
}

/// As if the user chose Exit in the tray.
pub fn exit() {
    emit(Event::Exit);
}

fn post(message: u32, w: usize) {
    let _ = unsafe { PostMessageW(Some(HWND(HELPER.load(Relaxed) as *mut _)), message, WPARAM(w), LPARAM(0)) };
}

/// A balloon at the tray icon: never a window on top of a game.
pub fn tell(message: &str) {
    lock(&MESSAGES).push(message.into());
    post(TELL, 0);
}

pub fn show_muted(muted: bool) {
    post(MUTED, muted as usize);
}

/// Modifiers and WPF key number of mic mute and each sound; key 0 = none.
pub fn set_hotkeys(keys: Vec<(u32, u32)>) {
    *lock(&KEYS) = keys;
    post(HOTKEYS, 0);
}

pub fn remove_tray() {
    unsafe { SendMessageW(HWND(HELPER.load(Relaxed) as *mut _), REMOVE, None, None) };
}

fn class_name() -> HSTRING {
    // tests with their own data folder do not count as the running mixer
    let folder = config::file("").to_string_lossy().bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    HSTRING::from(format!("BLAKORTs-Mixer-Rust-{folder:08x}"))
}

/// False if the mixer already runs with these settings: that one is shown instead. Two would both play into CABLE Input.
pub fn only_copy() -> bool {
    unsafe {
        let _ = CreateMutexW(None, true, &class_name()); // held until the app ends
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        if let Ok(running) = FindWindowW(&class_name(), None) {
            let mut pid = 0;
            GetWindowThreadProcessId(running, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let _ = PostMessageW(Some(running), SHOW, WPARAM(0), LPARAM(0));
        }
        false
    }
}

/// Starts the tray icon. `handler` is called on its thread.
pub fn start(handler: impl Fn(Event) + Send + Sync + 'static) {
    HANDLER.set(Box::new(handler)).ok();
    let (ready, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let name = class_name();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module.into(), lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() });
        // A normal window that is never shown, not a message-only one: those miss the sign-out and "taskbar restarted" messages.
        if let Ok(h) = CreateWindowExW(Default::default(), &name, None, WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(module.into()), None) {
            HELPER.store(h.0 as isize, Relaxed);
            tray(NIM_ADD, |_| ());
        }
        let _ = ready.send(());
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
    });
    let _ = wait.recv();
}

static MIC_MUTED: AtomicIsize = AtomicIsize::new(0);

fn tray(what: NOTIFY_ICON_MESSAGE, change: impl Fn(&mut NOTIFYICONDATAW)) {
    static ICONS: OnceLock<[isize; 2]> = OnceLock::new();
    let icons = ICONS.get_or_init(|| [icon(SM_CXSMICON).0 as isize, muted_icon().0 as isize]);
    let muted = MIC_MUTED.load(Relaxed);
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(HELPER.load(Relaxed) as *mut _),
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: HICON(icons[muted as usize] as *mut _),
        ..Default::default()
    };
    fill(&mut data.szTip, if muted == 1 { "BLAKORT's Mixer (mic muted)" } else { "BLAKORT's Mixer" });
    change(&mut data);
    let _ = unsafe { Shell_NotifyIconW(what, &data) };
}

fn fill(into: &mut [u16], from: &str) {
    let last = into.len() - 1;
    into[..last].iter_mut().zip(from.encode_utf16()).for_each(|(a, b)| *a = b);
}

extern "system" fn on_message(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    static TASKBAR: OnceLock<u32> = OnceLock::new();
    let restarted = *TASKBAR.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    match message {
        TRAY if l.0 as u32 == WM_LBUTTONUP => emit(Event::Open),
        TRAY if l.0 as u32 == WM_RBUTTONUP => unsafe {
            let Ok(menu) = CreatePopupMenu() else { return LRESULT(0) };
            let _ = (AppendMenuW(menu, MF_STRING, 1, w!("Open")), AppendMenuW(menu, MF_STRING, 2, w!("Exit")));
            let mut at = POINT::default();
            let _ = (GetCursorPos(&mut at), SetForegroundWindow(hwnd)); // else the menu stays when you click elsewhere
            match TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None).0 {
                1 => emit(Event::Open),
                2 => emit(Event::Exit),
                _ => {}
            }
            let _ = DestroyMenu(menu);
        },
        SHOW => emit(Event::Open),
        MUTED => {
            MIC_MUTED.store(w.0 as isize, Relaxed);
            tray(NIM_MODIFY, |_| ());
        }
        TELL => {
            for text in std::mem::take(&mut *lock(&MESSAGES)) {
                tray(NIM_MODIFY, |d| {
                    d.uFlags |= NIF_INFO;
                    d.dwInfoFlags = NIIF_INFO;
                    fill(&mut d.szInfoTitle, "BLAKORT's Mixer");
                    fill(&mut d.szInfo, &text);
                });
            }
        }
        HOTKEYS => {
            let keys = lock(&KEYS).clone();
            for id in 0..4 {
                let _ = unsafe { UnregisterHotKey(Some(hwnd), id) };
            }
            for (id, (modifiers, key)) in keys.into_iter().enumerate().filter(|(_, k)| k.1 != 0) {
                let what = if id == 0 { "Mute hotkey".into() } else { format!("Sound {id} hotkey") };
                let name = describe(modifiers, key);
                if unsafe { RegisterHotKey(Some(hwnd), id as i32, HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT, vk_of(key)) }.is_ok() {
                    config::info(&format!("{what}: {name}"));
                } else {
                    emit(Event::HotkeyTaken(format!("{what}: {name} is already used, by another app or another hotkey here. Choose different keys.")));
                }
            }
        }
        WM_HOTKEY => emit(Event::Hotkey(w.0)),
        REMOVE => tray(NIM_DELETE, |_| ()),
        WM_ENDSESSION if w.0 != 0 => emit(Event::Exit), // signing out: save, and give the apps their volume back
        _ if message == restarted => tray(NIM_ADD, |_| ()),
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

/// Short strum in your headset: up = mic on, down = muted.
pub fn beep(muted: bool) {
    static SOUNDS: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    let sounds = SOUNDS.get_or_init(|| {
        [strum([220.0, 329.7, 440.0], 5880.0), strum([329.7, 261.7, 196.0], 9921.0)].map(|samples| {
            let bytes = samples.len() as u32 * 2;
            let mut wav = b"RIFF".to_vec();
            wav.extend((36 + bytes).to_le_bytes());
            wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
            wav.extend(48_000u32.to_le_bytes());
            wav.extend(96_000u32.to_le_bytes());
            wav.extend(b"\x02\0\x10\0data");
            wav.extend(bytes.to_le_bytes());
            wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
            wav
        })
    });
    let _ = unsafe { PlaySoundW(PCWSTR(sounds[muted as usize].as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

/// Three low notes, 28 ms apart, each with softer layers around it. `peak` makes both strums equally loud to the ear.
fn strum(notes: [f64; 3], peak: f64) -> Vec<i16> {
    const LAYERS: [(f64, f64, f64); 5] = [(1.0, 1.0, 0.12), (1.5, 0.35, 0.09), (2.0, 0.22, 0.06), (0.5, 0.15, 0.10), (1.003, 0.4, 0.12)]; // pitch, loudness, seconds to fade
    let n = 48_000 * 46 / 100; // 460 ms
    let sum = |i: usize| -> f64 {
        let note = |(k, hz): (usize, &f64)| {
            let t = i as f64 / 48_000.0 - k as f64 * 0.028;
            let layer = |(pitch, loud, fade): &(f64, f64, f64)| loud * (std::f64::consts::TAU * hz * pitch * t).sin() * (-t / fade).exp();
            if t < 0.0 { 0.0 } else { (t / 0.01).min(1.0) * LAYERS.iter().map(layer).sum::<f64>() }
        };
        notes.iter().enumerate().map(note).sum::<f64>() * ((n - 1 - i) as f64 / 1440.0).min(1.0) // the last 30 ms: no click
    };
    let all: Vec<f64> = (0..n).map(sum).collect();
    let loudest = all.iter().fold(0.0, |m: f64, x| m.max(x.abs()));
    all.iter().map(|x| (x * peak / loudest) as i16).collect()
}

// ---- Keys. The settings hold WPF's key numbers, Windows wants its own ----

/// WPF number of the first key, Windows' code of it, how many follow in step.
const WPF_KEYS: &[(u32, u32, u32)] = &[
    (44, 0x41, 26), (34, 0x30, 10), (74, 0x60, 10), (90, 0x70, 24), (84, 0x6A, 6), // A-Z, 0-9, numpad 0-9, F1-F24, numpad * + , - . /
    (18, 0x20, 9), (30, 0x2C, 3), (7, 0x13, 1), (3, 0x09, 1), (6, 0x0D, 1), // space page end home arrows, print insert delete, pause, tab, enter
    (140, 0xBA, 7), (149, 0xDB, 4), (154, 0xE2, 1), (2, 0x08, 1), (13, 0x1B, 1), // ; = , - . / `, [ \ ] ', <>, back, escape
    (114, 0x90, 2), (122, 0xA6, 18), // num and scroll lock, browser, volume and media keys
];

pub fn vk_of(key: u32) -> u32 {
    WPF_KEYS.iter().find(|(k, _, n)| (*k..k + n).contains(&key)).map_or(0, |(k, vk, _)| vk + key - k)
}

fn key_of(vk: u32) -> u32 {
    WPF_KEYS.iter().find(|(_, v, n)| (*v..v + n).contains(&vk)).map_or(0, |(k, v, _)| k + vk - v)
}

pub fn describe(modifiers: u32, key: u32) -> String {
    if key == 0 {
        return "none".into();
    }
    let mut name: String = [(2, "Ctrl+"), (4, "Shift+"), (1, "Alt+"), (8, "Win+")].iter().filter(|m| modifiers & m.0 != 0).map(|m| m.1).collect();
    let vk = vk_of(key);
    name += &match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => unsafe {
            let extended = matches!(vk, 0x21..=0x28 | 0x2C..=0x2E | 0x6F | 0x90) as u32;
            let mut found = [0u16; 32];
            GetKeyNameTextW(((MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) << 16) | (extended << 24)) as i32, &mut found);
            if found[0] == 0 { format!("Key {vk}") } else { text(&found) }
        },
    };
    name
}

/// Modifiers and the key that is held down now, if any. Asked while the hotkey window is open.
pub fn held_keys() -> (u32, Option<u32>) {
    let down = |vk: u32| unsafe { GetAsyncKeyState(vk as i32) < 0 };
    let modifiers = [(1, 0x12), (2, 0x11), (4, 0x10), (8, 0x5B), (8, 0x5C)].iter().filter(|m| down(m.1)).fold(0, |a, m| a | m.0);
    (modifiers, (8..0xFF).filter(|vk| down(*vk)).map(key_of).find(|k| *k != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mute_sounds_start_and_end_without_a_click() {
        for (notes, peak) in [([220.0, 329.7, 440.0], 6000.0), ([329.7, 261.7, 196.0], 10_000.0)] {
            let s = strum(notes, peak);
            assert!(s[0] == 0 && s[s.len() - 1] == 0);
            assert!((peak as i16 - s.iter().map(|x| x.abs()).max().unwrap()).abs() <= 1);
            assert!(s.windows(2).all(|w| (w[1] - w[0]).abs() < peak as i16 / 8), "a jump is a click");
        }
    }

    #[test]
    fn keys_have_the_same_names_and_codes_as_the_original() {
        assert_eq!(describe(3, 56), "Ctrl+Alt+M");
        assert_eq!(describe(0, 98), "F9");
        assert_eq!(describe(4, 39), "Shift+5");
        assert_eq!(describe(2, 0), "none");
        assert_eq!([vk_of(56), vk_of(98), vk_of(23), vk_of(32), vk_of(146)], [0x4D, 0x78, 0x25, 0x2E, 0xC0]);
        for vk in 1..0xFF {
            assert!(key_of(vk) == 0 || vk_of(key_of(vk)) == vk, "key {vk:x}");
        }
    }

    #[test]
    fn finds_this_program() {
        let me = std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(root(&processes(), &me.to_uppercase()), Some(std::process::id()));
    }
}
