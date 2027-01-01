//! Own layouts: loose pieces that can be moved, resized and hidden. The same rules as CustomLayout.cs.
use crate::config::{EFFECTS, Kind, Layout, Piece, State, TOP_BAR};
use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

pub const CARD: &str = "card"; // these two move the whole strip
pub const NAME: &str = "name";
const GRID: f32 = 4.0;
const GAP: f32 = 4.0;
const CELL: Vec2 = vec2(88.0, 196.0);

fn snap(v: f32) -> f32 {
    (v / GRID).round_ties_even() * GRID
}

impl Piece {
    pub fn new(strip: &str, kind: &str, r: Rect) -> Self {
        let mut p = Self { strip: strip.into(), kind: kind.into(), ..Default::default() };
        p.set(r);
        p
    }
    pub fn rect(&self) -> Rect {
        Rect::from_min_size(pos2(self.x as f32, self.y as f32), vec2(self.w as f32, self.h as f32))
    }
    pub fn set(&mut self, r: Rect) {
        (self.x, self.y, self.w, self.h) = (r.min.x as f64, r.min.y as f64, r.width() as f64, r.height() as f64);
    }
}

fn at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

/// Name, fader and Mute.
pub fn cell(strip: &str, x: f32, y: f32) -> Vec<Piece> {
    [
        (CARD, at(x, y, CELL.x, CELL.y)),
        (NAME, at(x + 12.0, y + 4.0, CELL.x - 24.0, 20.0)),
        ("fader", at(x + 4.0, y + 28.0, CELL.x - 8.0, 132.0)),
        ("mute", at(x + 8.0, y + 164.0, CELL.x - 16.0, 28.0)),
    ]
    .map(|(kind, r)| Piece::new(strip, kind, r))
    .into()
}

/// A strip that was just added needs its app picker too.
pub fn new_strip(strip: &str) -> Vec<Piece> {
    let mut pieces = cell(strip, 0.0, 0.0);
    pieces[0].h += 36.0;
    pieces[3].y += 36.0;
    pieces.push(Piece::new(strip, "app", at(4.0, 164.0, CELL.x - 8.0, 32.0)));
    pieces
}

/// Every strip small, three in a row: fits a narrow window.
pub fn starter<'a>(name: &str, strips: impl Iterator<Item = &'a str>) -> Layout {
    let pieces: Vec<_> = strips.enumerate().flat_map(|(i, s)| cell(s, GAP + (i % 3) as f32 * (CELL.x + GAP), GAP + (i / 3) as f32 * (CELL.y + GAP))).collect();
    Layout { name: name.into(), pieces, ..Default::default() }
}

/// Moves boxes together, never past the left or top edge.
pub fn moved(boxes: &[Rect], by: Vec2) -> Vec<Rect> {
    let least = |f: fn(&Rect) -> f32| boxes.iter().map(f).fold(f32::MAX, f32::min);
    let by = vec2(snap(by.x).max(-least(|b| b.min.x)), snap(by.y).max(-least(|b| b.min.y)));
    boxes.iter().map(|b| b.translate(by)).collect()
}

/// Resizes the first box by its lower right corner; the others scale along inside it.
pub fn resized(boxes: &[Rect], by: Vec2) -> Vec<Rect> {
    let from = boxes[0];
    let least = if boxes.len() > 1 { 40.0f32 } else { 16.0 };
    let f = vec2(least.max(snap(from.width() + by.x)), least.max(snap(from.height() + by.y))) / from.size();
    boxes
        .iter()
        .map(|b| {
            let corner = (b.min - from.min) * f;
            at(snap(from.min.x + corner.x), snap(from.min.y + corner.y), snap(b.width() * f.x).max(8.0), snap(b.height() * f.y).max(8.0))
        })
        .collect()
}

/// The first empty place for something this big, from the top left; below everything if the width is full.
pub fn free_spot(pieces: &[Piece], size: Vec2, width: f32) -> Pos2 {
    let bottom = pieces.iter().map(|p| p.rect().max.y).fold(0.0, f32::max);
    let mut y = GAP;
    while y < bottom {
        let mut x = GAP;
        while x == GAP || x + size.x + GAP <= width {
            let spot = Rect::from_min_size(pos2(x, y), size);
            if !pieces.iter().any(|p| p.rect().intersects(spot)) {
                return spot.min;
            }
            x += GRID;
        }
        y += GRID;
    }
    pos2(GAP, snap(bottom) + GAP)
}

/// Above an own layout: Layout, Done, Undo... Always there while editing; else only if the layout has no such buttons itself.
pub const ROW: f32 = 40.0;
pub fn needs_row(pieces: &[Piece], editing: bool) -> bool {
    editing || !["layouts", "editlayout"].iter().all(|k| pieces.iter().any(|p| p.strip == TOP_BAR && p.kind == *k))
}

