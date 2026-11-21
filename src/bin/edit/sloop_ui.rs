// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The FM-1 SLOOP instrument's panel, after SLOOP's web editor: the port and the track across
//! the top, then its pages. **Sound** is the engine, the presets and every parameter of the
//! track, laid out from what the device describes ([`rocktamed::sloop::Desc`]) and grouped as its
//! own pages are; a value turned on the device shows here, through the link's pushes.

use eframe::egui;
use rocktamed::sloop::{fmt, request, Desc, Info, GLOBAL_SCOPE, TRACK_SCOPE};

use super::instruments::{named_knob, sized_group, KNOB};
use super::sidecar::Dest;
use super::sloop::Link;
use super::Editor;

/// The tracks, as SLOOP names them: three synth parts and the drums.
const TRACKS: [&str; 4] = ["T1", "T2", "T3", "DRUMS"];

/// The order the Sound page shows its groups in, after the device's pages.
const GROUPS: [&str; 12] = [
    "Engine",
    "Envelope",
    "Filter",
    "LFO",
    "Insert",
    "Voice",
    "Mix",
    "Key",
    "Arpeggiator",
    "Pattern",
    "Slicer",
    "Parameters",
];

/// The channel SLOOP plays `track` on, from its globals CH1..CH3 and CH4 (the drums); before the
/// device has said, its defaults: 1, 2, 3 and 10.
pub fn channel(descs: &DescsAndValues, track: u8) -> u8 {
    let label = ["CH1", "CH2", "CH3", "CH4"][track.min(3) as usize];
    let fallback = [1, 2, 3, 10][track.min(3) as usize];
    descs
        .globals
        .iter()
        .find(|(d, _)| d.label == label)
        .map_or(fallback, |(_, v)| (*v).clamp(0, 16) as u8)
}

/// What the panel draws from, copied out of the link's state so the lock is not held while it
/// is drawn.
#[derive(Default)]
pub struct DescsAndValues {
    pub params: Vec<(Desc, i32)>,
    pub globals: Vec<(Desc, i32)>,
}

impl Editor {
    /// The link to the FM-1 on `port`, opened on first use and kept; another port closes it.
    fn sloop_link(&mut self, port: &str) -> Option<&Link> {
        if self.sloop.as_ref().is_some_and(|l| l.port != port) {
            self.sloop = None;
        }
        if self.sloop.is_none() && !port.is_empty() {
            match Link::open(port, None) {
                Ok(link) => self.sloop = Some(link),
                Err(e) => {
                    self.status = format!("cannot reach SLOOP on {port}: {e}");
                    return None;
                }
            }
        }
        self.sloop.as_ref()
    }

    /// An FM-1 SLOOP instrument: its port and track, and the device's pages.
    pub(super) fn sloop_panel(&mut self, ui: &mut egui::Ui, slot: usize, port: &str, track: u8) {
        let mut picked_port = None;
        ui.horizontal(|ui| {
            ui.label("FM-1 port");
            egui::ComboBox::from_id_salt("sloop port")
                .width(220.0)
                .selected_text(if port.is_empty() { "pick a port" } else { port })
                .show_ui(ui, |ui| {
                    for name in super::midiout::ports() {
                        if ui.selectable_label(name == port, &name).clicked() {
                            picked_port = Some(name);
                        }
                    }
                });
        });
        if let Some(port) = picked_port {
            self.set_dest(slot, Some(Dest::Sloop { port, track }));
            return;
        }
        if port.is_empty() {
            ui.label("Pick the port the FM-1 is on: SLOOP calls it \"Felucca\"; macOS may keep the name it had before, such as \"Melodee FM-1\".");
            return;
        }
        let Some(link) = self.sloop_link(port) else {
            return;
        };
        // Pushes and replies arrive between frames; look again soon.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(120));
        let (info, view, selected, engine, presets, error, tracks, live, pans, all_presets) = {
            let Ok(state) = link.state.lock() else {
                return;
            };
            let view = state.dump.as_ref().map(|dump| DescsAndValues {
                params: dump
                    .params
                    .iter()
                    .enumerate()
                    .filter_map(|(id, v)| {
                        Some((state.descs.get(&(TRACK_SCOPE, id as u8))?.clone(), *v))
                    })
                    .collect(),
                globals: dump
                    .globals
                    .iter()
                    .enumerate()
                    .filter_map(|(id, v)| {
                        Some((state.descs.get(&(GLOBAL_SCOPE, id as u8))?.clone(), *v))
                    })
                    .collect(),
            });
            let engine = state.dump.as_ref().map(|d| d.engine);
            (
                state.info.clone(),
                view,
                state.tracks.as_ref().map(|t| t.selected),
                engine,
                engine.and_then(|e| state.presets.get(&e).cloned()),
                state.error.clone(),
                state.tracks.clone(),
                state.live.clone(),
                state.track_params.clone(),
                state.presets.clone(),
            )
        };
        if let Some(error) = error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
            return;
        }
        let (Some(info), Some(view)) = (info, view) else {
            ui.label("Reaching the FM-1…");
            return;
        };
        ui.label(egui::RichText::new(&info.version).weak());

