// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Mockups of **Rocktamed Live**, the pad player (PLAN.md Phase 9), drawn into
//! `docs/src/dev/pads/` so the look and the interaction can be chosen before any of it is built.
//! Nothing here plays or is part of the editor.
//!
//!     cargo run --features snapshot --example padmock

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, StrokeKind,
};

const BG: Color32 = Color32::from_rgb(15, 17, 21);
const PANEL: Color32 = Color32::from_rgb(24, 27, 33);
const CARD: Color32 = Color32::from_rgb(32, 36, 43);
const LINE: Color32 = Color32::from_rgb(55, 61, 72);
const TEXT: Color32 = Color32::from_rgb(233, 235, 239);
const DIM: Color32 = Color32::from_rgb(143, 150, 162);
const ACCENT: Color32 = Color32::from_rgb(232, 117, 48);

struct Group {
    name: &'static str,
    color: [u8; 3],
}

const GROUPS: [Group; 6] = [
    Group {
        name: "Intro",
        color: [82, 136, 142],
    },
    Group {
        name: "Verse",
        color: [92, 112, 150],
    },
    Group {
        name: "Chorus",
        color: [166, 140, 82],
    },
    Group {
        name: "Break",
        color: [134, 104, 146],
    },
    Group {
        name: "Samples",
        color: [104, 140, 110],
    },
    Group {
        name: "Notes",
        color: [164, 112, 128],
    },
];

/// Swatches offered for a group or a single pad: the editor's track palette.
const PALETTE: [[u8; 3]; 16] = [
    [92, 112, 150],
    [104, 140, 110],
    [166, 140, 82],
    [168, 104, 92],
    [134, 104, 146],
    [82, 136, 142],
    [132, 136, 84],
    [164, 112, 128],
    [232, 48, 48],
    [232, 117, 48],
    [232, 186, 48],
    [140, 232, 48],
    [48, 232, 94],
    [48, 232, 232],
    [48, 146, 232],
    [146, 48, 232],
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Playing,
    Looping,
    Queued,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Block,
    Sample,
    Note,
}

struct Pad {
    num: &'static str,
    label: &'static str,
    sub: &'static str,
    kind: Kind,
    group: usize,
    state: State,
    key: Option<&'static str>,
    midi: Option<u8>,
    assigned: bool,
}

impl Pad {
    fn empty(num: &'static str) -> Self {
        Pad {
            num,
            label: "",
            sub: "",
            kind: Kind::Block,
            group: 0,
            state: State::Idle,
            key: None,
            midi: None,
            assigned: false,
        }
    }

    fn block(
        num: &'static str,
        label: &'static str,
        sub: &'static str,
        group: usize,
        state: State,
        key: Option<&'static str>,
    ) -> Self {
        Pad {
            num,
            label,
            sub,
            kind: Kind::Block,
            group,
            state,
            key,
            midi: None,
            assigned: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sample(
        num: &'static str,
        label: &'static str,
        sub: &'static str,
        state: State,
        key: Option<&'static str>,
        midi: Option<u8>,
    ) -> Self {
        Pad {
            num,
            label,
            sub,
            kind: Kind::Sample,
            group: 4,
            state,
            key,
            midi,
            assigned: true,
        }
    }

    fn note(num: &'static str, label: &'static str, sub: &'static str, key: &'static str) -> Self {
        Pad {
            num,
            label,
            sub,
            kind: Kind::Note,
            group: 5,
            state: State::Idle,
            key: Some(key),
            midi: None,
            assigned: true,
        }
    }
}

fn tint(base: Color32, [r, g, b]: [u8; 3], t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(mix(base.r(), r), mix(base.g(), g), mix(base.b(), b))
}

fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Clone, Copy)]
enum Icon {
    Play,
    Loop,
    Next,
    Hit,
}

fn draw_icon(p: &egui::Painter, at: Pos2, r: f32, icon: Icon, color: Color32) {
    match icon {
        Icon::Play => {
            let pts = vec![
                pos2(at.x - r * 0.5, at.y - r * 0.72),
                pos2(at.x + r * 0.78, at.y),
                pos2(at.x - r * 0.5, at.y + r * 0.72),
            ];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Loop => {
            p.circle_stroke(at, r * 0.72, Stroke::new(1.7, color));
            let tip = pos2(at.x + r * 0.55, at.y - r * 0.62);
            let pts = vec![
                tip,
                pos2(tip.x - r * 0.6, tip.y - r * 0.05),
                pos2(tip.x - r * 0.05, tip.y + r * 0.55),
            ];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Next => {
            for dx in [0.0f32, r * 0.72] {
                let x = at.x - r * 0.52 + dx;
                let s = Stroke::new(1.7, color);
                p.line_segment(
                    [
                        pos2(x - r * 0.22, at.y - r * 0.55),
                        pos2(x + r * 0.24, at.y),
                    ],
                    s,
                );
                p.line_segment(
                    [
                        pos2(x + r * 0.24, at.y),
                        pos2(x - r * 0.22, at.y + r * 0.55),
                    ],
                    s,
                );
            }
        }
        Icon::Hit => {
            p.circle_filled(at, r * 0.55, color);
            p.circle_stroke(
                at,
                r * 0.95,
                Stroke::new(1.2, tint(CARD, [color.r(), color.g(), color.b()], 0.5)),
            );
        }
    }
}

fn key_cap(p: &egui::Painter, top_right: Pos2, label: &str, big: bool) {
    let size = if big { 11.0 } else { 9.5 };
    let w = (label.chars().count() as f32 * size * 0.62 + 11.0).max(if big { 22.0 } else { 17.0 });
    let h = if big { 18.0 } else { 15.0 };
    let rect = Rect::from_min_size(pos2(top_right.x - w, top_right.y), vec2(w, h));
    p.rect_filled(rect, 4.0, PANEL);
    p.rect_stroke(rect, 4.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(size),
        TEXT,
    );
}

fn waveform(p: &egui::Painter, area: Rect, wav: [u8; 3]) {
    let color = tint(CARD, wav, 0.9);
    p.line_segment(
        [
            pos2(area.left(), area.center().y),
            pos2(area.right(), area.center().y),
        ],
        Stroke::new(0.7, tint(CARD, wav, 0.35)),
    );
    let n = 34;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let env =
                ((t * 10.0 + 0.4).sin() * 0.55 + (t * 23.0).sin() * 0.25).abs() * (1.0 - t * 0.72);
            let y = area.center().y - (env - 0.28) * area.height();
            pos2(area.left() + t * area.width(), y)
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.3, color)));
}

