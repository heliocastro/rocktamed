// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The instrument window: the screen the tracker switches to for managing instruments, one slot at
//! a time, with a keyboard along the bottom that plays the slot being edited.
//!
//! A sampled slot gets a sample editor in the manner of OctaMED's: the waveform, a range selected
//! by dragging across it, cut, copy, paste and delete of the range, and the loop. Only mono 8- and
//! 16-bit PCM is cut; stereo, multi-octave and synthetic samples are shown and keep their settings
//! editable, but their data is left alone.

use eframe::egui;
use rocktamed::mmd::{Instrument, Sample, SampleData};

use super::sidecar::Dest;
#[cfg(feature = "sf2")]
use super::sidecar::Tone;
use super::Editor;

/// What a MIDI slot plays through, as the window offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Nothing,
    Plugin,
    Device,
    Sloop,
}

/// Which of the two screens the editor shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Tracker,
    Instruments,
}

/// What the instrument window keeps between frames.
#[derive(Default)]
pub struct Window {
    pub screen: Screen,
    /// The frames selected, start before end, and where the drag making it began.
    pub selection: Option<(usize, usize)>,
    anchor: Option<usize>,
    /// The loop end being dragged on the waveform, if one is.
    grab: Option<End>,
    /// An edit changed what the keyboard plays; the stream is reopened once the mouse is up.
    #[cfg(feature = "audio")]
    pub restart: bool,
    /// The SLOOP panel's page (0 Sound, 1 Tracks, 2 LIVE), and the track it asked the device to
    /// select, until the device says it has.
    #[cfg(feature = "midi-output")]
    pub sloop_page: u8,
    #[cfg(feature = "midi-output")]
    pub sloop_selecting: Option<u8>,
    /// When the LIVE state was last asked for; whether the Tracks page asked for the pans and
    /// preset names; whether the LIVE page's fill is held.
    #[cfg(feature = "midi-output")]
    pub sloop_polled: Option<std::time::Instant>,
    #[cfg(feature = "midi-output")]
    pub sloop_asked: bool,
    #[cfg(feature = "midi-output")]
    pub sloop_fill: bool,
    /// The patch the list last scrolled to, so it scrolls once per patch and not every frame.
    #[cfg(feature = "sf2")]
    shown_patch: Option<(usize, u8, u8)>,
    /// What was last cut or copied: 8- or 16-bit PCM, converted on paste into the other.
    clipboard: Option<SampleData>,
    /// The key the mouse holds down on the on-screen keyboard.
    mouse_key: Option<u8>,
    /// Computer keys held down, and the MIDI key each one plays.
    pub held: Vec<(egui::Key, u8)>,
}

/// An end of the loop, as the waveform lets it be dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Start,
    End,
}

/// The width and height of a knob with its value and label.
#[cfg(any(feature = "sf2", feature = "midi-output"))]
pub(super) const KNOB: f32 = 68.0;
#[cfg(any(feature = "sf2", feature = "midi-output"))]
pub(super) const KNOB_HEIGHT: f32 = 96.0;

/// The height of the velocity curve, and so of the row its knobs sit in.
#[cfg(feature = "sf2")]
const CURVE_HEIGHT: f32 = 110.0;

/// The width of every box in the SoundFont panel, so they stack in one even column.
#[cfg(feature = "sf2")]
const BOX: f32 = 440.0;

/// A titled box, as the plugin groups its controls, with an on/off switch before the title when
/// `on` is given. Every box is [`BOX`] wide and stacked under the last, each on its own muted
/// background — a track colour, `color`, laid over the panel — so they are told apart at a
/// glance; its text is the theme's strong colour, which the track colours are checked to carry.
#[cfg(feature = "sf2")]
fn group(
    ui: &mut egui::Ui,
    title: &str,
    color: u8,
    on: Option<&mut bool>,
    body: impl FnOnce(&mut egui::Ui, bool),
) {
    sized_group(ui, BOX, title, color, on, body);
}

/// [`group`], `width` wide.
#[cfg(any(feature = "sf2", feature = "midi-output"))]
pub(super) fn sized_group(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    color: u8,
    on: Option<&mut bool>,
    body: impl FnOnce(&mut egui::Ui, bool),
) {
    let fill = super::tint(
        ui.visuals().panel_fill,
        super::TRACK_COLORS[color as usize % super::TRACK_COLORS.len()].1,
    );
    egui::Frame::group(ui.style()).fill(fill).show(ui, |ui| {
        // Down, whatever the parent's direction: the title, then what is in the box. A box in a
        // row of boxes would otherwise lay its title and contents side by side.
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(width);
            let visuals = ui.visuals_mut();
            visuals.override_text_color = Some(visuals.strong_text_color());
            // The widgets' own fill would sink into the tint: the theme's extreme background —
            // near black when dark, white when light — stands off it either way.
            let well = visuals.extreme_bg_color;
            visuals.widgets.inactive.bg_fill = well;
            visuals.widgets.inactive.weak_bg_fill = well;
            let enabled = ui
                .horizontal(|ui| {
                    let enabled = match on {
                        Some(on) => {
                            switch(ui, on);
                            *on
                        }
                        None => true,
                    };
                    ui.label(egui::RichText::new(title).strong());
                    enabled
                })
                .inner;
            ui.add_enabled_ui(enabled, |ui| body(ui, enabled));
        });
    });
}

/// An on/off switch, as the plugin's group titles have.
#[cfg(any(feature = "sf2", feature = "midi-output"))]
pub(super) fn switch(ui: &mut egui::Ui, on: &mut bool) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(30.0, 16.0), egui::Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let visuals = ui.visuals();
    let track = if *on {
        visuals.selection.bg_fill
    } else {
        visuals.widgets.inactive.bg_fill
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, track);
    let x = if *on {
        rect.right() - 8.0
    } else {
        rect.left() + 8.0
    };
    painter.circle_filled(egui::pos2(x, rect.center().y), 6.0, egui::Color32::WHITE);
}

/// A knob: drag up or down to turn it, with its value written under it, editable, and a label.
/// True when it moved.
#[cfg(feature = "sf2")]
fn knob(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    decimals: usize,
    suffix: &str,
    label: &str,
) -> bool {
    let (r, suffix) = (range.clone(), suffix.to_string());
    show_knob(ui, value, range, label, move |ui, v| {
        ui.add(
            egui::DragValue::new(v)
                .range(r)
                .fixed_decimals(decimals)
                .suffix(suffix),
        );
    })
}

/// [`knob`] with its value written as `show` writes it: a device's own way of showing a value,
/// "LP 40%" or "1/16", rather than the number under it.
#[cfg(feature = "midi-output")]
pub(super) fn named_knob(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
    show: impl Fn(f64) -> String + 'static,
) -> bool {
    let r = range.clone();
    show_knob(ui, value, range, label, move |ui, v| {
        ui.add(
            egui::DragValue::new(v)
                .range(r)
                .custom_formatter(move |n, _| show(n)),
        );
    })
}

/// The dial both knobs draw, with `field` under it for the value.
#[cfg(any(feature = "sf2", feature = "midi-output"))]
fn show_knob(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
    field: impl FnOnce(&mut egui::Ui, &mut f32),
) -> bool {
    let (lo, hi) = (*range.start(), *range.end());
    let before = *value;
    // A fixed footprint, so knobs in a row line up whatever their label.
    ui.allocate_ui_with_layout(
        egui::vec2(KNOB, KNOB_HEIGHT),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.set_width(KNOB);
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::drag());
            if response.dragged() {
                *value = (*value - response.drag_delta().y * (hi - lo) / 150.0).clamp(lo, hi);
            }
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            let painter = ui.painter_at(rect.expand(2.0));
            let centre = rect.center();
            let radius = rect.width() / 2.0 - 4.0;
            let at = |t: f32| {
                // From the bottom left round over the top to the bottom right: 270 degrees.
                let angle = std::f32::consts::PI * (0.75 + 1.5 * t);
                centre + radius * egui::vec2(angle.cos(), angle.sin())
            };
            let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
                (0..=32)
                    .map(|i| at(from + (to - from) * i as f32 / 32.0))
                    .collect()
            };
            let visuals = ui.visuals();
            let t = ((*value - lo) / (hi - lo).max(f32::EPSILON)).clamp(0.0, 1.0);
            painter.add(egui::Shape::line(
                arc(0.0, 1.0),
                egui::Stroke::new(6.0, visuals.widgets.inactive.bg_fill),
            ));
            painter.add(egui::Shape::line(
                arc(0.0, t),
                egui::Stroke::new(6.0, visuals.selection.bg_fill),
            ));
            painter.circle_filled(at(t), 6.0, egui::Color32::WHITE);
            field(ui, value);
            ui.label(label);
        },
    );
    *value != before
}

