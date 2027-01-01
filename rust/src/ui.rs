//! The window. Default and the user's own layouts are the same thing: a list of pieces, each drawn by `piece`.
use crate::config::{self, EFFECTS, Kind, Layout, NONE, Piece, Preset, State, Strip, TOP_BAR, info};
use crate::dsp::MusicFx;
use crate::engine::{Cmd, Shared, recordings};
use crate::layout::{self, CARD, NAME};
use crate::sys;
use crate::theme::{self, Tone, color, colors};
use crate::update;
use eframe::egui::{self, *};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RED: Color32 = Color32::from_rgb(0xBE, 0x44, 0x59);
const SEMI: &str = "semibold";
const SEND: &str = "Plays this into your mic (CABLE Output), so Discord, game chat or any app using that mic hears it.";
const BOOST: &str = "100% = normal, 200% = +10 dB (about twice as loud), 300% = +20 dB.";
const DISCORD_STEPS: &str = "In Discord: User Settings > Voice & Video > Input Device = CABLE Output, Noise Suppression = None.";

fn white(alpha: u8) -> Color32 {
    Color32::from_white_alpha(alpha)
}

/// The tray asks for the window; `App::logic` also runs while it is hidden.
pub static SHOW: AtomicBool = AtomicBool::new(false);

struct Gradients {
    window: TextureHandle,
    card: TextureHandle,
    pill: TextureHandle,
    meter: TextureHandle,
    pad: TextureHandle,
}

type Picked = Arc<Mutex<Option<(Option<usize>, PathBuf)>>>; // a sound slot, or None for the File strip

pub struct App {
    shared: Arc<Shared>,
    look: Gradients,
    tone: Tone, // the theme that `look` was made for
    picked: Picked,
    dialog: Option<Dialog>,
    editing: bool,       // own layouts: pieces can be moved
    editing_strips: bool, // Default: move, rename, remove buttons
    undo: Vec<Vec<Piece>>, // the pieces as they were before each change
    untouched: Option<Vec<Piece>>, // Default's pieces as they were made, to notice that nothing was changed
    drag: Option<Drag>,
    natural: Vec2,       // the Default layout's size at 100%
    asked: Vec2,         // the window size we set last
    scale: f32,          // Default's scale at that size
    quiet: Instant,      // since when the window has kept its size
    size: Vec2,
    hold: Instant,       // until then a new size is on its way: do not remember the old one
    board: f32,          // how far the soundboard is out, 0..1
    first: bool,
    hidden: bool,
    told_about_tray: bool,
    muted: bool,
    autostart: bool,
    row_width: f32, // of the row while editing, at full size
    busy_since: Option<Instant>,
    preset: Option<String>, // the one the user picked; two may hold the same values
}

struct Drag {
    group: Vec<usize>,
    from: Vec<Rect>,
    start: Pos2,
    resize: bool,
    before: Vec<Piece>,
}

/// What OK does.
#[derive(Clone)]
enum Then {
    Nothing,
    RenameStrip(u64),
    RemoveStrip(u64),
    NewLayout,
    SaveAsNew,
    RenameLayout,
    DeleteLayout,
    ResetDefault,
    SavePreset,
    DeletePreset(String),
    Update,
    Hotkey(usize), // 0 = mic mute, 1.. = a sound
}

struct Dialog {
    title: String,
    text: String,
    ok: &'static str, // "" = no such button
    cancel: &'static str,
    name: Option<String>, // a box to type in
    then: Then,
    fresh: bool,          // just opened: the keys that opened it may still be down
    check: Option<Check>,
    theme: Option<(String, f32, f32)>, // More > Theme: what Cancel goes back to
}

/// More > Setup check.
struct Check {
    since: Instant,
    peak: f32,
}

impl Dialog {
    fn note(text: impl Into<String>) -> Self {
        Self { title: "BLAKORT's Mixer".into(), text: text.into(), ok: "OK", cancel: "", name: None, then: Then::Nothing, fresh: true, check: None, theme: None }
    }
    fn ask(text: String, ok: &'static str, then: Then) -> Self {
        Self { ok, cancel: "Cancel", then, ..Self::note(text) }
    }
    fn name(title: &str, text: &str, current: &str, then: Then) -> Self {
        Self { title: title.into(), name: Some(current.into()), ..Self::ask(text.into(), "Save", then) }
    }
}

pub fn hotkeys(state: &State) -> Vec<(u32, u32)> {
    std::iter::once((state.ui.hotkey_modifiers, state.ui.hotkey_key)).chain(state.ui.sounds.iter().take(3).map(|s| (s.modifiers, s.key))).collect()
}

fn current(state: &mut State) -> Option<&mut Layout> {
    match state.ui.layout.clone() {
        Some(name) => state.ui.layouts.iter_mut().flatten().find(|l| l.name == name),
        None => state.ui.edited_default.as_mut(),
    }
}

impl App {
    pub fn new(ctx: &Context, shared: Arc<Shared>, hidden: bool) -> Self {
        style(ctx);
        let tone = Tone::of(&shared.state().ui);
        let look = paint(ctx, tone);
        let now = Instant::now();
        shared.visible.store(!hidden, Relaxed);
        sys::cloak(hidden);
        Self {
            shared, look, tone, picked: Picked::default(), dialog: None, editing: false, editing_strips: false, undo: vec![], untouched: None, drag: None, natural: Vec2::ZERO, asked: Vec2::ZERO, scale: 1.0, quiet: now,
            size: Vec2::ZERO, hold: now, board: 1.0, first: true, hidden, told_about_tray: false, muted: false, autostart: sys::starts_with_windows(), row_width: 0.0, busy_since: None, preset: None,
        }
    }
}

fn style(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    let windows = PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts");
    // Segoe UI has no arrows and signs; the symbol and emoji fonts fill in.
    let mut names = vec![];
    for name in ["segoeui.ttf", "seguisb.ttf", "seguisym.ttf"] {
        if let Ok(data) = std::fs::read(windows.join(name)) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(data)));
            names.push(name.to_string());
        }
    }
    if names.is_empty() {
        fonts = FontDefinitions::default(); // never without text
        names = fonts.families[&FontFamily::Proportional].clone();
    }
    fonts.families.insert(FontFamily::Name(SEMI.into()), names.iter().filter(|n| *n != "segoeui.ttf").chain(names.iter().filter(|n| *n == "segoeui.ttf")).cloned().collect());
    fonts.families.insert(FontFamily::Proportional, names.iter().filter(|n| *n != "seguisb.ttf").cloned().collect());
    fonts.families.insert(FontFamily::Monospace, names);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        for (_, font) in &mut s.text_styles {
            *font = FontId::proportional(14.0);
        }
        s.interaction.selectable_labels = false;
        s.spacing.button_padding = vec2(6.0, 2.0);
        s.spacing.menu_margin = Margin::same(4);
        s.animation_time = if sys::animations() { 0.12 } else { 0.0 };
    });
}

/// Puts a theme on everything: egui's own controls, the title bar, and the gradients it returns.
fn paint(ctx: &Context, tone: Tone) -> Gradients {
    theme::set(tone);
    let c = |rgb| tone.shade(rgb);
    sys::title_bar(c(0x0D0A1C), c(0x2C2550), c(0xD6D0EA));
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.override_text_color = Some(colors().text);
        v.disabled_alpha = 0.35;
        v.window_fill = colors().popup;
        v.panel_fill = Color32::TRANSPARENT;
        v.window_stroke = Stroke::new(1.0, colors().edge);
        v.extreme_bg_color = colors().dark;
        v.selection.bg_fill = colors().pressed;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        for (w, fill) in [(&mut v.widgets.inactive, white(20)), (&mut v.widgets.hovered, white(36)), (&mut v.widgets.active, white(46)), (&mut v.widgets.open, white(36))] {
            (w.bg_fill, w.weak_bg_fill) = (fill, fill);
            w.bg_stroke = Stroke::NONE;
            w.expansion = 0.0;
            w.corner_radius = CornerRadius::same(4);
            w.fg_stroke = Stroke::new(1.0, colors().text);
        }
    });
    let gradient = |name: &str, size: [usize; 2], stops: &[(f32, u32)], at: &dyn Fn(f32, f32) -> f32| {
        let shade = |t: f32| {
            let i = stops.iter().rposition(|s| s.0 <= t).unwrap_or(0).min(stops.len() - 2);
            let (a, b) = (stops[i], stops[i + 1]);
            let part = |shift: u32| {
                let (x, y) = ((a.1 >> shift & 0xFF) as f32, (b.1 >> shift & 0xFF) as f32);
                (x + (y - x) * ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)).round() as u32
            };
            color(part(16) << 16 | part(8) << 8 | part(0))
        };
        let pixels = (0..size[0] * size[1]).map(|i| shade(at((i % size[0]) as f32 / (size[0].max(2) - 1) as f32, (i / size[0]) as f32 / (size[1].max(2) - 1) as f32))).collect();
        ctx.load_texture(name, ColorImage::new(size, pixels), TextureOptions::LINEAR)
    };
    Gradients {
        window: gradient("window", [64, 64], &[(0.0, c(0x050409)), (0.45, c(0x0C0818)), (0.8, c(0x160C2C)), (1.0, c(0x1D103C))], &|x, y| (x + 1.0 - y) / 2.0),
        card: gradient("card", [1, 64], &[(0.0, c(0x141030)), (1.0, c(0x0A0817))], &|_, y| y),
        pill: gradient("pill", [64, 1], &[(0.0, c(0x4A3A8C)), (1.0, c(0x324494))], &|x, _| x),
        meter: gradient("meter", [1, 128], &tone.meter(), &|_, y| 1.0 - y),
        pad: gradient("pad", [64, 64], &[(0.0, c(0x1E1140)), (1.0, c(0x07060F))], &|x, y| ((x - 0.5) / 0.9).hypot(y / 1.2)),
    }
}

// ---- Small controls. Each fills the rectangle it gets ----

fn filled(rect: Rect, radius: f32, texture: &TextureHandle, tint: Color32) -> Shape {
    let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    epaint::RectShape::filled(rect, radius, tint).with_texture(texture.id(), all).into()
}

fn push(ui: &mut Ui, rect: Rect, text: &str, size: f32) -> Response {
    soft(ui, 4.0, 16.0, |ui| ui.put(rect, Button::new(RichText::new(text).size(size)).truncate().min_size(rect.size())))
}

/// A button that brightens softly under the mouse, by `light` (egui's own change is a jump).
fn soft(ui: &mut Ui, radius: f32, light: f32, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    let w = &mut ui.visuals_mut().widgets;
    let before = (w.hovered.weak_bg_fill, w.active.weak_bg_fill);
    let still = if light > 20.0 { Color32::TRANSPARENT } else { w.inactive.weak_bg_fill }; // in a menu, only the entry under the mouse has a background
    (w.hovered.weak_bg_fill, w.active.weak_bg_fill) = (still, still);
    let r = add(ui);
    let w = &mut ui.visuals_mut().widgets;
    (w.hovered.weak_bg_fill, w.active.weak_bg_fill) = before;
    let down = r.is_pointer_button_down_on();
    let part = |name: &str, on: bool| ui.ctx().animate_bool(r.id.with(name), on && ui.is_enabled());
    let glow = part("over", r.hovered() || down) * light + part("down", down) * 10.0;
    ui.painter().rect_filled(r.rect, radius, white(glow as u8));
    r
}

/// How far something has slid out, 0..1.
fn slide(ui: &Ui, id: Id, out: bool) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(id, out, ui.style().animation_time * 1.6, emath::easing::cubic_out)
}

/// Text in the middle, cut off with "…" and shown whole in the tooltip.
fn label(ui: &mut Ui, rect: Rect, text: &str, size: f32, family: FontFamily, color: Color32) {
    let mut job = text::LayoutJob::single_section(text.into(), TextFormat::simple(FontId::new(size, family), color));
    job.wrap = text::TextWrapping::truncate_at_width(rect.width());
    job.halign = Align::Center;
    let galley = ui.painter().layout_job(job);
    ui.painter().with_clip_rect(rect.expand(2.0)).galley(pos2(rect.center().x, rect.center().y - galley.size().y / 2.0), galley, color);
}

/// Value 0..max. Drag or click, arrow keys, double-click = reset. True when changed.
fn slider(ui: &mut Ui, rect: Rect, value: &mut f32, max: f32, reset: f32, vertical: bool, k: f32, name: &str) -> (bool, Response) {
    let before = *value;
    let mut r = ui.interact(rect, ui.scope_id().with(name).with("slider"), Sense::click_and_drag());
    let thumb = 9.0 * k;
    let (low, high) = if vertical { (rect.bottom() - thumb, rect.top() + thumb) } else { (rect.left() + thumb, rect.right() - thumb) };
    if r.double_clicked() {
        *value = reset;
    } else if let Some(p) = r.interact_pointer_pos().filter(|_| r.is_pointer_button_down_on() || r.dragged()) {
        *value = (((if vertical { p.y } else { p.x }) - low) / (high - low)).clamp(0.0, 1.0) * max;
        r.request_focus();
    }
    if r.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(r.id, EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
        let keys = |a, b| ui.input(|i| i.num_presses(a) + i.num_presses(b)) as f32;
        *value += (keys(Key::ArrowUp, Key::ArrowRight) - keys(Key::ArrowDown, Key::ArrowLeft)) * max / 50.0;
        *value += (keys(Key::PageUp, Key::PageUp) - keys(Key::PageDown, Key::PageDown)) / 2.0 * max / 10.0;
    }
    let asked = |a| ui.input(|i| i.num_accesskit_action_requests(r.id, a)) as f32; // screen readers
    *value += (asked(accesskit::Action::Increment) - asked(accesskit::Action::Decrement)) * max / 50.0;
    *value = value.clamp(0.0, max);
    let shown = *value;
    r.widget_info(|| WidgetInfo::slider(ui.is_enabled(), shown as f64, name));
    ui.ctx().accesskit_node_builder(r.id, |n| {
        n.set_min_numeric_value(0.0);
        n.set_max_numeric_value(max as f64);
        n.add_action(accesskit::Action::Increment);
        n.add_action(accesskit::Action::Decrement);
    });

    let at = low + (high - low) * shown / max;
    let c = rect.center();
    let (dot, rail, lit) = if vertical {
        let rail = Rect::from_x_y_ranges(c.x - 2.0 * k..=c.x + 2.0 * k, high..=low);
        (pos2(c.x, at), rail, rail.with_min_y(at))
    } else {
        let rail = Rect::from_x_y_ranges(low..=high, c.y - 2.0 * k..=c.y + 2.0 * k);
        (pos2(at, c.y), rail, rail.with_max_x(at))
    };
    let p = ui.painter();
    p.rect_filled(rail, 2.0 * k, white(40));
    p.rect_filled(lit, 2.0 * k, colors().accent);
    p.circle_filled(dot, thumb, colors().ring);
    p.circle_filled(dot, if r.hovered() || r.dragged() { thumb * 0.68 } else { thumb * 0.56 }, if r.hovered() { colors().hover } else { colors().accent });
    if r.has_focus() && ui.input(|i| i.pointer.time_since_last_movement() > 2.0) {
        p.circle_stroke(dot, thumb + 1.0, Stroke::new(1.0, colors().text));
    }
    if *value != before {
        r.mark_changed();
    }
    (*value != before, r)
}

