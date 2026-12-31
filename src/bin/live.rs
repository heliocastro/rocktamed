// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rocktamed Live: the pad player. A main grid of pads played from the computer keyboard, the
//! pointer or (later) a MIDI pad grid, two setup modules open at the right whose pads and the
//! samples of a local sample pool are dragged into it. See `docs/src/dev/live.md`.

#[path = "live/audio.rs"]
mod audio;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, StrokeKind};
use rocktamed::live::{
    self, Assign, Command, Group, Pad, PoolEntry, Settings, SourcePad, PADS, SETUPS,
};
use rocktamed::mmd::Module;

const BG: Color32 = Color32::from_rgb(15, 17, 21);
const PANEL: Color32 = Color32::from_rgb(24, 27, 33);
const CARD: Color32 = Color32::from_rgb(32, 36, 43);
const LINE: Color32 = Color32::from_rgb(55, 61, 72);
const TEXT: Color32 = Color32::from_rgb(233, 235, 239);
const DIM: Color32 = Color32::from_rgb(143, 150, 162);
const ACCENT: Color32 = Color32::from_rgb(232, 117, 48);

fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn tint(base: Color32, [r, g, b]: [u8; 3], t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(mix(base.r(), r), mix(base.g(), g), mix(base.b(), b))
}

fn tag_color(tag: &str) -> [u8; 3] {
    match tag {
        "A" => [82, 136, 142],
        "B" => [134, 104, 146],
        _ => [104, 140, 110],
    }
}

fn source_color(assign: &Assign) -> [u8; 3] {
    tag_color(assign.tag())
}

/// What is being dragged from a setup card or the sample pool toward a main pad.
#[derive(Clone)]
struct DragItem {
    assign: Assign,
    label: String,
    sub: String,
}

/// A pad held down: waiting to tell a tap from a long press, or gating a sample.
struct Press {
    pad: usize,
    started: f64,
    block: bool,
    long_fired: bool,
}

struct LiveApp {
    settings: Settings,
    settings_path: Option<PathBuf>,
    modules: [Option<Module>; SETUPS],
    sources: [Vec<SourcePad>; SETUPS],
    audio: Option<audio::Playing>,
    status: String,
    search: String,
    selected: Option<usize>,
    dragging: Option<DragItem>,
    press: Option<Press>,
    pad_rects: [Rect; PADS],
    /// Data of the pool samples the main grid uses, read again when the engine is rebuilt.
    samples: Vec<(String, Vec<f32>)>,
    /// Generation of the last pad configuration built for the running engine, and the copies the
    /// window keeps so the audio thread never frees a bank.
    config_gen: u64,
    held: Vec<(u64, Arc<live::Config>)>,
    /// The starting BPM of the first module loaded, shown when no block plays.
    bpm: Option<f32>,
    /// The pool sample picked in the browser, for its key editor.
    selected_sample: Option<String>,
}

impl LiveApp {
    fn new(settings_path: Option<PathBuf>) -> Self {
        let settings = settings_path
            .as_ref()
            .map(|p| Settings::load(p))
            .unwrap_or_default();
        let mut app = LiveApp {
            settings,
            settings_path,
            modules: [None, None],
            sources: [Vec::new(), Vec::new()],
            audio: None,
            status: String::new(),
            search: String::new(),
            selected: None,
            dragging: None,
            press: None,
            pad_rects: [Rect::ZERO; PADS],
            samples: Vec::new(),
            config_gen: 0,
            held: Vec::new(),
            bpm: None,
            selected_sample: None,
        };
        for i in 0..SETUPS {
            if let Some(path) = app.settings.setups[i].clone() {
                app.load_module(i, path, false);
            }
        }
        app.rebuild_audio();
        app
    }

    fn save(&mut self) {
        if let Some(path) = &self.settings_path {
            if let Err(e) = self.settings.store(path) {
                self.status = format!("cannot save settings: {e}");
            }
        }
    }