        // The track: the instrument plays it, and the device's pages edit it, so the device
        // selects it too.
        let mut picked_track = None;
        ui.horizontal(|ui| {
            ui.label("track");
            for (t, name) in TRACKS.iter().enumerate() {
                if ui.selectable_label(track as usize == t, *name).clicked() {
                    picked_track = Some(t as u8);
                }
            }
        });
        if let Some(t) = picked_track {
            let channel = channel(&view, t);
            let before = self.parts();
            if let Some(i) = self.module.song.instruments.get_mut(slot) {
                i.midi_channel = channel.max(1);
                i.midi_preset = 0;
            }
            self.dests.insert(
                slot,
                Dest::Sloop {
                    port: port.to_string(),
                    track: t,
                },
            );
            self.record(before, None);
            return;
        }
        if selected != Some(track) && self.window.sloop_selecting != Some(track) {
            if let Some(link) = &self.sloop {
                link.send(request::select(track));
                link.send(request::dump());
                link.send(request::tracks());
            }
            self.window.sloop_selecting = Some(track);
        }
        if selected == Some(track) {
            self.window.sloop_selecting = None;
        }

        ui.horizontal(|ui| {
            for (i, name) in ["Sound", "Tracks", "LIVE"].iter().enumerate() {
                if ui
                    .selectable_label(self.window.sloop_page == i as u8, *name)
                    .clicked()
                {
                    self.window.sloop_page = i as u8;
                    self.window.sloop_asked = false;
                }
            }
        });
        ui.separator();
        if selected != Some(track) {
            ui.label("Selecting the track on the FM-1…");
            return;
        }
        // The Tracks and LIVE pages show the LIVE state: ask for it about eight times a second
        // while one of them shows, as SLOOP's own page does.
        if self.window.sloop_page != 0
            && self
                .window
                .sloop_polled
                .is_none_or(|at| at.elapsed() > std::time::Duration::from_millis(125))
        {
            if let Some(link) = &self.sloop {
                link.send(request::live(0, &[]));
            }
            self.window.sloop_polled = Some(std::time::Instant::now());
        }
        match self.window.sloop_page {
            0 => self.sloop_sound(ui, &info, &view, track, engine, presets),
            1 => self.sloop_tracks(ui, &info, &view, tracks, live, &pans, &all_presets),
            _ => self.sloop_live(ui, &view, live),
        }
    }

    /// The Sound page: engine, presets, and every parameter of the selected track.
    fn sloop_sound(
        &mut self,
        ui: &mut egui::Ui,
        info: &Info,
        view: &DescsAndValues,
        track: u8,
        engine: Option<u8>,
        presets: Option<(Vec<String>, [String; 2])>,
    ) {
        let drums = track == 3;
        let mut sets: Vec<(u8, u8, i32)> = Vec::new();
        let mut load = None;
        egui::ScrollArea::vertical()
            .id_salt("sloop sound")
            .show(ui, |ui| {
                if !drums {
                    if let (Some(engine), Some((eng, _))) =
                        (engine, view.globals.iter().find(|(d, _)| d.label == "ENG"))
                    {
                        ui.horizontal(|ui| {
                            ui.label("engine");
                            egui::ComboBox::from_id_salt("sloop engine")
                                .width(160.0)
                                .selected_text(
                                    info.engines
                                        .get(engine as usize)
                                        .map_or("?", |s| s.as_str()),
                                )
                                .show_ui(ui, |ui| {
                                    for (i, name) in info.engines.iter().enumerate() {
                                        if ui.selectable_label(i == engine as usize, name).clicked()
                                        {
                                            sets.push((GLOBAL_SCOPE, eng.id, i as i32));
                                        }
                                    }
                                });
                        });
                    }
                    if let (Some(engine), Some((names, _))) = (engine, &presets) {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("presets");
                            for (i, name) in names.iter().enumerate() {
                                if ui.button(name).clicked() {
                                    load = Some((engine, i as u8));
                                }
                            }
                        });
                    }
                }
                let width = ui.available_width() - 16.0;
                for (color, group) in GROUPS.iter().enumerate() {
                    let ids: Vec<usize> = view
                        .params
                        .iter()
                        .enumerate()
                        .filter(|(_, (d, _))| {
                            d.min < d.max && rocktamed::sloop::group(info, d.id) == *group
                        })
                        // The drum track uses its kit (the first engine parameter), the pattern and
                        // the mix; the rest describe engine 0, unused there.
                        .filter(|(_, (d, _))| {
                            !drums
                                || d.id == info.engine_params
                                || matches!(*group, "Pattern" | "Mix")
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if ids.is_empty() {
                        continue;
                    }
                    let title = match (*group, &presets) {
                        ("Engine", _) if drums => "Kit".to_string(),
                        ("Engine", Some((_, [a, b]))) if !a.is_empty() => {
                            format!("Engine — {a} / {b}")
                        }
                        _ => group.to_string(),
                    };
                    sized_group(ui, width, &title, color as u8 % 8, None, |ui, _| {
                        ui.horizontal_wrapped(|ui| {
                            for i in ids {
                                let (desc, value) = &view.params[i];
                                if let Some(v) = control(ui, desc, *value) {
                                    sets.push((TRACK_SCOPE, desc.id, v));
                                }
                            }
                        });
                    });
                }
            });
        if let Some(link) = &self.sloop {
            for (scope, id, value) in sets {
                link.set(scope, id, value);
            }
            if let Some((engine, preset)) = load {
                link.send(request::preset(engine, preset));
            }
        }
    }
}