/// A slider with its name and value above it.
fn knob(ui: &mut Ui, rect: Rect, size: f32, k: f32, text: &str, value: &mut f32, max: f32, reset: f32, tip: &str) -> bool {
    let shown = if max == 10.0 { format!("{text} {}", (*value * 10.0).round() / 10.0) } else { format!("{text} {:.0}%", *value * 100.0) };
    let line = (size * 1.35).min(rect.height() / 2.0);
    let (words, rail) = rect.split_top_bottom_at_y(rect.top() + line);
    let (typed, n) = number(ui, words, size, &shown, value, max, text);
    let (moved, r) = slider(ui, rail, value, max, reset, false, k, text);
    tip_above(&[n, r], words, &format!("{tip}."));
    moved || typed
}

/// The tooltip of a slider and its number: above the cursor, never on the number, and gone while the mouse button is down.
fn tip_above(parts: &[Response], number: Rect, tip: &str) {
    for r in parts {
        let Some(p) = r.hover_pos().filter(|_| !r.ctx.input(|i| i.pointer.any_down())) else { continue };
        let mut around = Rect::from_center_size(p, vec2(24.0, 12.0)); // the cursor
        let mut places = [RectAlign::TOP_START, RectAlign::TOP_END, RectAlign::RIGHT_END, RectAlign::LEFT_END]; // no room above: beside it, going up
        if number.top() < p.y {
            around = around.union(number);
            places[2..].copy_from_slice(&[RectAlign::BOTTOM_START, RectAlign::BOTTOM_END]);
        }
        let mut t = Tooltip::for_enabled(r);
        t.popup = t.popup.anchor(around).align(RectAlign::TOP).align_alternatives(&places);
        t.show(|ui| ui.label(format!("{tip} Double-click the slider to reset, click the number to type.")));
    }
}

/// The value of a slider in words; click it to type a number. True when changed.
fn number(ui: &mut Ui, rect: Rect, size: f32, shown: &str, value: &mut f32, max: f32, name: &str) -> (bool, Response) {
    let id = ui.scope_id().with(name).with("number");
    let unit = if max == 10.0 { 1.0 } else { 100.0 }; // a knob from 0 to 10, or percent
    let Some((mut text, fresh)) = ui.data(|d| d.get_temp::<(String, bool)>(id)) else {
        label(ui, rect, shown, size, FontFamily::Proportional, colors().text);
        let r = ui.interact(rect, id.with("label"), Sense::click()).on_hover_cursor(CursorIcon::Text);
        r.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, ui.is_enabled(), format!("Type a number: {name}")));
        if r.clicked() {
            let now = (*value * unit * 10.0).round() / 10.0;
            ui.data_mut(|d| d.insert_temp(id, (now.to_string(), true)));
            ui.ctx().request_repaint();
        }
        return (false, r);
    };
    let frame = Frame::new().fill(colors().dark).stroke(Stroke::new(1.0, colors().accent)).corner_radius(3.0);
    let edit = ui.put(rect, TextEdit::singleline(&mut text).id(id).font(FontId::proportional(size)).align(Align2::CENTER_CENTER).frame(frame).margin(Margin::ZERO).char_limit(6));
    if fresh {
        select_all(&edit, &text);
    }
    if fresh || edit.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, (text, false)));
        return (false, edit);
    }
    // Enter, or a click elsewhere. Esc keeps the old value.
    ui.data_mut(|d| d.remove::<(String, bool)>(id));
    let typed = typed_number(&text).filter(|_| edit.lost_focus() && !ui.input(|i| i.key_pressed(Key::Escape)));
    let before = *value;
    *value = typed.map_or(before, |n| (n / unit).clamp(0.0, max));
    (typed.is_some(), edit)
}

/// "85", "85%", "6,5", also with Arabic digits.
fn typed_number(text: &str) -> Option<f32> {
    let plain: String = text.trim().trim_end_matches('%').trim_end().chars().map(|c| match c {
        ',' | '\u{66b}' => '.',
        '\u{660}'..='\u{669}' => char::from(b'0' + (c as u32 - 0x660) as u8),
        c => c,
    }).collect();
    plain.parse::<f32>().ok().filter(|n| n.is_finite())
}

/// For a text box that was just opened: typing replaces what is in it.
fn select_all(edit: &Response, text: &str) {
    edit.request_focus();
    let mut all = TextEdit::load_state(&edit.ctx, edit.id).unwrap_or_default();
    all.cursor.set_char_range(Some(text::CCursorRange::two(text::CCursor::new(0), text::CCursor::new(text.chars().count()))));
    all.store(&edit.ctx, edit.id);
}

/// A button that opens a list. Returns the choice.
fn picker(ui: &mut Ui, rect: Rect, size: f32, now: &str, list: &[(String, String)], name: &str) -> Option<String> {
    let shown = list.iter().find(|i| i.0 == now).map_or("", |i| &i.1);
    let r = soft(ui, 4.0, 16.0, |ui| ui.put(rect, Button::new(RichText::new(shown).size(size)).truncate().right_text(RichText::new("\u{25be}").size(size)).min_size(rect.size())));
    r.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, true, format!("{name}: {shown}"))); // a ComboBox role could not be opened by a screen reader
    let mut choice = None;
    Popup::menu(&r).width(rect.width().max(150.0)).show(|ui| {
        ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            for (id, text) in list {
                if entry(ui, Button::selectable(id == now, text), ui.available_width()) {
                    choice = Some(id.clone());
                }
            }
        });
    });
    if !shown.is_empty() {
        r.on_hover_text(shown);
    }
    choice.filter(|c| c != now)
}

fn item(ui: &mut Ui, text: impl Into<WidgetText>) -> bool {
    entry(ui, Button::new(text.into()).fill(Color32::TRANSPARENT), 170.0)
}

