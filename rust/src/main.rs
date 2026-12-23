//! BLAKORT's Mixer in Rust. See DECISIONS.md for how it differs from the C# app.
#![windows_subsystem = "windows"]
mod audio;
mod config;
mod dsp;
mod engine;
mod layout;
mod sys;
mod theme;
mod ui;
mod update;

use eframe::egui;
use engine::{Cmd, Shared};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock, mpsc};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    if let Some(folder) = after("--data") {
        unsafe { std::env::set_var("MIXER_DATA", folder) }; // an update started from here uses it too; no other thread runs yet
    }
    let helper = after("--apply-update").zip(args.last()).map(|(target, pid)| (target, update::wait_for_old(pid.parse().unwrap_or(0))));
    config::set_folder(std::env::var_os("MIXER_DATA").map(Into::into));
    std::panic::set_hook(Box::new(|p| config::error(&format!("Crash: {p}"))));
    if let Some((target, closed)) = helper {
        return update::apply(target.as_ref(), closed);
    }
    if !sys::only_copy() {
        return; // the running one shows its window
    }

    let (send, commands) = mpsc::channel();
    let state = config::State::load();
    let keys = ui::hotkeys(&state);
    let shared = Shared::new(state, send);
    let engine = std::thread::spawn({
        let shared = shared.clone();
        move || engine::run(shared, commands)
    });

    static WINDOW: OnceLock<egui::Context> = OnceLock::new();
    let engine = Mutex::new(Some(engine));
    let handler = shared.clone();
    sys::start(move |event| match event {
        sys::Event::Open => {
            ui::SHOW.store(true, Relaxed);
            if let Some(ctx) = WINDOW.get() {
                ctx.request_repaint();
            }
        }
        sys::Event::Exit => {
            handler.send(Cmd::Exit);
            if let Some(e) = config::lock(&engine).take() {
                let _ = e.join(); // saves, gives the apps their volume back, closes the devices
            }
            sys::remove_tray();
            std::process::exit(0);
        }
        sys::Event::Hotkey(id) => handler.send(Cmd::Hotkey(id)),
        sys::Event::HotkeyTaken(text) => {
            if handler.visible.load(Relaxed) { handler.state().notes.push(text) } else { sys::tell(&text) }
        }
    });

    let hidden = args.iter().any(|a| a == "--tray"); // started by Windows at sign-in
    let viewport = egui::ViewportBuilder::default().with_title("BLAKORT's Mixer").with_inner_size([1100.0, 640.0]).with_visible(!hidden).with_icon(egui::IconData::default());
    let started = eframe::run_native("BLAKORT's Mixer", eframe::NativeOptions { viewport, ..Default::default() }, Box::new(move |cc| {
        if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
            sys::dress(h.hwnd.get());
        }
        WINDOW.set(cc.egui_ctx.clone()).ok();
        sys::set_hotkeys(keys);
        update::started();
        update::watch(shared.clone());
        Ok(Box::new(ui::App::new(&cc.egui_ctx, shared, hidden)))
    }));
    if let Err(e) = started {
        config::error(&format!("The window could not be opened: {e}"));
        sys::ask(&format!("The mixer could not open its window.\n{e}"), false);
    }
}