/// A row of controls centred in the box. egui lays a row out from the left, so the row's width is
/// measured as it is drawn and kept, and the next frame starts it half the spare width in; the
/// first frame of a new row is drawn from the left and asks for the next one.
#[cfg(feature = "sf2")]
fn centered(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let id = ui.id().with(id);
    let known: Option<f32> = ui.ctx().data(|d| d.get_temp(id));
    ui.horizontal_top(|ui| {
        ui.add_space(((ui.available_width() - known.unwrap_or(0.0)) / 2.0).max(0.0));
        let width = ui.horizontal_top(add).response.rect.width();
        if known != Some(width) {
            ui.ctx().data_mut(|d| d.insert_temp(id, width));
            ui.ctx().request_repaint();
        }
    });
}

/// [`knob`] for a setting kept as a whole percentage.
#[cfg(feature = "sf2")]
fn percent_knob(ui: &mut egui::Ui, value: &mut u8, label: &str) {
    let mut v = *value as f32;
    if knob(ui, &mut v, 0.0..=100.0, 0, "", label) {
        *value = v.round() as u8;
    }
}

/// The velocity curve, drawn as velocity in against velocity out.
#[cfg(feature = "sf2")]
fn velocity_curve(ui: &mut egui::Ui, curve: i8, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let points: Vec<egui::Pos2> = (0..=127u8)
        .step_by(4)
        .chain([127])
        .map(|v| {
            let out = rocktamed::tone::curve(v, curve) as f32 / 127.0;
            egui::pos2(
                rect.left() + v as f32 / 127.0 * rect.width(),
                rect.bottom() - out * rect.height(),
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, ui.visuals().selection.bg_fill),
    ));
}

/// Note names, for the tonality and the temperament's keys.
#[cfg(feature = "sf2")]
const NOTES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// One octave of keys with what the temperament does to each, in cents, as the plugin draws it:
/// the black keys' above the white keys'.
#[cfg(feature = "sf2")]
fn temperament_keys(ui: &mut egui::Ui, temperament: u8, tonality: u8) {
    let offsets = rocktamed::tone::TEMPERAMENTS
        .get(temperament as usize)
        .map_or([0.0; 12], |t| t.1);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(252.0, 52.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let white = rect.width() / 7.0;
    let font = egui::FontId::proportional(10.0);
    let whites = [0usize, 2, 4, 5, 7, 9, 11];
    let blacks = [(1usize, 0usize), (3, 1), (6, 3), (8, 4), (10, 5)];
    let cents = |class: usize| offsets[(class + 12 - tonality as usize % 12) % 12];
    let text = |c: f32| {
        if c == 0.0 {
            "0".to_string()
        } else {
            format!("{c:+.1}")
        }
    };
    for (i, class) in whites.iter().enumerate() {
        let r = egui::Rect::from_min_size(
            egui::pos2(rect.left() + i as f32 * white, rect.top()),
            egui::vec2(white - 1.0, rect.height()),
        );
        painter.rect_filled(r, 2.0, egui::Color32::from_gray(235));
        painter.text(
            egui::pos2(r.center().x, r.bottom() - 8.0),
            egui::Align2::CENTER_CENTER,
            text(cents(*class)),
            font.clone(),
            egui::Color32::from_gray(40),
        );
    }
    for (class, after) in blacks {
        let r = egui::Rect::from_min_size(
            egui::pos2(rect.left() + (after as f32 + 0.6) * white, rect.top()),
            egui::vec2(white * 0.8, rect.height() * 0.55),
        );
        painter.rect_filled(r, 2.0, egui::Color32::from_gray(30));
        painter.text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            text(cents(class)),
            font.clone(),
            egui::Color32::from_gray(230),
        );
    }
}

/// Frames of a sample the editor can cut, or none: mono 8- or 16-bit PCM only.
pub fn frames(sample: &Sample) -> Option<usize> {
    if sample.stereo {
        return None;
    }
    match &sample.data {
        SampleData::Pcm8(d) => Some(d.len()),
        SampleData::Pcm16(d) => Some(d.len()),
        _ => None,
    }
}

/// Frames to one loop word, whatever the sample's width: a looped 16-bit sample's loop points
/// count two frames to the word as well (docs/src/re/29-original-verification.md).
const FRAMES_PER_WORD: usize = 2;

/// The frames `a..b` of a sample, as a clipboard holds them.
pub fn copy(data: &SampleData, (a, b): (usize, usize)) -> Option<SampleData> {
    match data {
        SampleData::Pcm8(d) => Some(SampleData::Pcm8(d.get(a..b)?.to_vec())),
        SampleData::Pcm16(d) => Some(SampleData::Pcm16(d.get(a..b)?.to_vec())),
        _ => None,
    }
}

/// Replace the frames `a..b` with `with` (empty to delete, `a == b` to insert), converting
/// between 8 and 16 bits as needed, and keep the loop on the same sound: shifted when the edit is
/// before it, stretched when it is inside it, dropped when it cuts across an end. False, and
/// nothing changed, for a sample that is not plain PCM or a range past its end.
pub fn splice(
    data: &mut SampleData,
    instrument: &mut Instrument,
    (a, b): (usize, usize),
    with: &SampleData,
) -> bool {
    let inserted = match (&mut *data, with) {
        (SampleData::Pcm8(d), SampleData::Pcm8(w)) if a <= b && b <= d.len() => {
            d.splice(a..b, w.iter().copied());
            w.len()
        }
        (SampleData::Pcm8(d), SampleData::Pcm16(w)) if a <= b && b <= d.len() => {
            d.splice(a..b, w.iter().map(|v| (v >> 8) as i8));
            w.len()
        }
        (SampleData::Pcm16(d), SampleData::Pcm16(w)) if a <= b && b <= d.len() => {
            d.splice(a..b, w.iter().copied());
            w.len()
        }
        (SampleData::Pcm16(d), SampleData::Pcm8(w)) if a <= b && b <= d.len() => {
            d.splice(a..b, w.iter().map(|v| (*v as i16) << 8));
            w.len()
        }
        _ => return false,
    };
    if instrument.loop_len > 1 {
        let per = FRAMES_PER_WORD;
        let start = instrument.loop_start as usize * per;
        let end = start + instrument.loop_len as usize * per;
        let delta = inserted as isize - (b - a) as isize;
        let words = |frames: isize| u16::try_from(frames / per as isize).ok();
        let moved = if b <= start {
            words(start as isize + delta).map(|s| (s, instrument.loop_len))
        } else if a >= end {
            Some((instrument.loop_start, instrument.loop_len))
        } else if a >= start && b <= end {
            words((end - start) as isize + delta).map(|l| (instrument.loop_start, l))
        } else {
            None
        };
        match moved {
            Some((s, l)) if l > 1 => (instrument.loop_start, instrument.loop_len) = (s, l),
            _ => (instrument.loop_start, instrument.loop_len) = (0, 1),
        }
    }
    true
}

/// The MIDI key the on-screen keyboard and the piano rows start at, for the editor's octave:
/// octave 3 starts on key 48, which plays C-3.
fn base_key(octave: u8) -> u8 {
    octave
        .saturating_mul(12)
        .saturating_add(12)
        .min(127 - (KEYS - 1))
}

/// Semitone to white-key index, and whether the key is black.
const LAYOUT: [(u8, bool); 12] = [
    (0, false),
    (0, true),
    (1, false),
    (1, true),
    (2, false),
    (3, false),
    (3, true),
    (4, false),
    (4, true),
    (5, false),
    (5, true),
    (6, false),
];