/// Closes its menu itself: the menu only notices clicks of a mouse, not of a keyboard or screen reader.
fn entry(ui: &mut Ui, button: Button<'_>, width: f32) -> bool {
    let clicked = soft(ui, 4.0, 36.0, |ui| ui.add(button.min_size(vec2(width, 26.0)))).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        colors().window.to_normalized_gamma_f32()
    }

    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if SHOW.swap(false, Relaxed) {
            self.hidden = false;
            sys::cloak(false);
            for c in [ViewportCommand::Visible(true), ViewportCommand::Minimized(false), ViewportCommand::Focus] {
                ctx.send_viewport_cmd(c);
            }
            ctx.request_repaint();
        }
        if !self.hidden && ctx.input(|i| i.viewport().close_requested()) {
            // X hides to the tray; the mixer keeps running. "Exit" in the tray menu quits.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.hidden = true;
            if !std::mem::replace(&mut self.told_about_tray, true) {
                sys::tell("Still running in the tray. Right-click the icon and choose Exit to quit.");
            }
        }
        self.shared.visible.store(!self.hidden, Relaxed);
        self.drop_key_box(self.hidden || !ctx.input(|i| i.focused));
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    fn draw(&mut self, ui: &mut Ui) {
        let shared = self.shared.clone();
        let mut state = shared.state();
        let state = &mut *state;
        self.pick_up(state);
        let tone = Tone::of(&state.ui);
        if tone != self.tone {
            (self.tone, self.look) = (tone, paint(ui.ctx(), tone));
        }

        let shut = if let Some(l) = current(state) { layout::is_folded(l) && !self.editing } else { state.ui.soundboard_folded };
        self.board = slide(ui, Id::unique("board"), !shut);

        let all = ui.max_rect();
        ui.painter().add(filled(all, 0.0, &self.look.window, Color32::WHITE));
        let looks_only = cfg!(debug_assertions) && std::env::var_os("MIXER_UI_TEST").is_some(); // to test the window without VB-CABLE
        let busy = state.busy.clone().filter(|_| !looks_only);
        // A short reconnect goes unseen: a cover that flashes looks like a stutter.
        self.busy_since = busy.as_ref().and(self.busy_since.or(Some(Instant::now())));
        let busy = busy.filter(|_| self.busy_since.is_some_and(|t| t.elapsed().as_millis() > 500));
        if busy.is_some() {
            ui.disable();
        }
        if current(state).is_none() {
            state.ui.layout = None;
            self.default_view(ui, all, state);
        } else {
            self.own_view(ui, all, state);
        }
        self.track_window(ui, all, state);
        if let Some(text) = busy {
            let p = ui.ctx().layer_painter(LayerId::new(Order::Middle, Id::unique("busy")));
            p.rect_filled(all, 0.0, Color32::from_black_alpha(150));
            p.text(all.center(), Align2::CENTER_CENTER, text, FontId::new(18.0, FontFamily::Name(SEMI.into())), colors().text);
        }
        self.show_dialog(ui.ctx(), state);
        if self.hidden {
            ui.ctx().send_viewport_cmd(ViewportCommand::Visible(false)); // a start in the tray, see sys::cloak
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(40)); // the meters
        }
    }

    /// What happened outside the window since the last picture.
    fn pick_up(&mut self, state: &mut State) {
        if let Some((slot, file)) = config::lock(&self.picked).take() {
            match slot {
                None => self.shared.send(Cmd::Open(file)),
                Some(i) => {
                    self.shared.send(Cmd::StopSound(i));
                    state.ui.sounds[i].file = Some(file);
                    self.shared.send(Cmd::Save);
                }
            }
        }
        if self.dialog.is_none() && !state.notes.is_empty() {
            self.dialog = Some(Dialog::note(state.notes.remove(0)));
        }
        let muted = state.mic().s.mute;
        if std::mem::replace(&mut self.muted, muted) != muted {
            sys::taskbar_badge(muted);
        }
    }

    // ---- The two views ----

    fn default_view(&mut self, ui: &mut Ui, all: Rect, state: &mut State) {
        let pieces = layout::default(state, self.editing_strips);
        let natural = layout::extent(&pieces, 8.0);
        let (from, scale) = self.zoom(ui.ctx(), all, natural, state.ui.scale as f32);
        for p in &pieces {
            let r = Rect::from_min_size(from + p.rect().min.to_vec2() * scale, p.rect().size() * scale);
            self.piece(ui, state, p, r, 15.0 * scale, scale);
        }
    }

    /// Where a view of this size (at 100%) starts in the window, and how big it is drawn.
    fn zoom(&mut self, ctx: &Context, all: Rect, natural: Vec2, wanted: f32) -> (Pos2, f32) {
        if natural != self.natural {
            self.natural = natural;
            self.fit(ctx, wanted); // strips came or went, or another layout
        }
        if Instant::now() < self.hold || self.as_asked(all) {
            return (all.min, self.scale); // the window is about to get this size: squeezing into the old one first would flicker
        }
        let fits = (all.size() / natural).min_elem().max(0.1);
        (all.center() - natural * fits / 2.0, fits)
    }

    fn own_view(&mut self, ui: &mut Ui, all: Rect, state: &mut State) {
        let editing = self.editing; // shows everything, so every piece can be moved
        let Some((pieces, wanted)) = current(state).map(|l| (if layout::is_folded(l) && !editing { layout::fold(&l.pieces) } else { l.pieces.clone() }, layout::scale(l))) else { return };
        let row = if layout::needs_row(&pieces, editing) { layout::ROW } else { 0.0 };
        if !editing {
            let natural = layout::natural(&pieces, row);
            let (from, k) = self.zoom(ui.ctx(), all, natural, wanted);
            if row > 0.0 {
                self.edit_row(ui, Rect::from_min_size(from, vec2(natural.x, row) * k), k, state);
            }
            return self.pieces(ui, state, &pieces, from + vec2(0.0, row * k), k);
        }

        // The window gets its size once. From then on it stays as you make it, so there is room to move pieces to.
        if self.natural == Vec2::ZERO {
            let row = row / wanted; // the row is not zoomed
            self.natural = layout::natural(&pieces, row).max(vec2(300.0 / wanted, 0.0));
            self.fit(ui.ctx(), wanted);
        }
        let k = self.scale;
        let bar = all.with_max_y(all.top() + row);
        self.edit_row(ui, bar, 1.0, state);
        let mut below = ui.new_child(UiBuilder::new().max_rect(all.with_min_y(bar.bottom())));
        ScrollArea::both().auto_shrink(false).scroll_source(scroll_area::ScrollSource { drag: scroll_area::DragScroll::Never, ..Default::default() }).show(&mut below, |ui| {
            let (area, _) = ui.allocate_exact_size(layout::extent(&pieces, 4.0) * k, Sense::hover());
            self.pieces(ui, state, &pieces, area.min, k);
            for i in layout::order(&pieces) {
                self.handles(ui, state, &pieces, i, area.min.to_vec2(), k);
            }
        });
    }

    fn pieces(&mut self, ui: &mut Ui, state: &mut State, pieces: &[Piece], from: Pos2, k: f32) {
        for i in layout::order(pieces) {
            let p = &pieces[i];
            let owner = state.strips.iter().find(|s| s.title == p.strip).map(|s| s.kind);
            let Some(normal) = layout::kinds(owner, &p.strip).into_iter().find(|k| k.0 == p.kind) else { continue };
            let r = Rect::from_min_size(from + p.rect().min.to_vec2() * k, p.rect().size() * k);
            self.piece(ui, state, p, r, layout::font(p, (normal.2, normal.3)) * k, k);
        }
    }

    fn edit_row(&mut self, ui: &mut Ui, bar: Rect, k: f32, state: &mut State) {
        let mut top = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(8.0, 6.0) * k)).layout(egui::Layout::left_to_right(Align::Center)));
        // A small window (TinyMixer) gets smaller buttons, so none is cut off.
        let fit = (top.available_width() / self.row_width.max(1.0)).clamp(0.6 * k, k);
        top.style_mut().text_styles.values_mut().for_each(|f| f.size *= fit);
        top.spacing_mut().item_spacing.x *= fit;
        top.spacing_mut().button_padding.x *= fit;
        self.layout_menu(&mut top, None, state);
        if top.button(if self.editing { "Done" } else { "Edit layout" }).clicked() {
            self.set_editing(!self.editing, state);
        }
        if self.editing {
            self.add_menu(&mut top, state, bar.width() / self.scale);
            let undo = top.add_enabled(!self.undo.is_empty(), Button::new("Undo")).on_hover_text("Ctrl+Z");
            let keys = self.dialog.is_none() && top.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Z));
            if (undo.clicked() || keys) && self.drag.is_none() {
                if let (Some(before), Some(l)) = (self.undo.pop(), current(state)) {
                    l.pieces = before;
                }
            }
            if top.button("Save as new").clicked() {
                self.dialog = Some(Dialog::name("Save as new layout", "Name for this layout.", "", Then::SaveAsNew));
            }
            if state.ui.layout.is_none() && top.button("Reset default").clicked() {
                self.dialog = Some(Dialog::ask("Put Default back to its original look? Your changes to it are lost. Strips and their settings stay.\n\nTo keep your changes, choose Cancel and then \"Save as new\".".into(), "Reset", Then::ResetDefault));
            }
        }
        let wide = top.min_rect().width() / fit;
        if (wide - self.row_width).abs() > 1.0 {
            self.row_width = wide;
            top.ctx().request_repaint();
        }
    }

    /// Covers a piece while editing: drag = move, lower right corner = resize, x = hide.
    fn handles(&mut self, ui: &mut Ui, state: &mut State, pieces: &[Piece], i: usize, origin: Vec2, k: f32) {
        let p = &pieces[i];
        let whole = p.kind == CARD;
        let r = (p.rect() * k).translate(origin);
        let corner = Rect::from_min_max(r.max - vec2(12.0, 12.0), r.max);
        let x = if whole { Rect::from_min_size(r.right_top() - vec2(14.0, 0.0), vec2(14.0, 14.0)) } else { Rect::from_min_size(r.min, vec2(14.0, 14.0)) }; // apart, where a name covers its strip
        let id = ui.scope_id().with(("cover", i));
        let cover = ui.interact(r, id, Sense::click_and_drag()).on_hover_cursor(CursorIcon::Move);
        let grip = ui.interact(corner, id.with("corner"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeNwSe);
        let hide = ui.interact(x, id.with("hide"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        hide.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, true, format!("Hide {} {}", p.strip, p.kind)));
        let paint = ui.painter();
        let line = Stroke::new(1.0, colors().accent);
        if whole {
            paint.rect_stroke(r, 8.0, line, StrokeKind::Inside);
        } else {
            let c = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            paint.extend(Shape::dashed_line(&c, line, 3.0, 2.0));
        }
        paint.add(Shape::convex_polygon(vec![corner.right_top(), corner.right_bottom(), corner.left_bottom()], colors().accent, Stroke::NONE));
        paint.circle_filled(x.center(), 7.0, RED);
        paint.text(x.center(), Align2::CENTER_CENTER, "\u{2715}", FontId::proportional(9.0), Color32::WHITE);

        let Some(l) = current(state) else { return };
        if hide.on_hover_text(if whole { "Hide this strip" } else { "Hide" }).clicked() {
            self.undo.push(pieces.to_vec());
            l.pieces.retain(|o| !(*o == *p || (whole && o.strip == p.strip)));
            return;
        }
        for (r, resize) in [(cover, false), (grip, true)] {
            if r.drag_started() {
                let all = !ui.input(|i| i.modifiers.shift) && (whole || (p.kind == NAME && !resize));
                let group: Vec<_> = std::iter::once(i).chain((0..pieces.len()).filter(|o| all && *o != i && pieces[*o].strip == p.strip)).collect();
                let from = group.iter().map(|g| pieces[*g].rect()).collect();
                let start = ui.input(|i| i.pointer.press_origin()).unwrap_or_default() - origin;
                self.drag = Some(Drag { group, from, start, resize, before: pieces.to_vec() });
            }
            if let (true, Some(d), Some(at)) = (r.dragged(), &self.drag, r.interact_pointer_pos()) {
                let by = (at - origin - d.start) / k;
                let to = if d.resize { layout::resized(&d.from, by) } else { layout::moved(&d.from, by) };
                for (g, to) in d.group.iter().zip(to) {
                    l.pieces[*g].set(to);
                }
            }
            if r.drag_stopped() {
                if let Some(d) = self.drag.take().filter(|d| d.before != l.pieces) {
                    self.undo.push(d.before); // one drag = one step, a click = none
                }
            }
        }
    }

    fn add_menu(&mut self, ui: &mut Ui, state: &mut State, width: f32) {
        let r = ui.button("+ Add");
        let Some(l) = current(state) else { return };
        let have = l.pieces.clone();
        let owners: Vec<_> = state.strips.iter().map(|s| (s.title.clone(), Some(s.kind))).chain([(EFFECTS.into(), None), (TOP_BAR.into(), None)]).collect();
        let mut add = None;
        Popup::menu(&r).show(|ui| {
            let mut any = false;
            for (title, kind) in owners {
                let missing: Vec<_> = layout::kinds(kind, &title).into_iter().filter(|k| !have.iter().any(|p| p.strip == title && p.kind == k.0)).collect();
                if missing.is_empty() {
                    continue;
                }
                any = true;
                ui.menu_button(&title, |ui| {
                    if kind.is_some() && !have.iter().any(|p| p.strip == title) && item(ui, "Whole strip") {
                        add = Some(layout::cell(&title, 0.0, 0.0));
                    }
                    for (kind, text, w, h) in missing {
                        if item(ui, text) {
                            add = Some(vec![Piece::new(&title, kind, Rect::from_min_size(Pos2::ZERO, vec2(w, h)))]);
                        }
                    }
                });
            }
            if !any {
                ui.label("Everything is shown");
            }
        });
        if let Some(new) = add {
            self.add(state, new, width);
        }
    }

    /// Puts new pieces in the first empty place. The first one is the biggest (a strip's background).
    fn add(&mut self, state: &mut State, mut new: Vec<Piece>, width: f32) {
        let Some(l) = current(state) else { return };
        self.undo.push(l.pieces.clone());
        let spot = layout::free_spot(&l.pieces, new[0].rect().size(), width);
        for p in &mut new {
            p.x += spot.x as f64;
            p.y += spot.y as f64;
        }
        l.pieces.append(&mut new);
    }

    // ---- One piece: which control of which strip. k: size of dots and lines ----

    fn piece(&mut self, ui: &mut Ui, state: &mut State, p: &Piece, r: Rect, size: f32, k: f32) {
        if !ui.is_rect_visible(r) {
            return;
        }
        let own = state.ui.layout.is_some() || state.ui.edited_default.is_some();
        // The sounds slide out from under their title. Only they move: a window that changes size in steps stutters.
        let out = if p.kind.starts_with("sound") && p.kind != "soundtitle" { self.board } else { 1.0 };
        let r = r.translate(vec2(0.0, (out - 1.0) * 16.0 * k));
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(r).id_salt((&p.strip, &p.kind)));
        ui.multiply_opacity(out);
        let semi = FontFamily::Name(SEMI.into());
        let title = p.strip.as_str();
        let index = state.strips.iter().position(|s| s.title == title);

        // Parts that look the same for every owner.
        match p.kind.as_str() {
            CARD => {
                ui.painter().add(filled(r, 8.0, &self.look.card, white(230)));
                ui.painter().rect_stroke(r, 8.0, Stroke::new(1.0, colors().edge), StrokeKind::Inside);
                if !own {
                    let back = ui.interact(r, ui.scope_id(), Sense::click());
                    self.strip_menu(&back, state, title, own);
                }
                return;
            }
            NAME => {
                label(ui, r, title, size, semi, colors().text);
                let name = ui.interact(r, ui.scope_id(), Sense::click());
                name.widget_info(|| WidgetInfo::labeled(accesskit::Role::Label, true, title));
                self.strip_menu(&name, state, title, own);
                if let Some(i) = index.filter(|i| state.strips[*i].kind == Kind::App) {
                    if name.double_clicked() {
                        self.rename(&state.strips[i]);
                    }
                    name.on_hover_text(format!("{title}\nRight-click to rename or remove the strip"));
                }
                return;
            }
            _ => {}
        }
        match index {
            None if title == TOP_BAR => return self.top_bar(ui, state, p, r, size),
            None if title != EFFECTS => return,
            _ => {}
        }

        let streaming = !state.stream.is_empty();
        let (apps, mics, mic) = (state.apps.clone(), state.mics.clone(), state.mic.clone());
        let id = state.strips[index.unwrap_or(0)].id; // the effects belong to the mic
        let s = &mut state.strips[index.unwrap_or(0)];
        let on = |ui: &mut Ui, look: &Gradients, value: bool, text: &str, enabled: bool, pill: bool, tip: &str| toggle(ui, look, r, size, value, text, enabled, pill, title, tip);
        match p.kind.as_str() {
            "fader" => {
                let max = s.max_volume();
                let foot = size * 1.35;
                let rows = r.with_max_y(r.bottom() - foot);
                let k = if own { (r.width() / 56.0).min(1.0) } else { k };
                let slide = Rect::from_center_size(rows.center() - vec2(7.0 * k, 0.0), vec2(24.0 * k, rows.height()));
                let (moved, slide) = slider(ui, slide, &mut s.s.volume, max, 1.0, true, k, &format!("{title} volume"));
                let meter = Rect::from_center_size(rows.center() + vec2(15.0 * k, 0.0), vec2(8.0 * k, rows.height() - 4.0));
                ui.painter().add(filled(meter, 3.0 * k, &self.look.meter, Color32::WHITE));
                ui.painter().rect_filled(meter.with_max_y(meter.bottom() - meter.height() * s.level), 3.0 * k, colors().dark);
                let tip = if s.kind == Kind::App { "The app's Windows volume, 0-100%." } else { BOOST };
                let shown = format!("{:.0}%", s.s.volume * 100.0);
                let foot = r.with_min_y(r.bottom() - foot);
                let (typed, n) = number(ui, foot, size, &shown, &mut s.s.volume, max, &format!("{title} volume"));
                tip_above(&[n, slide], foot, tip);
                s.chosen |= moved || typed;
            }
            "mute" if on(ui, &self.look, s.s.mute, "Mute", true, false, &format!("Mute {title}")) => {
                s.s.mute = !s.s.mute;
                s.chosen = true;
            }
            "listen" if on(ui, &self.look, s.listen, "\u{1F3A7} Listen", true, false, "Hear yourself. While on, Discord and the stream do not hear you.") => s.listen = !s.listen,
            "fx" => {
                let tip = "Echo and tone for this app. You hear them, and so does everyone it is sent to with Send to Mic; \"Send to Stream\" stays clean. While on, you hear the app slightly late.";
                let b = toggle_button(ui, &self.look, r, size, s.has_fx(), "FX", s.can_duck(), true, title, tip);
                if b.clicked() {
                    s.s.music.on = true; // the window has "Turn off"
                }
                Popup::menu(&b).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| fx_rows(ui, &self.look, title, &mut s.s.music));
            }
            "send" if on(ui, &self.look, s.s.send, "Send to Mic", s.can_send(), true, SEND) => s.s.send = !s.s.send,
            "stream" if on(ui, &self.look, s.s.stream, "Send to Stream", streaming && s.has_source(), true, "Plays this to the output at \"Stream sound to\".") => s.s.stream = !s.s.stream,
            "duck" => {
                // On: the button makes room for a second one, so the strip stays as high as it is. It moves like the soundboard.
                let out = slide(ui, ui.scope_id().with("split"), s.s.duck && s.can_duck());
                let (duck, me) = r.split_left_right_at_fraction(1.0 - 0.33 * out);
                if toggle(ui, &self.look, duck, size, s.s.duck, "Auto-duck", s.can_duck(), true, title, "Turns this app down while friends talk in Discord, then back up.") {
                    s.s.duck = !s.s.duck;
                }
                if out > 0.0 {
                    let gap = 4.0 * r.height() / 32.0;
                    let me = Rect::from_min_size(me.min + vec2(gap, 0.0), vec2(0.33 * r.width() - gap, r.height())); // comes in from the right edge
                    let tip = "Also turns this app down while you talk. Not while you are muted.";
                    let clicked = ui.push_id("me", |ui| {
                        ui.shrink_clip_rect(r);
                        ui.multiply_opacity(out);
                        toggle(ui, &self.look, me, size, s.s.duck_me, "Me", true, true, &format!("Auto-duck, {title}"), tip)
                    });
                    if clicked.inner && s.s.duck {
                        s.s.duck_me = !s.s.duck_me;
                    }
                }
            }
            "noise" if on(ui, &self.look, s.s.noise_removal, "Noise removal", true, true, "Noise removal on your mic") => s.s.noise_removal = !s.s.noise_removal,
            "streamlevel" => {
                if !own && !s.s.stream {
                    ui.disable();
                }
                knob(ui, r, size, k, "Stream level", &mut s.s.stream_volume, 2.0, 1.0, "Level on stream only (0-200%). Does not change what you hear or Discord");
            }
            "ducklevel" => {
                if !own && !s.s.duck {
                    ui.disable();
                }
                knob(ui, r, size, k, "Duck to", &mut s.s.duck_level, 1.0, 0.3, "How loud this app stays during Auto-duck. Lower = quieter");
            }
            "gate" => _ = knob(ui, r, size, k, "Gate", &mut s.s.fx.gate, 10.0, 0.0, "Cuts quiet room noise between words. 0 = off"),
            "comp" => _ = knob(ui, r, size, k, "Comp", &mut s.s.fx.comp, 10.0, 0.0, "Compressor: evens out loud and quiet speech. 0 = off"),
            "clarity" => _ = knob(ui, r, size, k, "Clarity", &mut s.s.fx.audibility, 10.0, 0.0, "Boosts the range where speech is understood (3 kHz). 0 = off"),
            "delay" => _ = knob(ui, r, size, k, "Delay", &mut s.s.fx.delay, 10.0, 0.0, "Repeating echo (350 ms). 0 = off"),
            "strength" => {
                if !s.s.noise_removal {
                    ui.disable();
                }
                knob(ui, r, size, k, "Strength", s.s.denoiser.get_or_insert(5.0), 10.0, 5.0, "2 = plain noise removal. Higher also turns leftover noise down between words (up to 30 dB at 10)");
            }
            "pad" => pad(ui, &self.look, r, &mut s.s.fx.tone_x, &mut s.s.fx.echo, &MIC_PAD),
            "app" => {
                let list: Vec<_> = apps.into_iter().map(|a| (a.clone(), a)).collect();
                if let Some(app) = picker(ui, r, size, s.s.app.as_deref().unwrap_or(NONE), &list, title) {
                    s.choose_app(&app);
                }
            }
            "mic" => {
                if let Some(device) = picker(ui, r, size, &mic, &mics, "Microphone") {
                    s.s.device = Some(device);
                }
            }
            "editrow" => {
                for (i, (text, tip)) in [("\u{25c0}", "Move left"), ("\u{270e}", "Rename"), ("\u{2715}", "Remove strip"), ("\u{25b6}", "Move right")].into_iter().enumerate() {
                    let w = r.width() / 4.0;
                    let r = push(ui, Rect::from_min_size(r.min + vec2(w * i as f32, 0.0), vec2(w, r.height())).shrink(1.0), text, size);
                    r.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, true, format!("{tip}: {title}")));
                    if r.on_hover_text(tip).clicked() {
                        match i {
                            0 | 3 => return move_strip(state, id, if i == 0 { -1 } else { 1 }),
                            1 => self.rename(&state.strips[index.unwrap_or(0)]),
                            _ => self.remove(title, id),
                        }
                    }
                }
            }
            "preset" => self.preset_menu(ui, state, r, size),
            kind => self.sounds_and_files(ui, state, kind, r, size, k, title),
        }
    }

    fn sounds_and_files(&mut self, ui: &mut Ui, state: &mut State, kind: &str, r: Rect, size: f32, k: f32, title: &str) {
        let semi = FontFamily::Name(SEMI.into());
        match kind {
            "soundtitle" => {
                let shut = if let Some(l) = current(state) { l.folded || !layout::has_sounds(&l.pieces) } else { state.ui.soundboard_folded };
                let text = if shut { "Soundboard \u{25b8}" } else { "Soundboard \u{25be}" };
                let b = ui.put(r, Button::new(RichText::new(text).size(size).family(semi)).frame_when_inactive(false).min_size(r.size()));
                if b.on_hover_text("Sounds you play into your mic with a hotkey, also from inside a game. Click to fold them away; the hotkeys keep working.").clicked() {
                    self.fold_sounds(state);
                }
            }
            "soundvolume" => _ = knob(ui, r, size, k, "Sounds", &mut state.ui.sound_volume, 2.0, 1.0, "Soundboard volume"),
            "sound1" | "sound2" | "sound3" => {
                let i = kind.as_bytes()[5] as usize - b'1' as usize;
                let playing = state.sound == Some(i);
                let sound = &mut state.ui.sounds[i];
                let file = sound.file.as_ref().map(|f| f.file_stem().unwrap_or_default().to_string_lossy().into_owned());
                let text = file.as_ref().map_or("+ Add sound".into(), |f| format!("{} {f}", if playing { "\u{25a0}" } else { "\u{25b6}" }));
                let keys = if sound.key == 0 { "no hotkey".into() } else { sys::describe(sound.modifiers, sound.key) };
                let menu = if r.width() > 90.0 { 18.0 * k } else { 0.0 };
                let main = r.with_max_x(r.right() - menu - if menu > 0.0 { 2.0 } else { 0.0 });
                let two = main.height() > size * 2.4;
                let b = push(ui, main, "", size);
                b.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, true, format!("{text}, {keys}")));
                let line = |n: f32| Rect::from_min_size(main.min + vec2(4.0, main.height() * n / 2.0), vec2(main.width() - 8.0, main.height() / 2.0));
                label(ui, if two { line(0.0) } else { main.shrink2(vec2(4.0, 0.0)) }, &text, size * 0.93, FontFamily::Proportional, colors().text);
                if two {
                    label(ui, line(1.0), &keys, size * 0.76, FontFamily::Proportional, colors().soft);
                }
                let mut act = None;
                let mut list = |ui: &mut Ui| {
                    for (n, text) in ["Choose file\u{2026}", "Hotkey\u{2026}", "Clear"].into_iter().enumerate() {
                        if item(ui, text) {
                            act = Some(n);
                        }
                    }
                };
                b.context_menu(&mut list);
                if menu > 0.0 {
                    let more = push(ui, r.with_min_x(r.right() - menu), "\u{22ee}", size);
                    more.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, true, format!("Sound {} options", i + 1)));
                    Popup::menu(&more).show(&mut list);
                }
                let clicked = b.on_hover_text(if file.is_some() { format!("{text}\nHotkey: {keys}\nClick or press the hotkey to play, again to stop.") } else { "Pick a sound to play into your mic with a hotkey".into() }).clicked();
                match act {
                    Some(0) => self.choose_file(ui.ctx(), Some(i)),
                    Some(1) => self.ask_keys(i + 1, &keys),
                    Some(_) => {
                        *sound = Default::default();
                        self.shared.send(Cmd::StopSound(i));
                        sys::set_hotkeys(hotkeys(state));
                    }
                    None if clicked && file.is_none() => self.choose_file(ui.ctx(), Some(i)),
                    None if clicked => self.shared.send(Cmd::Sound(i)),
                    None => {}
                }
            }
            "file" => {
                let g = ui.painter().layout(state.file_label.clone(), FontId::proportional(size * 0.87), colors().text, r.width());
                ui.painter().with_clip_rect(r).galley(pos2(r.center().x - g.size().x / 2.0, r.top()), g, colors().text);
                let list: Vec<_> = state.files.iter().map(|f| config::file_name(f)).collect();
                ui.interact(r, ui.scope_id(), Sense::hover()).on_hover_text(if list.is_empty() { state.file_label.clone() } else { list.join("\n") });
            }
            "record" => {
                let text = if state.recording { "\u{25a0} Stop" } else { "\u{25cf} Record" };
                if toggle(ui, &self.look, r, size, state.recording, text, true, false, "", "Records everything you hear, plus your mic") {
                    self.shared.send(Cmd::Record(!state.recording));
                }
            }
            "play" => {
                let text = if state.playing { "\u{25a0} Stop" } else { "\u{25b6} Play" };
                if toggle(ui, &self.look, r, size, state.playing, text, !state.files.is_empty(), false, title, "Play or stop the file") {
                    self.shared.send(Cmd::Play(!state.playing));
                }
            }
            "choose" if push(ui, r, "Choose file\u{2026}", size).clicked() => self.choose_file(ui.ctx(), None),
            "recordings" if push(ui, r, "See recordings", size).clicked() => {
                let folder = state.last_recording.clone().unwrap_or_else(recordings);
                let _ = std::fs::create_dir_all(&folder);
                sys::explore(&folder);
            }
            _ => {}
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, state: &mut State, p: &Piece, r: Rect, size: f32) {
        // A name with its picker beside it.
        let named = |ui: &mut Ui, text: &str| {
            let g = ui.painter().layout_no_wrap(text.into(), FontId::new(size, FontFamily::Name(SEMI.into())), colors().text);
            let w = g.size().x;
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, colors().text);
            r.with_min_x((r.left() + w + 8.0).min(r.right() - 24.0))
        };
        match p.kind.as_str() {
            "start" => {
                if toggle(ui, &self.look, r, size, self.autostart, "Start with Windows", true, true, "", "Starts hidden in the tray when you sign in to Windows") {
                    if let Err(e) = sys::start_with_windows(!self.autostart) {
                        self.dialog = Some(Dialog::note(format!("Could not change Windows startup.\n{e}")));
                    }
                    self.autostart = sys::starts_with_windows();
                }
            }
            "output" => {
                let to = named(ui, "Mixer sound to");
                if let Some(id) = picker(ui, to, size, &state.output, &state.outputs, "Mixer sound to") {
                    self.shared.send(Cmd::Output(id));
                }
            }
            "streamout" => {
                let to = named(ui, "Stream sound to");
                if let Some(id) = picker(ui, to, size, &state.stream, &state.stream_choices, "Stream sound to") {
                    self.shared.send(Cmd::Stream(id));
                }
            }
            "addstrip" if push(ui, r, "+ Add strip", size).on_hover_text("Adds a strip for another app. Right-click a strip's name to rename or remove it.").clicked() => {
                let title = state.add_app_strip();
                if current(state).is_some() {
                    self.add(state, layout::new_strip(&title), self.size.x);
                }
            }
            "editstrips" => {
                if toggle(ui, &self.look, r, size, self.editing_strips, "Edit strips", true, false, "", "Move, rename or remove the app strips. Click again when done.") {
                    self.editing_strips = !self.editing_strips;
                }
            }
            "more" => {
                let b = push(ui, r, "More \u{25be}", size);
                Popup::menu(&b).show(|ui| {
                    let keys = sys::describe(state.ui.hotkey_modifiers, state.ui.hotkey_key);
                    if item(ui, format!("Mute hotkey: {keys}\u{2026}")) {
                        self.ask_keys(0, &keys);
                    }
                    if item(ui, "Theme\u{2026}") {
                        let before = (state.ui.theme.clone(), state.ui.theme_hue, state.ui.theme_strength);
                        self.dialog = Some(Dialog { title: "Theme".into(), cancel: "Cancel", theme: Some(before), ..Dialog::note("") });
                    }
                    if item(ui, "Setup check\u{2026}") {
                        self.shared.send(Cmd::CheckDiscord);
                        self.dialog = Some(Dialog { title: "Setup check".into(), ok: "Check again", cancel: "Close", check: Some(Check { since: Instant::now(), peak: 0.0 }), ..Dialog::note("") });
                    }
                    if item(ui, "Report a problem\u{2026}") {
                        let body = format!("**What happened?**\n\n\n**What did you expect?**\n\n\n---\nBLAKORT's Mixer {} (Rust version)\nPlease drag `log.txt` here (its folder just opened). It lists your audio devices, strip and app names, and errors, which can include file names. Have a look before you post it.", env!("CARGO_PKG_VERSION"));
                        let safe: String = body.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
                        sys::browse(&format!("https://github.com/BLAKORT/BLAKORTs-Mixer/issues/new?body={safe}"));
                        sys::explore_file(&config::file("log.txt"));
                    }
                    if item(ui, "Open log folder") {
                        sys::explore_file(&config::file("log.txt"));
                    }
                });
            }
            "layouts" => self.layout_menu(ui, Some((r, size)), state),
            "editlayout" if push(ui, r, "Edit layout", size).clicked() => self.set_editing(true, state),
            "hidden" => {
                let b = push(ui, r, &format!("Hidden ({}) \u{25be}", state.ui.hidden.len()), size);
                let hidden = &mut state.ui.hidden;
                Popup::menu(&b).show(|ui| {
                    let mut show = None;
                    for (i, title) in hidden.iter().enumerate() {
                        if item(ui, format!("Show {title}")) {
                            show = Some(i);
                        }
                    }
                    if hidden.len() > 1 && item(ui, "Show all") {
                        hidden.clear();
                    } else if let Some(i) = show {
                        hidden.remove(i);
                    }
                });
                b.on_hover_text("Hidden strips keep working. Click to show them again.");
            }
            "update" => {
                let b = ui.put(r, Button::new(RichText::new(update_text(state)).size(size).color(Color32::WHITE)).fill(colors().pressed).truncate().min_size(r.size()));
                if b.on_hover_text("One click updates the mixer. Your settings stay.").clicked() {
                    self.ask_update(state);
                }
            }
            "warning" => {
                let b = ui.put(r, Button::new(RichText::new("\u{26a0} Screen share may double your voice").size(size).color(Color32::WHITE)).fill(Color32::from_rgb(0x9A, 0x5B, 0)).truncate().min_size(r.size()));
                if b.on_hover_text("Click for the 1-minute fix").clicked() {
                    self.explain_shared();
                }
            }
            _ => {}
        }
    }

    // ---- Menus ----

    /// Right-click a strip in Default (also its name): hide it; app strips also rename or remove.
    fn strip_menu(&mut self, r: &Response, state: &mut State, title: &str, own: bool) {
        let strip = state.strips.iter().find(|s| s.title == title && s.kind == Kind::App).cloned();
        if own && strip.is_none() {
            return;
        }
        r.context_menu(|ui| {
            if !own && item(ui, "Hide") {
                state.ui.hidden.push(title.into());
            }
            if let Some(s) = strip {
                if item(ui, "Rename\u{2026}") {
                    self.rename(&s);
                }
                if item(ui, "Remove strip") {
                    self.remove(title, s.id);
                }
            }
        });
    }

    fn rename(&mut self, s: &Strip) {
        self.dialog = Some(Dialog::name("Rename strip", "New name for this strip.", &s.title, Then::RenameStrip(s.id)));
    }

    fn remove(&mut self, title: &str, id: u64) {
        self.dialog = Some(Dialog::ask(format!("Remove the strip \"{title}\" and its settings?"), "Remove", Then::RemoveStrip(id)));
    }

    fn preset_menu(&mut self, ui: &mut Ui, state: &mut State, r: Rect, size: f32) {
        // Shows the preset that matches the knobs, or none once a knob was moved.
        let now = state.mic_preset();
        let picked = self.preset.clone().filter(|p| state.ui.presets.get(p) == Some(&now));
        self.preset = picked.or_else(|| state.ui.presets.iter().find(|p| *p.1 == now).map(|p| p.0.clone()));
        let shown = self.preset.clone();
        let b = push(ui, r, &format!("{} \u{25be}", shown.as_deref().unwrap_or("Preset")), size);
        Popup::menu(&b).show(|ui| {
            let mut pick = None;
            for name in state.ui.presets.keys() {
                if entry(ui, Button::selectable(shown.as_ref() == Some(name), name), 170.0) {
                    pick = Some(name.clone());
                }
            }
            if !state.ui.presets.is_empty() {
                ui.separator();
            }
            if item(ui, "Save as preset\u{2026}") {
                self.dialog = Some(Dialog::name("Save mic preset", "Name for these mic effects. An existing name is replaced.", shown.as_deref().unwrap_or(""), Then::SavePreset));
            }
            if let Some(name) = &shown {
                if item(ui, format!("Delete {name}\u{2026}")) {
                    self.dialog = Some(Dialog::ask(format!("Delete the preset \"{name}\"? The effects stay as they are."), "Delete", Then::DeletePreset(name.clone())));
                }
            }
            if let Some(name) = pick {
                let Preset { noise_removal, denoiser, fx } = state.ui.presets[&name].clone();
                let mic = &mut state.mic().s;
                (mic.noise_removal, mic.denoiser, mic.fx) = (noise_removal, Some(denoiser), fx);
                info(&format!("Mic preset: {name}"));
                self.preset = Some(name);
            }
        });
        b.on_hover_text("Your saved mic effects, for example Discord, Stream or Night");
    }

    fn ask_update(&mut self, state: &State) {
        let Some(new) = state.update.as_ref().filter(|_| state.updating.is_none()) else { return };
        if !new.can_install() {
            sys::browse(update::PAGE);
            self.dialog = Some(Dialog::note("The mixer cannot replace its own files here, so please update by hand:\n\n1. Download the zip from the page that opened.\n2. Close the mixer from the tray (Exit).\n3. Unzip it over the old folder. Your settings stay."));
            return;
        }
        let notes = ["**", "`", "### ", "## "].iter().fold(new.notes.clone(), |n, mark| n.replace(mark, ""));
        let text = format!("Update to {}? The mixer restarts, so friends cannot hear you for a few seconds.\n\n{}", new.tag, notes.trim());
        self.dialog = Some(Dialog { title: "Update".into(), ..Dialog::ask(text, "Update now", Then::Update) });
    }

    fn layout_menu(&mut self, ui: &mut Ui, place: Option<(Rect, f32)>, state: &mut State) {
        // Own layouts have no place for the update button: it waits in this menu.
        let news = current(state).is_some() && state.update.is_some();
        let name = if news { "\u{25cf} Layout \u{25be}" } else { "Layout \u{25be}" };
        let b = match place {
            Some((r, size)) => push(ui, r, name, size),
            None => ui.button(name),
        };
        Popup::menu(&b).show(|ui| {
            let now = state.ui.layout.clone();
            let own = current(state).is_some();
            let mut go = None;
            let mut choice = |ui: &mut Ui, text: &str, target: Option<String>| {
                if entry(ui, Button::selectable(now == target, text), 170.0) {
                    go = Some(target);
                }
            };
            choice(ui, "Default", None);
            for l in state.ui.layouts.iter().flatten() {
                choice(ui, &l.name, Some(l.name.clone()));
            }
            ui.separator();
            if item(ui, "+ New layout\u{2026}") {
                self.dialog = Some(Dialog::name("New layout", "Name for this layout.", "", Then::NewLayout));
            }
            if !own && item(ui, "Edit Default") {
                self.edit_default(state);
            }
            if let Some(name) = &now {
                if item(ui, format!("Rename {name}\u{2026}")) {
                    self.dialog = Some(Dialog::name("Rename layout", "Name for this layout.", name, Then::RenameLayout));
                }
                if item(ui, format!("Delete {name}\u{2026}")) {
                    self.dialog = Some(Dialog::ask(format!("Delete the layout \"{name}\"? Your strips and their settings stay."), "Delete", Then::DeleteLayout));
                }
            }
            if news && item(ui, update_text(state)) {
                self.ask_update(state);
            }
            if own && state.shared_cable && item(ui, "\u{26a0} Screen share may double your voice") {
                self.explain_shared();
            }
            if let Some(target) = go {
                self.use_layout(ui.ctx(), state, target);
            }
        });
        b.on_hover_text("Switch to your own small layout, or make a new one");
    }

    fn explain_shared(&mut self) {
        self.dialog = Some(Dialog::note(
            "Windows did not let the mixer take CABLE Input for itself, so friends may hear your voice twice when you share your whole screen in Discord.\n\nTo fix it:\n\
            1. Press Win + R, type mmsys.cpl, press Enter.\n2. Playback tab: double-click CABLE Input.\n3. Advanced tab: tick \"Allow applications to take exclusive control of this device\", then OK.\n\
            4. Close the mixer from the tray (Exit) and start it again.\n\nSharing a single window instead of the whole screen also avoids it.",
        ));
    }

    // ---- Layouts ----

    fn use_layout(&mut self, ctx: &Context, state: &mut State, target: Option<String>) {
        self.set_editing(false, state);
        state.ui.layout = target;
        self.undo.clear();
        self.go_to_layout(ctx, state);
    }

    /// The window goes where this layout had it, at its size (see `zoom`).
    fn go_to_layout(&mut self, ctx: &Context, state: &mut State) {
        if ctx.input(|i| i.viewport().maximized == Some(true)) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        self.hold = Instant::now() + Duration::from_millis(700);
        let (left, top) = current(state).map(|l| (l.left, l.top)).unwrap_or((state.ui.x, state.ui.y));
        sys::place_window(left, top);
        self.natural = Vec2::ZERO; // fits the window at the next picture
    }

    fn set_editing(&mut self, on: bool, state: &mut State) {
        if self.editing && !on {
            if let Some(made) = self.untouched.take() {
                if state.ui.layout.is_none() && state.ui.edited_default.as_ref().is_some_and(|l| l.pieces == made) {
                    self.reset_default(state); // nothing changed: stay on the original
                }
            }
            self.shared.send(Cmd::Save);
        }
        if self.editing != on {
            self.natural = Vec2::ZERO; // the window makes room for the row and hidden sounds, and fits the pieces again after
        }
        self.editing = on;
        self.drag = None;
    }

    /// The window gets lower and higher with the soundboard, as in Default.
    fn fold_sounds(&mut self, state: &mut State) {
        let Some(l) = current(state) else {
            state.ui.soundboard_folded = !state.ui.soundboard_folded;
            return;
        };
        if layout::has_sounds(&l.pieces) {
            l.folded = !l.folded;
        } else {
            l.folded = false; // it was saved without them
            layout::add_sounds(&mut l.pieces);
        }
        self.shared.send(Cmd::Save);
    }

    /// Default turns into pieces that look the same, and those can be changed.
    fn edit_default(&mut self, state: &mut State) {
        let bar = layout::kinds(None, TOP_BAR);
        let folded = std::mem::take(&mut state.ui.soundboard_folded); // the sounds belong to the layout, also when they do not show
        let made = layout::default(state, false);
        state.ui.soundboard_folded = folded;
        let pieces: Vec<_> = made
            .into_iter()
            .map(|p| if p.kind == "editstrips" { Piece { kind: "editlayout".into(), ..p } } else { p })
            .filter(|p| p.strip != TOP_BAR || bar.iter().any(|k| k.0 == p.kind))
            .collect();
        self.untouched = Some(pieces.clone());
        state.ui.edited_default = Some(Layout { name: "Default".into(), left: state.ui.x, top: state.ui.y, folded, scale: state.ui.scale, pieces, ..Default::default() });
        self.undo.clear();
        self.editing = true;
        self.first = true; // places the window at the next picture
    }

    fn reset_default(&mut self, state: &mut State) {
        if let Some(old) = state.ui.edited_default.take() {
            (state.ui.x, state.ui.y) = (old.left, old.top);
        }
        self.editing = false;
        self.untouched = None;
        self.undo.clear();
        self.first = true;
    }

    // ---- Window size and place, remembered per layout ----

    fn set_size(&mut self, ctx: &Context, size: Vec2) {
        self.asked = size;
        if ctx.input(|i| i.viewport().maximized == Some(true)) {
            return; // it stays maximised
        }
        self.hold = Instant::now() + Duration::from_millis(700);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }

    /// The window has the size we set. Windows rounds it to whole pixels; following that would shift everything a little.
    fn as_asked(&self, all: Rect) -> bool {
        (all.size() - self.asked).abs().max_elem() < 2.0
    }

    /// Sizes the window to show everything at this scale, smaller if the screen is too small.
    fn fit(&mut self, ctx: &Context, scale: f32) {
        let ppp = ctx.pixels_per_point();
        let (w, h) = sys::work_area();
        let room = (vec2(w, h) / ppp - frame(ctx)) / self.natural;
        self.scale = scale.clamp(0.5, 2.5).min(room.x).min(room.y);
        self.set_size(ctx, self.natural * self.scale);
    }

    fn track_window(&mut self, ui: &Ui, all: Rect, state: &mut State) {
        let ctx = ui.ctx();
        if std::mem::take(&mut self.first) {
            return self.go_to_layout(ctx, state);
        }
        if (all.size() - self.size).length() > 0.5 {
            self.size = all.size();
            self.quiet = Instant::now();
        }
        if Instant::now() < self.hold || self.quiet.elapsed().as_millis() < 300 || sys::mouse_down() {
            return;
        }
        if let Some(corner) = sys::window_rect() {
            self.remember(ctx, all, corner, state);
        }
    }

    fn remember(&mut self, ctx: &Context, all: Rect, (x, y): (i32, i32), state: &mut State) {
        if let Some(l) = current(state) {
            (l.left, l.top) = (Some(x), Some(y));
        } else {
            (state.ui.x, state.ui.y) = (Some(x), Some(y));
        }
        // Not resized by the user: the scale stays exactly as it was. No natural size: "Done" was just clicked, see `zoom`.
        if self.editing || self.natural == Vec2::ZERO || self.as_asked(all) {
            return;
        }
        let scale = (all.width() / self.natural.x).min(all.height() / self.natural.y);
        let rounded = (scale.clamp(0.5, 2.5) as f64 * 1000.0).round() / 1000.0;
        match current(state) {
            Some(l) => l.scale = rounded,
            None => state.ui.scale = rounded,
        }
        // The user dragged an edge: snap to the right shape. Once; Windows may refuse a size.
        let right = self.natural * scale.clamp(0.5, 2.5);
        if (right - all.size()).abs().max_elem() > 2.0 && (right - self.asked).abs().max_elem() > 1.0 {
            self.scale = scale.clamp(0.5, 2.5);
            self.set_size(ctx, right);
        }
    }

    // ---- Dialogs ----

    fn ask_keys(&mut self, id: usize, now: &str) {
        sys::set_hotkeys(vec![]); // free the current keys, so pressing them again can pick them
        let (title, what) = if id == 0 { ("Mute hotkey", "mute / unmute your mic") } else { ("Sound hotkey", "play this sound") };
        let text = format!("Press the keys to {what}.\nFor example Ctrl+Alt+M, or F9.\n\nNow: {now}\n\nEsc = cancel, Backspace = no hotkey");
        self.dialog = Some(Dialog { title: title.into(), ok: "", then: Then::Hotkey(id), ..Dialog::note(text) });
    }

    /// All hotkeys are off while the box for new keys is open. So it closes when you go elsewhere: Mute must work in a game.
    fn drop_key_box(&mut self, away: bool) {
        if away && self.dialog.take_if(|d| matches!(d.then, Then::Hotkey(_))).is_some() {
            sys::set_hotkeys(hotkeys(&self.shared.state()));
        }
    }

    fn choose_file(&self, ctx: &Context, slot: Option<usize>) {
        let (picked, ctx) = (self.picked.clone(), ctx.clone());
        // On its own thread: the window goes on while the list is open.
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new().add_filter("Audio files", &["wav", "mp3", "m4a", "aac", "wma", "flac"]).add_filter("All files", &["*"]);
            if let Some(file) = dialog.pick_file() {
                *config::lock(&picked) = Some((slot, file));
                ctx.request_repaint();
            }
        });
    }

    fn show_dialog(&mut self, ctx: &Context, state: &mut State) {
        let Some(mut d) = self.dialog.take() else { return };
        let (mut ok, mut close) = (false, false);
        let backdrop = Color32::from_black_alpha(if d.theme.is_some() { 0 } else { 100 }); // a theme is judged by the window behind
        let modal = Modal::new(Id::unique("dialog")).backdrop_color(backdrop).frame(Frame::new().fill(colors().popup).stroke(Stroke::new(1.0, colors().edge)).corner_radius(8.0).inner_margin(20.0)).show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 60.0).clamp(180.0, 440.0));
            ui.label(RichText::new(&d.title).size(16.0).family(FontFamily::Name(SEMI.into())));
            ui.add_space(6.0);
            if let Some(check) = &mut d.check {
                setup_rows(ui, state, check);
            } else if d.theme.is_some() {
                // In a small layout this part scrolls, so OK and Cancel stay in the window.
                ScrollArea::vertical().max_height((ctx.content_rect().height() - 150.0).max(60.0)).show(ui, |ui| theme_rows(ui, &mut state.ui));
            } else {
                let room = (ctx.content_rect().height() - 150.0).max(60.0); // release notes can be long
                ScrollArea::vertical().max_height(room).show(ui, |ui| ui.label(&d.text));
            }
            if let Some(name) = &mut d.name {
                ui.add_space(8.0);
                let edit = ui.add(TextEdit::singleline(name).char_limit(20).desired_width(240.0));
                if d.fresh {
                    select_all(&edit, name);
                }
            }
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let big = |text: &str| Button::new(text).min_size(vec2(80.0, 28.0));
                if !d.cancel.is_empty() {
                    close |= soft(ui, 4.0, 16.0, |ui| ui.add(big(d.cancel))).clicked();
                }
                if !d.ok.is_empty() {
                    let b = soft(ui, 4.0, 16.0, |ui| ui.add(big(d.ok).fill(colors().pressed)));
                    if d.fresh && d.name.is_none() {
                        b.request_focus();
                    }
                    ok |= b.clicked();
                }
            });
        });
        ok |= d.name.is_some() && ctx.input(|i| i.key_pressed(Key::Enter));
        close |= modal.should_close();

        if let Then::Hotkey(id) = d.then {
            let (modifiers, key) = sys::held_keys();
            let focused = ctx.input(|i| i.focused);
            match key.filter(|_| !d.fresh && focused) {
                Some(13) => close = true, // Esc
                Some(2 | 32) => {
                    self.set_keys(state, id, 0, 0); // Backspace, Delete
                    return;
                }
                // A plain letter or digit alone would fire while you type in chat: needs a modifier.
                Some(k) if modifiers == 0 && matches!(k, 34..=69 | 18 | 6 | 3) => {
                    d.text = format!("{} alone would fire while you type.\nAdd Ctrl, Alt or Shift, or use an F-key.\n\nEsc = cancel, Backspace = no hotkey", sys::describe(0, k));
                }
                Some(k) => return self.set_keys(state, id, modifiers, k),
                None => {}
            }
            d.fresh &= key.is_some();
            if close {
                sys::set_hotkeys(hotkeys(state));
                return;
            }
            self.dialog = Some(d);
            return;
        }
        d.fresh = false;
        if let Some(before) = d.theme.take_if(|_| close && !ok) {
            (state.ui.theme, state.ui.theme_hue, state.ui.theme_strength) = before;
        }
        if ok && d.check.is_some() {
            self.shared.send(Cmd::CheckDiscord);
            d.check = Some(Check { since: Instant::now(), peak: 0.0 });
            ok = false;
        }
        if ok {
            self.done(ctx, state, d.then, d.name.unwrap_or_default().trim());
        } else if !close {
            self.dialog = Some(d);
        }
    }

    fn set_keys(&mut self, state: &mut State, id: usize, modifiers: u32, key: u32) {
        match id {
            0 => (state.ui.hotkey_modifiers, state.ui.hotkey_key) = (modifiers, key),
            _ => (state.ui.sounds[id - 1].modifiers, state.ui.sounds[id - 1].key) = (modifiers, key),
        }
        sys::set_hotkeys(hotkeys(state));
        self.shared.send(Cmd::Save);
    }

    fn done(&mut self, ctx: &Context, state: &mut State, then: Then, name: &str) {
        let named = matches!(then, Then::RenameStrip(_) | Then::NewLayout | Then::SaveAsNew | Then::RenameLayout | Then::SavePreset);
        if named && name.is_empty() {
            return;
        }
        if matches!(then, Then::NewLayout | Then::SaveAsNew | Then::RenameLayout) {
            let now = matches!(then, Then::RenameLayout).then(|| state.ui.layout.clone()).flatten();
            if now.as_deref() == Some(name) {
                return;
            }
            let taken = state.ui.layouts.iter().flatten().any(|l| Some(&l.name) != now.as_ref() && l.name.to_lowercase() == name.to_lowercase());
            if taken || name.eq_ignore_ascii_case("Default") {
                self.dialog = Some(Dialog::note(format!("There is already a layout called \"{name}\".")));
                return;
            }
        }
        match then {
            Then::Nothing | Then::Hotkey(_) => return,
            Then::Update => {
                if let Some(new) = state.update.clone() {
                    state.updating = Some("Downloading 0%".into());
                    update::install(self.shared.clone(), new);
                }
            }
            Then::RenameStrip(id) => {
                if state.title_taken(name, id) {
                    self.dialog = Some(Dialog::note(format!("The name \"{name}\" is already used.")));
                    return;
                }
                let Some(s) = state.strip(id) else { return };
                let old = std::mem::replace(&mut s.title, name.into());
                info(&format!("Strip renamed: {old} -> {name}"));
                state.all_layouts().flat_map(|l| &mut l.pieces).filter(|p| p.strip == old).for_each(|p| p.strip = name.into());
                state.ui.hidden.iter_mut().filter(|h| **h == old).for_each(|h| *h = name.into());
                self.undo.clear(); // they still have the old name
            }
            Then::RemoveStrip(id) => {
                let Some(i) = state.strips.iter().position(|s| s.id == id) else { return };
                let gone = state.strips.remove(i).title;
                state.all_layouts().for_each(|l| l.pieces.retain(|p| p.strip != gone));
                state.ui.hidden.retain(|h| *h != gone);
                self.undo.clear();
                info(&format!("Strip removed: {gone}"));
            }
            Then::NewLayout => {
                let made = layout::starter(name, state.strips.iter().map(|s| s.title.as_str()));
                state.ui.layouts.get_or_insert_default().push(made);
                self.use_layout(ctx, state, Some(name.into()));
                self.editing = true;
            }
            // What is on screen becomes a layout of its own. Default itself goes back to its original look.
            Then::SaveAsNew => {
                let Some(copy) = current(state).map(|l| Layout { name: name.into(), ..l.clone() }) else { return };
                if state.ui.layout.is_none() {
                    self.reset_default(state);
                }
                state.ui.layouts.get_or_insert_default().push(copy);
                self.use_layout(ctx, state, Some(name.into()));
            }
            Then::RenameLayout => {
                if let Some(l) = current(state) {
                    l.name = name.into();
                    state.ui.layout = Some(name.into());
                }
            }
            Then::DeleteLayout => {
                let gone = state.ui.layout.clone();
                self.use_layout(ctx, state, None);
                state.ui.layouts.get_or_insert_default().retain(|l| Some(&l.name) != gone.as_ref());
            }
            Then::ResetDefault => self.reset_default(state),
            Then::SavePreset => {
                state.ui.presets.insert(name.into(), state.mic_preset());
                self.preset = Some(name.into());
            }
            Then::DeletePreset(name) => _ = state.ui.presets.remove(&name),
        }
        self.shared.send(Cmd::Save);
    }
}