fn mini_keys(p: &egui::Painter, area: Rect, base: [u8; 3]) {
    let keys = 7;
    let gap = 2.0;
    let kw = (area.width() - gap * (keys as f32 - 1.0)) / keys as f32;
    for i in 0..keys {
        let r = Rect::from_min_size(
            pos2(area.left() + i as f32 * (kw + gap), area.top()),
            vec2(kw, area.height()),
        );
        p.rect_filled(r, 2.0, tint(CARD, base, 0.30));
        p.rect_stroke(
            r,
            2.0,
            Stroke::new(0.7, tint(CARD, base, 0.55)),
            StrokeKind::Inside,
        );
        if matches!(i, 0 | 1 | 3 | 4 | 5) {
            let b = Rect::from_min_size(
                pos2(r.left() + kw * 0.62, area.top()),
                vec2(kw * 0.55, area.height() * 0.58),
            );
            p.rect_filled(b, 1.0, PANEL);
        }
    }
}

fn badge(p: &egui::Painter, left_bottom: Pos2, text: &str, icon: Icon, group: [u8; 3]) {
    let text_w = text.len() as f32 * 6.8;
    let w = text_w + 32.0;
    let rect = Rect::from_min_size(pos2(left_bottom.x, left_bottom.y - 21.0), vec2(w, 21.0));
    p.rect_filled(rect, 6.0, tint(PANEL, group, 0.34));
    p.rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, tint(LINE, group, 0.9)),
        StrokeKind::Inside,
    );
    draw_icon(
        p,
        pos2(rect.left() + 12.0, rect.center().y),
        5.0,
        icon,
        tint(TEXT, group, 0.35),
    );
    p.text(
        pos2(rect.left() + 23.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::monospace(10.0),
        tint(TEXT, [255, 255, 255], 0.0),
    );
}

fn draw_pad(ui: &egui::Ui, rect: Rect, pad: &Pad, selected: bool, big: bool) {
    let p = ui.painter();
    let group = GROUPS[pad.group].color;
    let r = if big { 14.0 } else { 9.0 };
    let number_size = if big { 11.0 } else { 9.0 };

    if !pad.assigned {
        p.rect_filled(rect, r, tint(CARD, [20, 22, 26], 0.4));
        p.rect_stroke(rect, r, Stroke::new(1.0, LINE), StrokeKind::Inside);
        p.text(
            pos2(
                rect.left() + if big { 12.0 } else { 7.0 },
                rect.top() + if big { 9.0 } else { 5.0 },
            ),
            Align2::LEFT_TOP,
            pad.num,
            FontId::monospace(number_size),
            tint(DIM, [20, 22, 26], 0.35),
        );
        return;
    }

    let (fill_t, border_a, width) = match pad.state {
        State::Idle => (0.14, 0.50, 1.2),
        State::Playing => (0.32, 1.0, 2.4),
        State::Looping => (0.38, 1.0, 2.4),
        State::Queued => (0.22, 0.95, 2.0),
    };
    if matches!(pad.state, State::Playing | State::Looping) {
        p.rect_stroke(
            rect.expand(3.0),
            r + 3.0,
            Stroke::new(2.5, tint(BG, group, 0.35)),
            StrokeKind::Outside,
        );
    }
    p.rect_filled(rect, r, tint(CARD, group, fill_t));
    p.rect_stroke(
        rect,
        r,
        Stroke::new(width, tint(LINE, group, border_a)),
        StrokeKind::Inside,
    );
    if pad.state == State::Queued {
        p.rect_stroke(
            rect.shrink(3.5),
            (r - 2.0).max(2.0),
            Stroke::new(1.0, tint(LINE, group, 0.8)),
            StrokeKind::Inside,
        );
    }
    if selected {
        p.rect_stroke(
            rect.expand(4.5),
            r + 4.5,
            Stroke::new(1.6, TEXT),
            StrokeKind::Outside,
        );
    }

    let pad_pos = pos2(
        rect.left() + if big { 12.0 } else { 7.0 },
        rect.top() + if big { 9.0 } else { 5.0 },
    );
    p.text(
        pad_pos,
        Align2::LEFT_TOP,
        pad.num,
        FontId::monospace(number_size),
        DIM,
    );

    let key_top = pos2(
        rect.right() - if big { 12.0 } else { 6.0 },
        rect.top() + if big { 8.0 } else { 5.0 },
    );
    if let Some(key) = pad.key {
        key_cap(p, key_top, key, big);
    } else if let Some(midi) = pad.midi {
        p.text(
            key_top,
            Align2::RIGHT_TOP,
            format!("n{midi}"),
            FontId::monospace(9.5),
            DIM,
        );
    }

    let label_color = match pad.state {
        State::Idle => tint(TEXT, group, 0.25),
        _ => Color32::from_rgb(255, 255, 255),
    };
    if big {
        p.text(
            pos2(rect.center().x, rect.top() + 46.0),
            Align2::CENTER_TOP,
            pad.label,
            FontId::proportional(21.0),
            label_color,
        );
        p.text(
            pos2(rect.center().x, rect.top() + 76.0),
            Align2::CENTER_TOP,
            pad.sub,
            FontId::proportional(12.0),
            DIM,
        );
        match pad.kind {
            Kind::Sample => waveform(
                p,
                Rect::from_min_max(
                    pos2(rect.left() + 14.0, rect.top() + 99.0),
                    pos2(rect.right() - 14.0, rect.bottom() - 28.0),
                ),
                group,
            ),
            Kind::Note => mini_keys(
                p,
                Rect::from_min_max(
                    pos2(rect.left() + 18.0, rect.top() + 102.0),
                    pos2(rect.right() - 18.0, rect.top() + 116.0),
                ),
                group,
            ),
            Kind::Block => {}
        }
        let (text, icon) = match pad.state {
            State::Playing if pad.kind == Kind::Sample => ("HIT", Icon::Hit),
            State::Playing => ("PLAY", Icon::Play),
            State::Looping => ("LOOP", Icon::Loop),
            State::Queued => ("NEXT", Icon::Next),
            State::Idle => ("", Icon::Play),
        };
        if !text.is_empty() {
            badge(
                p,
                pos2(rect.left() + 12.0, rect.bottom() - 10.0),
                text,
                icon,
                group,
            );
        }
    } else {
        p.text(
            pos2(rect.center().x, rect.top() + 25.0),
            Align2::CENTER_TOP,
            pad.label,
            FontId::proportional(13.0),
            label_color,
        );
        p.text(
            pos2(rect.center().x, rect.top() + 42.0),
            Align2::CENTER_TOP,
            pad.sub,
            FontId::proportional(9.5),
            DIM,
        );
        if pad.kind == Kind::Sample {
            waveform(
                p,
                Rect::from_min_max(
                    pos2(rect.left() + 10.0, rect.top() + 54.0),
                    pos2(rect.right() - 10.0, rect.bottom() - 9.0),
                ),
                group,
            );
        }
        let icon = match pad.state {
            State::Playing if pad.kind == Kind::Sample => Some(Icon::Hit),
            State::Playing => Some(Icon::Play),
            State::Looping => Some(Icon::Loop),
            State::Queued => Some(Icon::Next),
            State::Idle => None,
        };
        if let Some(icon) = icon {
            draw_icon(
                p,
                pos2(rect.right() - 11.0, rect.bottom() - 11.0),
                5.2,
                icon,
                tint(TEXT, group, 0.35),
            );
        }
    }
}