/// How near a loop end, in points, the pointer has to be to drag it.
const GRAB: f32 = 6.0;

/// Three octaves and the C above them.
const KEYS: u8 = 37;

fn key_rect(rect: egui::Rect, semitone: u8) -> egui::Rect {
    let whites = (KEYS / 12 * 7 + 1) as f32;
    let w = rect.width() / whites;
    let (white, black) = LAYOUT[(semitone % 12) as usize];
    let x = rect.left() + ((semitone / 12) as f32 * 7.0 + white as f32) * w;
    if black {
        egui::Rect::from_min_size(
            egui::pos2(x + w * 0.65, rect.top()),
            egui::vec2(w * 0.7, rect.height() * 0.6),
        )
    } else {
        egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, rect.height()))
    }
}

/// The semitone under `pos`: black keys sit on top, so they are tried first.
fn key_at(rect: egui::Rect, pos: egui::Pos2) -> Option<u8> {
    let black = (0..KEYS).filter(|s| LAYOUT[(s % 12) as usize].1);
    let white = (0..KEYS).filter(|s| !LAYOUT[(s % 12) as usize].1);
    black
        .chain(white)
        .find(|s| key_rect(rect, *s).contains(pos))
}

impl Editor {
    /// Switch screens. The instrument window keeps a stream open, so its keyboard has something
    /// to play through.
    pub(super) fn show(&mut self, screen: Screen) {
        self.window.screen = screen;
        #[cfg(feature = "audio")]
        self.idle();
    }

    fn note_on(&mut self, key: u8) {
        #[cfg(feature = "audio")]
        {
            if !self.transport.is_open() {
                self.idle();
            }
            self.transport
                .screen
                .slot
                .store(self.instrument, std::sync::atomic::Ordering::Relaxed);
            self.transport.screen.note_on(key, 100);
        }
        #[cfg(not(feature = "audio"))]
        let _ = key;
    }

    fn note_off(&mut self, key: u8) {
        #[cfg(feature = "audio")]
        self.transport.screen.note_off(key);
        #[cfg(not(feature = "audio"))]
        let _ = key;
    }

    /// A key pressed or released on the computer keyboard while the instrument window shows: the
    /// piano rows play, the number keys pick the octave. True when the key was taken.
    pub(super) fn piano_key(&mut self, key: egui::Key, pressed: bool) -> bool {
        if pressed {
            if let Some(digit) = super::digit(key) {
                self.octave = digit.clamp(1, 5);
                return true;
            }
            let Some(semitone) = super::semitone(key) else {
                return false;
            };
            if self.window.held.iter().any(|(k, _)| *k == key) {
                return true;
            }
            let midi = base_key(self.octave) + semitone;
            self.window.held.push((key, midi));
            self.note_on(midi);
            true
        } else if let Some(at) = self.window.held.iter().position(|(k, _)| *k == key) {
            let (_, midi) = self.window.held.remove(at);
            self.note_off(midi);
            true
        } else {
            false
        }
    }

    /// Empty a slot: its sample, its settings and its name go, in one undo.
    pub(super) fn remove_instrument(&mut self, slot: usize) {
        let before = self.parts();
        let old = self.module.samples.get(slot).cloned().flatten();
        if let Some(sample) = self.module.samples.get_mut(slot) {
            *sample = None;
        }
        if let Some(instrument) = self.module.song.instruments.get_mut(slot) {
            *instrument = Instrument::default();
        }
        if let Some(name) = self.module.instrument_names.get_mut(slot) {
            name.clear();
        }
        self.dests.remove(&slot);
        self.tones.remove(&slot);
        self.window.selection = None;
        self.record_sample(before, None, Some((slot, old, None)));
        self.status = format!("instrument {:02X} removed", slot + 1);
        #[cfg(feature = "audio")]
        self.idle();
    }

    /// Change the current slot's sample data, with its loop, as one undo.
    fn edit_sample(
        &mut self,
        slot: usize,
        f: impl FnOnce(&mut SampleData, &mut Instrument) -> bool,
    ) {
        let before = self.parts();
        let Some(old) = self.module.samples.get(slot).cloned().flatten() else {
            return;
        };
        let mut sample = old.clone();
        let Some(instrument) = self.module.song.instruments.get_mut(slot) else {
            return;
        };
        if !f(&mut sample.data, instrument) {
            return;
        }
        self.module.samples[slot] = Some(sample.clone());
        self.record_sample(before, None, Some((slot, Some(old), Some(sample))));
        #[cfg(feature = "audio")]
        self.idle();
    }

    pub(super) fn cut(&mut self, slot: usize, delete_only: bool) {
        let Some(range) = self.window.selection else {
            return;
        };
        let mut clip = None;
        self.edit_sample(slot, |data, instrument| {
            clip = copy(data, range);
            splice(data, instrument, range, &SampleData::Pcm8(Vec::new()))
        });
        if !delete_only {
            self.window.clipboard = clip.or(self.window.clipboard.take());
        }
        self.window.selection = Some((range.0, range.0));
    }

    pub(super) fn copy_selection(&mut self, slot: usize) {
        let Some(range) = self.window.selection else {
            return;
        };
        if let Some(clip) = self
            .module
            .samples
            .get(slot)
            .and_then(Option::as_ref)
            .and_then(|s| copy(&s.data, range))
        {
            self.window.clipboard = Some(clip);
        }
    }

    /// Paste over the selection, or at its start when it is empty.
    pub(super) fn paste(&mut self, slot: usize) {
        let (Some(range), Some(clip)) = (self.window.selection, self.window.clipboard.clone())
        else {
            return;
        };
        let len = match &clip {
            SampleData::Pcm8(d) => d.len(),
            SampleData::Pcm16(d) => d.len(),
            _ => 0,
        };
        self.edit_sample(slot, |data, instrument| {
            splice(data, instrument, range, &clip)
        });
        self.window.selection = Some((range.0, range.0 + len));
    }

    /// Set a slot's settings, merging a drag into one undo per field.
    fn set_instrument(&mut self, slot: usize, field: &str, f: impl FnOnce(&mut Instrument)) {
        let before = self.parts();
        if let Some(instrument) = self.module.song.instruments.get_mut(slot) {
            f(instrument);
        }
        self.record(before, Some(format!("{field} {slot}")));
    }