fn update_text(state: &State) -> String {
    let new = state.update.as_ref().map_or("", |u| &u.tag);
    state.updating.clone().unwrap_or(format!("Update available: {new}"))
}

/// Title bar and borders, in points.
fn frame(ctx: &Context) -> Vec2 {
    ctx.input(|i| i.viewport().outer_rect.zip(i.viewport().inner_rect).map_or(vec2(16.0, 39.0), |(o, n)| o.size() - n.size()))
}

/// A button that stays down, or a round pill. True when clicked.
#[allow(clippy::too_many_arguments)]
fn toggle(ui: &mut Ui, look: &Gradients, r: Rect, size: f32, on: bool, text: &str, enabled: bool, pill: bool, owner: &str, tip: &str) -> bool {
    toggle_button(ui, look, r, size, on, text, enabled, pill, owner, tip).clicked()
}

#[allow(clippy::too_many_arguments)]
fn toggle_button(ui: &mut Ui, look: &Gradients, r: Rect, size: f32, on: bool, text: &str, enabled: bool, pill: bool, owner: &str, tip: &str) -> Response {
    if !enabled {
        ui.disable();
    }
    let radius = if pill { r.height() / 2.0 } else { 4.0 };
    let lit = ui.ctx().animate_bool(ui.scope_id().with("lit"), on);
    if pill {
        ui.painter().add(filled(r, radius, &look.pill, white((lit * 255.0) as u8)));
    } else {
        ui.painter().rect_filled(r, radius, colors().pressed.gamma_multiply(lit));
    }
    let b = Button::new(RichText::new(text).size(size).color(if on { Color32::WHITE } else { colors().text })).truncate().corner_radius(radius).min_size(r.size()).fill(white((20.0 * (1.0 - lit)) as u8));
    let r = soft(ui, radius, 16.0, |ui| ui.put(r, b));
    r.widget_info(|| WidgetInfo::selected(accesskit::Role::CheckBox, enabled, on, if owner.is_empty() { text.into() } else { format!("{text}: {owner}") }));
    r.on_hover_text(tip)
}