/// Cards first, so everything else is drawn on them.
pub fn order(pieces: &[Piece]) -> Vec<usize> {
    let (mut cards, others): (Vec<_>, Vec<_>) = (0..pieces.len()).partition(|i| pieces[*i].kind == CARD);
    cards.extend(others);
    cards
}

/// The size a window needs for these pieces at 100%, with the same edge on every side.
pub fn natural(pieces: &[Piece], row: f32) -> Vec2 {
    let edge = pieces.iter().map(|p| p.x as f32).fold(8.0, f32::min).max(4.0);
    (extent(pieces, edge) + vec2(0.0, row)).max(vec2(200.0, 100.0))
}

pub fn scale(l: &Layout) -> f32 {
    if l.scale > 0.0 { l.scale as f32 } else { 1.0 }
}

// ---- The soundboard in an own layout folds as in Default. The layout always keeps the sounds' places ----

const SOUNDS: [(&str, f32); 4] = [("sound1", 40.0), ("sound2", 40.0), ("sound3", 40.0), ("soundvolume", 44.0)]; // with the heights in Default

fn is_sound(p: &Piece) -> bool {
    SOUNDS.iter().any(|s| s.0 == p.kind)
}

pub fn has_sounds(pieces: &[Piece]) -> bool {
    pieces.iter().any(is_sound)
}

/// Without the title there is no arrow to bring the sounds back, so they stay.
pub fn is_folded(l: &Layout) -> bool {
    l.folded && l.pieces.iter().any(|p| p.kind == "soundtitle")
}

/// The strips that end at the same height as the mic's: these get lower and higher together. With that height, and the space below their last piece.
fn row_of_mic(pieces: &[Piece]) -> Option<(Vec<String>, f32, f32)> {
    let mic = &pieces.iter().find(|p| p.kind == "soundtitle")?.strip;
    let end = pieces.iter().find(|p| p.kind == CARD && p.strip == *mic)?.rect().max.y;
    let row: Vec<_> = pieces.iter().filter(|p| p.kind == CARD && (p.rect().max.y - end).abs() < GRID).map(|p| p.strip.clone()).collect();
    let space = end - lowest(pieces, &row);
    Some((row, end, space))
}

fn lowest(pieces: &[Piece], row: &[String]) -> f32 {
    pieces.iter().filter(|p| p.kind != CARD && row.contains(&p.strip)).map(|p| p.rect().max.y).fold(0.0, f32::max)
}

/// Makes the strips next to the mic this much higher, and moves what is below them.
fn grow(pieces: &mut [Piece], row: &[String], end: f32, by: f32) {
    for p in pieces {
        if p.kind == CARD && row.contains(&p.strip) {
            p.h += by as f64;
        } else if p.y as f32 >= end {
            p.y += by as f64;
        }
    }
}

/// The pieces while the soundboard is folded.
pub fn fold(pieces: &[Piece]) -> Vec<Piece> {
    let mut left: Vec<_> = pieces.iter().filter(|p| !is_sound(p)).cloned().collect();
    let Some((row, end, space)) = row_of_mic(pieces) else { return left };
    let beside = left.iter().any(|p| p.kind == CARD && !row.contains(&p.strip) && p.rect().min.y < end && p.rect().max.y > end);
    let less = if beside { 0.0 } else { (end - space - lowest(&left, &row)).max(0.0) };
    grow(&mut left, &row, end, -less);
    left
}

/// For a layout without the sounds: puts them below their title, as in Default.
pub fn add_sounds(pieces: &mut Vec<Piece>) {
    let Some(title) = pieces.iter().find(|p| p.kind == "soundtitle").cloned() else { return };
    let place = row_of_mic(pieces);
    let (t, k) = (title.rect(), title.h as f32 / 24.0);
    let high = SOUNDS.iter().map(|s| (s.1 + 6.0) * k).sum::<f32>();
    pieces.iter_mut().filter(|p| p.kind != CARD && p.strip == title.strip && p.rect().min.y >= t.max.y).for_each(|p| p.y += high as f64);
    let mut y = t.max.y + 6.0 * k;
    let mut new = vec![];
    for (kind, h) in SOUNDS {
        new.push(Piece::new(&title.strip, kind, at(t.min.x, y.round(), t.width(), (h * k).round())));
        y += (h + 6.0) * k;
    }
    if let Some((row, end, space)) = place {
        let more = (lowest(&new, &row).max(lowest(pieces, &row)) + space - end).max(0.0);
        // The mic's own pieces are in place already; only what lies below the strips moves.
        let (mut own, mut others): (Vec<_>, Vec<_>) = pieces.drain(..).partition(|p| p.kind != CARD && row.contains(&p.strip));
        grow(&mut others, &row, end, more);
        pieces.append(&mut others);
        pieces.append(&mut own);
    }
    pieces.append(&mut new);
}