impl Editor {
    /// The Tracks page: a strip per track — its sound, level, pan, mute, solo and meter — as
    /// SLOOP's mixer.
    #[allow(clippy::too_many_arguments)]
    fn sloop_tracks(
        &mut self,
        ui: &mut egui::Ui,
        info: &Info,
        view: &DescsAndValues,
        tracks: Option<rocktamed::sloop::Tracks>,
        live: Option<rocktamed::sloop::Live>,
        pans: &std::collections::HashMap<(u8, u8), i32>,
        presets: &std::collections::HashMap<u8, (Vec<String>, [String; 2])>,
    ) {
        let Some(tracks) = tracks else {
            ui.label("Reading the tracks…");
            return;
        };
        let pan = view
            .params
            .iter()
            .find(|(d, _)| d.label == "PAN")
            .map(|(d, _)| d.clone());
        let mut asks = Vec::new();
        let mut actions: Vec<Vec<u8>> = Vec::new();
        ui.horizontal_top(|ui| {
            for (t, strip) in tracks.tracks.iter().enumerate() {
                let t = t as u8;
                let name = TRACKS.get(t as usize).copied().unwrap_or("?");
                let sound = match info.engines.get(strip.engine as usize) {
                    Some(engine) => {
                        let preset = presets
                            .get(&strip.engine)
                            .and_then(|(names, _)| names.get(strip.preset as usize));
                        if preset.is_none() && !presets.contains_key(&strip.engine) {
                            asks.push(request::names(strip.engine));
                        }
                        match preset {
                            Some(p) => format!("{engine}\n{p}"),
                            None => engine.clone(),
                        }
                    }
                    None => "drum kit".to_string(),
                };
                sized_group(ui, 170.0, name, t * 2 % 8, None, |ui, _| {
                    // A box takes its parent's direction: a strip's own is down.
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(sound).small());
                        ui.horizontal_top(|ui| {
                            let mut level = strip.level as f32;
                            if named_knob(ui, &mut level, 0.0..=127.0, "level", |n| {
                                format!("{}", n.round())
                            }) {
                                actions.push(request::mix(t, level.round() as i32, strip.mute));
                            }
                            if let Some(pan) = &pan {
                                match pans.get(&(t, pan.id)) {
                                    Some(value) => {
                                        let mut v = *value as f32;
                                        let shown = pan.clone();
                                        if named_knob(
                                            ui,
                                            &mut v,
                                            pan.min as f32..=pan.max as f32,
                                            "pan",
                                            move |n| shown.show(n.round() as i32),
                                        ) {
                                            actions.push(request::track_param(
                                                t,
                                                pan.id,
                                                v.round() as i32,
                                            ));
                                        }
                                    }
                                    None => asks.push(request::track_param_get(t, pan.id)),
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            let mut mute = strip.mute;
                            super::instruments::switch(ui, &mut mute);
                            ui.label("mute");
                            if mute != strip.mute {
                                actions.push(request::mix(t, strip.level, mute));
                            }
                        });
                        ui.horizontal(|ui| {
                            let mut solo = tracks.solo >> t & 1 != 0;
                            let was = solo;
                            super::instruments::switch(ui, &mut solo);
                            ui.label("solo");
                            if solo != was {
                                // GLO + white keys 5..8, as on the device: a press toggles.
                                actions.push(request::live(2, &[6, 4 + t, 1]));
                                actions.push(request::live(2, &[6, 4 + t, 0]));
                                actions.push(request::tracks());
                            }
                        });
                        if let Some(live) = &live {
                            meter(ui, live.meters.get(t as usize).copied().unwrap_or(0));
                        }
                    });
                });
            }
        });
        if let Some(link) = &self.sloop {
            // Asked once: the pans and names come back, and are kept.
            if !self.window.sloop_asked {
                for ask in asks {
                    link.send(ask);
                }
                self.window.sloop_asked = true;
            }
            for action in actions {
                link.send(action);
            }
        }
    }

    /// The LIVE page: the transport, the sections, the fill, the master, as SLOOP's own.
    fn sloop_live(
        &mut self,
        ui: &mut egui::Ui,
        view: &DescsAndValues,
        live: Option<rocktamed::sloop::Live>,
    ) {
        let Some(live) = live else {
            ui.label("Reading the LIVE state…");
            return;
        };
        let mut actions: Vec<Vec<u8>> = Vec::new();
        let mut sets = Vec::new();
        sized_group(
            ui,
            ui.available_width() - 16.0,
            "Transport",
            0,
            None,
            |ui, _| {
                ui.horizontal(|ui| {
                    if ui
                        .button(if live.playing { "■ stop" } else { "▶ play" })
                        .clicked()
                    {
                        actions.push(request::live(1, &[2]));
                    }
                    if ui
                        .add(egui::Button::selectable(live.rec_armed, "rec"))
                        .on_hover_text("as the REC button: arm, and record from the next note")
                        .clicked()
                    {
                        actions.push(request::live(4, &[]));
                    }
                    if ui
                        .add_enabled(live.can_undo, egui::Button::new("undo"))
                        .clicked()
                    {
                        actions.push(request::live(5, &[0]));
                    }
                    if ui
                        .add_enabled(live.can_redo, egui::Button::new("redo"))
                        .clicked()
                    {
                        actions.push(request::live(5, &[1]));
                    }
                    ui.label(format!("CPU {}%", live.cpu));
                    if live.song_mode {
                        ui.label("song mode");
                    }
                });
                if let Some((bpm, _)) = view.globals.iter().find(|(d, _)| d.label == "BPM") {
                    let mut value = live.bpm as f32;
                    ui.horizontal(|ui| {
                        if named_knob(
                            ui,
                            &mut value,
                            bpm.min as f32..=bpm.max as f32,
                            "BPM",
                            |n| format!("{}", n.round()),
                        ) {
                            sets.push((GLOBAL_SCOPE, bpm.id, value.round() as i32));
                        }
                        let mut master = live.master.saturating_sub(1) as f32;
                        if named_knob(ui, &mut master, 0.0..=126.0, "master", |n| {
                            format!("{}", n.round())
                        }) {
                            actions.push(request::live(11, &[master.round() as u8]));
                        }
                        if live.master != 0
                            && ui
                                .button("knob")
                                .on_hover_text(
                                    "give the master level back to the FM-1's MASTER knob",
                                )
                                .clicked()
                        {
                            actions.push(request::live(11, &[127]));
                        }
                    });
                }
            },
        );
        sized_group(
            ui,
            ui.available_width() - 16.0,
            "Sections",
            1,
            None,
            |ui, _| {
                ui.horizontal(|ui| {
                    for (i, name) in ["A", "B", "C", "D"].iter().enumerate() {
                        let playing = live.section == i as u8 + 1;
                        let next = live.asked == i as u8 + 1;
                        let stored = live.stored >> i & 1 != 0;
                        let text = match (playing, next, stored) {
                            (true, _, _) => format!("{name} playing"),
                            (_, true, _) => format!("{name} next"),
                            (_, _, true) => name.to_string(),
                            _ => format!("{name} empty"),
                        };
                        if ui
                            .add_sized([96.0, 40.0], egui::Button::selectable(playing, text))
                            .on_hover_text("plays on the next bar; stopped, at once")
                            .clicked()
                        {
                            actions.push(request::live(2, &[7, i as u8, 1]));
                            actions.push(request::live(2, &[7, i as u8, 0]));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    // Fill while held, as GLO + key 9; fill the next bar, as GLO + key 10.
                    let held = ui
                        .add(egui::Button::selectable(live.fill, "fill (hold)"))
                        .is_pointer_button_down_on();
                    if held != self.window.sloop_fill {
                        actions.push(request::live(2, &[6, 8, held as u8]));
                        self.window.sloop_fill = held;
                    }
                    if ui
                        .add(egui::Button::selectable(live.fill_next_bar, "fill bar"))
                        .clicked()
                    {
                        actions.push(request::live(2, &[6, 9, 1]));
                        actions.push(request::live(2, &[6, 9, 0]));
                    }
                });
            },
        );
        sized_group(
            ui,
            ui.available_width() - 16.0,
            "Meters",
            2,
            None,
            |ui, _| {
                ui.horizontal(|ui| {
                    for (t, name) in TRACKS.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.label(*name);
                            meter(ui, live.meters[t]);
                        });
                    }
                });
            },
        );
        if let Some(link) = &self.sloop {
            for action in actions {
                link.send(action);
            }
            for (scope, id, value) in sets {
                link.set(scope, id, value);
            }
        }
    }
}