/// What the FX button of an app strip opens.
fn fx_rows(ui: &mut Ui, look: &Gradients, title: &str, fx: &mut MusicFx) {
    ui.visuals_mut().widgets.inactive.weak_bg_fill = white(20); // menus have none
    ui.spacing_mut().item_spacing.y = 8.0;
    let mut row = |h: f32| ui.allocate_exact_size(vec2(198.0, h), Sense::hover()).0;
    let (name, tone, echo, buttons) = (row(20.0), row(120.0), row(44.0), row(28.0));
    label(ui, name, &format!("FX: {title}"), 14.0, FontFamily::Name(SEMI.into()), colors().text);
    let words = Words { top: "bright", middle: "", name: "Tone pad", up: "brightness", tip: "Drag: left = more bass (Lo), right = thinner and sharper (Hi), up = brighter. Double-click to reset." };
    pad(ui, look, tone, &mut fx.tone, &mut fx.bright, &words);
    knob(ui, echo, 14.0, 1.0, "Echo", &mut fx.echo, 10.0, 0.0, "How much the music sounds like it plays in a big hall. 0 = off");
    let (reset, off) = buttons.split_left_right_at_fraction(0.5);
    if push(ui, reset.with_max_x(reset.right() - 3.0), "Reset", 14.0).on_hover_text("Back to the normal sound").clicked() {
        *fx = MusicFx { on: fx.on, ..Default::default() };
    }
    if push(ui, off.with_min_x(off.left() + 3.0), "Turn off", 14.0).on_hover_text("The effects stay as they are for next time").clicked() {
        fx.on = false;
        ui.close();
    }
}