    /// The list of slots, for the panel on the window's left, with add and remove above it.
    pub(super) fn instrument_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("+ sample…")
                .on_hover_text("load a sample (WAV, AIFF, IFF 8SVX/16SV or raw) into a free slot")
                .clicked()
            {
                self.pick_sample(None);
            }
            if ui
                .button("+ MIDI")
                .on_hover_text("a MIDI instrument on channel 1 in a free slot")
                .clicked()
            {
                self.add_midi();
            }
            #[cfg(feature = "sf2")]
            if ui
                .button("+ SoundFont…")
                .on_hover_text("a SoundFont instrument in a free slot: its own font and patch")
                .clicked()
            {
                match self.free_slot() {
                    Some(slot) => self.pick_font(slot, true),
                    None => self.status = "all 63 instrument slots are in use".into(),
                }
            }
            let slot = self.instrument as usize - 1;
            if ui
                .add_enabled(self.slot_used(slot), egui::Button::new("remove"))
                .on_hover_text("empty this slot: sample, settings and name")
                .clicked()
            {
                self.remove_instrument(slot);
            }
        });
        ui.separator();
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("instrument slots")
            .show(ui, |ui| {
                for i in 0..rocktamed::mmd::NUM_INSTRUMENTS {
                    let Some(settings) = self.module.song.instruments.get(i) else {
                        break;
                    };
                    let sample = self.module.samples.get(i).and_then(Option::as_ref);
                    let what = match sample {
                        _ if settings.is_midi() => {
                            let via = match self.dests.get(&i) {
                                Some(Dest::Plugin(_)) => "plug",
                                Some(Dest::Device { .. }) => "dev",
                                Some(Dest::Sloop { .. }) => "fm1",
                                Some(Dest::Font { .. }) => "sf2",
                                _ => "midi",
                            };
                            format!("{via} {:>2}", settings.midi_channel)
                        }
                        _ if matches!(self.dests.get(&i), Some(Dest::Font { .. })) => {
                            "sf2".to_string()
                        }
                        Some(sample) => super::kind(sample).to_string(),
                        None => "—".to_string(),
                    };
                    let name = self
                        .module
                        .instrument_names
                        .get(i)
                        .map_or("", String::as_str);
                    let slot = i as u8 + 1;
                    let text = egui::RichText::new(format!("{slot:02X} {what:<8} {name}"))
                        .font(egui::FontId::monospace(super::CELL - 1.0));
                    if ui.selectable_label(self.instrument == slot, text).clicked() {
                        picked = Some(slot);
                    }
                }
            });
        if let Some(slot) = picked {
            if slot != self.instrument {
                self.window.selection = None;
            }
            self.instrument = slot;
        }
    }

    fn slot_used(&self, slot: usize) -> bool {
        self.dests.contains_key(&slot)
            || self.module.samples.get(slot).is_some_and(Option::is_some)
            || self
                .module
                .song
                .instruments
                .get(slot)
                .is_some_and(|i| i.is_midi())
    }

    /// The current slot, edited.
    pub(super) fn instrument_window(&mut self, ui: &mut egui::Ui) {
        let slot = self.instrument as usize - 1;
        ui.heading(format!("Instrument {:02X}", slot + 1));
        let Some(settings) = self.module.song.instruments.get(slot).copied() else {
            ui.label("this module has no instrument table");
            return;
        };
        let sample = self.module.samples.get(slot).cloned().flatten();
        let font = match self.dests.get(&slot) {
            Some(Dest::Font {
                path,
                bank,
                program,
            }) if !settings.is_midi() => Some((path.clone(), *bank, *program)),
            _ => None,
        };
        if sample.is_none() && !settings.is_midi() && font.is_none() {
            ui.label("empty slot");
            ui.horizontal(|ui| {
                if ui.button("load sample…").clicked() {
                    self.pick_sample(Some(slot));
                }
                if ui.button("make MIDI").clicked() {
                    let before = self.parts();
                    self.take_slot(slot, 1);
                    self.record(before, None);
                }
                #[cfg(feature = "sf2")]
                if ui.button("make SoundFont…").clicked() {
                    self.pick_font(slot, true);
                }
            });
            return;
        }

        let mut name = self
            .module
            .instrument_names
            .get(slot)
            .cloned()
            .unwrap_or_default();
        if ui
            .add(
                egui::TextEdit::singleline(&mut name)
                    .hint_text("instrument name")
                    .char_limit(39)
                    .desired_width(320.0),
            )
            .changed()
        {
            let before = self.parts();
            let names = &mut self.module.instrument_names;
            if names.len() <= slot {
                names.resize(slot + 1, String::new());
            }
            names[slot] = name;
            self.record(before, Some(format!("instrument name {slot}")));
        }

        if let Some((path, bank, program)) = &font {
            #[cfg(feature = "sf2")]
            self.soundfont_panel(ui, slot, settings, path, *bank, *program);
            #[cfg(not(feature = "sf2"))]
            {
                let _ = (bank, program);
                ui.label(format!("{path}: built without sf2, so it plays nothing"));
            }
            return;
        }
        // Its panel has these.
        let on_font = matches!(self.dests.get(&slot), Some(Dest::Font { .. }));
        if settings.is_midi() && on_font && cfg!(feature = "sf2") {
            self.midi_instrument(ui, slot, settings);
            return;
        }
        ui.horizontal(|ui| {
            let mut volume = settings.volume;
            ui.label("volume");
            if ui
                .add(egui::DragValue::new(&mut volume).range(0..=64))
                .changed()
            {
                self.set_instrument(slot, "volume", |i| i.volume = volume);
            }
            let mut transpose = settings.transpose;
            ui.label("transpose");
            if ui
                .add(egui::DragValue::new(&mut transpose).range(-24..=24))
                .on_hover_text("semitones added to every note this instrument plays")
                .changed()
            {
                self.set_instrument(slot, "transpose", |i| i.transpose = transpose);
            }
        });
        ui.separator();

        if settings.is_midi() {
            self.midi_instrument(ui, slot, settings);
            return;
        }
        let Some(sample) = sample else {
            return;
        };
        self.sample_editor(ui, slot, &sample, settings);
    }

    fn sample_editor(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        sample: &Sample,
        settings: Instrument,
    ) {
        let editable = frames(sample);
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "{}{}",
                super::kind(sample),
                if sample.stereo { ", stereo" } else { "" }
            ));
            if let Some(n) = editable {
                ui.label(format!("{n} frames"));
            }
            if ui
                .button("load sample…")
                .on_hover_text("replace this slot's sample")
                .clicked()
            {
                self.pick_sample(Some(slot));
            }
        });
        let Some(n) = editable else {
            ui.label("this kind of sample is shown, not cut");
            return;
        };
        let per = FRAMES_PER_WORD;
        let selection = self.window.selection.filter(|(_, b)| *b <= n);
        let has_range = selection.is_some_and(|(a, b)| b > a);

        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(has_range, egui::Button::new("cut"))
                .clicked()
            {
                self.cut(slot, false);
            }
            if ui
                .add_enabled(has_range, egui::Button::new("copy"))
                .clicked()
            {
                self.copy_selection(slot);
            }
            if ui
                .add_enabled(
                    selection.is_some() && self.window.clipboard.is_some(),
                    egui::Button::new("paste"),
                )
                .on_hover_text("over the selection, or at its start")
                .clicked()
            {
                self.paste(slot);
            }
            if ui
                .add_enabled(has_range, egui::Button::new("delete"))
                .clicked()
            {
                self.cut(slot, true);
            }
            if ui.button("select all").clicked() {
                self.window.selection = Some((0, n));
            }
            if ui
                .add_enabled(has_range, egui::Button::new("loop selection"))
                .clicked()
            {
                if let Some((a, b)) = selection {
                    let start = u16::try_from(a / per).ok();
                    let len = u16::try_from((b - a) / per).ok();
                    match (start, len) {
                        (Some(s), Some(l)) if l > 1 => self.set_instrument(slot, "loop", |i| {
                            i.loop_start = s;
                            i.loop_len = l;
                        }),
                        _ => self.status = "the selection is too short or too long to loop".into(),
                    }
                }
            }
        });

        let words = u16::try_from(n / per).unwrap_or(u16::MAX);
        ui.horizontal(|ui| {
            let mut looped = settings.loop_len > 1;
            if ui.checkbox(&mut looped, "loop").changed() {
                self.set_instrument(slot, "loop", |i| {
                    (i.loop_start, i.loop_len) = if looped { (0, words) } else { (0, 1) };
                });
            }
            if settings.loop_len > 1 {
                let (mut start, mut len) = (settings.loop_start, settings.loop_len);
                ui.label("start");
                let a = ui.add(egui::DragValue::new(&mut start).range(0..=words.saturating_sub(2)));
                ui.label("length");
                let b = ui.add(
                    egui::DragValue::new(&mut len).range(2..=words.saturating_sub(start).max(2)),
                );
                if a.changed() || b.changed() {
                    self.set_instrument(slot, "loop", |i| {
                        i.loop_start = start;
                        i.loop_len = len;
                    });
                }
                ui.label("words");
            }
        });

        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ui.available_height().max(120.0)),
            egui::Sense::click_and_drag(),
        );
        let frame_at = |x: f32| {
            (((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * n as f32).round() as usize
        };
        let x_of = |frame: usize| rect.left() + frame as f32 / n.max(1) as f32 * rect.width();
        // The loop's ends, in words, and where they are drawn.
        let ends = (settings.loop_len > 1).then(|| {
            let start = settings.loop_start as usize;
            (start, start + settings.loop_len as usize)
        });
        let near = |x: f32| -> Option<End> {
            let (start, end) = ends?;
            let (ds, de) = ((x - x_of(start * per)).abs(), (x - x_of(end * per)).abs());
            match (ds <= GRAB, de <= GRAB) {
                (true, true) if de < ds => Some(End::End),
                (true, _) => Some(End::Start),
                (_, true) => Some(End::End),
                _ => None,
            }
        };
        if let Some(pos) = response.hover_pos() {
            if self.window.grab.is_some() || near(pos.x).is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
        }
        if response.drag_started() {
            self.window.grab = response.interact_pointer_pos().and_then(|p| near(p.x));
        }
        if let (Some(pos), Some(grab), Some((start, end))) =
            (response.interact_pointer_pos(), self.window.grab, ends)
        {
            // Snapped to words, and never shorter than the two words a loop needs.
            let word = (frame_at(pos.x) / per).min(n / per);
            let (start, end) = match grab {
                End::Start => (word.min(end.saturating_sub(2)), end),
                End::End => (start, word.max(start + 2).min(n / per)),
            };
            if let (Ok(s), Ok(l)) = (u16::try_from(start), u16::try_from(end - start)) {
                if l > 1 && (s, l) != (settings.loop_start, settings.loop_len) {
                    self.set_instrument(slot, "loop", |i| {
                        i.loop_start = s;
                        i.loop_len = l;
                    });
                }
            }
        } else if let Some(pos) = response.interact_pointer_pos() {
            let at = frame_at(pos.x);
            if response.drag_started() || response.clicked() {
                self.window.anchor = Some(at);
            }
            if let Some(anchor) = self.window.anchor {
                self.window.selection = Some((anchor.min(at), anchor.max(at)));
            }
        }
        if response.drag_stopped() {
            self.window.anchor = None;
            self.window.grab = None;
        }
        // Where the keys held on this slot are sounding in it, redrawn while they do.
        #[cfg(feature = "audio")]
        let sounding = self.transport.sounding(slot as u8 + 1);
        #[cfg(not(feature = "audio"))]
        let sounding = Vec::new();
        if !sounding.is_empty() {
            ui.ctx().request_repaint();
        }
        draw_wave(ui, rect, sample, n, self.window.selection, settings, per);
        let painter = ui.painter_at(rect);
        let play = egui::Stroke::new(1.5, egui::Color32::from_rgb(80, 200, 120));
        for frame in sounding.into_iter().filter(|f| *f <= n) {
            let x = x_of(frame);
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                play,
            );
        }
    }

    /// Set what a slot plays through, as one undo.
    pub(super) fn set_dest(&mut self, slot: usize, dest: Option<Dest>) {
        let before = self.parts();
        match dest {
            Some(dest) => self.dests.insert(slot, dest),
            None => self.dests.remove(&slot),
        };
        self.record(before, None);
    }

    /// A MIDI slot: its channel, what it plays through, and that kind's own settings.
    fn midi_instrument(&mut self, ui: &mut egui::Ui, slot: usize, settings: Instrument) {
        let mut channel = settings.midi_channel;
        ui.horizontal(|ui| {
            ui.label("MIDI channel");
            if ui
                .add(egui::DragValue::new(&mut channel).range(1..=16))
                .changed()
            {
                self.set_instrument(slot, "channel", |i| i.midi_channel = channel);
            }
        });
        let sharing: Vec<String> = self
            .module
            .song
            .instruments
            .iter()
            .enumerate()
            .filter(|(i, s)| *i != slot && s.midi_channel == channel)
            .map(|(i, _)| format!("{:02X}", i + 1))
            .collect();
        if !sharing.is_empty() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "channel {channel} is instrument {} too: what plays one channel hears both",
                    sharing.join(", ")
                ),
            );
        }

        let kind = match self.dests.get(&slot) {
            Some(Dest::Plugin(_)) => Kind::Plugin,
            Some(Dest::Device { .. } | Dest::Font { .. }) => Kind::Device,
            Some(Dest::Sloop { .. }) => Kind::Sloop,
            _ => Kind::Nothing,
        };
        let mut picked = kind;
        ui.horizontal(|ui| {
            ui.label("plays through");
            ui.selectable_value(&mut picked, Kind::Nothing, "nothing");
            ui.add_enabled_ui(cfg!(feature = "plugins"), |ui| {
                ui.selectable_value(&mut picked, Kind::Plugin, "plugin")
                    .on_disabled_hover_text("built without vst3 and clap");
            });
            ui.add_enabled_ui(cfg!(any(feature = "midi-output", feature = "sf2")), |ui| {
                ui.selectable_value(&mut picked, Kind::Device, "MIDI output")
                    .on_hover_text("a device, or a SoundFont of the song's")
                    .on_disabled_hover_text("built without midi-output and sf2");
            });
            ui.add_enabled_ui(cfg!(feature = "midi-output"), |ui| {
                ui.selectable_value(&mut picked, Kind::Sloop, "FM-1 SLOOP")
                    .on_disabled_hover_text("built without midi-output");
            });
            #[cfg(not(feature = "midi-output"))]
            ui.label(
                egui::RichText::new("(rebuild with --features midi-input to reach a device)")
                    .weak(),
            );
        });
        if picked != kind {
            match picked {
                Kind::Nothing => self.set_dest(slot, None),
                // The plugin picked last, until another is picked for this slot.
                Kind::Plugin => {
                    let last = self.settings.plugin.clone().unwrap_or_default();
                    self.set_dest(slot, Some(Dest::Plugin(last)))
                }
                Kind::Device => self.set_dest(
                    slot,
                    Some(Dest::Device {
                        port: String::new(),
                        bank: None,
                    }),
                ),
                Kind::Sloop => {
                    // The port that looks like the FM-1's, if there is one: SLOOP names it
                    // "Felucca", and macOS may keep the name the device had before.
                    #[cfg(feature = "midi-output")]
                    let port = super::midiout::ports()
                        .into_iter()
                        .find(|p| p.contains("Felucca") || p.contains("FM-1"))
                        .unwrap_or_default();
                    #[cfg(not(feature = "midi-output"))]
                    let port = String::new();
                    let before = self.parts();
                    if let Some(i) = self.module.song.instruments.get_mut(slot) {
                        // Track 1 plays on channel 1 unless SLOOP says otherwise; no program
                        // change, which would change the FM-1's sound under the editor.
                        i.midi_channel = 1;
                        i.midi_preset = 0;
                    }
                    self.dests.insert(slot, Dest::Sloop { port, track: 0 });
                    self.record(before, None);
                }
            }
        }
        ui.separator();

        match self.dests.get(&slot).cloned() {
            Some(Dest::Sloop { port, track }) => {
                #[cfg(feature = "midi-output")]
                self.sloop_panel(ui, slot, &port, track);
                #[cfg(not(feature = "midi-output"))]
                ui.label(format!(
                    "{port}, track {}: built without midi-output, so it plays nothing",
                    track + 1
                ));
            }
            Some(Dest::Font {
                path,
                bank,
                program,
            }) => {
                #[cfg(feature = "sf2")]
                if !self.midi_output(ui, slot, "", Some(&path)) {
                    self.soundfont_panel(ui, slot, settings, &path, bank, program);
                }
                #[cfg(not(feature = "sf2"))]
                {
                    let _ = (bank, program);
                    ui.label(format!("{path}: built without sf2, so it plays nothing"));
                }
            }
            Some(Dest::Device { port, bank }) => {
                #[cfg(any(feature = "midi-output", feature = "sf2"))]
                if self.midi_output(ui, slot, &port, None) {
                    return;
                }
                #[cfg(feature = "midi-output")]
                self.device_panel(ui, slot, channel, &port, bank);
                #[cfg(not(feature = "midi-output"))]
                {
                    let _ = bank;
                    ui.label(format!(
                        "{port}: built without midi-output, so it plays nothing"
                    ));
                }
            }
            Some(Dest::Plugin(_)) => {
                #[cfg(feature = "plugins")]
                self.plugin_panel(ui, slot);
                self.preset_number(ui, slot);
            }
            _ => {
                ui.label("It sends its notes, and nothing plays them yet.");
                self.preset_number(ui, slot);
            }
        }
    }

    /// The SoundFonts in the song, by path, each once: every one is a MIDI output of its own,
    /// inside the editor, with sixteen channels.
    #[cfg(feature = "sf2")]
    pub(super) fn song_fonts(&self) -> Vec<String> {
        let paths = self.dests.values().filter_map(|dest| match dest {
            Dest::Font { path, .. } => Some(path.clone()),
            _ => None,
        });
        let paths: std::collections::BTreeSet<String> = paths.collect();
        paths.into_iter().collect()
    }

    /// The output a MIDI instrument is sent to: the song's SoundFonts, then this machine's ports.
    /// It is on `port`, or on `font`. True when another was picked.
    #[cfg(any(feature = "midi-output", feature = "sf2"))]
    fn midi_output(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        port: &str,
        font: Option<&str>,
    ) -> bool {
        let file_name = |path: &str| {
            std::path::Path::new(path)
                .file_name()
                .map_or(path.to_string(), |n| n.to_string_lossy().into_owned())
        };
        let shown = match font {
            Some(path) => format!("SoundFont: {}", file_name(path)),
            None if port.is_empty() => "pick an output".into(),
            None => port.to_string(),
        };
        #[cfg(feature = "midi-output")]
        let mut picked = None;
        // A font of the song's, or one to be asked for.
        #[cfg(feature = "sf2")]
        let mut picked_font: Option<Option<String>> = None;
        ui.horizontal(|ui| {
            ui.label("output");
            egui::ComboBox::from_id_salt("midi output")
                .width(260.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    #[cfg(feature = "sf2")]
                    {
                        for path in self.song_fonts() {
                            let on = font == Some(path.as_str());
                            let name = format!("SoundFont: {}", file_name(&path));
                            let label = ui.selectable_label(on, name).on_hover_text(&path);
                            if label.clicked() && !on {
                                picked_font = Some(Some(path));
                            }
                        }
                        if ui.selectable_label(false, "add a SoundFont…").clicked() {
                            picked_font = Some(None);
                        }
                    }
                    #[cfg(all(feature = "sf2", feature = "midi-output"))]
                    ui.separator();
                    #[cfg(feature = "midi-output")]
                    {
                        // Listed as the menu opens: devices come and go.
                        let own = super::midiout::OWN;
                        if cfg!(unix)
                            && ui
                                .selectable_label(own == port, "Rocktamed, for other programs")
                                .on_hover_text(
                                    "a port of our own, for a program that listens to one",
                                )
                                .clicked()
                        {
                            picked = Some(own.to_string());
                        }
                        let ports = super::midiout::ports();
                        if ports.is_empty() {
                            ui.label("no MIDI outputs on this machine");
                        }
                        for name in ports {
                            if ui.selectable_label(name == port, &name).clicked() {
                                picked = Some(name);
                            }
                        }
                    }
                });
        });
        #[cfg(feature = "midi-output")]
        if let Some(port) = picked {
            let bank = match self.dests.get(&slot) {
                Some(Dest::Device { bank, .. }) => *bank,
                _ => None,
            };
            self.set_dest(slot, Some(Dest::Device { port, bank }));
            return true;
        }
        #[cfg(feature = "sf2")]
        if let Some(font) = picked_font {
            match font {
                Some(path) => self.use_font(slot, path, false),
                None => self.pick_font(slot, false),
            }
            return true;
        }
        false
    }

    /// A MIDI instrument played by a device: the bank selected before each
    /// program change, the preset, and a button that sends the patch to the device now, so it can
    /// be heard before a note asks for it.
    #[cfg(feature = "midi-output")]
    fn device_panel(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        channel: u8,
        port: &str,
        bank: Option<u8>,
    ) {
        let route = self.midi_route(slot);
        if !port.is_empty() {
            match self.port(port).map(|p| p.midi2) {
                None => {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("{port} is not there: plug it in, or pick another"),
                    );
                }
                Some(true) if !route.midi1 => {
                    ui.weak(format!("MIDI 2.0, group {}", route.group + 1));
                }
                Some(_) => {
                    ui.weak("MIDI 1.0");
                }
            }
        }
        let mut selected = bank.is_some();
        let mut value = bank.unwrap_or(0);
        let changed = ui
            .horizontal(|ui| {
                let a = ui
                    .checkbox(&mut selected, "bank select")
                    .on_hover_text(
                        "send controller 0 before each program change: MED sends none, and most \
                         devices keep their own bank otherwise",
                    )
                    .changed();
                let b = ui
                    .add_enabled(selected, egui::DragValue::new(&mut value).range(0..=127))
                    .changed();
                a || b
            })
            .inner;
        if changed {
            let bank = selected.then_some(value);
            self.set_dest(
                slot,
                Some(Dest::Device {
                    port: port.to_string(),
                    bank,
                }),
            );
        }
        self.preset_number(ui, slot);
        let preset = self.preset(slot);
        if ui
            .add_enabled(
                !port.is_empty() && preset != 0,
                egui::Button::new("send patch"),
            )
            .on_hover_text("send the bank and program to the device now")
            .clicked()
        {
            let bank = selected.then_some(value);
            if let Some(device) = self.port(port) {
                device.patch(route, channel - 1, bank, (preset - 1) as u8);
            }
        }
        ui.label(
            egui::RichText::new(
                "The song sends the program itself, before the instrument's first note, as \
                 OctaMED does.",
            )
            .weak(),
        );
    }

    /// Ask for a SoundFont for `slot`, at the font's first patch. `fresh` makes the slot a new
    /// SoundFont instrument — full volume, no transpose, named after the patch; otherwise it
    /// only changes the font a SoundFont slot plays. One undo either way.
    #[cfg(feature = "sf2")]
    pub(super) fn pick_font(&mut self, slot: usize, fresh: bool) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("SoundFont", &["sf2", "SF2", "sf3", "SF3"])
            .pick_file()
        else {
            return;
        };
        self.use_font(slot, super::sidecar::absolute(&path), fresh);
    }

    /// [`Editor::pick_font`] for a font already chosen, from the dialog or the recent list.
    #[cfg(feature = "sf2")]
    pub(super) fn use_font(&mut self, slot: usize, path: String, fresh: bool) {
        // A MIDI instrument keeps the program it sends, if the font has it.
        let instrument = self.module.song.instruments.get(slot);
        let midi = !fresh && instrument.is_some_and(|i| i.is_midi());
        let sent = self.preset(slot).checked_sub(1).filter(|_| midi);
        let Some(first) = self.font(&path).and_then(|f| {
            let same = f.presets.iter().find(|p| Some(p.program as u16) == sent);
            same.or(f.presets.first()).cloned()
        }) else {
            return;
        };
        self.settings.font_opened(&path);
        self.remember();
        let before = self.parts();
        if fresh {
            self.take_slot(slot, 0);
            let names = &mut self.module.instrument_names;
            if names.len() <= slot {
                names.resize(slot + 1, String::new());
            }
            names[slot] = first.name.chars().take(39).collect();
        }
        self.dests.insert(
            slot,
            Dest::Font {
                path,
                bank: first.bank,
                program: first.program,
            },
        );
        if midi {
            self.put_preset(slot, first.program as u16 + 1);
        }
        self.record(before, None);
    }

    /// Set a SoundFont instrument's tone; a drag is one undo.
    #[cfg(feature = "sf2")]
    fn set_tone(&mut self, slot: usize, tone: Tone) {
        let before = self.parts();
        if tone == Tone::default() {
            self.tones.remove(&slot);
        } else {
            self.tones.insert(slot, tone);
        }
        self.record(before, Some(format!("tone {slot}")));
    }

    /// Silence everything now: the stream is closed and opened again.
    #[cfg(feature = "sf2")]
    fn panic(&mut self) {
        self.transport.stop();
        self.block_only = false;
        self.idle();
    }

    /// A SoundFont instrument, laid out after Polyphone's plugin: the font, its gain and Open…
    /// across the top; the patches down the left; tuning, velocity, temperament, reverb and
    /// chorus beside them. The keyboard is the window's own, along the bottom.
    #[cfg(feature = "sf2")]
    fn soundfont_panel(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        settings: Instrument,
        path: &str,
        bank: u8,
        program: u8,
    ) {
        let tone = self.tones.get(&slot).copied().unwrap_or_default();
        let mut t = tone;
        let mut open = None;
        let mut panic = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading(
                    std::path::Path::new(path)
                        .file_name()
                        .map_or(path.into(), |n| n.to_string_lossy().into_owned()),
                );
                ui.label(egui::RichText::new(path).weak().small());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("Recent", |ui| {
                    if self.settings.recent_fonts.is_empty() {
                        ui.label("no recent SoundFonts");
                    }
                    for recent in &self.settings.recent_fonts {
                        let name = std::path::Path::new(recent)
                            .file_name()
                            .map_or(recent.clone(), |n| n.to_string_lossy().into_owned());
                        if ui.button(name).on_hover_text(recent).clicked() {
                            open = Some(Some(recent.clone()));
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("recent SoundFonts");
                if ui.button("Open…").clicked() {
                    open = Some(None);
                }
                let mut gain = t.gain as f32;
                if knob(ui, &mut gain, -40.0..=12.0, 1, " dB", "Gain") {
                    t.gain = gain.round() as i8;
                }
            });
        });
        ui.separator();

        let Some(presets) = self.font(path).map(|f| f.presets.clone()) else {
            ui.label("the font did not load: it plays nothing");
            if ui
                .button("find it…")
                .on_hover_text("say where the font is now; the patches stay as they are")
                .clicked()
            {
                self.locate_font(path);
            }
            return;
        };
        let mut picked = None;
        let mut transpose = settings.transpose;
        let mut volume = settings.volume;
        let footer = 28.0;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(260.0);
                ui.horizontal(|ui| {
                    let _ = ui.selectable_label(true, "One instrument");
                });
                egui::ScrollArea::vertical()
                    .id_salt("patches")
                    .max_height((ui.available_height() - footer).max(120.0))
                    .show(ui, |ui| {
                        for p in &presets {
                            let on = p.bank == bank && p.program == program;
                            let text = egui::RichText::new(super::label(p))
                                .font(egui::FontId::monospace(super::CELL - 1.0));
                            let response = ui.selectable_label(on, text);
                            if on && self.window.shown_patch != Some((slot, bank, program)) {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                picked = Some((p.bank, p.program));
                            }
                        }
                    });
                self.window.shown_patch = Some((slot, bank, program));
            });
            ui.vertical(|ui| {
                egui::ScrollArea::vertical().id_salt("tone").show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    group(ui, "Tuning", 0, None, |ui, _| {
                        centered(ui, "pitch", |ui| {
                            ui.label("Reference pitch A4 =");
                            let mut hz = t.pitch as f32 / 10.0;
                            let mut moved = ui
                                .add(
                                    egui::DragValue::new(&mut hz)
                                        .range(400.0..=480.0)
                                        .speed(0.1)
                                        .fixed_decimals(1)
                                        .suffix(" Hz"),
                                )
                                .changed();
                            if ui.small_button("-").clicked() {
                                hz = (hz - 0.1).max(400.0);
                                moved = true;
                            }
                            if ui.small_button("+").clicked() {
                                hz = (hz + 0.1).min(480.0);
                                moved = true;
                            }
                            if moved {
                                t.pitch = (hz * 10.0).round() as u16;
                            }
                        });
                        centered(ui, "transposition", |ui| {
                            ui.label("Transposition");
                            ui.add(egui::DragValue::new(&mut transpose).range(-24..=24))
                                .on_hover_text(
                                    "semitones added to every note this instrument plays",
                                );
                        });
                    });
                    group(ui, "Velocity", 1, None, |ui, _| {
                        // The curve takes what the two knobs leave, and they sit beside it,
                        // centred on its height.
                        // A row of the curve's height, not of all the height there is.
                        let row = egui::vec2(ui.available_width(), CURVE_HEIGHT);
                        ui.allocate_ui_with_layout(
                            row,
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                let spacing = ui.spacing().item_spacing.x;
                                let width = ui.available_width() - 2.0 * (KNOB + spacing);
                                velocity_curve(
                                    ui,
                                    t.curve,
                                    egui::vec2(width.max(96.0), CURVE_HEIGHT),
                                );
                                let mut curve = t.curve as f32;
                                if knob(ui, &mut curve, -4.0..=4.0, 0, "", "Curve") {
                                    t.curve = curve.round() as i8;
                                }
                                let mut level = volume as f32;
                                if knob(ui, &mut level, 0.0..=64.0, 0, "", "Volume") {
                                    volume = level.round() as u8;
                                }
                            },
                        );
                    });
                    group(
                        ui,
                        "Temperaments and scales",
                        5,
                        Some(&mut t.temper),
                        |ui, _| {
                            centered(ui, "temperament", |ui| {
                                ui.vertical(|ui| {
                                    let names = rocktamed::tone::TEMPERAMENTS;
                                    egui::ComboBox::from_id_salt("temperament")
                                        .width(150.0)
                                        .selected_text(
                                            names[t.temperament as usize % names.len()].0,
                                        )
                                        .show_ui(ui, |ui| {
                                            for (i, (name, _)) in names.iter().enumerate() {
                                                ui.selectable_value(
                                                    &mut t.temperament,
                                                    i as u8,
                                                    *name,
                                                );
                                            }
                                        });
                                    ui.horizontal(|ui| {
                                        ui.label("Tonality");
                                        egui::ComboBox::from_id_salt("tonality")
                                            .width(48.0)
                                            .selected_text(NOTES[t.tonality as usize % 12])
                                            .show_ui(ui, |ui| {
                                                for (i, name) in NOTES.iter().enumerate() {
                                                    ui.selectable_value(
                                                        &mut t.tonality,
                                                        i as u8,
                                                        *name,
                                                    );
                                                }
                                            });
                                    });
                                });
                                temperament_keys(ui, t.temperament, t.tonality);
                            });
                        },
                    );
                    group(ui, "Reverb", 4, Some(&mut t.reverb), |ui, _| {
                        centered(ui, "reverb", |ui| {
                            percent_knob(ui, &mut t.reverb_level, "Level");
                            percent_knob(ui, &mut t.reverb_size, "Size");
                            percent_knob(ui, &mut t.reverb_width, "Width");
                            percent_knob(ui, &mut t.reverb_damping, "Damping");
                        });
                    });
                    group(ui, "Chorus", 2, Some(&mut t.chorus), |ui, _| {
                        centered(ui, "chorus", |ui| {
                            percent_knob(ui, &mut t.chorus_level, "Level");
                            percent_knob(ui, &mut t.chorus_depth, "Depth");
                            percent_knob(ui, &mut t.chorus_frequency, "Frequency");
                        });
                    });
                    ui.horizontal(|ui| {
                        panic = ui
                            .button("Panic")
                            .on_hover_text("silence every note now")
                            .clicked();
                        ui.label(
                        egui::RichText::new(if settings.is_midi() {
                            "A MIDI instrument: the font plays its channel."
                        } else {
                            "Not a MIDI instrument: its notes go to its own font, on no channel."
                        })
                        .weak(),
                    );
                    });
                });
            });
        });

        if let Some((bank, program)) = picked {
            let before = self.parts();
            let path = path.to_string();
            self.dests.insert(
                slot,
                Dest::Font {
                    path,
                    bank,
                    program,
                },
            );
            // The song sends a MIDI instrument's program, so it has to be the patch picked.
            if settings.is_midi() {
                self.put_preset(slot, program as u16 + 1);
            }
            self.record(before, None);
        }
        if transpose != settings.transpose {
            self.set_instrument(slot, "transpose", |i| i.transpose = transpose);
        }
        if volume != settings.volume {
            self.set_instrument(slot, "volume", |i| i.volume = volume);
        }
        if t != tone {
            self.set_tone(slot, t);
        }
        match open {
            Some(None) => self.pick_font(slot, false),
            Some(Some(recent)) => self.use_font(slot, recent, false),
            None => {}
        }
        if panic {
            self.panic();
        }
    }

    /// The preset as a number, for a slot with no font to name it from: 1 to 128, the program
    /// change sent being one less.
    fn preset_number(&mut self, ui: &mut egui::Ui, slot: usize) {
        let mut preset = self.preset(slot);
        let was = preset;
        ui.horizontal(|ui| {
            ui.label("preset");
            ui.add(egui::DragValue::new(&mut preset).range(0..=128));
        });
        if preset != was && !self.set_preset(slot, preset) {
            self.status = format!("preset {preset} does not fit in this module");
        }
    }

    /// Three octaves from the editor's octave, played with the mouse.
    pub(super) fn virtual_keyboard(&mut self, ui: &mut egui::Ui) {
        let base = base_key(self.octave);
        ui.horizontal(|ui| {
            ui.label(format!("octave {}", self.octave));
            if ui.small_button("−").clicked() {
                self.octave = self.octave.saturating_sub(1).max(1);
            }
            if ui.small_button("+").clicked() {
                self.octave = (self.octave + 1).min(5);
            }
            ui.label("ZSXDCVGBHNJM and QWERTYU play it; the number keys pick the octave");
            #[cfg(not(feature = "audio"))]
            ui.label("— built without audio, so nothing sounds");
        });
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 64.0),
            egui::Sense::click_and_drag(),
        );
        let under = response
            .is_pointer_button_down_on()
            .then(|| response.interact_pointer_pos())
            .flatten()
            .and_then(|p| key_at(rect, p))
            .map(|s| base + s);
        if under != self.window.mouse_key {
            if let Some(old) = self.window.mouse_key.take() {
                self.note_off(old);
            }
            if let Some(new) = under {
                self.note_on(new);
                self.window.mouse_key = Some(new);
            }
        }
        let down = |s: u8| {
            let key = base + s;
            self.window.mouse_key == Some(key) || self.window.held.iter().any(|(_, k)| *k == key)
        };
        let painter = ui.painter_at(rect);
        let accent = ui.visuals().selection.bg_fill;
        let edge = egui::Stroke::new(1.0, egui::Color32::DARK_GRAY);
        for black in [false, true] {
            for s in (0..KEYS).filter(|s| LAYOUT[(s % 12) as usize].1 == black) {
                let r = key_rect(rect, s);
                let fill = match (down(s), black) {
                    (true, _) => accent,
                    (false, true) => egui::Color32::from_gray(30),
                    (false, false) => egui::Color32::from_gray(230),
                };
                painter.rect_filled(r, 2.0, fill);
                painter.rect_stroke(r, 2.0, edge, egui::StrokeKind::Inside);
            }
        }
    }
}