/// Everything a strip can show: kind, name in the + Add menu, normal size.
pub fn kinds(owner: Option<Kind>, title: &str) -> Vec<(&'static str, &'static str, f32, f32)> {
    let common = [(CARD, "Background", 88.0, 196.0), (NAME, "Name", 64.0, 20.0), ("fader", "Fader", 80.0, 132.0), ("mute", "Mute", 72.0, 28.0)];
    let sends = [("send", "Send to Mic", 108.0, 28.0), ("stream", "Send to Stream", 124.0, 28.0), ("streamlevel", "Stream level", 120.0, 44.0)];
    match owner {
        Some(Kind::Mic) => [&common[..], &[("mic", "Mic picker", 120.0, 32.0), ("listen", "Listen", 92.0, 28.0), ("soundtitle", "Soundboard title", 120.0, 22.0),
            ("sound1", "Sound 1", 120.0, 28.0), ("sound2", "Sound 2", 120.0, 28.0), ("sound3", "Sound 3", 120.0, 28.0), ("soundvolume", "Soundboard volume", 120.0, 44.0)]].concat(),
        Some(Kind::App) => [&common[..], &[("app", "App picker", 120.0, 32.0)], &sends, &[("fx", "FX", 34.0, 28.0), ("duck", "Auto-duck", 92.0, 28.0), ("ducklevel", "Duck level", 120.0, 44.0)]].concat(),
        Some(Kind::File) => [&common[..], &sends, &[("file", "File name", 120.0, 40.0), ("record", "Record", 120.0, 28.0), ("play", "Play / Stop", 100.0, 28.0),
            ("choose", "Choose file", 100.0, 28.0), ("recordings", "See recordings", 120.0, 28.0)]].concat(),
        None if title == TOP_BAR => vec![("start", "Start with Windows", 140.0, 28.0), ("output", "Mixer sound to", 292.0, 30.0), ("streamout", "Stream sound to", 224.0, 30.0),
            ("addstrip", "+ Add strip", 92.0, 28.0), ("more", "More", 72.0, 28.0), ("layouts", "Layout", 78.0, 28.0), ("editlayout", "Edit layout", 84.0, 28.0)],
        None if title == EFFECTS => vec![common[0], common[1], ("preset", "Preset", 120.0, 28.0), ("pad", "Tone and echo pad", 160.0, 100.0), ("gate", "Gate", 120.0, 44.0), ("comp", "Comp", 120.0, 44.0),
            ("clarity", "Clarity", 120.0, 44.0), ("delay", "Delay", 120.0, 44.0), ("noise", "Noise removal", 120.0, 28.0), ("strength", "Noise removal strength", 120.0, 44.0)],
        None => vec![],
    }
}

/// The font size of a piece in an own layout: its text grows and shrinks with it.
pub fn font(p: &Piece, normal: (f32, f32)) -> f32 {
    let scale = (p.w as f32 / normal.0).min(p.h as f32 / normal.1);
    14.0 * if p.kind == "fader" { scale.sqrt() } else { scale }.clamp(0.6, 2.5) // fader: only its small percent text
}