struct Words {
    top: &'static str,
    middle: &'static str,
    name: &'static str,
    up: &'static str, // what the vertical way changes
    tip: &'static str,
}
/// Lower half = brightness, upper half = a small reverb.
const MIC_PAD: Words = Words {
    top: "fx echo", middle: "brightness", name: "Tone and echo pad", up: "echo",
    tip: "Drag: left = warmer (Lo), right = brighter (Hi). Up to the middle line = more brightness, above it = a small echo. Double-click to reset.",
};

/// Drag the dot. Left/right = tone, -1..1; `y` is 0..1.
fn pad(ui: &mut Ui, look: &Gradients, r: Rect, x: &mut f32, y: &mut f32, text: &Words) {
    let k = (r.width() / 198.0).min(r.height() / 120.0);
    let p = ui.painter().with_clip_rect(r);
    p.add(filled(r, 0.0, &look.pad, Color32::WHITE));
    let line = Stroke::new(1.0, colors().line);
    p.line_segment([r.center_top(), r.center_bottom()], line);
    p.line_segment([r.left_center(), r.right_center()], line);
    let words = [(r.center_top() + vec2(0.0, 26.0 * k), Align2::CENTER_CENTER, text.top), (r.center() + vec2(0.0, 14.0 * k), Align2::CENTER_CENTER, text.middle),
        (r.left_bottom() + vec2(6.0, -3.0) * k, Align2::LEFT_BOTTOM, "Lo"), (r.right_bottom() + vec2(-6.0, -3.0) * k, Align2::RIGHT_BOTTOM, "Hi")];
    for (at, align, word) in words {
        p.text(at, align, word, FontId::proportional(14.0 * k), colors().word);
    }
    let room = r.shrink(8.0 * k);
    let hit = ui.interact(r, ui.scope_id().with("pad"), Sense::click_and_drag());
    if hit.double_clicked() {
        (*x, *y) = (0.0, 0.0);
    } else if let Some(at) = hit.interact_pointer_pos().filter(|_| hit.is_pointer_button_down_on() || hit.dragged()) {
        *x = ((at.x - room.left()) / room.width() * 2.0 - 1.0).clamp(-1.0, 1.0);
        *y = (1.0 - (at.y - room.top()) / room.height()).clamp(0.0, 1.0);
        hit.request_focus();
    }
    if hit.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(hit.id, EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
        let keys = |k| ui.input(|i| i.num_presses(k)) as f32;
        *x = (*x + (keys(Key::ArrowRight) - keys(Key::ArrowLeft)) * 0.05).clamp(-1.0, 1.0);
        *y = (*y + (keys(Key::ArrowUp) - keys(Key::ArrowDown)) * 0.05).clamp(0.0, 1.0);
    }
    p.circle_filled(pos2(room.left() + (*x + 1.0) / 2.0 * room.width(), room.bottom() - *y * room.height()), 8.0 * k, colors().accent);
    hit.widget_info(|| WidgetInfo::labeled(accesskit::Role::Button, true, format!("{}: tone {:.0}, {} {:.0}", text.name, *x * 100.0, text.up, *y * 100.0)));
    hit.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(text.tip);
}

/// Settings are saved by name, so a strip keeps them wherever it goes. Mic stays first, File last.
fn move_strip(state: &mut State, id: u64, by: isize) {
    let Some(from) = state.strips.iter().position(|s| s.id == id) else { return };
    let app = 1..state.strips.len() as isize - 1;
    let mut to = from as isize + by;
    while app.contains(&to) && state.ui.hidden.contains(&state.strips[to as usize].title) {
        to += by; // past hidden ones, or the click seems to do nothing
    }
    if app.contains(&to) {
        let s = state.strips.remove(from);
        state.strips.insert(to as usize, s);
    }
}