fn header(ui: &mut egui::Ui, module: &str, status: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("ROCKTAMED").size(13.0).strong().color(DIM));
        ui.label(RichText::new("LIVE").size(13.0).strong().color(ACCENT));
        ui.add_space(10.0);
        chip(ui, module, [82, 136, 142]);
        ui.add_space(6.0);
        ui.label(RichText::new(status).size(12.5).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::Button::new(
                    RichText::new("STOP ALL   Esc / Space")
                        .size(11.5)
                        .strong()
                        .color(TEXT),
                )
                .fill(Color32::from_rgb(112, 44, 42))
                .stroke(Stroke::new(1.0, Color32::from_rgb(214, 108, 98)))
                .corner_radius(8.0),
            );
            ui.add_space(8.0);
            ui.add(
                egui::Button::new(RichText::new("learn pad…").size(11.5).color(TEXT))
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(8.0),
            );
            ui.add_space(6.0);
            chip(ui, "Launchpad X", [92, 112, 150]);
        });
    });
}

fn chip(ui: &mut egui::Ui, text: &str, color: [u8; 3]) {
    egui::Frame::new()
        .fill(tint(PANEL, color, 0.28))
        .stroke(Stroke::new(1.0, tint(LINE, color, 0.75)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(TEXT));
        });
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(10.5).strong().color(DIM));
    ui.add_space(2.0);
}

fn group_chip(ui: &mut egui::Ui, g: &Group, picked: bool) {
    let fill = if picked {
        tint(CARD, g.color, 0.34)
    } else {
        CARD
    };
    let stroke = if picked {
        Stroke::new(1.4, rgb(g.color))
    } else {
        Stroke::new(1.0, LINE)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(7.0)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, rgb(g.color));
                ui.label(
                    RichText::new(g.name)
                        .size(11.5)
                        .color(if picked { TEXT } else { DIM }),
                );
            });
        });
}

fn swatch_row(ui: &mut egui::Ui, picked: usize, per_row: usize) {
    for (row, colors) in PALETTE.chunks(per_row).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (col, c) in colors.iter().enumerate() {
                let i = row * per_row + col;
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 4.0, rgb(*c));
                if i == picked {
                    ui.painter().rect_stroke(
                        r.expand(2.0),
                        5.0,
                        Stroke::new(1.5, TEXT),
                        StrokeKind::Outside,
                    );
                }
            }
        });
    }
}