/// The Default layout at 100%. The window draws it from these pieces, and "Edit Default" starts from the same ones.
pub fn default(state: &State, editing_strips: bool) -> Vec<Piece> {
    let ui = &state.ui;
    let mut made: Vec<Piece> = vec![];
    let mut left = 8.0;
    let mut bottom = 0f32;
    let mut column = |owner: &str, width: f32, kinds: &[&str]| {
        let card = made.len();
        made.push(Piece::new(owner, CARD, at(left, 0.0, width, 0.0)));
        let mut y = 8.0;
        for &kind in kinds {
            if kind == "fx" {
                made.push(Piece::new(owner, kind, at(left + width - 43.0, y - 130.0, 34.0, 28.0))); // beside the fader above it
                continue;
            }
            let h = match kind {
                NAME | "soundtitle" => 24.0,
                "fader" => 200.0,
                "pad" => 120.0,
                "file" | "sound1" | "sound2" | "sound3" => 40.0,
                "gate" | "comp" | "clarity" | "delay" | "strength" | "streamlevel" | "ducklevel" | "soundvolume" => 44.0,
                _ => 32.0,
            };
            made.push(Piece::new(owner, kind, at(left + 8.0, y, width - 16.0, h)));
            y += if kind == "file" { 32.0 } else { h } + 6.0; // as high as an app picker: the faders line up
        }
        bottom = bottom.max(y + 2.0);
        left += width + 8.0;
        card
    };
    let mut cards = vec![];
    let shown = |title: &str| !ui.hidden.iter().any(|h| h == title);
    if shown(EFFECTS) {
        cards.push(column(EFFECTS, 214.0, &[NAME, "preset", "pad", "gate", "comp", "clarity", "delay", "noise", "strength"]));
    }
    let stream: &[&str] = if state.stream.is_empty() { &[] } else { &["stream", "streamlevel"] };
    for s in state.strips.iter().filter(|s| shown(&s.title)) {
        let sounds: &[&str] = if ui.soundboard_folded { &[] } else { &["sound1", "sound2", "sound3", "soundvolume"] };
        cards.push(column(&s.title, 140.0, &match s.kind {
            Kind::Mic => [&[NAME, "mic", "fader", "mute", "listen", "soundtitle"], sounds].concat(),
            Kind::App => [&[NAME, if editing_strips { "editrow" } else { "app" }, "fader"][..], if s.is_discord() { &[] } else { &["fx"] }, &["mute", "send"], stream, &["duck", "ducklevel"]].concat(),
            Kind::File => [&[NAME, "file", "fader", "mute", "send"], stream, &["record", "play", "choose", "recordings"]].concat(),
        }));
    }
    for card in cards {
        made[card].h = bottom as f64;
    }

    // The top bar goes above, in as many rows as the strips' width needs.
    let hidden = format!("Hidden ({}) \u{25be}", ui.hidden.len());
    let mut bar = vec![("start", 146.0), ("output", 306.0), ("streamout", 236.0), ("addstrip", 100.0), ("editstrips", 90.0), ("more", 76.0), ("layouts", 84.0)];
    if !ui.hidden.is_empty() {
        bar.push(("hidden", 14.0 + 7.5 * hidden.len() as f32));
    }
    if state.update.is_some() {
        bar.push(("update", 206.0));
    }
    if state.shared_cable {
        bar.push(("warning", 290.0));
    }
    let width = left.max(484.0);
    let (mut x, mut y) = (8.0, 4.0);
    let mut top = vec![];
    for (kind, w) in bar {
        if x > 8.0 && x + w + 8.0 > width {
            (x, y) = (8.0, y + 36.0);
        }
        top.push(Piece::new(TOP_BAR, kind, at(x, y, w, 32.0)));
        x += w + 8.0;
    }
    for p in &mut made {
        p.y += (y + 40.0) as f64;
    }
    made.extend(top);
    made
}

/// The size of everything, with the small edge around it.
pub fn extent(pieces: &[Piece], edge: f32) -> Vec2 {
    pieces.iter().fold(Vec2::ZERO, |v, p| v.max(p.rect().max.to_vec2())) + Vec2::splat(edge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_soundboard_folds_like_in_default() {
        let mut state = State::default();
        state.strips.clear();
        for (id, (kind, title)) in [(Kind::Mic, "Mic"), (Kind::App, "Game"), (Kind::File, "File")].into_iter().enumerate() {
            state.strips.push(crate::config::Strip { id: id as u64, kind, title: title.into(), s: Default::default(), listen: false, chosen: false, level: 0.0 });
        }
        let open = default(&state, false);
        state.ui.soundboard_folded = true;
        let shut = default(&state, false);
        let sort = |mut p: Vec<Piece>| {
            p.sort_by(|a, b| (&a.strip, &a.kind).cmp(&(&b.strip, &b.kind)));
            p
        };
        assert!(extent(&shut, 8.0).y < extent(&open, 8.0).y);
        assert_eq!(sort(fold(&open)), sort(shut.clone()), "looks as Default does");
        let mut again = shut; // saved while folded: the sounds were not in it
        add_sounds(&mut again);
        assert_eq!(sort(again), sort(open.clone()));

        let mut l = Layout { pieces: open, folded: true, ..Default::default() };
        assert!(is_folded(&l));
        l.pieces.retain(|p| p.kind != "soundtitle");
        assert!(!is_folded(&l), "no arrow: the sounds stay");
    }

    #[test]
    fn the_same_rules_as_the_original() {
        let one = at(4.0, 8.0, 40.0, 40.0);
        assert_eq!(moved(&[one], vec2(-100.0, 5.0)), [at(0.0, 12.0, 40.0, 40.0)], "a piece must stop at the edge");
        assert_eq!(resized(&[one], vec2(-100.0, 9.0)), [at(4.0, 8.0, 16.0, 48.0)], "smallest piece");
        assert_eq!(resized(&[one, at(24.0, 28.0, 20.0, 20.0)], vec2(40.0, 40.0))[1], at(44.0, 48.0, 40.0, 40.0), "pieces scale with their strip");
        let made = starter("x", ["a", "b", "c", "d"].into_iter());
        assert_eq!(free_spot(&made.pieces, CELL, 288.0), pos2(GAP + CELL.x + GAP, GAP + CELL.y + GAP), "free spot beside the last strip");
    }
}