/// The choice shows at once, in the whole window.
fn theme_rows(ui: &mut Ui, now: &mut config::Ui) {
    let own = Tone::own(now.theme_hue, now.theme_strength).accent();
    let list = theme::READY.map(|t| (t.0, Tone::named(t.0).unwrap().accent())).into_iter().chain([(theme::OWN, own)]);
    ui.horizontal_wrapped(|ui| {
        for (name, dot) in list {
            let on = now.theme == name;
            let b = Button::new(format!("      {name}")).fill(if on { colors().pressed } else { white(20) }).min_size(vec2(124.0, 30.0));
            let r = soft(ui, 4.0, 16.0, |ui| ui.add(b));
            r.widget_info(|| WidgetInfo::selected(accesskit::Role::RadioButton, true, on, name));
            ui.painter().circle(r.rect.left_center() + vec2(16.0, 0.0), 7.0, dot, Stroke::new(1.0, white(120)));
            if r.clicked() {
                now.theme = name.into();
            }
        }
    });
    ui.add_space(10.0);
    let wide = ui.available_width().min(400.0);
    let (bar, _) = ui.allocate_exact_size(vec2(wide, 8.0), Sense::hover());
    let step = (wide - 18.0) / 60.0; // as long as the slider's way below it
    for i in 0..60 {
        let part = Rect::from_min_size(bar.left_top() + vec2(9.0 + i as f32 * step, 0.0), vec2(step + 0.5, 8.0));
        ui.painter().rect_filled(part, 0.0, Tone::own(i as f32 * 6.0, now.theme_strength).accent());
    }
    let mut row = || ui.allocate_exact_size(vec2(wide, 38.0), Sense::hover()).0;
    let (hue, strength) = (row(), row());
    let line = |r: Rect, name: &str| (r.with_max_y(r.top() + 18.0), r.with_min_y(r.top() + 18.0), name.to_string());
    for (value, max, reset, (words, rail, name)) in [(&mut now.theme_hue, 360.0, 293.0, line(hue, "Color")), (&mut now.theme_strength, 1.5, 1.0, line(strength, "Strength"))] {
        label(ui, words, &name, 14.0, FontFamily::Proportional, colors().text);
        if slider(ui, rail, value, max, reset, false, 1.0, &name).0 {
            now.theme = theme::OWN.into();
        }
    }
}