/// Idea A: 4×4 big touch pads with an inspector and groups on the right.
fn idea_a(ui: &mut egui::Ui) {
    egui::Panel::top("a-top")
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::symmetric(18, 12)),
        )
        .show(ui, |ui| {
            header(ui, "Lorelie.rmed", "playing  Chorus A  ·  loop")
        });

    egui::Panel::right("a-side")
        .resizable(false)
        .exact_size(348.0)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ui, |ui| {
            let width = ui.available_width();
            egui::ScrollArea::vertical().max_width(width).show(ui, |ui| {
                ui.set_max_width(width);
                ui.label(RichText::new("Pad 05  ·  Chorus A").size(15.0).strong().color(TEXT));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let mut kind = 0;
                    ui.selectable_value(&mut kind, 0, "Block");
                    ui.selectable_value(&mut kind, 1, "Sample");
                    ui.selectable_value(&mut kind, 2, "Note");
                });

                section(ui, "ASSIGNMENT");
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(7.0)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(RichText::new("Block 04 — Chorus A").size(12.5).color(TEXT));
                    });
                ui.label(
                    RichText::new("tap: play now, or next when a block plays\nhold: loop it, ring fills on the pad")
                        .size(11.0)
                        .color(DIM),
                );

                section(ui, "GROUP");
                ui.horizontal_wrapped(|ui| {
                    for (i, g) in GROUPS.iter().take(4).enumerate() {
                        group_chip(ui, g, i == 2);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for (i, g) in GROUPS.iter().enumerate().skip(4) {
                        group_chip(ui, g, false);
                        let _ = i;
                    }
                    ui.label(RichText::new("+ new group").size(11.0).color(DIM));
                });

                section(ui, "BINDINGS");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("key").size(11.5).color(DIM));
                    key_chip(ui, "Q");
                    ui.add_space(14.0);
                    ui.label(RichText::new("MIDI pad").size(11.5).color(DIM));
                    key_chip(ui, "note 40");
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Esc and Space always stop all audio")
                        .size(10.5)
                        .color(DIM),
                );

                ui.separator();
                section(ui, "GROUPS");
                for (i, g) in GROUPS.iter().enumerate() {
                    let picked = i == 2;
                    let fill = if picked { tint(CARD, g.color, 0.22) } else { PANEL };
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
                                ui.painter().rect_filled(r, 3.0, rgb(g.color));
                                ui.label(RichText::new(g.name).size(12.0).color(TEXT));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(RichText::new("4 pads").size(10.5).color(DIM));
                                    },
                                );
                            });
                        });
                }
                ui.add_space(6.0);
                swatch_row(ui, 2, 16);
            });
        });

    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(egui::Margin::same(22)),
        )
        .show(ui, |ui| {
            let pads = [
                Pad::block("P01", "Intro", "#00 · 32 lines", 0, State::Idle, Some("1")),
                Pad::block(
                    "P02",
                    "Intro B",
                    "#01 · 32 lines",
                    0,
                    State::Idle,
                    Some("2"),
                ),
                Pad::block(
                    "P03",
                    "Verse",
                    "#02 · 32 lines",
                    1,
                    State::Playing,
                    Some("3"),
                ),
                Pad::block(
                    "P04",
                    "Verse Fill",
                    "#03 · 32 lines",
                    1,
                    State::Idle,
                    Some("4"),
                ),
                Pad::block(
                    "P05",
                    "Chorus A",
                    "#04 · 32 lines",
                    2,
                    State::Looping,
                    Some("Q"),
                ),
                Pad::block(
                    "P06",
                    "Chorus B",
                    "#05 · 32 lines",
                    2,
                    State::Queued,
                    Some("W"),
                ),
                Pad::block("P07", "Break", "#06 · 32 lines", 3, State::Idle, Some("E")),
                Pad::block("P08", "Drop", "#07 · 32 lines", 3, State::Idle, Some("R")),
                Pad::sample(
                    "P09",
                    "Kick",
                    "C-3 · instr 01",
                    State::Idle,
                    Some("A"),
                    Some(36),
                ),
                Pad::sample(
                    "P10",
                    "Snare",
                    "D-3 · instr 02",
                    State::Idle,
                    Some("S"),
                    Some(37),
                ),
                Pad::sample(
                    "P11",
                    "Clap",
                    "D#3 · instr 03",
                    State::Idle,
                    Some("D"),
                    Some(38),
                ),
                Pad::sample(
                    "P12",
                    "Hat",
                    "F#3 · instr 04",
                    State::Idle,
                    Some("F"),
                    Some(39),
                ),
                Pad::note("P13", "Bass", "C-2 · MIDI ch 2", "Z"),
                Pad::note("P14", "Lead", "Piano · sf2", "X"),
                Pad::sample(
                    "P15",
                    "Riser",
                    "sample · 8 bars",
                    State::Idle,
                    Some("C"),
                    None,
                ),
                Pad::block("P16", "Outro", "#08 · 32 lines", 0, State::Idle, Some("V")),
            ];
            let area = ui.max_rect();
            let columns = 4;
            let rows = 4;
            let gap = 16.0;
            let w = (area.width() - gap * (columns as f32 - 1.0)) / columns as f32;
            let h = (area.height() - gap * (rows as f32 - 1.0)) / rows as f32;
            let size = w.min(h);
            let grid_w = size * columns as f32 + gap * (columns as f32 - 1.0);
            let grid_h = size * rows as f32 + gap * (rows as f32 - 1.0);
            let left = area.left() + (area.width() - grid_w) / 2.0;
            let top = area.top() + (area.height() - grid_h) / 2.0;
            for (i, pad) in pads.iter().enumerate() {
                let col = (i % columns) as f32;
                let row = (i / columns) as f32;
                let rect = Rect::from_min_size(
                    pos2(left + col * (size + gap), top + row * (size + gap)),
                    vec2(size, size),
                );
                draw_pad(ui, rect, pad, i == 4, true);
            }
        });
}

fn key_chip(ui: &mut egui::Ui, label: &str) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).monospace().size(11.0).color(TEXT));
        });
}