    fn load_module(&mut self, setup: usize, path: String, rebuild: bool) {
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("cannot read {path}: {e}");
                return;
            }
        };
        match rocktamed::load::song(&bytes) {
            Ok(song) => {
                if self.bpm.is_none() {
                    self.bpm = Some(rocktamed::replay::bpm(&song.module).round());
                }
                self.sources[setup] = live::source_pads(&song.module, setup as u8);
                self.modules[setup] = Some(song.module);
                self.settings.setups[setup] = Some(path.clone());
                self.status = format!("setup {} loaded {path}", if setup == 0 { "A" } else { "B" });
                self.save();
                if rebuild {
                    self.rebuild_audio();
                }
            }
            Err(e) => self.status = format!("{path}: {e}"),
        }
    }

    fn unload_module(&mut self, setup: usize) {
        if self.running(setup) > 0 {
            self.status =
                "stop its pads first: a setup with pads running cannot be unloaded".into();
            return;
        }
        self.modules[setup] = None;
        self.sources[setup].clear();
        self.settings.setups[setup] = None;
        self.status = format!("setup {} unloaded", if setup == 0 { "A" } else { "B" });
        self.save();
        self.rebuild_audio();
    }

    /// How many pads of setup `setup` are sounding or queued right now.
    fn running(&self, setup: usize) -> u32 {
        let Some(audio) = &self.audio else {
            return 0;
        };
        let m = &audio.meters;
        let cell = if setup == 0 {
            &m.running_a
        } else {
            &m.running_b
        };
        cell.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn push(&self, cmd: Command) {
        if let Some(audio) = &self.audio {
            audio.ring.push(cmd);
        }
    }

    /// Read the pool samples the main grid uses that are not read yet.
    fn ensure_samples(&mut self) {
        let mut needed: Vec<String> = Vec::new();
        for pad in &self.settings.pads {
            if let Some(Assign::LiveSample { path, .. }) = &pad.assign {
                if !self.samples.iter().any(|(p, _)| p == path) && !needed.contains(path) {
                    needed.push(path.clone());
                }
            }
        }
        for path in needed {
            match live::read_sample(std::path::Path::new(&path)) {
                Ok(data) => self.samples.push((path, data)),
                Err(e) => self.status = e,
            }
        }
    }

    /// Read the pool samples the main grid uses, and (re)open the audio output with an engine
    /// built for the current setups, pads and samples.
    fn rebuild_audio(&mut self) {
        self.audio = None;
        self.ensure_samples();
        self.held.clear();
        self.config_gen = 0;
        let bpm = self.bpm.map(|b| b.round().clamp(20.0, 400.0) as u16);
        match audio::start(
            self.modules.clone(),
            &self.settings.pads,
            &self.samples,
            bpm,
        ) {
            Ok(playing) => {
                self.audio = Some(playing);
            }
            Err(e) => {
                self.audio = None;
                if self.status.is_empty() {
                    self.status = e;
                }
            }
        }
    }

    /// Build a new pad configuration and hand it to the running engine: a dragged pad, a cleared
    /// one or a gate toggle takes effect on the next buffer without stopping what plays.
    fn live_update_pads(&mut self) {
        self.ensure_samples();
        let Some(audio) = &self.audio else {
            return;
        };
        self.config_gen += 1;
        let config = live::build_config(
            &self.modules,
            &self.settings.pads,
            &self.samples,
            self.config_gen,
        );
        audio.send_config(Arc::clone(&config));
        self.held.push((self.config_gen, config));
    }

    /// What a main pad says: title and subtitle, from its assignment and loaded modules.
    fn pad_text(&self, pad: &Pad) -> (String, String) {
        match &pad.assign {
            None => ("".into(), "".into()),
            Some(Assign::Block { setup, block }) => {
                let module = self.modules.get(*setup as usize).and_then(Option::as_ref);
                match module.and_then(|m| m.blocks.get(*block as usize).map(|b| (m, b))) {
                    Some((_, b)) => (
                        if b.name.is_empty() {
                            format!("Block {block}")
                        } else {
                            b.name.clone()
                        },
                        format!("#{block} · {} lines", b.lines),
                    ),
                    None => (format!("Block {block}"), "not loaded".into()),
                }
            }
            Some(Assign::Instrument { setup, slot, note }) => {
                let module = self.modules.get(*setup as usize).and_then(Option::as_ref);
                let name = module
                    .and_then(|m| m.instrument_names.get(*slot as usize))
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("Instr {:02}", slot + 1));
                let sub = format!(
                    "{} · note {note}",
                    if *setup == 0 { "setup A" } else { "setup B" }
                );
                (name, sub)
            }
            Some(Assign::LiveSample { path, note }) => {
                let name = std::path::Path::new(path)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                (name, format!("live sample · key {note}"))
            }
        }
    }

    fn begin_press(&mut self, pad: usize, now: f64) {
        let Some(assign) = self.settings.pads.get(pad).and_then(|p| p.assign.as_ref()) else {
            return;
        };
        let block = assign.is_block();
        self.selected = Some(pad);
        self.press = Some(Press {
            pad,
            started: now,
            block,
            long_fired: false,
        });
        if !block {
            self.push(Command::Down(pad as u8));
        }
    }

    fn end_press(&mut self, pad: usize) {
        let Some(press) = self.press.take() else {
            return;
        };
        if press.pad != pad {
            self.press = Some(press);
            return;
        }
        if press.block {
            if !press.long_fired {
                self.push(Command::Tap(pad as u8));
            }
        } else {
            self.push(Command::Up(pad as u8));
        }
    }

    fn assign_pad(&mut self, pad: usize, assign: Assign) {
        if pad >= PADS {
            return;
        }
        self.settings.pads[pad].assign = Some(assign);
        self.selected = Some(pad);
        self.save();
        self.live_update_pads();
    }

    fn clear_pad(&mut self, pad: usize) {
        self.settings.pads[pad].assign = None;
        self.save();
        self.live_update_pads();
    }

    /// Set the key a sample plays at, kept in the pool for the next load and in every pad that
    /// uses the sample.
    fn set_sample_key(&mut self, path: &str, key: i16) {
        let key = key.clamp(1, 63);
        for entry in &mut self.settings.pool {
            if entry.path == path {
                entry.key = key;
            }
        }
        for pad in &mut self.settings.pads {
            if let Some(Assign::LiveSample { path: p, note }) = &mut pad.assign {
                if p == path {
                    *note = key;
                }
            }
        }
        self.save();
        self.live_update_pads();
    }

    /// Change the master tempo, which the running engine takes on its next buffer without
    /// stopping what plays.
    fn adjust_bpm(&mut self, delta: f32) {
        let Some(current) = self.bpm else {
            return;
        };
        let next = (current + delta).clamp(20.0, 400.0);
        self.bpm = Some(next);
        if let Some(audio) = &self.audio {
            audio.set_bpm(next.round() as u16);
        }
    }

    /// Clear every pad except one left playing on loop, so the loop goes on while the rest of
    /// the grid empties.
    fn clear_all_pads(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        let (playing, looping) = self
            .audio
            .as_ref()
            .map(|audio| {
                (
                    audio.meters.playing.load(Relaxed),
                    audio.meters.looping.load(Relaxed),
                )
            })
            .unwrap_or((0, false));
        let keep = (playing > 0 && looping).then(|| playing as usize - 1);
        live::clear_all(&mut self.settings.pads, keep);
        if self.selected.is_some_and(|selected| Some(selected) != keep) {
            self.selected = keep;
        }
        self.press = None;
        self.dragging = None;
        self.save();
        self.live_update_pads();
    }

    fn load_setup_dialog(&mut self, setup: usize) {
        let mut dialog = rfd::FileDialog::new().add_filter("Songs", &["rmed", "med", "mod", "mmd"]);
        if let Some(path) = &self.settings.setups[setup] {
            if let Some(dir) = std::path::Path::new(path).parent() {
                dialog = dialog.set_directory(dir);
            }
        }
        if let Some(path) = dialog.pick_file() {
            self.load_module(setup, path.to_string_lossy().into_owned(), true);
        }
    }

    fn draw(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        ctx.set_visuals(egui::Visuals::dark());
        if let Some(audio) = &self.audio {
            let active = audio
                .meters
                .config_gen
                .load(std::sync::atomic::Ordering::Relaxed);
            self.held.retain(|(id, _)| *id >= active);
        }
        let now = ctx.input(|i| i.time);

        // Long press: fills the ring for 400 ms, then loops or queues the block.
        if let Some(press) = &mut self.press {
            if press.block && !press.long_fired && now - press.started >= 0.4 {
                let pad = press.pad;
                press.long_fired = true;
                self.push(Command::Loop(pad as u8));
            }
        }

        // Keyboard: Esc and Space stop all; the rest play the pads bound to them.
        let typing = ctx.egui_wants_keyboard_input();
        if !typing {
            let keys: Vec<(egui::Key, bool)> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key,
                            pressed,
                            repeat: false,
                            ..
                        } => Some((*key, *pressed)),
                        _ => None,
                    })
                    .collect()
            });
            for (key, pressed) in keys {
                if matches!(key, egui::Key::Escape | egui::Key::Space) {
                    if pressed {
                        self.press = None;
                        self.push(Command::StopAll);
                    }
                    continue;
                }
                let step = match key {
                    egui::Key::ArrowUp => Some(1.0),
                    egui::Key::ArrowDown => Some(-1.0),
                    egui::Key::ArrowRight => Some(5.0),
                    egui::Key::ArrowLeft => Some(-5.0),
                    _ => None,
                };
                if let Some(step) = step {
                    if pressed {
                        self.adjust_bpm(step);
                    }
                    continue;
                }
                let name = key.name();
                let mut chars = name.chars();
                let (Some(ch), None) = (chars.next(), chars.next()) else {
                    continue;
                };
                let Some(pad) = self
                    .settings
                    .pads
                    .iter()
                    .position(|p| p.key.is_some_and(|k| k.eq_ignore_ascii_case(&ch)))
                else {
                    continue;
                };
                if pressed {
                    self.begin_press(pad, now);
                } else if self.press.as_ref().is_some_and(|p| p.pad == pad) {
                    self.end_press(pad);
                }
            }
        }

        // Pointer press and release on the main pads.
        let pointer = ctx.input(|i| {
            let pos = i.pointer.interact_pos().or(i.pointer.latest_pos());
            (pos, i.pointer.primary_pressed(), i.pointer.any_released())
        });
        if let (Some(pos), true, _) = (pointer.0, pointer.1, pointer.2) {
            if self.dragging.is_none() && self.press.is_none() {
                if let Some(pad) = self.pad_rects.iter().position(|r| r.contains(pos)) {
                    self.begin_press(pad, now);
                }
            }
        }
        if pointer.2 {
            if let Some(press) = &self.press {
                let pad = press.pad;
                self.end_press(pad);
            }
        }

        // Dropping a dragged source pad or sample onto the main grid.
        if let Some(drag) = self.dragging.clone() {
            if pointer.2 {
                if let Some(pos) = pointer.0 {
                    if let Some(pad) = self.pad_rects.iter().position(|r| r.contains(pos)) {
                        let assign = drag.assign.clone();
                        self.assign_pad(pad, assign);
                    }
                }
                self.dragging = None;
            }
        }

        let playing = self.audio.as_ref().map(|a| {
            use std::sync::atomic::Ordering::Relaxed;
            (
                a.meters.playing.load(Relaxed),
                a.meters.queued.load(Relaxed),
                a.meters.looping.load(Relaxed),
                a.meters.hits.load(Relaxed),
            )
        });
        let (playing, queued, looping, hits) = playing.unwrap_or((0, 0, false, 0));
        let shown_bpm = self.bpm;
        let mut bpm_drag = 0.0f32;

        let mut top = Vec::new();
        let mut clear_all = false;
        egui::Panel::top("live-top")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(18, 12)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ROCKTAMED").size(13.0).strong().color(DIM));
                    ui.label(RichText::new("LIVE").size(13.0).strong().color(ACCENT));
                    if let Some(bpm) = shown_bpm {
                        ui.add_space(8.0);
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(78.0, 24.0),
                            egui::Sense::click_and_drag(),
                        );
                        let p = ui.painter();
                        p.rect_filled(rect, 6.0, tint(CARD, [232, 117, 48], 0.25));
                        p.rect_stroke(
                            rect,
                            6.0,
                            Stroke::new(1.0, tint(LINE, [232, 117, 48], 0.9)),
                            StrokeKind::Inside,
                        );
                        p.text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            format!("{bpm:.0} BPM"),
                            FontId::monospace(12.0),
                            TEXT,
                        );
                        let resp = resp
                            .on_hover_cursor(egui::CursorIcon::ResizeVertical)
                            .on_hover_text("drag up or down, or use ↑ ↓ (±1) and ← → (±5)");
                        if resp.dragged() {
                            bpm_drag -= resp.drag_delta().y * 0.5;
                        }
                    }
                    ui.add_space(10.0);
                    let status = if let Some(pad) = playing.checked_sub(1) {
                        let (label, _) = self.pad_text(&self.settings.pads[pad as usize]);
                        let mode = if looping { "loop" } else { "play" };
                        format!("{mode}: {label} (pad {:02})", pad + 1)
                    } else {
                        "idle".into()
                    };
                    ui.label(RichText::new(status).size(12.5).color(TEXT));
                    if let Some(pad) = queued.checked_sub(1) {
                        let (label, _) = self.pad_text(&self.settings.pads[pad as usize]);
                        ui.label(
                            RichText::new(format!("· next: {label}"))
                                .size(12.0)
                                .color(DIM),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("STOP ALL   Esc / Space")
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT),
                                )
                                .fill(Color32::from_rgb(112, 44, 42))
                                .stroke(Stroke::new(1.0, Color32::from_rgb(214, 108, 98)))
                                .corner_radius(8.0),
                            )
                            .clicked()
                        {
                            top.push(Command::StopAll);
                        }
                        ui.add_space(6.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("CLEAR ALL").size(11.5).color(TEXT),
                                )
                                .fill(CARD)
                                .stroke(Stroke::new(1.0, LINE))
                                .corner_radius(8.0),
                            )
                            .on_hover_text("clear every pad except one left playing on loop")
                            .clicked()
                        {
                            clear_all = true;
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new(&self.status).size(11.0).color(DIM));
                    });
                });
            });
        for cmd in top {
            self.press = None;
            self.push(cmd);
        }
        if bpm_drag != 0.0 {
            self.adjust_bpm(bpm_drag);
        }
        if clear_all {
            self.clear_all_pads();
        }

        // Right: setups A and B, the sample pool and the picked pad.
        let mut drag_started: Option<DragItem> = None;
        let mut to_load: Option<usize> = None;
        let mut to_unload: Option<usize> = None;
        let mut pool_action: Option<PoolAction> = None;
        let mut pick_sample: Option<String> = None;
        let mut sample_key_edit: Option<(String, i16)> = None;
        egui::Panel::right("live-side")
            .resizable(false)
            .exact_size(392.0)
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(root, |ui| {
                let width = ui.available_width();
                egui::ScrollArea::vertical().max_width(width).show(ui, |ui| {
                    ui.set_max_width(width);
                    for setup in 0..SETUPS {
                        let running = self.running(setup);
                        let title = if setup == 0 { "Setup A" } else { "Setup B" };
                        egui::Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(title).size(12.5).strong().color(TEXT));
                                    let name = self.settings.setups[setup]
                                        .as_deref()
                                        .and_then(|p| std::path::Path::new(p).file_name())
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "no module".into());
                                    ui.label(RichText::new(ellipsis(&name, 22)).size(11.0).color(DIM));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if running > 0 {
                                                ui.label(
                                                    RichText::new(format!("{running} running"))
                                                        .size(10.5)
                                                        .color(ACCENT),
                                                );
                                            } else if self.modules[setup].is_some() {
                                                ui.label(
                                                    RichText::new("idle").size(10.5).color(DIM),
                                                );
                                            }
                                        },
                                    );
                                });
                                ui.add_space(6.0);
                                if self.modules[setup].is_some() {
                                    let sources = self.sources[setup].clone();
                                    for chunk in sources.chunks(4) {
                                        ui.horizontal(|ui| {
                                            for source in chunk {
                                                let (rect, resp) = ui.allocate_exact_size(
                                                    egui::vec2(68.0, 62.0),
                                                    egui::Sense::click_and_drag(),
                                                );
                                                let color = source_color(&source.assign);
                                                let p = ui.painter();
                                                p.rect_filled(rect, 8.0, tint(CARD, color, 0.18));
                                                p.rect_stroke(
                                                    rect,
                                                    8.0,
                                                    Stroke::new(
                                                        1.2,
                                                        tint(LINE, color, 0.7),
                                                    ),
                                                    StrokeKind::Inside,
                                                );
                                                p.text(
                                                    egui::pos2(rect.center().x, rect.top() + 18.0),
                                                    Align2::CENTER_CENTER,
                                                    ellipsis(&source.label, 9),
                                                    FontId::proportional(11.0),
                                                    TEXT,
                                                );
                                                p.text(
                                                    egui::pos2(rect.center().x, rect.top() + 36.0),
                                                    Align2::CENTER_CENTER,
                                                    &source.sub,
                                                    FontId::proportional(9.0),
                                                    DIM,
                                                );
                                                p.text(
                                                    egui::pos2(rect.center().x, rect.bottom() - 11.0),
                                                    Align2::CENTER_CENTER,
                                                    "drag",
                                                    FontId::monospace(8.5),
                                                    tint(DIM, color, 0.5),
                                                );
                                                if resp.drag_started() {
                                                    drag_started = Some(DragItem {
                                                        assign: source.assign.clone(),
                                                        label: source.label.clone(),
                                                        sub: source.sub.clone(),
                                                    });
                                                }
                                            }
                                        });
                                    }
                                } else {
                                    ui.label(
                                        RichText::new("load a module to drag its blocks and samples")
                                            .size(11.0)
                                            .color(DIM),
                                    );
                                }
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let can_change = running == 0;
                                    if ui
                                        .add_enabled(
                                            can_change && self.modules[setup].is_some(),
                                            egui::Button::new(
                                                RichText::new("unload").size(11.0).color(TEXT),
                                            )
                                            .fill(PANEL)
                                            .stroke(Stroke::new(1.0, LINE))
                                            .corner_radius(6.0),
                                        )
                                        .clicked()
                                    {
                                        to_unload = Some(setup);
                                    }
                                    if ui
                                        .add_enabled(
                                            can_change,
                                            egui::Button::new(
                                                RichText::new("load…").size(11.0).color(TEXT),
                                            )
                                            .fill(PANEL)
                                            .stroke(Stroke::new(1.0, LINE))
                                            .corner_radius(6.0),
                                        )
                                        .clicked()
                                    {
                                        to_load = Some(setup);
                                    }
                                    ui.label(
                                        RichText::new(if running > 0 {
                                            "drag out, then unload"
                                        } else {
                                            "drag a pad into the main grid"
                                        })
                                        .size(10.0)
                                        .color(DIM),
                                    );
                                });
                            });
                        ui.add_space(8.0);
                    }

                    // The sample pool: folders scanned and kept locally, like a collection.
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Sample pool").size(12.5).strong().color(TEXT));
                                ui.label(
                                    RichText::new(format!("{} samples", self.settings.pool.len()))
                                        .size(11.0)
                                        .color(DIM),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("+ folder…")
                                                        .size(11.0)
                                                        .color(TEXT),
                                                )
                                                .fill(PANEL)
                                                .stroke(Stroke::new(1.0, LINE))
                                                .corner_radius(6.0),
                                            )
                                            .clicked()
                                        {
                                            pool_action = Some(PoolAction::AddFolder);
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("rescan").size(11.0).color(TEXT),
                                                )
                                                .fill(PANEL)
                                                .stroke(Stroke::new(1.0, LINE))
                                                .corner_radius(6.0),
                                            )
                                            .clicked()
                                        {
                                            pool_action = Some(PoolAction::Rescan);
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .hint_text("search samples")
                                    .desired_width(f32::INFINITY),
                            );
                            if self.settings.pool_folders.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "Add a folder to scan for WAV, AIFF, 8SVX/16SV\nsamples. The pool is kept here between runs.",
                                    )
                                    .size(10.5)
                                    .color(DIM),
                                );
                            } else {
                                let folders = self.settings.pool_folders.join("  ·  ");
                                ui.label(
                                    RichText::new(ellipsis(&folders, 46))
                                        .size(10.0)
                                        .color(DIM),
                                );
                            }
                            ui.add_space(4.0);
                            let needle = self.search.to_lowercase();
                            let entries: Vec<PoolEntry> = self
                                .settings
                                .pool
                                .iter()
                                .filter(|e| {
                                    needle.is_empty()
                                        || e.name().to_lowercase().contains(&needle)
                                        || e.path.to_lowercase().contains(&needle)
                                })
                                .cloned()
                                .collect();
                            egui::ScrollArea::vertical()
                                .id_salt("pool")
                                .max_height(190.0)
                                .show(ui, |ui| {
                                    ui.set_max_width(width - 24.0);
                                    for entry in entries {
                                        let (rect, resp) = ui.allocate_exact_size(
                                            egui::vec2((width - 26.0).max(120.0), 22.0),
                                            egui::Sense::click_and_drag(),
                                        );
                                        let missing = !entry.exists();
                                        let selected = self.selected_sample.as_deref()
                                            == Some(entry.path.as_str());
                                        let p = ui.painter();
                                        p.rect_filled(
                                            rect,
                                            4.0,
                                            if selected {
                                                tint(CARD, [232, 117, 48], 0.22)
                                            } else if resp.hovered() {
                                                PANEL
                                            } else {
                                                CARD
                                            },
                                        );
                                        if selected {
                                            p.rect_stroke(
                                                rect,
                                                4.0,
                                                Stroke::new(
                                                    1.0,
                                                    tint(LINE, [232, 117, 48], 0.9),
                                                ),
                                                StrokeKind::Inside,
                                            );
                                        }
                                        p.text(
                                            egui::pos2(rect.left() + 8.0, rect.center().y),
                                            Align2::LEFT_CENTER,
                                            ellipsis(&entry.name(), 20),
                                            FontId::proportional(11.5),
                                            if missing { tint(DIM, [168, 104, 92], 0.6) } else { TEXT },
                                        );
                                        p.text(
                                            egui::pos2(rect.right() - 8.0, rect.center().y),
                                            Align2::RIGHT_CENTER,
                                            if missing {
                                                "missing".to_string()
                                            } else {
                                                format!("key {} · drag", entry.key)
                                            },
                                            FontId::monospace(9.0),
                                            DIM,
                                        );
                                        if resp.clicked() {
                                            pick_sample = Some(entry.path.clone());
                                        }
                                        if resp.drag_started() {
                                            drag_started = Some(DragItem {
                                                assign: Assign::LiveSample {
                                                    path: entry.path.clone(),
                                                    note: entry.key,
                                                },
                                                label: entry.name(),
                                                sub: format!("key {}", entry.key),
                                            });
                                        }
                                    }
                                });
                            if let Some(selected) = self.selected_sample.as_deref() {
                                if let Some(entry) = self
                                    .settings
                                    .pool
                                    .iter()
                                    .find(|e| e.path == selected)
                                    .cloned()
                                {
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · key",
                                                ellipsis(&entry.name(), 16)
                                            ))
                                            .size(10.5)
                                            .color(DIM),
                                        );
                                        let mut key = entry.key;
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut key)
                                                    .range(1..=63)
                                                    .speed(0.2),
                                            )
                                            .changed()
                                        {
                                            sample_key_edit = Some((entry.path.clone(), key));
                                        }
                                        ui.label(
                                            RichText::new("25 = C-3 · natural")
                                                .size(10.0)
                                                .color(DIM),
                                        );
                                    });
                                }
                            }
                        });

                    // The picked pad.
                    if let Some(index) = self.selected {
                        if index < PADS {
                            ui.add_space(8.0);
                            let (label, sub) = self.pad_text(&self.settings.pads[index]);
                            egui::Frame::new()
                                .fill(CARD)
                                .stroke(Stroke::new(1.0, LINE))
                                .corner_radius(10.0)
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(ellipsis(
                                            &format!("Pad {:02}  ·  {label}", index + 1),
                                            30,
                                        ))
                                            .size(12.5)
                                            .strong()
                                            .color(TEXT),
                                    );
                                    if !sub.is_empty() {
                                        ui.label(RichText::new(sub).size(11.0).color(DIM));
                                    }
                                    if self.settings.pads[index].assign.is_some() {
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            let gated = self.settings.pads[index].gate;
                                            if ui
                                                .button(if gated { "gated" } else { "one-shot" })
                                                .clicked()
                                            {
                                                self.settings.pads[index].gate = !gated;
                                                self.save();
                                                self.live_update_pads();
                                            }
                                            if ui.button("clear").clicked() {
                                                self.clear_pad(index);
                                            }
                                            if let Some(key) = self.settings.pads[index].key {
                                                ui.label(
                                                    RichText::new(format!("key {key}"))
                                                        .size(11.0)
                                                        .color(DIM),
                                                );
                                            }
                                        });
                                        if let Some(Assign::LiveSample { path, note }) =
                                            self.settings.pads[index].assign.clone()
                                        {
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("sample key")
                                                        .size(10.5)
                                                        .color(DIM),
                                                );
                                                let mut key = note;
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(&mut key)
                                                            .range(1..=63)
                                                            .speed(0.2),
                                                    )
                                                    .changed()
                                                {
                                                    sample_key_edit = Some((path.clone(), key));
                                                }
                                                ui.label(
                                                    RichText::new("25 = C-3 · natural")
                                                        .size(10.0)
                                                        .color(DIM),
                                                );
                                            });
                                        }
                                        ui.add_space(4.0);
                                        let mut picked = None;
                                        let entries: Vec<(usize, Group)> = self
                                            .settings
                                            .groups
                                            .iter()
                                            .cloned()
                                            .enumerate()
                                            .take(8)
                                            .collect();
                                        for chunk in entries.chunks(4) {
                                            ui.horizontal(|ui| {
                                                for (i, group) in chunk {
                                                    let selected =
                                                        self.settings.pads[index].group == *i as u8;
                                                    if group_chip(ui, group, selected).clicked() {
                                                        picked = Some(*i as u8);
                                                    }
                                                }
                                            });
                                        }
                                        if let Some(group) = picked {
                                            self.settings.pads[index].group = group;
                                            self.save();
                                        }
                                    }
                                });
                        }
                    }
                });
            });
        if let Some(drag) = drag_started {
            self.dragging = Some(drag);
        }
        if let Some(setup) = to_load {
            self.load_setup_dialog(setup);
        }
        if let Some(setup) = to_unload {
            self.unload_module(setup);
        }
        if let Some(path) = pick_sample {
            self.selected_sample = Some(path);
        }
        if let Some((path, key)) = sample_key_edit {
            self.set_sample_key(&path, key);
        }
        match pool_action {
            Some(PoolAction::AddFolder) => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let path = dir.to_string_lossy().into_owned();
                    if !self.settings.pool_folders.contains(&path) {
                        self.settings.pool_folders.push(path);
                    }
                    self.rescan_pool();
                }
            }
            Some(PoolAction::Rescan) => self.rescan_pool(),
            None => {}
        }

        // Centre: the main pad grid.
        let mut pressed_now: Option<usize> = None;
        egui::CentralPanel::no_frame()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(root, |ui| {
                let area = ui.max_rect();
                let columns = 4;
                let rows = 4;
                let gap = 16.0;
                let w = (area.width() - gap * (columns as f32 - 1.0)) / columns as f32;
                let h = (area.height() - gap * (rows as f32 - 1.0)) / rows as f32;
                let size = w.min(h).max(40.0);
                let grid_w = size * columns as f32 + gap * (columns as f32 - 1.0);
                let grid_h = size * rows as f32 + gap * (rows as f32 - 1.0);
                let left = area.left() + (area.width() - grid_w) / 2.0;
                let top = area.top() + (area.height() - grid_h) / 2.0;
                for i in 0..PADS {
                    let col = (i % columns) as f32;
                    let row = (i / columns) as f32;
                    let rect = Rect::from_min_size(
                        egui::pos2(left + col * (size + gap), top + row * (size + gap)),
                        egui::vec2(size, size),
                    );
                    self.pad_rects[i] = rect;
                    let pad = self.settings.pads[i].clone();
                    let color = self.settings.group_color(pad.group);
                    let is_playing = playing == (i as u32 + 1);
                    let is_queued = queued == (i as u32 + 1);
                    let is_hit = hits & (1 << i) != 0;
                    draw_pad(
                        ui,
                        rect,
                        i,
                        &pad,
                        &self.pad_text(&pad),
                        color,
                        is_playing,
                        is_queued,
                        is_playing && looping,
                        is_hit,
                        self.press
                            .as_ref()
                            .filter(|p| p.pad == i && p.block && !p.long_fired)
                            .map(|p| ((now - p.started) / 0.4).clamp(0.0, 1.0) as f32),
                        self.dragging.is_some(),
                    );
                    if ui
                        .interact(rect, ui.id().with(("pad", i)), egui::Sense::click())
                        .clicked()
                    {
                        pressed_now = Some(i);
                    }
                }
                if let Some(i) = pressed_now {
                    self.selected = Some(i);
                }
                if let Some(drag) = &self.dragging {
                    if let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) {
                        draw_ghost(ui, pos, size * 0.62, drag);
                    }
                }
            });

        if self.audio.is_some() || self.press.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