/// Is everything ready for friends to hear you? Each line says what is wrong and how to fix it.
fn setup_rows(ui: &mut Ui, state: &mut State, check: &mut Check) {
    let row = |ui: &mut Ui, state: Option<bool>, title: String, help: &str| {
        let (mark, color) = match state {
            Some(true) => ("\u{2713}", Color32::from_rgb(0x5F, 0xBF, 0x8F)),
            Some(false) => ("\u{2717}", Color32::from_rgb(0xE0, 0x60, 0x7A)),
            None => ("i", Color32::from_rgb(0x8C, 0x9B, 0xE0)),
        };
        ui.horizontal_top(|ui| {
            ui.add_sized([20.0, 20.0], Label::new(RichText::new(mark).size(15.0).strong().color(color)));
            ui.vertical(|ui| {
                ui.label(RichText::new(title).family(FontFamily::Name(SEMI.into())));
                if !help.is_empty() {
                    ui.label(RichText::new(help).color(colors().soft));
                }
            });
        });
        ui.add_space(8.0);
    };
    if let Some(busy) = &state.busy {
        return row(ui, Some(false), busy.clone(), "");
    }
    row(ui, if state.shared_cable { None } else { Some(true) }, "VB-CABLE is installed".into(), if state.shared_cable { "Friends may hear you twice when you share your whole screen. Click the warning in the top bar for the fix." } else { "" });
    let wrong = state.speakers.starts_with("CABLE");
    row(ui, Some(!wrong), format!("Windows plays to {}", state.speakers), if wrong { "You hear nothing this way. In Windows Settings > System > Sound, pick your headset or speakers as the output." } else { "" });
    check.peak = check.peak.max(state.mic_raw);
    if check.since.elapsed().as_secs() < 3 {
        return row(ui, None, "Say something\u{2026} listening to your mic for 3 seconds".into(), "");
    }
    match state.mics.iter().find(|m| m.0 == state.mic) {
        None => row(ui, Some(false), "No microphone".into(), "Plug one in, or pick another on the Mic strip."),
        Some(m) if check.peak < 0.01 => row(ui, Some(false), format!("No sound from {}", m.1), "Check the mute switch on the mic, or pick another on the Mic strip. Also Windows Settings > Privacy & security > Microphone must be on."),
        Some(m) => row(ui, Some(true), format!("Your mic works: {}", m.1), ""),
    }
    if state.mic().s.mute {
        row(ui, Some(false), "Mute is on".into(), "Friends do not hear you. Turn off Mute on the Mic strip.");
    }
    if state.mic().listen {
        row(ui, Some(false), "Listen is on".into(), "Friends do not hear you while you listen to yourself. Turn off Listen on the Mic strip.");
    }
    match state.discord.as_deref() {
        None => row(ui, None, "Discord is not running".into(), DISCORD_STEPS),
        Some([]) => row(ui, None, "Join a voice channel to check Discord's microphone".into(), DISCORD_STEPS),
        Some(names) if names.iter().any(|n| n.starts_with("CABLE Output")) => row(ui, Some(true), "Discord listens to CABLE Output".into(), "Also set Discord's Noise Suppression to None, or it cuts music and sounds."),
        Some(names) => row(ui, Some(false), format!("Discord listens to {}", names[0]), &format!("It skips the mixer. {DISCORD_STEPS}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window without a screen: draws it and feeds it mouse and keys.
    struct Screen {
        ctx: Context,
        app: App,
        size: Vec2,
        time: f64,
        commands: std::sync::mpsc::Receiver<Cmd>,
    }

    impl Screen {
        fn new(state: State) -> Self {
            let (send, commands) = std::sync::mpsc::channel();
            let ctx = Context::default();
            let size = layout::extent(&layout::default(&state, false), 8.0); // Default at 100%
            let app = App::new(&ctx, Shared::new(state, send), false);
            let mut s = Self { ctx, app, size, time: 0.0, commands };
            s.wait();
            s
        }
        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.03;
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), time: Some(self.time), events, ..Default::default() };
            let app = &mut self.app;
            self.ctx.run_ui(input, |ui| app.draw(ui)).textures_delta.clear();
        }
        /// Long enough for menus to open, and to not count as a double-click.
        fn wait(&mut self) {
            (0..20).for_each(|_| self.frame(vec![]));
        }
        fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) {
            self.frame(vec![Event::PointerMoved(at), Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE }]);
        }
        fn click(&mut self, at: Pos2) {
            self.click_with(at, PointerButton::Primary);
            self.wait();
        }
        fn click_with(&mut self, at: Pos2, b: PointerButton) {
            self.frame(vec![Event::PointerMoved(at)]);
            self.button(at, b, true);
            self.button(at, b, false);
        }
        fn drag(&mut self, from: Pos2, by: Vec2) {
            self.frame(vec![Event::PointerMoved(from)]);
            self.button(from, PointerButton::Primary, true);
            for i in 1..=5 {
                self.frame(vec![Event::PointerMoved(from + by * i as f32 / 5.0)]);
            }
            self.button(from + by, PointerButton::Primary, false);
            self.wait();
        }
        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.wait();
        }
        fn state(&self) -> MutexGuard<'_, State> {
            self.app.shared.state()
        }
        /// Where a control of the Default layout is.
        fn at(&self, strip: &str, kind: &str) -> Rect {
            let pieces = layout::default(&self.state(), self.app.editing_strips);
            pieces.iter().find(|p| p.strip == strip && p.kind == kind).unwrap_or_else(|| panic!("{strip} {kind}")).rect()
        }
        fn sent(&self) -> Vec<Cmd> {
            self.commands.try_iter().collect()
        }
    }
    use std::sync::MutexGuard;

    fn state() -> State {
        let mut s = State::load();
        s.ui = Default::default();
        s.ui.scale = 1.0;
        s.ui.sounds.resize_with(3, Default::default);
        s.ui.layouts = Some(vec![]);
        s.strips.retain(|s| s.kind != Kind::App);
        for app in ["game", "music"] {
            let title = s.add_app_strip();
            let strip = s.strips.iter_mut().find(|s| s.title == title).unwrap();
            strip.choose_app(app);
        }
        s
    }

    #[test]
    fn faders_buttons_and_the_pad_follow_the_mouse() {
        let mut w = Screen::new(state());
        let fader = w.at("App 1", "fader");
        w.drag(fader.center() - vec2(7.0, 0.0), vec2(0.0, 30.0));
        let volume = w.state().strips[1].s.volume;
        assert!(volume > 0.1 && volume < 0.45, "{volume}");
        assert!(w.state().strips[1].chosen);
        let on = fader.center() - vec2(7.0, 0.0);
        w.click_with(on, PointerButton::Primary);
        w.click_with(on, PointerButton::Primary);
        assert_eq!(w.state().strips[1].s.volume, 1.0, "double-click resets");
        w.key(Key::ArrowDown, Modifiers::NONE);
        assert!((w.state().strips[1].s.volume - 0.98).abs() < 0.001, "keyboard");

        let mute = w.at("Mic", "mute").center();
        w.click(mute);
        assert!(w.state().mic().s.mute);
        let send = w.at("App 1", "send").center();
        w.click(send);
        assert!(w.state().strips[1].s.send);
        w.click(send);
        // FX beside the fader, also without Send to Mic: turns on and opens its window.
        let fx = w.at("App 1", "fx");
        w.click(fx.center());
        assert!(w.state().strips[1].has_fx() && !w.state().strips[1].s.send && !w.state().strips[2].has_fx());
        w.drag(fx.left_bottom() + vec2(20.0, 100.0), vec2(0.0, -20.0)); // somewhere in its pad
        let now = w.state().strips[1].s.music;
        assert!(now.on && now.bright > 0.0, "{now:?}");
        w.key(Key::Escape, Modifiers::NONE);
        w.state().strips[1].choose_app("Discord");
        assert!(!w.state().strips[1].has_fx(), "friends must not reach you late");
        w.state().strips[1].choose_app("game");
        let duck = w.at("App 2", "duck").center();
        w.click(duck);
        assert!(w.state().strips[2].s.duck);
        // Now it is two buttons: Me on the right, Auto-duck on the left.
        let both = w.at("App 2", "duck");
        w.click(both.right_center() - vec2(12.0, 0.0));
        assert!(w.state().strips[2].s.duck && w.state().strips[2].s.duck_me);
        let ducks = |w: &Screen, friends, you| w.state().strips[2].ducks(friends, you);
        assert!(ducks(&w, true, false) && ducks(&w, false, true) && !ducks(&w, false, false));
        w.click(both.right_center() - vec2(12.0, 0.0));
        assert!(!w.state().strips[2].s.duck_me && !ducks(&w, false, true) && ducks(&w, true, false));
        w.click(both.left_center() + vec2(12.0, 0.0));
        assert!(!w.state().strips[2].s.duck);
        w.click(duck);
        assert!(w.state().strips[2].s.duck);

        let pad = w.at(EFFECTS, "pad");
        w.drag(pad.center(), vec2(300.0, -300.0)); // past the corner
        let fx = w.state().mic().s.fx;
        assert_eq!((fx.tone_x, fx.echo), (1.0, 1.0));

        w.state().files = vec!["a.wav".into()];
        let (record, play) = (w.at("File", "record").center(), w.at("File", "play").center());
        w.sent();
        w.click(record);
        w.click(play);
        assert!(matches!(w.sent()[..], [Cmd::Record(true), Cmd::Play(true)]));
    }

    #[test]
    fn numbers_can_be_typed_and_no_tooltip_covers_them() {
        for (text, want) in [("85", Some(85.0)), (" 85 % ", Some(85.0)), ("6,5", Some(6.5)), ("\u{668}\u{665}", Some(85.0)), ("", None), ("loud", None), ("nan", None), ("inf", None)] {
            assert_eq!(typed_number(text), want, "{text}");
        }
        let mut w = Screen::new(state());
        let typing = |w: &mut Screen, at: Pos2, text: &str, end: Key| {
            w.click(at);
            w.frame(vec![Event::Text(text.into())]); // replaces the old number
            w.key(end, Modifiers::NONE);
        };
        let (app, mic) = (w.at("App 1", "fader"), w.at("Mic", "fader"));
        let foot = |r: Rect| r.center_bottom() - vec2(0.0, 8.0);
        typing(&mut w, foot(app), "42%", Key::Enter);
        let strip = w.state().strips[1].clone();
        assert_eq!((strip.s.volume, strip.chosen), (0.42, true));
        typing(&mut w, foot(app), "70", Key::Escape);
        assert_eq!(w.state().strips[1].s.volume, 0.42, "Esc keeps the old value");
        typing(&mut w, foot(app), "900", Key::Enter);
        assert_eq!(w.state().strips[1].s.volume, 1.0, "an app ends at 100%");
        typing(&mut w, foot(mic), "250", Key::Enter);
        assert_eq!(w.state().mic().s.volume, 2.5);
        let gate = w.at(EFFECTS, "gate");
        typing(&mut w, gate.center_top() + vec2(0.0, 8.0), "6.5", Key::Enter);
        assert_eq!(w.state().mic().s.fx.gate, 6.5);
        // A click elsewhere takes the number too.
        w.click(foot(app));
        w.frame(vec![Event::Text("30".into())]);
        w.click(gate.center_top() - vec2(0.0, 3.0));
        assert_eq!(w.state().strips[1].s.volume, 0.3);

        // The tooltip is above the cursor and never on the number, also with little room.
        let tooltip = |w: &mut Screen| {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, w.size)), time: Some(w.time), ..Default::default() };
            let app = &mut w.app;
            let mut out = w.ctx.run_ui(input, |ui| app.draw(ui));
            out.textures_delta.clear();
            out.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().contains("click the number to type") => Some(t.visual_bounding_rect().expand(5.0)),
                _ => None,
            })
        };
        let line = 20.0;
        let (duck, on) = (w.at("App 1", "ducklevel"), vec2(-7.0, 0.0));
        let (fader_number, gate_number) = (|r: Rect| r.with_min_y(r.bottom() - line), |r: Rect| r.with_max_y(r.top() + line));
        w.state().strips[1].s.duck = true;
        for (at, number) in [
            (app.center() + on, fader_number(app)),
            (app.center_top() + on + vec2(0.0, 12.0), fader_number(app)),
            (app.center_bottom() + on - vec2(0.0, 34.0), fader_number(app)),
            (mic.center() + on, fader_number(mic)),
            (foot(app), fader_number(app)),
            (gate.center_bottom() - vec2(0.0, 8.0), gate_number(gate)),
            (gate.center_top() + vec2(0.0, 8.0), gate_number(gate)),
            (duck.center_bottom() - vec2(0.0, 6.0), gate_number(duck)),
        ] {
            w.frame(vec![Event::PointerMoved(at)]);
            w.wait();
            w.wait();
            let tip = tooltip(&mut w).unwrap_or_else(|| panic!("no tooltip at {at:?}"));
            assert!(tip.bottom() < at.y && !tip.intersects(number), "{tip:?} at {at:?}, number {number:?}");
        }
        // It goes away when the mouse button is pressed, and stays away during the drag.
        let at = app.center() + on;
        w.frame(vec![Event::PointerMoved(at)]);
        w.wait();
        w.wait();
        assert!(tooltip(&mut w).is_some());
        w.button(at, PointerButton::Primary, true);
        for i in 0..40 {
            w.frame(vec![Event::PointerMoved(at + vec2(0.0, i as f32 / 4.0))]);
            assert!(tooltip(&mut w).is_none(), "covers the fader while dragging");
        }
        w.wait();
        assert!(tooltip(&mut w).is_none(), "mouse held still");
        w.button(at, PointerButton::Primary, false);
    }

    #[test]
    fn strips_are_added_renamed_moved_hidden_and_removed() {
        let mut w = Screen::new(state());
        let add = w.at(TOP_BAR, "addstrip").center();
        w.click(add);
        let size = layout::extent(&layout::default(&w.state(), false), 8.0);
        w.size = size;
        w.wait();
        let titles = |w: &Screen| w.state().strips.iter().map(|s| s.title.clone()).collect::<Vec<_>>().join(",");
        assert_eq!(titles(&w), "Mic,App 1,App 2,App 3,File");

        let name = w.at("App 2", NAME).center();
        w.click_with(name, PointerButton::Primary);
        w.click_with(name, PointerButton::Primary); // opens Rename with the whole name selected
        w.wait();
        w.frame(vec![Event::Text("\u{623}\u{63a}\u{627}\u{646}\u{64a}".into())]);
        w.key(Key::Enter, Modifiers::NONE);
        assert_eq!(titles(&w), "Mic,App 1,\u{623}\u{63a}\u{627}\u{646}\u{64a},App 3,File");

        let edit = w.at(TOP_BAR, "editstrips").center();
        w.click(edit);
        let row = w.at("App 1", "editrow");
        w.click(row.right_center() - vec2(8.0, 0.0));
        assert_eq!(titles(&w), "Mic,\u{623}\u{63a}\u{627}\u{646}\u{64a},App 1,App 3,File");
        let name = w.at("App 3", NAME).center();
        w.click_with(name, PointerButton::Secondary);
        w.wait();
        w.click(name + vec2(30.0, 16.0)); // Hide, the first line
        assert_eq!(w.state().ui.hidden, ["App 3"]);

        let id = w.state().strips[2].id;
        w.app.remove("App 1", id);
        w.wait();
        w.key(Key::Enter, Modifiers::NONE);
        assert_eq!(titles(&w), "Mic,\u{623}\u{63a}\u{627}\u{646}\u{64a},App 3,File");
        let id = w.state().strips[2].id;
        w.app.remove("App 3", id);
        w.wait();
        w.key(Key::Escape, Modifiers::NONE);
        assert_eq!(w.state().strips.len(), 4, "Esc changes nothing");
    }

    #[test]
    fn nothing_jumps_while_the_window_gets_its_new_size() {
        let mut s = state();
        s.ui.scale = 0.889; // sizes that are not whole pixels
        let mut w = Screen::new(s);
        w.size = w.app.asked.round();
        w.app.hold = Instant::now(); // the window has settled
        w.wait();
        // Where the name of the first card is drawn, and how big.
        let name = |w: &mut Screen| {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, w.size)), time: Some(w.time), ..Default::default() };
            let app = &mut w.app;
            let mut out = w.ctx.run_ui(input, |ui| app.draw(ui));
            out.textures_delta.clear();
            let found = out.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == EFFECTS => Some((t.pos, t.galley.size())),
                _ => None,
            });
            found.unwrap()
        };
        let before = name(&mut w);
        for folded in [true, false] {
            let old = w.size;
            w.state().ui.soundboard_folded = folded;
            for _ in 0..3 {
                assert_eq!(name(&mut w), before, "old window size, folded: {folded}");
            }
            assert_ne!(w.app.asked, old, "asks for a new size");
            w.size = w.app.asked.round();
            assert_eq!(name(&mut w), before, "new window size, folded: {folded}");
            w.app.hold = Instant::now();
            assert_eq!(name(&mut w), before, "a moment later, folded: {folded}");
        }
    }

    #[test]
    fn buttons_fade_and_the_soundboard_slides_but_the_window_grows_once() {
        for time in [0.12, 0.0] {
            let mut st = state();
            st.ui.soundboard_folded = true;
            let mut w = Screen::new(st);
            w.ctx.all_styles_mut(|s| s.animation_time = time); // 0 = animations are off in Windows
            w.wait();
            let mute = w.at("Mic", "mute");
            let mut glow = vec![];
            for _ in 0..12 {
                w.time += 0.016;
                let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, w.size)), time: Some(w.time), events: vec![Event::PointerMoved(mute.center())], ..Default::default() };
                let app = &mut w.app;
                let mut out = w.ctx.run_ui(input, |ui| app.draw(ui));
                out.textures_delta.clear();
                let last = out.shapes.iter().rev().find_map(|s| match &s.shape {
                    Shape::Rect(r) if r.rect.center().distance(mute.center()) < 1.0 && r.fill.r() == r.fill.a() => Some(r.fill.a()),
                    _ => None,
                });
                glow.push(last.unwrap_or(0));
            }
            assert!(glow.is_sorted() && glow.last() == Some(&16), "{glow:?}");
            assert_eq!(glow.iter().any(|g| (1..16).contains(g)), time > 0.0, "{glow:?}");

            let old = w.app.asked;
            w.state().ui.soundboard_folded = false;
            w.frame(vec![]);
            let (new, first) = (w.app.asked, w.app.board);
            assert_ne!(new, old);
            assert_eq!(first < 1.0, time > 0.0, "{first}");
            for _ in 0..20 {
                w.frame(vec![]);
                assert_eq!(w.app.asked, new, "one step");
            }
            assert_eq!(w.app.board, 1.0);

            // Me slides in beside Auto-duck, and out again.
            let duck = w.at("App 2", "duck");
            for on in [true, false] {
                w.click_with(duck.left_center() + vec2(12.0, 0.0), PointerButton::Primary);
                let mut places = vec![];
                for _ in 0..20 {
                    w.time += 0.016;
                    let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, w.size)), time: Some(w.time), ..Default::default() };
                    let app = &mut w.app;
                    let mut out = w.ctx.run_ui(input, |ui| app.draw(ui));
                    out.textures_delta.clear();
                    places.extend(out.shapes.iter().find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == "Me" => Some(t.pos.x),
                        _ => None,
                    }));
                }
                let steps = places.windows(2).map(|p| p[1] - p[0]).filter(|d| d.abs() > 0.01).collect::<Vec<_>>();
                assert!(steps.iter().all(|d| (*d < 0.0) == on), "one way: {places:?}");
                assert_eq!(steps.len() > 3, time > 0.0, "{places:?}");
                assert_eq!(places.len() == 20, on, "gone when off: {places:?}");
                w.wait();
            }
        }
    }

    #[test]
    fn hotkeys_come_back_when_you_leave_the_box_for_new_keys() {
        let mut s = state();
        (s.ui.hotkey_modifiers, s.ui.hotkey_key) = (3, 56);
        let mut w = Screen::new(s);
        w.app.ask_keys(0, "");
        w.app.drop_key_box(false);
        assert!(w.app.dialog.is_some() && config::lock(&sys::KEYS).is_empty());
        w.app.drop_key_box(true);
        assert!(w.app.dialog.is_none());
        assert_eq!(config::lock(&sys::KEYS)[0], (3, 56));
    }

    #[test]
    fn a_theme_shows_at_once_and_cancel_takes_it_back() {
        let mut s = Screen::new(state());
        let (open, purple) = (Some(("Purple".to_string(), 200.0, 1.0)), colors().accent);
        let dialog = || Dialog { title: "Theme".into(), cancel: "Cancel", theme: open.clone(), ..Dialog::note("") };
        for keep in [false, true] {
            s.app.dialog = Some(dialog());
            s.wait();
            s.state().ui.theme = "Rose".into(); // as a click on it does
            s.wait();
            assert_ne!(colors().accent, purple);
            s.key(if keep { Key::Enter } else { Key::Escape }, Modifiers::NONE); // Enter: OK has the focus
            s.wait();
            assert!(s.app.dialog.is_none());
            assert_eq!(s.state().ui.theme, if keep { "Rose" } else { "Purple" });
            assert_eq!(colors().accent == purple, !keep);
        }
    }

    #[test]
    fn layouts_are_edited_undone_saved_and_reset() {
        let mut w = Screen::new(state());
        {
            let shared = w.app.shared.clone();
            w.app.edit_default(&mut shared.state());
        }
        w.size += vec2(200.0, 200.0);
        w.wait();
        let pieces = |w: &Screen| current(&mut w.state()).unwrap().pieces.clone();
        let find = |w: &Screen, strip: &str, kind: &str| pieces(w).into_iter().find(|p| p.strip == strip && p.kind == kind).map(|p| p.rect());
        let before = pieces(&w);
        let row = vec2(0.0, 40.0); // the row with Layout, Done, Undo

        let mute = find(&w, "App 1", "mute").unwrap();
        w.drag(mute.center() + row, vec2(40.0, 80.0));
        let moved = find(&w, "App 1", "mute").unwrap();
        assert!((moved.min - mute.min - vec2(40.0, 80.0)).length() < 9.0, "{mute} {moved}");
        assert_eq!(pieces(&w).iter().zip(&before).filter(|p| p.0 != p.1).count(), 1, "only that piece");
        w.drag(moved.max + row - vec2(3.0, 3.0), vec2(24.0, 0.0));
        assert!(find(&w, "App 1", "mute").unwrap().width() > mute.width() + 10.0);
        w.key(Key::Z, Modifiers::CTRL);
        w.key(Key::Z, Modifiers::CTRL);
        assert_eq!(pieces(&w), before, "both steps undone");

        let name = find(&w, "App 1", NAME).unwrap(); // moves the whole strip
        w.drag(name.center() + row, vec2(0.0, 40.0));
        let strip = before.iter().filter(|p| p.strip == "App 1").count();
        assert_eq!(pieces(&w).iter().zip(&before).filter(|p| p.0 != p.1).count(), strip);
        w.click(name.min + row + vec2(7.0, 47.0)); // x on the name: hides only the name
        assert_eq!(pieces(&w).len(), before.len() - 1);

        let shared = w.app.shared.clone();
        w.app.done(&w.ctx.clone(), &mut shared.state(), Then::SaveAsNew, "Mine");
        w.wait();
        assert_eq!(w.state().ui.layout.as_deref(), Some("Mine"));
        assert_eq!(pieces(&w).len(), before.len() - 1);
        assert!(w.state().ui.edited_default.is_none(), "Default is back to its original look");
        for kind in ["layouts", "editlayout"] {
            let old = before.iter().find(|p| p.strip == TOP_BAR && p.kind == kind).unwrap().rect();
            assert_eq!(find(&w, TOP_BAR, kind), Some(old), "{kind} stays where it was");
        }
        // Another window size zooms an own layout, as it does Default.
        let normal = w.app.natural;
        w.app.hold = Instant::now(); // the window has settled
        for zoom in [1.5, 0.7] {
            w.size = normal * zoom;
            w.wait();
            let on = |w: &Screen| w.state().mic().s.mute;
            let was = on(&w);
            let mute = find(&w, "Mic", "mute").unwrap().center();
            w.click((mute.to_vec2() * zoom).to_pos2());
            assert_ne!(on(&w), was, "Mute is not at its zoomed place, {zoom}");
        }
        w.size = normal;
        w.wait();
        w.click(find(&w, TOP_BAR, "editlayout").unwrap().center()); // no row above the pieces any more
        assert!(w.app.editing);
        assert_eq!(w.app.asked.y, normal.y + 40.0);
        w.app.set_editing(false, &mut shared.state());
        w.wait();
        assert_eq!(w.app.asked, normal);

        // Done, after the window was made bigger while editing: the layout keeps its size.
        w.app.set_editing(true, &mut shared.state());
        w.wait();
        let big = Rect::from_min_size(Pos2::ZERO, w.size + vec2(200.0, 150.0));
        let before_done = current(&mut w.state()).unwrap().scale;
        w.app.set_editing(false, &mut shared.state());
        w.app.remember(&w.ctx.clone(), big, (0, 0), &mut shared.state());
        assert_eq!(current(&mut w.state()).unwrap().scale, before_done);
        w.wait();
        assert_eq!(w.app.asked, normal);

        // While editing a zoomed layout, a piece follows the mouse.
        current(&mut w.state()).unwrap().scale = 2.0;
        w.app.set_editing(true, &mut shared.state());
        w.app.first = true;
        w.wait();
        let k = w.app.scale;
        w.size = w.app.asked;
        w.wait();
        let mute = find(&w, "Mic", "mute").unwrap();
        w.drag((mute.center().to_vec2() * k).to_pos2() + row, vec2(40.0, 0.0) * k);
        let moved = find(&w, "Mic", "mute").unwrap().min - mute.min;
        assert!((moved - vec2(40.0, 0.0)).length() < 9.0, "{moved} at {k}");
        w.app.set_editing(false, &mut shared.state());
        w.app.done(&w.ctx.clone(), &mut shared.state(), Then::NewLayout, "mine");
        assert!(w.app.dialog.take().is_some_and(|d| d.text.contains("already")));
        w.app.done(&w.ctx.clone(), &mut shared.state(), Then::DeleteLayout, "");
        w.wait();
        let ui = w.state().ui.clone();
        assert_eq!((ui.layout, ui.layouts.unwrap().len()), (None, 0));
    }
}