/// All 64 pads of an 8×8 Launchpad-shaped grid: blocks on the top two rows, then samples and notes.
fn launchpad_pads() -> Vec<Pad> {
    let mut pads: Vec<Pad> = (0..64)
        .map(|i| Pad::empty(Box::leak(format!("P{:02}", i + 1).into_boxed_str())))
        .collect();
    let blocks: [(&'static str, &'static str, &'static str, usize, State); 16] = [
        ("Intro", "#00", "16 lines", 0, State::Idle),
        ("Intro B", "#01", "16 lines", 0, State::Idle),
        ("Verse", "#02", "32 lines", 1, State::Playing),
        ("Verse Fl", "#03", "32 lines", 1, State::Idle),
        ("Chorus A", "#04", "32 lines", 2, State::Looping),
        ("Chorus B", "#05", "32 lines", 2, State::Queued),
        ("Break", "#06", "16 lines", 3, State::Idle),
        ("Drop", "#07", "16 lines", 3, State::Idle),
        ("Verse 2", "#08", "32 lines", 1, State::Idle),
        ("Chorus C", "#09", "32 lines", 2, State::Idle),
        ("Chorus D", "#10", "32 lines", 2, State::Idle),
        ("Bridge", "#11", "16 lines", 3, State::Idle),
        ("Break 2", "#12", "16 lines", 3, State::Idle),
        ("Drop 2", "#13", "16 lines", 3, State::Idle),
        ("Outro", "#14", "32 lines", 0, State::Idle),
        ("End", "#15", "8 lines", 0, State::Idle),
    ];
    for (i, (label, sub, lines, group, state)) in blocks.into_iter().enumerate() {
        let mut p = Pad::block(pads[i].num, label, sub, group, state, None);
        p.sub = lines;
        pads[i] = p;
    }
    let samples: [(&'static str, &'static str, State); 8] = [
        ("Kick", "C-3", State::Idle),
        ("Snare", "D-3", State::Idle),
        ("Clap", "D#3", State::Playing),
        ("Rim", "E-3", State::Idle),
        ("Hat", "F#3", State::Idle),
        ("Open Hat", "G#3", State::Idle),
        ("Tom", "A-3", State::Idle),
        ("Cym", "C-4", State::Idle),
    ];
    for (i, (label, sub, state)) in samples.into_iter().enumerate() {
        let mut p = Pad::sample(pads[16 + i].num, label, sub, state, None, None);
        if i == 0 {
            p.key = Some("Z");
        }
        pads[16 + i] = p;
    }
    let notes: [(&'static str, &'static str, &'static str); 8] = [
        ("Bass C2", "ch 2", "A"),
        ("Bass D2", "ch 2", "S"),
        ("Sub", "ch 2", "D"),
        ("Lead C4", "sf2", "F"),
        ("Lead E4", "sf2", "G"),
        ("Pluck", "sf2", "H"),
        ("Pad", "ch 3", "J"),
        ("Stab", "sf2", "K"),
    ];
    for (i, (label, sub, key)) in notes.into_iter().enumerate() {
        pads[24 + i] = Pad::note(pads[24 + i].num, label, sub, key);
    }
    pads[32] = Pad::sample(pads[32].num, "Vox Oh", "slot 09", State::Idle, None, None);
    pads[33] = Pad::sample(pads[33].num, "Vox Ah", "slot 10", State::Idle, None, None);
    pads[34] = Pad::sample(pads[34].num, "Riser", "slot 11", State::Idle, None, None);
    pads[35] = Pad::sample(pads[35].num, "Down", "slot 12", State::Idle, None, None);
    pads[36] = Pad::block(pads[36].num, "Fill", "#16", 2, State::Idle, None);
    pads[37] = Pad::block(pads[37].num, "Fill 2", "#17", 2, State::Idle, None);
    pads[38] = Pad::block(pads[38].num, "Break 3", "#18", 3, State::Idle, None);
    pads[39] = Pad::block(pads[39].num, "Outro 2", "#19", 0, State::Idle, None);
    pads[40] = Pad::block(pads[40].num, "Intro C", "#20", 0, State::Idle, None);
    pads[41] = Pad::sample(pads[41].num, "FX 1", "slot 13", State::Idle, None, None);
    pads
}

/// Idea B: the same pads as an 8×8 Launchpad X-shaped grid, mirrored from the hardware.
fn idea_b(ui: &mut egui::Ui) {
    egui::Panel::top("b-top")
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::symmetric(18, 12)),
        )
        .show(ui, |ui| {
            header(
                ui,
                "Lorelie.rmed",
                "Chorus A  ·  loop  ·  8×8 Launchpad mirror",
            )
        });

    egui::Panel::right("b-side")
        .resizable(false)
        .exact_size(288.0)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ui, |ui| {
            let width = ui.available_width();
            egui::ScrollArea::vertical().max_width(width).show(ui, |ui| {
                ui.set_max_width(width);
                ui.label(RichText::new("Pad 05  ·  Chorus A").size(14.0).strong().color(TEXT));
                ui.add_space(4.0);
                ui.label(RichText::new("Block 04 · 32 lines").size(11.5).color(DIM));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    chip(ui, "loop", [166, 140, 82]);
                    chip(ui, "next: Chorus B", [166, 140, 82]);
                });
                section(ui, "GROUP");
                for (row, groups) in GROUPS.chunks(3).enumerate() {
                    ui.horizontal(|ui| {
                        for (col, g) in groups.iter().enumerate() {
                            group_chip(ui, g, row == 0 && col == 2);
                        }
                    });
                }
                section(ui, "COLOUR");
                swatch_row(ui, 2, 12);
                section(ui, "BINDINGS");
                ui.horizontal(|ui| {
                    key_chip(ui, "Q");
                    ui.label(RichText::new("key   ·  MIDI pad learns").size(11.0).color(DIM));
                });
                ui.separator();
                section(ui, "MIDI PADS");
                ui.add(
                    egui::Label::new(
                        RichText::new("Launchpad X — connected\nTap a pad here, then press a pad on the Launchpad to bind it.")
                            .size(11.0)
                            .color(DIM),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.add(
                    egui::Button::new(RichText::new("learn from MIDI pad…").size(11.5).color(TEXT))
                        .fill(tint(CARD, [232, 117, 48], 0.18))
                        .stroke(Stroke::new(1.0, tint(LINE, [232, 117, 48], 0.9)))
                        .corner_radius(7.0),
                );
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "A pad shows its block or note, its group colour and whether it loops, is queued or idle.",
                        )
                        .size(11.0)
                        .color(DIM),
                    )
                    .wrap(),
                );
            });
        });

    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(egui::Margin::same(18)),
        )
        .show(ui, |ui| {
            let pads = launchpad_pads();
            let area = ui.max_rect();
            // The device body: grid plus a right column of group buttons.
            let body_w = area.width().min((area.height() - 32.0) * 1.01 + 66.0);
            let body = Rect::from_center_size(area.center(), vec2(body_w, area.height() - 8.0));
            let p = ui.painter();
            p.rect_filled(body, 18.0, Color32::from_rgb(21, 23, 28));
            p.rect_stroke(body, 18.0, Stroke::new(1.0, LINE), StrokeKind::Inside);

            let inset = 20.0;
            let col_w = 52.0;
            let grid_rect = Rect::from_min_max(
                pos2(body.left() + inset, body.top() + inset),
                pos2(body.right() - col_w - inset, body.bottom() - inset),
            );
            let gap = 7.0;
            let cell =
                ((grid_rect.width() - gap * 7.0) / 8.0).min((grid_rect.height() - gap * 7.0) / 8.0);
            let grid_w = cell * 8.0 + gap * 7.0;
            let grid_h = cell * 8.0 + gap * 7.0;
            let left = grid_rect.center().x - grid_w / 2.0;
            let top = grid_rect.center().y - grid_h / 2.0;
            for (i, pad) in pads.iter().enumerate() {
                let col = (i % 8) as f32;
                let row = (i / 8) as f32;
                let rect = Rect::from_min_size(
                    pos2(left + col * (cell + gap), top + row * (cell + gap)),
                    vec2(cell, cell),
                );
                draw_pad(ui, rect, pad, i == 4, false);
            }
            // The right-hand column of round group buttons, as on the Launchpad.
            let cx = body.right() - inset - col_w / 2.0 + 8.0;
            for i in 0..8 {
                let at = pos2(cx, top + cell / 2.0 + i as f32 * (cell + gap) + 4.0 * gap);
                if let Some(g) = GROUPS.get(i) {
                    let selected = i == 2;
                    p.circle_filled(at, 15.0, tint(Color32::from_rgb(21, 23, 28), g.color, 0.75));
                    p.circle_stroke(
                        at,
                        15.0,
                        Stroke::new(
                            if selected { 2.0 } else { 1.0 },
                            if selected { TEXT } else { rgb(g.color) },
                        ),
                    );
                    p.text(
                        at + vec2(0.0, 22.0),
                        Align2::CENTER_CENTER,
                        g.name,
                        FontId::proportional(9.0),
                        if selected { TEXT } else { DIM },
                    );
                } else {
                    p.circle_filled(at, 15.0, CARD);
                    p.circle_stroke(at, 15.0, Stroke::new(1.0, LINE));
                }
            }
        });
}