/// A track's meter as SLOOP sends it, 8 log2 |peak|: 48 is -54 dB, 128 is +6 dB, 0 silence.
fn meter(ui: &mut egui::Ui, value: u8) {
    let fraction = if value == 0 {
        0.0
    } else {
        ((value as f32 - 48.0) / 80.0).clamp(0.0, 1.0)
    };
    let db = 6.0 - (128.0 - value as f32) * 0.75;
    let text = if value == 0 {
        "silent".to_string()
    } else {
        format!("{db:.0} dB")
    };
    ui.add(
        egui::ProgressBar::new(fraction)
            .desired_width(120.0)
            .text(text),
    );
}

/// One parameter: a menu for a list of names, a knob for a number, written as the device writes
/// it. The new value when it was changed.
fn control(ui: &mut egui::Ui, desc: &Desc, value: i32) -> Option<i32> {
    if desc.fmt == fmt::ENUM || desc.fmt == fmt::ONOFF {
        let mut picked = None;
        ui.allocate_ui_with_layout(
            egui::vec2(KNOB * 1.5, super::instruments::KNOB_HEIGHT),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                // In the knobs' value row, under where a dial would be, so the labels of a row
                // of knobs and menus line up.
                ui.add_space(48.0);
                egui::ComboBox::from_id_salt(("sloop", desc.scope, desc.id))
                    .width(KNOB * 1.4)
                    .selected_text(desc.show(value))
                    .show_ui(ui, |ui| {
                        for v in desc.min..=desc.max {
                            if ui.selectable_label(v == value, desc.show(v)).clicked() {
                                picked = Some(v);
                            }
                        }
                    });
                ui.label(&desc.label);
            },
        );
        return picked.filter(|v| *v != value);
    }
    let mut v = value as f32;
    let shown = desc.clone();
    named_knob(
        ui,
        &mut v,
        desc.min as f32..=desc.max as f32,
        &desc.label,
        move |n| shown.show(n.round() as i32),
    )
    .then(|| v.round() as i32)
    .filter(|v| *v != value)
}