fn draw_wave(
    ui: &egui::Ui,
    rect: egui::Rect,
    sample: &Sample,
    n: usize,
    selection: Option<(usize, usize)>,
    settings: Instrument,
    per: usize,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
    let x_of = |frame: usize| rect.left() + frame as f32 / n.max(1) as f32 * rect.width();
    if let Some((a, b)) = selection {
        let fill = ui.visuals().selection.bg_fill.gamma_multiply(0.5);
        let r = egui::Rect::from_x_y_ranges(x_of(a)..=x_of(b).max(x_of(a) + 1.0), rect.y_range());
        painter.rect_filled(r, 0.0, fill);
    }
    let mid = rect.center().y;
    let half = rect.height() / 2.0;
    painter.line_segment(
        [egui::pos2(rect.left(), mid), egui::pos2(rect.right(), mid)],
        egui::Stroke::new(1.0, egui::Color32::from_gray(70)),
    );
    let level = |i: usize| -> f32 {
        match &sample.data {
            SampleData::Pcm8(d) => d[i] as f32 / 128.0,
            SampleData::Pcm16(d) => d[i] as f32 / 32768.0,
            _ => 0.0,
        }
    };
    let stroke = egui::Stroke::new(1.0, ui.visuals().text_color());
    let columns = rect.width().max(1.0) as usize;
    if n > 0 {
        for x in 0..columns {
            let a = x * n / columns;
            let b = ((x + 1) * n / columns).max(a + 1).min(n);
            if a >= n {
                break;
            }
            let (lo, hi) = (a..b)
                .map(level)
                .fold((1.0f32, -1.0f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let px = rect.left() + x as f32 + 0.5;
            painter.line_segment(
                [
                    egui::pos2(px, mid - hi * half),
                    egui::pos2(px, mid - lo * half + 0.5),
                ],
                stroke,
            );
        }
    }
    if settings.loop_len > 1 {
        let start = settings.loop_start as usize * per;
        let end = start + settings.loop_len as usize * per;
        let loop_stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(230, 160, 40));
        for frame in [start, end.min(n)] {
            let x = x_of(frame);
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                loop_stroke,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looped(start: u16, len: u16) -> Instrument {
        Instrument {
            loop_start: start,
            loop_len: len,
            ..Instrument::default()
        }
    }

    fn pcm8(d: &[i8]) -> SampleData {
        SampleData::Pcm8(d.to_vec())
    }

    #[test]
    fn a_cut_and_a_paste_put_the_sample_back() {
        let mut data = pcm8(&[1, 2, 3, 4, 5, 6]);
        let mut instrument = looped(0, 1);
        let clip = copy(&data, (2, 4)).unwrap();
        assert!(splice(&mut data, &mut instrument, (2, 4), &pcm8(&[])));
        assert_eq!(data, pcm8(&[1, 2, 5, 6]));
        assert!(splice(&mut data, &mut instrument, (2, 2), &clip));
        assert_eq!(data, pcm8(&[1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn a_paste_converts_between_8_and_16_bits() {
        let mut data = SampleData::Pcm16(vec![0, 0]);
        let mut instrument = looped(0, 1);
        splice(&mut data, &mut instrument, (1, 1), &pcm8(&[-128, 64]));
        assert_eq!(data, SampleData::Pcm16(vec![0, -32768, 16384, 0]));
        let mut data = pcm8(&[0]);
        splice(
            &mut data,
            &mut instrument,
            (0, 1),
            &SampleData::Pcm16(vec![0x4000]),
        );
        assert_eq!(data, pcm8(&[0x40]));
    }

    #[test]
    fn a_range_past_the_end_changes_nothing() {
        let mut data = pcm8(&[1, 2]);
        let mut instrument = looped(0, 1);
        assert!(!splice(&mut data, &mut instrument, (1, 3), &pcm8(&[])));
        assert_eq!(data, pcm8(&[1, 2]));
    }

    /// The loop is in words, two frames of 8-bit: frames 4..12 are start 2, length 4.
    #[test]
    fn the_loop_follows_the_sound_it_was_on() {
        let sixteen = pcm8(&[0; 16]);
        let edit = |range, with: &[i8]| {
            let mut data = sixteen.clone();
            let mut instrument = looped(2, 4);
            splice(&mut data, &mut instrument, range, &pcm8(with));
            (instrument.loop_start, instrument.loop_len)
        };
        assert_eq!(edit((0, 2), &[]), (1, 4), "cut before it: moved back");
        assert_eq!(edit((0, 0), &[0, 0]), (3, 4), "pasted before it: moved on");
        assert_eq!(edit((14, 16), &[]), (2, 4), "cut after it: untouched");
        assert_eq!(edit((6, 8), &[]), (2, 3), "cut inside it: shorter");
        assert_eq!(edit((2, 6), &[]), (0, 1), "cut across its start: gone");
        assert_eq!(edit((4, 12), &[]), (0, 1), "cut whole: gone");
    }

    #[test]
    fn the_keyboard_starts_on_the_octave_and_hits_black_keys_first() {
        assert_eq!(base_key(3), 48, "C-3 is MIDI key 48");
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(220.0, 60.0));
        // White keys are 10 wide; C# sits over the C/D edge, in the top part only.
        assert_eq!(key_at(rect, egui::pos2(10.0, 10.0)), Some(1));
        assert_eq!(key_at(rect, egui::pos2(12.0, 50.0)), Some(2), "below it, D");
        assert_eq!(key_at(rect, egui::pos2(2.0, 50.0)), Some(0));
        assert_eq!(key_at(rect, egui::pos2(215.0, 50.0)), Some(36), "the top C");
    }
}