/// Idea C: what a press does, the long-press ring, a sample pad, and the groups/colour editor.
fn idea_c(ui: &mut egui::Ui) {
    egui::Panel::top("c-top")
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::symmetric(18, 12)),
        )
        .show(ui, |ui| {
            header(ui, "Lorelie.rmed", "Chorus A  ·  loop  ·  next: Chorus B")
        });

    egui::Panel::bottom("c-foot")
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::symmetric(18, 8)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(
                        "playing   Chorus A  [loop]     next   Chorus B     pad 05 selected",
                    )
                    .monospace()
                    .size(11.0)
                    .color(DIM),
                );
            });
        });

    egui::Panel::right("c-side")
        .resizable(false)
        .exact_size(344.0)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ui, |ui| {
            ui.label(
                RichText::new("Groups & colours")
                    .size(14.5)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Each group has a name and a colour; a pad takes its group's, or its own.",
                )
                .size(11.0)
                .color(DIM),
            );
            section(ui, "GROUPS");
            for (i, g) in GROUPS.iter().enumerate() {
                let picked = i == 2;
                let fill = if picked {
                    tint(CARD, g.color, 0.22)
                } else {
                    PANEL
                };
                egui::Frame::new()
                    .fill(fill)
                    .stroke(if picked {
                        Stroke::new(1.2, tint(LINE, g.color, 0.95))
                    } else {
                        Stroke::new(1.0, PANEL)
                    })
                    .corner_radius(7.0)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 4.0, rgb(g.color));
                            ui.label(RichText::new(g.name).size(12.0).color(TEXT));
                            if picked {
                                ui.label(RichText::new("rename").size(10.0).color(DIM));
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new("4 pads").size(10.5).color(DIM));
                                },
                            );
                        });
                    });
            }
            ui.add_space(4.0);
            ui.label(RichText::new("+ new group").size(11.0).color(DIM));
            section(ui, "CHORUS COLOUR");
            swatch_row(ui, 2, 12);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                key_chip(ui, "ochre");
                key_chip(ui, "#A68C52");
                key_chip(ui, "4 pads");
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Saved with the editor for now;\nthe .rmed format is not touched yet.",
                )
                .size(11.0)
                .color(DIM),
            );
        });

    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(egui::Margin::same(24)),
        )
        .show(ui, |ui| {
            let area = ui.max_rect();
            let demos: [(&Pad, &str, &str); 4] = [
                (
                    &Pad::block(
                        "P03",
                        "Verse",
                        "#02 · 32 lines",
                        1,
                        State::Playing,
                        Some("3"),
                    ),
                    "TAP  ·  nothing playing",
                    "starts at once",
                ),
                (
                    &Pad::block(
                        "P06",
                        "Chorus B",
                        "#05 · 32 lines",
                        2,
                        State::Queued,
                        Some("W"),
                    ),
                    "TAP  ·  a block is playing",
                    "waits for it to end,\npad says NEXT",
                ),
                (
                    &Pad::block(
                        "P05",
                        "Chorus A",
                        "#04 · 32 lines",
                        2,
                        State::Looping,
                        Some("Q"),
                    ),
                    "HOLD  ·  long press",
                    "ring fills, then loops ·\npad keeps a loop mark",
                ),
                (
                    &Pad::sample(
                        "P09",
                        "Kick",
                        "C-3 · instr 01",
                        State::Playing,
                        Some("A"),
                        Some(36),
                    ),
                    "SAMPLE PAD",
                    "mixes at once,\nany time",
                ),
            ];
            let gap = 18.0;
            let size = ((area.width() - gap * 3.0) / 4.0).min(214.0);
            let total_w = size * 4.0 + gap * 3.0;
            let left = area.left() + (area.width() - total_w) / 2.0;
            let top = area.top() + 18.0;
            for (i, (pad, title, caption)) in demos.iter().enumerate() {
                let rect = Rect::from_min_size(
                    pos2(left + i as f32 * (size + gap), top),
                    vec2(size, size),
                );
                draw_pad(ui, rect, pad, false, true);
                if i == 2 {
                    // The hold ring filling around a long press.
                    let ring = rect.expand(11.0);
                    let p = ui.painter();
                    let center = ring.center();
                    let radius = ring.width().min(ring.height()) / 2.0;
                    let mut pts = Vec::new();
                    for step in 0..=40 {
                        let t = step as f32 / 40.0;
                        let a = -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::TAU * 0.72;
                        pts.push(center + vec2(a.cos() * radius, a.sin() * radius));
                    }
                    p.add(egui::Shape::line(
                        pts,
                        Stroke::new(3.0, rgb(GROUPS[2].color)),
                    ));
                    let _ = ACCENT;
                }
                let p = ui.painter();
                p.text(
                    pos2(rect.center().x, rect.bottom() + 18.0),
                    Align2::CENTER_TOP,
                    *title,
                    FontId::monospace(11.5),
                    tint(TEXT, [255, 255, 255], 0.0),
                );
                for (line, caption) in caption.split('\n').enumerate() {
                    p.text(
                        pos2(rect.center().x, rect.bottom() + 37.0 + line as f32 * 16.0),
                        Align2::CENTER_TOP,
                        caption,
                        FontId::proportional(11.5),
                        DIM,
                    );
                }
            }
        });
}