enum PoolAction {
    AddFolder,
    Rescan,
}

impl LiveApp {
    fn rescan_pool(&mut self) {
        let warnings = self.settings.scan_pool();
        self.save();
        self.status = if warnings.is_empty() {
            format!("sample pool: {} samples", self.settings.pool.len())
        } else {
            format!(
                "sample pool: {} samples, {}",
                self.settings.pool.len(),
                warnings.join("; ")
            )
        };
    }
}

fn ellipsis(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn group_chip(ui: &mut egui::Ui, group: &Group, picked: bool) -> egui::Response {
    let fill = if picked {
        tint(CARD, group.color, 0.34)
    } else {
        CARD
    };
    let stroke = if picked {
        Stroke::new(1.4, rgb(group.color))
    } else {
        Stroke::new(1.0, LINE)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(7.0)
        .inner_margin(egui::Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, resp) =
                    ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(r.center(), 4.5, rgb(group.color));
                ui.label(RichText::new(&group.name).size(10.5).color(TEXT));
                resp
            })
            .inner
        })
        .inner
}

#[allow(clippy::too_many_arguments)]
fn draw_pad(
    ui: &egui::Ui,
    rect: Rect,
    index: usize,
    pad: &Pad,
    (label, sub): &(String, String),
    color: [u8; 3],
    playing: bool,
    queued: bool,
    looping: bool,
    hit: bool,
    ring: Option<f32>,
    dragging: bool,
) {
    let p = ui.painter();
    let r = 14.0;
    if pad.assign.is_none() {
        p.rect_filled(rect, r, tint(CARD, [20, 22, 26], 0.4));
        p.rect_stroke(
            rect,
            r,
            Stroke::new(
                if dragging { 2.0 } else { 1.0 },
                if dragging {
                    tint(LINE, [232, 117, 48], 0.8)
                } else {
                    LINE
                },
            ),
            StrokeKind::Inside,
        );
        p.text(
            egui::pos2(rect.left() + 12.0, rect.top() + 9.0),
            Align2::LEFT_TOP,
            format!("P{:02}", index + 1),
            FontId::monospace(11.0),
            tint(DIM, [20, 22, 26], 0.35),
        );
        if let Some(key) = pad.key {
            let key_rect = Rect::from_min_size(
                egui::pos2(rect.right() - 32.0, rect.top() + 8.0),
                egui::vec2(22.0, 18.0),
            );
            p.rect_filled(key_rect, 4.0, PANEL);
            p.rect_stroke(key_rect, 4.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
            p.text(
                key_rect.center(),
                Align2::CENTER_CENTER,
                key.to_string(),
                FontId::monospace(11.0),
                DIM,
            );
        }
        if dragging {
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "drop here",
                FontId::proportional(12.0),
                tint(DIM, [232, 117, 48], 0.5),
            );
        }
        return;
    }
    let active = playing || hit;
    let (fill_t, border_t, width) = if active || looping {
        (0.34, 1.0, 2.4)
    } else if queued {
        (0.22, 0.95, 2.0)
    } else {
        (0.14, 0.5, 1.2)
    };
    if active || looping {
        // A breathing glow around the pad that is playing, so it reads at a glance.
        let t = ui.ctx().input(|i| i.time) as f32;
        let breath = 0.72 + 0.28 * (t * 3.2).sin();
        let c = rgb(color);
        let alpha = |v: f32| (v * breath).clamp(0.0, 255.0) as u8;
        p.rect_filled(
            rect.expand(8.0),
            r + 8.0,
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha(46.0)),
        );
        p.rect_stroke(
            rect.expand(4.0),
            r + 4.0,
            Stroke::new(
                2.5,
                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha(175.0)),
            ),
            StrokeKind::Outside,
        );
    }
    p.rect_filled(rect, r, tint(CARD, color, fill_t));
    p.rect_stroke(
        rect,
        r,
        Stroke::new(width, tint(LINE, color, border_t)),
        StrokeKind::Inside,
    );
    if queued {
        p.rect_stroke(
            rect.shrink(3.5),
            r - 2.0,
            Stroke::new(1.0, tint(LINE, color, 0.8)),
            StrokeKind::Inside,
        );
    }
    let assign = pad.assign.as_ref().expect("assigned above");
    let tc = tag_color(assign.tag());
    let num = egui::pos2(rect.left() + 12.0, rect.top() + 9.0);
    p.text(
        num,
        Align2::LEFT_TOP,
        format!("P{:02}", index + 1),
        FontId::monospace(11.0),
        DIM,
    );
    let tag_rect = Rect::from_min_size(num + egui::vec2(30.0, -2.0), egui::vec2(18.0, 15.0));
    p.rect_filled(tag_rect, 4.0, tint(CARD, tc, 0.45));
    p.rect_stroke(
        tag_rect,
        4.0,
        Stroke::new(1.0, tint(LINE, tc, 0.9)),
        StrokeKind::Inside,
    );
    p.text(
        tag_rect.center(),
        Align2::CENTER_CENTER,
        assign.tag(),
        FontId::monospace(9.5),
        TEXT,
    );
    if let Some(key) = pad.key {
        let key_rect = Rect::from_min_size(
            egui::pos2(rect.right() - 32.0, rect.top() + 8.0),
            egui::vec2(22.0, 18.0),
        );
        p.rect_filled(key_rect, 4.0, PANEL);
        p.rect_stroke(key_rect, 4.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        p.text(
            key_rect.center(),
            Align2::CENTER_CENTER,
            key.to_string(),
            FontId::monospace(11.0),
            TEXT,
        );
    }
    let label_color = if active || looping || queued {
        Color32::WHITE
    } else {
        tint(TEXT, color, 0.25)
    };
    p.text(
        egui::pos2(rect.center().x, rect.top() + 42.0),
        Align2::CENTER_TOP,
        ellipsis(label, 15),
        FontId::proportional(20.0),
        label_color,
    );
    p.text(
        egui::pos2(rect.center().x, rect.top() + 70.0),
        Align2::CENTER_TOP,
        ellipsis(sub, 24),
        FontId::proportional(11.5),
        DIM,
    );
    if let Some(fraction) = ring {
        let center = rect.center();
        let radius = rect.width() * 0.42;
        let mut pts = Vec::new();
        for step in 0..=36 {
            let t = step as f32 / 36.0 * fraction;
            let a = -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::TAU;
            pts.push(center + egui::vec2(a.cos() * radius, a.sin() * radius));
        }
        if pts.len() > 1 {
            p.add(egui::Shape::line(pts, Stroke::new(3.0, ACCENT)));
        }
    }
    let badge = if hit {
        ("HIT", true)
    } else if looping {
        ("LOOP", true)
    } else if queued {
        ("NEXT", false)
    } else if playing {
        ("PLAY", false)
    } else {
        ("", false)
    };
    if !badge.0.is_empty() {
        let text = badge.0;
        let w = text.len() as f32 * 6.8 + 22.0;
        let r2 = Rect::from_min_size(
            egui::pos2(rect.left() + 12.0, rect.bottom() - 31.0),
            egui::vec2(w, 21.0),
        );
        p.rect_filled(r2, 6.0, tint(PANEL, color, 0.34));
        p.rect_stroke(
            r2,
            6.0,
            Stroke::new(1.0, tint(LINE, color, 0.9)),
            StrokeKind::Inside,
        );
        let bright = tint(TEXT, color, 0.35);
        let icon = egui::pos2(r2.left() + 12.0, r2.center().y);
        if looping {
            p.circle_stroke(icon, 4.0, Stroke::new(1.6, bright));
        } else if badge.1 {
            p.circle_filled(icon, 3.5, bright);
        } else {
            p.add(egui::Shape::convex_polygon(
                vec![
                    icon + egui::vec2(-3.0, -4.0),
                    icon + egui::vec2(4.0, 0.0),
                    icon + egui::vec2(-3.0, 4.0),
                ],
                bright,
                Stroke::NONE,
            ));
        }
        p.text(
            egui::pos2(r2.left() + 21.0, r2.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::monospace(10.0),
            TEXT,
        );
    }
}

fn draw_ghost(ui: &egui::Ui, pos: Pos2, size: f32, drag: &DragItem) {
    let p = ui.painter();
    let g = source_color(&drag.assign);
    let rect = Rect::from_center_size(pos, egui::vec2(size, size));
    p.rect_filled(
        rect,
        12.0,
        Color32::from_rgba_unmultiplied(g[0] / 2 + 30, g[1] / 2 + 28, g[2] / 2 + 34, 220),
    );
    p.rect_stroke(rect, 12.0, Stroke::new(2.2, rgb(g)), StrokeKind::Inside);
    p.text(
        egui::pos2(rect.center().x, rect.center().y - 10.0),
        Align2::CENTER_CENTER,
        ellipsis(&drag.label, 10),
        FontId::proportional(14.0),
        TEXT,
    );
    p.text(
        egui::pos2(rect.center().x, rect.center().y + 10.0),
        Align2::CENTER_CENTER,
        ellipsis(&drag.sub, 16),
        FontId::proportional(9.5),
        DIM,
    );
}

#[cfg(all(test, feature = "snapshot"))]
mod snapshots {
    use super::*;

    fn sample_module(names: &[&str]) -> Module {
        let mut module = Module::new_song().unwrap();
        let base = module.blocks[0].clone();
        module.blocks = names
            .iter()
            .map(|name| {
                let mut block = base.clone();
                block.name = (*name).to_string();
                block
            })
            .collect();
        if module.samples.is_empty() {
            module.samples.push(None);
        }
        if module.song.instruments.is_empty() {
            module.song.instruments.push(rocktamed::mmd::Instrument {
                volume: 64,
                ..Default::default()
            });
        }
        module.samples[0] = Some(rocktamed::mmd::Sample {
            raw_type: 0,
            stereo: false,
            data: rocktamed::mmd::SampleData::Pcm8(
                (0..256).map(|i| (i as i8).wrapping_mul(3)).collect(),
            ),
            right: None,
        });
        module.instrument_names = vec!["Kick".into()];
        module
    }

    fn sample_app() -> LiveApp {
        let dir = std::path::Path::new("target/live-samples");
        std::fs::create_dir_all(dir).unwrap();
        let mut settings = Settings::default();
        settings.setups[0] = Some("Lorelie.rmed".into());
        settings.setups[1] = Some("Abba Forever.rmed".into());
        let module = sample_module(&["Intro", "Verse", "Chorus A", "Chorus B", "Break", "Drop"]);
        let second = sample_module(&["Fill", "Bridge", "Outro"]);
        let assign = |pad: &mut Pad, assign: Assign, group: u8| {
            pad.assign = Some(assign);
            pad.group = group;
        };
        assign(
            &mut settings.pads[0],
            Assign::Block { setup: 0, block: 0 },
            0,
        );
        assign(
            &mut settings.pads[1],
            Assign::Block { setup: 0, block: 1 },
            1,
        );
        assign(
            &mut settings.pads[2],
            Assign::Block { setup: 0, block: 2 },
            2,
        );
        assign(
            &mut settings.pads[3],
            Assign::Block { setup: 0, block: 3 },
            2,
        );
        assign(
            &mut settings.pads[4],
            Assign::Block { setup: 0, block: 4 },
            3,
        );
        assign(
            &mut settings.pads[5],
            Assign::Block { setup: 0, block: 5 },
            3,
        );
        assign(
            &mut settings.pads[6],
            Assign::Instrument {
                setup: 0,
                slot: 0,
                note: 25,
            },
            4,
        );
        assign(
            &mut settings.pads[7],
            Assign::Block { setup: 1, block: 0 },
            1,
        );
        let live = ["Airhorn", "Vox Oh", "Riser", "Hat 909", "Clap 909", "Crash"];
        for (i, name) in live.iter().enumerate() {
            let path = dir.join(format!("{name}.wav"));
            std::fs::write(&path, b"RIFF").unwrap();
            let path = path.to_string_lossy().into_owned();
            assign(
                &mut settings.pads[8 + i],
                Assign::LiveSample {
                    path: path.clone(),
                    note: 25,
                },
                4,
            );
            settings.pool.push(PoolEntry {
                path,
                size: 4096,
                key: 25,
            });
        }
        let sources0 = live::source_pads(&module, 0);
        let sources1 = live::source_pads(&second, 1);
        LiveApp {
            settings,
            settings_path: None,
            modules: [Some(module), Some(second)],
            sources: [sources0, sources1],
            audio: None,
            status: "sample pool: 6 samples".into(),
            search: String::new(),
            selected: Some(2),
            dragging: None,
            press: None,
            pad_rects: [Rect::ZERO; PADS],
            samples: Vec::new(),
            config_gen: 0,
            held: Vec::new(),
            bpm: Some(125.0),
            selected_sample: None,
        }
    }

    #[test]
    fn the_live_screen_draws() {
        let app = sample_app();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1200.0, 820.0))
            .wgpu()
            .build_ui_state(|ui, app: &mut LiveApp| app.draw(ui), app);
        harness.run_steps(3);
        let image = harness.render().unwrap();
        std::fs::create_dir_all("target/screens").unwrap();
        image.save("target/screens/live-screen.png").unwrap();
    }
}

impl eframe::App for LiveApp {
    fn ui(&mut self, root: &mut egui::Ui, _: &mut eframe::Frame) {
        self.draw(root);
    }
}

fn main() -> eframe::Result {
    let settings_path = live::settings_path();
    eframe::run_native(
        "Rocktamed Live",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1200.0, 820.0]),
            ..Default::default()
        },
        Box::new(move |_cc| Ok(Box::new(LiveApp::new(settings_path)))),
    )
}