/// A deck tab for the DJ A/B top bar.
fn deck_tab(ui: &mut egui::Ui, deck: &str, module: &str, active: bool) {
    let color = if active {
        [166, 140, 82]
    } else {
        [92, 112, 150]
    };
    let fill = if active {
        tint(CARD, color, 0.32)
    } else {
        PANEL
    };
    let stroke = if active {
        Stroke::new(1.6, rgb(color))
    } else {
        Stroke::new(1.0, LINE)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(deck)
                        .monospace()
                        .strong()
                        .size(13.0)
                        .color(if active { TEXT } else { DIM }),
                );
                ui.label(
                    RichText::new(module)
                        .size(12.0)
                        .color(if active { TEXT } else { DIM }),
                );
                if active {
                    ui.label(RichText::new("ACTIVE").size(9.5).strong().color(rgb(color)));
                }
            });
        });
}

/// Idea D: DJ A/B — two loaded modules, each with its own pads and keys, one active at a time.
fn idea_d(ui: &mut egui::Ui) {
    egui::Panel::top("d-top")
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::symmetric(18, 12)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("ROCKTAMED").size(13.0).strong().color(DIM));
                ui.label(RichText::new("LIVE").size(13.0).strong().color(ACCENT));
                ui.add_space(10.0);
                deck_tab(ui, "A", "Lorelie.rmed", true);
                deck_tab(ui, "B", "Abba Forever.rmed", false);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Button::new(
                            RichText::new("STOP ALL   Esc / Space")
                                .size(11.5)
                                .strong()
                                .color(TEXT),
                        )
                        .fill(Color32::from_rgb(112, 44, 42))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(214, 108, 98)))
                        .corner_radius(8.0),
                    );
                    ui.add_space(8.0);
                    ui.add(
                        egui::Button::new(RichText::new("learn pad…").size(11.5).color(TEXT))
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(8.0),
                    );
                    ui.add_space(6.0);
                    chip(ui, "Launchpad X", [92, 112, 150]);
                });
            });
        });

    egui::Panel::right("d-side")
        .resizable(false)
        .exact_size(344.0)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ui, |ui| {
            ui.label(RichText::new("Deck B — inactive").size(14.0).strong().color(TEXT));
            ui.label(RichText::new("Abba Forever.rmed · 31 blocks").size(11.0).color(DIM));
            ui.add_space(6.0);
            let (area, _) = ui.allocate_exact_size(vec2(296.0, 296.0), egui::Sense::hover());
            let gap = 6.0;
            let cell = (area.width() - gap * 3.0) / 4.0;
            let ghost = [
                ("Intro", 0),
                ("Verse", 1),
                ("Chorus", 2),
                ("Break", 3),
                ("Kick", 4),
                ("Snare", 4),
                ("Hat", 4),
                ("Clap", 4),
                ("Bass", 5),
                ("Lead", 5),
                ("Pluck", 5),
                ("Pad", 5),
                ("", 0),
                ("", 0),
                ("", 0),
                ("", 0),
            ];
            for (i, (label, group)) in ghost.iter().enumerate() {
                let col = (i % 4) as f32;
                let row = (i / 4) as f32;
                let rect = Rect::from_min_size(
                    pos2(area.left() + col * (cell + gap), area.top() + row * (cell + gap)),
                    vec2(cell, cell),
                );
                let pad = if label.is_empty() {
                    Pad::empty("")
                } else {
                    Pad::block("", label, "", *group, State::Idle, None)
                };
                draw_pad(ui, rect, &pad, false, false);
            }
            ui.painter().rect_filled(
                area.expand(6.0),
                8.0,
                Color32::from_rgba_unmultiplied(15, 17, 21, 150),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::Button::new(RichText::new("activate deck B").size(11.5).color(TEXT))
                        .fill(tint(CARD, [166, 140, 82], 0.25))
                        .stroke(Stroke::new(1.0, tint(LINE, [166, 140, 82], 0.95)))
                        .corner_radius(7.0),
                );
                ui.add(
                    egui::Button::new(RichText::new("remove").size(11.5).color(TEXT))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(7.0),
                );
                ui.add(
                    egui::Button::new(RichText::new("load…").size(11.5).color(TEXT))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(7.0),
                );
            });
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Deck B has its own pads and key bindings. Switch to it and its pads are live.\n\nDeck A is active: it cannot be removed or loaded over — switch to the other deck first.",
                    )
                    .size(11.0)
                    .color(DIM),
                )
                .wrap(),
            );
        });

    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(egui::Margin::same(22)),
        )
        .show(ui, |ui| {
            let pads = [
                Pad::block("P01", "Intro", "#00 · 32 lines", 0, State::Idle, Some("1")),
                Pad::block(
                    "P02",
                    "Intro B",
                    "#01 · 32 lines",
                    0,
                    State::Idle,
                    Some("2"),
                ),
                Pad::block(
                    "P03",
                    "Verse",
                    "#02 · 32 lines",
                    1,
                    State::Playing,
                    Some("3"),
                ),
                Pad::block(
                    "P04",
                    "Verse Fill",
                    "#03 · 32 lines",
                    1,
                    State::Idle,
                    Some("4"),
                ),
                Pad::block(
                    "P05",
                    "Chorus A",
                    "#04 · 32 lines",
                    2,
                    State::Looping,
                    Some("Q"),
                ),
                Pad::block(
                    "P06",
                    "Chorus B",
                    "#05 · 32 lines",
                    2,
                    State::Queued,
                    Some("W"),
                ),
                Pad::block("P07", "Break", "#06 · 32 lines", 3, State::Idle, Some("E")),
                Pad::block("P08", "Drop", "#07 · 32 lines", 3, State::Idle, Some("R")),
                Pad::sample(
                    "P09",
                    "Kick",
                    "C-3 · instr 01",
                    State::Idle,
                    Some("A"),
                    Some(36),
                ),
                Pad::sample(
                    "P10",
                    "Snare",
                    "D-3 · instr 02",
                    State::Idle,
                    Some("S"),
                    Some(37),
                ),
                Pad::sample(
                    "P11",
                    "Clap",
                    "D#3 · instr 03",
                    State::Idle,
                    Some("D"),
                    Some(38),
                ),
                Pad::sample(
                    "P12",
                    "Hat",
                    "F#3 · instr 04",
                    State::Idle,
                    Some("F"),
                    Some(39),
                ),
                Pad::note("P13", "Bass", "C-2 · MIDI ch 2", "Z"),
                Pad::note("P14", "Lead", "Piano · sf2", "X"),
                Pad::sample(
                    "P15",
                    "Riser",
                    "sample · 8 bars",
                    State::Idle,
                    Some("C"),
                    None,
                ),
                Pad::block("P16", "Outro", "#08 · 32 lines", 0, State::Idle, Some("V")),
            ];
            let area = ui.max_rect();
            let columns = 4;
            let rows = 4;
            let gap = 16.0;
            let w = (area.width() - gap * (columns as f32 - 1.0)) / columns as f32;
            let h = (area.height() - gap * (rows as f32 - 1.0)) / rows as f32;
            let size = w.min(h);
            let grid_w = size * columns as f32 + gap * (columns as f32 - 1.0);
            let grid_h = size * rows as f32 + gap * (rows as f32 - 1.0);
            let left = area.left() + (area.width() - grid_w) / 2.0;
            let top = area.top() + (area.height() - grid_h) / 2.0;
            for (i, pad) in pads.iter().enumerate() {
                let col = (i % columns) as f32;
                let row = (i / columns) as f32;
                let rect = Rect::from_min_size(
                    pos2(left + col * (size + gap), top + row * (size + gap)),
                    vec2(size, size),
                );
                draw_pad(ui, rect, pad, i == 4, true);
            }
        });
}

fn save(name: &str, size: [f32; 2], mut draw: impl FnMut(&mut egui::Ui) + 'static) {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(vec2(size[0], size[1]))
        .wgpu()
        .build_ui(move |ui| {
            ui.ctx().set_visuals(egui::Visuals::dark());
            draw(ui);
        });
    harness.run_steps(3);
    let path = format!("docs/src/dev/pads/{name}.png");
    harness.render().unwrap().save(&path).unwrap();
    println!("wrote {path}");
}

fn main() {
    std::fs::create_dir_all("docs/src/dev/pads").unwrap();
    save("idea-a-touch-4x4", [1160.0, 780.0], idea_a);
    save("idea-b-launchpad-8x8", [1200.0, 820.0], idea_b);
    save("idea-c-press-states", [1160.0, 640.0], idea_c);
    save("idea-d-decks-ab", [1200.0, 780.0], idea_d);
}
