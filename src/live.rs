// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rocktamed Live: the pad player's model, its settings, the sample pool and the player engine.
//!
//! Standard library only, so the model and the engine can be tested without a window or an audio
//! device. The binary `rocktamed-live` puts the window and the cpal stream around this; the design
//! is in `docs/src/dev/live.md`.

use std::path::{Path, PathBuf};

use crate::mmd::{Module, SampleData};
use crate::replay::Player;

/// Pads in the main grid.
pub const PADS: usize = 16;
/// Setup slots: A and B.
pub const SETUPS: usize = 2;
/// Live voices for sample and note pads, as many as `replay::JAM_VOICES`.
pub const VOICES: usize = 8;

/// What a group is called and the colour it paints its pads, from the editor's track palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub color: [u8; 3],
}

/// The six starter groups, the same as the mockups.
pub fn default_groups() -> Vec<Group> {
    let group = |name: &str, color| Group {
        name: name.into(),
        color,
    };
    vec![
        group("Intro", [82, 136, 142]),
        group("Verse", [92, 112, 150]),
        group("Chorus", [166, 140, 82]),
        group("Break", [134, 104, 146]),
        group("Samples", [104, 140, 110]),
        group("Notes", [164, 112, 128]),
    ]
}

/// The default key of each pad: row by row, leaving Esc and Space for stop-all.
pub fn default_keys() -> [Option<char>; PADS] {
    let keys = [
        '1', '2', '3', '4', 'Q', 'W', 'E', 'R', 'A', 'S', 'D', 'F', 'Z', 'X', 'C', 'V',
    ];
    std::array::from_fn(|i| Some(keys[i]))
}

/// What a pad plays, and where its asset comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Assign {
    /// A block of setup `setup` (0 is A, 1 is B).
    Block { setup: u8, block: u16 },
    /// An instrument slot (0-based) and MED note of setup `setup`.
    Instrument { setup: u8, slot: u8, note: i16 },
    /// A sample loaded into Live's pool, by its file's path.
    LiveSample { path: String, note: i16 },
}

impl Assign {
    /// The small tag that says where a pad's asset came from: `A`, `B` or `S`.
    pub fn tag(&self) -> &'static str {
        match self {
            Assign::Block { setup, .. } | Assign::Instrument { setup, .. } => match setup {
                0 => "A",
                1 => "B",
                _ => "?",
            },
            Assign::LiveSample { .. } => "S",
        }
    }

    /// Which asset it is: `A`, `B` (setups) or `Live`.
    pub fn source(&self) -> u8 {
        match self {
            Assign::Block { setup, .. } | Assign::Instrument { setup, .. } => *setup,
            Assign::LiveSample { .. } => 2,
        }
    }

    pub fn is_block(&self) -> bool {
        matches!(self, Assign::Block { .. })
    }
}

/// One pad of the main grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Pad {
    pub assign: Option<Assign>,
    /// Sample/note pads: gated while held (true) or one-shot (false).
    pub gate: bool,
    pub group: u8,
    pub key: Option<char>,
}

impl Pad {
    pub fn empty(group: u8, key: Option<char>) -> Self {
        Pad {
            assign: None,
            gate: true,
            group,
            key,
        }
    }
}

/// One sample in Live's pool: kept locally between runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolEntry {
    pub path: String,
    pub size: u64,
    /// The key (MED note) the sample plays at; 25 is C-3, its own speed. Kept with the sample so
    /// the next load knows it.
    pub key: i16,
}

impl PoolEntry {
    /// Its name, the file stem.
    pub fn name(&self) -> String {
        Path::new(&self.path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone())
    }

    pub fn exists(&self) -> bool {
        Path::new(&self.path).is_file()
    }
}

/// Live's settings: setups, the main grid, groups, the sample pool and its folders.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Module path loaded in setups A and B.
    pub setups: [Option<String>; SETUPS],
    pub pads: [Pad; PADS],
    pub groups: Vec<Group>,
    /// Folders the sample pool is scanned from.
    pub pool_folders: Vec<String>,
    /// What the last scan found.
    pub pool: Vec<PoolEntry>,
}

impl Default for Settings {
    fn default() -> Self {
        let keys = default_keys();
        let groups = default_groups();
        Settings {
            setups: [None, None],
            pads: std::array::from_fn(|i| {
                let group = match i {
                    0..=3 => 0,
                    4..=7 => 1,
                    8..=11 => 2,
                    _ => 4,
                };
                Pad::empty(group, keys[i])
            }),
            groups,
            pool_folders: Vec::new(),
            pool: Vec::new(),
        }
    }
}

/// The extensions the pool scan looks at: the formats `import` reads, minus raw files, which any
/// file might be.
const SAMPLE_EXT: [&str; 9] = [
    "wav", "wave", "aif", "aiff", "aifc", "svx", "8svx", "16sv", "iff",
];

impl Settings {
    /// Read the text settings, skipping unknown or malformed lines.
    pub fn parse(text: &str) -> Self {
        let mut out = Settings::default();
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((head, rest)) = line.split_once(' ') else {
                continue;
            };
            match head {
                "setup" => {
                    let Some((slot, path)) = rest.split_once(' ') else {
                        continue;
                    };
                    let index = match slot {
                        "A" => 0,
                        "B" => 1,
                        _ => continue,
                    };
                    let path = path.to_string();
                    if !path.is_empty() {
                        out.setups[index] = Some(path);
                    }
                }
                "group" => {
                    // group <idx> <r> <g> <b> <name...>
                    let mut it = rest.splitn(5, ' ');
                    let (Some(Ok(i)), Some(Ok(r)), Some(Ok(g)), Some(Ok(b)), Some(name)) = (
                        it.next().map(str::parse::<usize>),
                        it.next().map(str::parse::<u8>),
                        it.next().map(str::parse::<u8>),
                        it.next().map(str::parse::<u8>),
                        it.next(),
                    ) else {
                        continue;
                    };
                    let name = name.trim();
                    if name.is_empty() || i > 63 {
                        continue;
                    }
                    if i >= out.groups.len() {
                        out.groups.resize_with(i + 1, || Group {
                            name: String::new(),
                            color: [128, 128, 128],
                        });
                    }
                    out.groups[i] = Group {
                        name: name.to_string(),
                        color: [r, g, b],
                    };
                }
                "pad" => {
                    // pad <idx> block <A|B> <block> <group> <key|->
                    // pad <idx> inst <A|B> <slot> <note> <gate|oneshot> <group> <key|->
                    // pad <idx> live <note> <gate|oneshot> <group> <key|-> <path...>
                    let mut words = rest.split(' ');
                    let Some(Ok(index)) = words.next().map(str::parse::<usize>) else {
                        continue;
                    };
                    if index >= PADS {
                        continue;
                    }
                    let Some(kind) = words.next() else { continue };
                    let pad = out.pads.get_mut(index).expect("bounds checked");
                    let parse_key = |w: Option<&str>| match w {
                        Some("-") | None => None,
                        Some(s) => s.chars().next(),
                    };
                    match kind {
                        "block" => {
                            let (Some(setup), Some(Ok(block)), Some(Ok(group)), key) = (
                                words.next(),
                                words.next().map(str::parse::<u16>),
                                words.next().map(str::parse::<u8>),
                                parse_key(words.next()),
                            ) else {
                                continue;
                            };
                            let Some(setup) = setup_index(setup) else {
                                continue;
                            };
                            pad.assign = Some(Assign::Block { setup, block });
                            pad.group = group;
                            pad.key = key;
                        }
                        "inst" => {
                            let (
                                Some(setup),
                                Some(Ok(slot)),
                                Some(Ok(note)),
                                Some(mode),
                                Some(Ok(group)),
                                key,
                            ) = (
                                words.next(),
                                words.next().map(str::parse::<u8>),
                                words.next().map(str::parse::<i16>),
                                words.next(),
                                words.next().map(str::parse::<u8>),
                                parse_key(words.next()),
                            )
                            else {
                                continue;
                            };
                            let Some(setup) = setup_index(setup) else {
                                continue;
                            };
                            pad.assign = Some(Assign::Instrument { setup, slot, note });
                            pad.gate = mode != "oneshot";
                            pad.group = group;
                            pad.key = key;
                        }
                        "live" => {
                            let (Some(Ok(note)), Some(mode), Some(Ok(group)), key) = (
                                words.next().map(str::parse::<i16>),
                                words.next(),
                                words.next().map(str::parse::<u8>),
                                parse_key(words.next()),
                            ) else {
                                continue;
                            };
                            let path = words.collect::<Vec<_>>().join(" ");
                            if path.is_empty() {
                                continue;
                            }
                            pad.assign = Some(Assign::LiveSample { path, note });
                            pad.gate = mode != "oneshot";
                            pad.group = group;
                            pad.key = key;
                        }
                        _ => {}
                    }
                }
                "pool-folder" => {
                    if !rest.is_empty() {
                        let path = rest.to_string();
                        if !out.pool_folders.contains(&path) {
                            out.pool_folders.push(path);
                        }
                    }
                }
                "pool-entry" => {
                    // pool-entry <size> <key> <path...>, or the old form without a key.
                    let mut words = rest.splitn(3, ' ');
                    let (Some(Ok(size)), Some(second)) =
                        (words.next().map(str::parse::<u64>), words.next())
                    else {
                        continue;
                    };
                    let third = words.next();
                    let (key, path) = match (second.parse::<i16>(), third) {
                        (Ok(key), Some(path)) if !path.is_empty() => (key, path.to_string()),
                        _ => (
                            25,
                            match third {
                                Some(tail) => format!("{second} {tail}"),
                                None => second.to_string(),
                            },
                        ),
                    };
                    if !path.is_empty() {
                        out.pool.push(PoolEntry {
                            path,
                            size,
                            key: key.clamp(1, 63),
                        });
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn format(&self) -> String {
        let mut out = String::new();
        for (i, path) in self.setups.iter().enumerate() {
            if let Some(path) = path {
                out.push_str(&format!(
                    "setup {} {path}\n",
                    if i == 0 { "A" } else { "B" }
                ));
            }
        }
        for (i, g) in self.groups.iter().enumerate() {
            if !g.name.is_empty() {
                out.push_str(&format!(
                    "group {i} {} {} {} {}\n",
                    g.color[0],
                    g.color[1],
                    g.color[2],
                    g.name.replace('\n', " ")
                ));
            }
        }
        for (i, pad) in self.pads.iter().enumerate() {
            let key = pad.key.map(|c| c.to_string()).unwrap_or_else(|| "-".into());
            match &pad.assign {
                None => {}
                Some(Assign::Block { setup, block }) => out.push_str(&format!(
                    "pad {i} block {} {block} {} {key}\n",
                    setup_name(*setup),
                    pad.group
                )),
                Some(Assign::Instrument { setup, slot, note }) => out.push_str(&format!(
                    "pad {i} inst {} {slot} {note} {} {} {key}\n",
                    setup_name(*setup),
                    if pad.gate { "gate" } else { "oneshot" },
                    pad.group
                )),
                Some(Assign::LiveSample { path, note }) => out.push_str(&format!(
                    "pad {i} live {note} {} {} {key} {path}\n",
                    if pad.gate { "gate" } else { "oneshot" },
                    pad.group
                )),
            }
        }
        for folder in &self.pool_folders {
            out.push_str(&format!("pool-folder {folder}\n"));
        }
        for entry in &self.pool {
            out.push_str(&format!(
                "pool-entry {} {} {}\n",
                entry.size, entry.key, entry.path
            ));
        }
        out
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn store(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.format())
    }

    /// The colour a pad takes from its group, or grey for a group not there.
    pub fn group_color(&self, group: u8) -> [u8; 3] {
        self.groups
            .get(group as usize)
            .map(|g| g.color)
            .unwrap_or([120, 126, 138])
    }

    /// Scan the folders for sample files, replacing the pool. Returns problems to show.
    pub fn scan_pool(&mut self) -> Vec<String> {
        let old: Vec<(String, i16)> = self.pool.iter().map(|e| (e.path.clone(), e.key)).collect();
        let mut found = Vec::new();
        let mut warnings = Vec::new();
        for folder in &self.pool_folders {
            scan_dir(Path::new(folder), &mut found, 0, &mut warnings);
        }
        for entry in &mut found {
            if let Some((_, key)) = old.iter().find(|(path, _)| path == &entry.path) {
                entry.key = *key;
            }
        }
        found.sort_by(|a, b| {
            a.name()
                .to_lowercase()
                .cmp(&b.name().to_lowercase())
                .then(a.path.cmp(&b.path))
        });
        found.dedup_by(|a, b| a.path == b.path);
        self.pool = found;
        warnings
    }
}

fn setup_name(setup: u8) -> &'static str {
    match setup {
        0 => "A",
        _ => "B",
    }
}

fn setup_index(word: &str) -> Option<u8> {
    match word {
        "A" => Some(0),
        "B" => Some(1),
        _ => None,
    }
}

/// Live's settings file, in the same folder as the editor's: `live` beside `settings`.
pub fn settings_path() -> Option<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    }?;
    Some(base.join("rocktamed").join("live"))
}

fn scan_dir(dir: &Path, out: &mut Vec<PoolEntry>, depth: usize, warnings: &mut Vec<String>) {
    if depth > 16 {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            warnings.push(format!("{}: {e}", dir.display()));
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            scan_dir(&path, out, depth + 1, warnings);
        } else if kind.is_file() {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if SAMPLE_EXT.contains(&ext.as_str()) {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(PoolEntry {
                    path: path.to_string_lossy().into_owned(),
                    size,
                    key: 25,
                });
            }
        }
    }
}

/// A source pad derived from a loaded module, for dragging into the main grid: a block or a
/// sample instrument with its default note (C-3, MED 25).
#[derive(Debug, Clone, PartialEq)]
pub struct SourcePad {
    pub label: String,
    pub sub: String,
    pub assign: Assign,
}

/// The pads a loaded module offers as sources, for setup `setup`.
pub fn source_pads(module: &Module, setup: u8) -> Vec<SourcePad> {
    let mut out = Vec::new();
    for (i, block) in module.blocks.iter().enumerate() {
        out.push(SourcePad {
            label: if block.name.is_empty() {
                format!("Block {i}")
            } else {
                block.name.clone()
            },
            sub: format!("#{i}"),
            assign: Assign::Block {
                setup,
                block: i as u16,
            },
        });
    }
    for (slot, sample) in module.samples.iter().enumerate() {
        let Some(sample) = sample else { continue };
        if pcm_to_f32(&sample.data).is_none() {
            continue;
        }
        let name = module
            .instrument_names
            .get(slot)
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Instr {:02}", slot + 1));
        out.push(SourcePad {
            label: name,
            sub: format!("slot {:02}", slot + 1),
            assign: Assign::Instrument {
                setup,
                slot: slot.min(255) as u8,
                note: 25,
            },
        });
    }
    out
}

/// Convert a sample to mono `f32`, for the Live voices. Synthetic and hybrid payloads are not
/// ordinary PCM and are left out for now.
pub fn pcm_to_f32(data: &SampleData) -> Option<Vec<f32>> {
    Some(match data {
        SampleData::Pcm8(d) => d.iter().map(|&v| v as f32 / 128.0).collect(),
        SampleData::MultiOctave { data, .. } => data.iter().map(|&v| v as f32 / 128.0).collect(),
        SampleData::Pcm16(d) => d.iter().map(|&v| v as f32 / 32768.0).collect(),
        SampleData::Synth(_) | SampleData::Hybrid(_) => return None,
    })
}

/// Read a sample file (WAV, AIFF/AIFC, IFF 8SVX/16SV or raw) as mono `f32`.
pub fn read_sample(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let imported = crate::import::read(&bytes)?;
    pcm_to_f32(&imported.sample.data).ok_or_else(|| format!("{}: no PCM samples", path.display()))
}

/// Clear every main-grid pad except `keep`, a pad left playing on loop. The pads' keys, groups
/// and gate settings stay; their assignments go.
pub fn clear_all(pads: &mut [Pad; PADS], keep: Option<usize>) {
    for (i, pad) in pads.iter_mut().enumerate() {
        if Some(i) != keep {
            pad.assign = None;
        }
    }
}

/// A command from the window to the engine: one pad pressed, released or held, or stop-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// A short press of a block pad: play it once, now or after the block playing.
    Tap(u8),
    /// A long press of a block pad: play it looping, now or after the block playing.
    Loop(u8),
    /// A press of a sample or note pad: start its voice.
    Down(u8),
    /// Its release: a gated voice fades out; a one-shot ignores it.
    Up(u8),
    /// Esc or Space: stop everything at once.
    StopAll,
}

impl Command {
    /// Pack into one `u32` for a lock-free ring: the pad in the low byte, the kind above.
    pub fn pack(self) -> u32 {
        let (kind, pad) = match self {
            Command::Tap(p) => (1u32, p),
            Command::Loop(p) => (2, p),
            Command::Down(p) => (3, p),
            Command::Up(p) => (4, p),
            Command::StopAll => (5, 0),
        };
        kind << 8 | pad as u32
    }

    pub fn unpack(word: u32) -> Option<Command> {
        match word >> 8 {
            1 => Some(Command::Tap(word as u8)),
            2 => Some(Command::Loop(word as u8)),
            3 => Some(Command::Down(word as u8)),
            4 => Some(Command::Up(word as u8)),
            5 => Some(Command::StopAll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Play {
    Block {
        setup: u8,
        block: u16,
    },
    Sample {
        note: i16,
        gate: bool,
        source: u8,
        pad: u8,
    },
}

/// One sample in the engine's bank: mono `f32` at its own rate, and its gain.
#[derive(Debug)]
struct BankSample {
    data: Vec<f32>,
    gain: f32,
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    active: bool,
    pos: f64,
    step: f64,
    releasing: bool,
    env: f32,
    pad: u8,
    source: u8,
    gated: bool,
    age: u64,
}

impl Voice {
    const SILENT: Voice = Voice {
        active: false,
        pos: 0.0,
        step: 1.0,
        releasing: false,
        env: 0.0,
        pad: 0,
        source: 0,
        gated: false,
        age: 0,
    };
}

/// The runtime pads and the sample bank of one engine configuration, built off the audio
/// thread. [`Engine::adopt`] takes a new one without stopping what plays.
pub struct Config {
    generation: u64,
    pads: [Option<Play>; PADS],
    /// One sample per pad slot, so a voice of another pad keeps its sound when a new
    /// configuration is adopted.
    bank: [Option<BankSample>; PADS],
}

/// Resolve `pads` against the loaded setups and pool samples into a configuration: a pad whose
/// asset is not loaded is silent. Allocates, so never call it on the audio thread.
pub fn build_config(
    setups: &[Option<Module>; SETUPS],
    pads: &[Pad; PADS],
    pool: &[(String, Vec<f32>)],
    generation: u64,
) -> std::sync::Arc<Config> {
    let mut bank: [Option<BankSample>; PADS] = std::array::from_fn(|_| None);
    let mut play: [Option<Play>; PADS] = [None; PADS];
    for (i, pad) in pads.iter().enumerate() {
        let Some(assign) = &pad.assign else { continue };
        match assign {
            Assign::Block { setup, block } => {
                let loaded = setups
                    .get(*setup as usize)
                    .and_then(Option::as_ref)
                    .is_some_and(|m| (*block as usize) < m.blocks.len());
                if loaded {
                    play[i] = Some(Play::Block {
                        setup: *setup,
                        block: *block,
                    });
                }
            }
            Assign::Instrument { setup, slot, note } => {
                let sample = setups
                    .get(*setup as usize)
                    .and_then(Option::as_ref)
                    .and_then(|module| {
                        let sample = module.samples.get(*slot as usize)?.as_ref()?;
                        let data = pcm_to_f32(&sample.data)?;
                        let volume = module
                            .song
                            .instruments
                            .get(*slot as usize)
                            .map(|i| i.volume)
                            .unwrap_or(64);
                        Some((data, volume as f32 / 64.0))
                    });
                if let Some((data, volume)) = sample {
                    bank[i] = Some(BankSample {
                        data,
                        gain: 0.5 * volume,
                    });
                    play[i] = Some(Play::Sample {
                        note: *note,
                        gate: pad.gate,
                        source: *setup,
                        pad: i as u8,
                    });
                }
            }
            Assign::LiveSample { path, note } => {
                if let Some((_, data)) = pool.iter().find(|(p, _)| p == path) {
                    bank[i] = Some(BankSample {
                        data: data.clone(),
                        gain: 0.5,
                    });
                    play[i] = Some(Play::Sample {
                        note: *note,
                        gate: pad.gate,
                        source: 2,
                        pad: i as u8,
                    });
                }
            }
        }
    }
    std::sync::Arc::new(Config {
        generation,
        pads: play,
        bank,
    })
}

/// The Live player: one [`Player`] for the blocks of setups A and B, and a small sampler for the
/// sample and note pads (including the live-only samples). Allocating happens in [`Engine::new`]
/// and [`build_config`]; [`Engine::render`] and [`Engine::apply`] do not allocate and never block.
pub struct Engine {
    player: Player,
    /// Setup index that the player's module 0 is: 0 when A is loaded, 1 when only B is.
    primary: u8,
    config: std::sync::Arc<Config>,
    voices: [Voice; VOICES],
    rate: u32,
    age: u64,
    playing: Option<u8>,
    queued: Option<u8>,
    queued_target: Option<(u8, u16)>,
    looping: bool,
}

impl Engine {
    /// Build an engine for `rate`, from the loaded setup modules, the main grid and the pool's
    /// samples (path and mono `f32`).
    pub fn new(
        rate: u32,
        mut setups: [Option<Module>; SETUPS],
        pads: &[Pad; PADS],
        pool: &[(String, Vec<f32>)],
    ) -> Engine {
        let config = build_config(&setups, pads, pool, 0);
        Engine::assemble(rate, &mut setups, config)
    }

    /// Build an engine from modules and a configuration already built by [`build_config`].
    pub fn with_config(
        rate: u32,
        mut setups: [Option<Module>; SETUPS],
        config: std::sync::Arc<Config>,
    ) -> Engine {
        Engine::assemble(rate, &mut setups, config)
    }

    fn assemble(
        rate: u32,
        setups: &mut [Option<Module>; SETUPS],
        config: std::sync::Arc<Config>,
    ) -> Engine {
        let primary = if setups[0].is_some() { 0 } else { 1 };
        let primary_module = setups[primary]
            .take()
            .unwrap_or_else(|| Module::new_song().expect("the new-song template parses"));
        let mut player = Player::new(primary_module, rate);
        if let Some(second) = setups[1 - primary].take() {
            player.set_second_module(second);
        }
        // A loaded module stays silent until a pad is pressed: keep an order entry for
        // `play_block_from` to replace in place, then stop the player so its own sequence never
        // runs by itself.
        if player.playhead().block.is_none() {
            player.play_block(0);
        }
        player.stop();
        Engine {
            player,
            primary: primary as u8,
            config,
            voices: [Voice::SILENT; VOICES],
            rate,
            age: 0,
            playing: None,
            queued: None,
            queued_target: None,
            looping: false,
        }
    }

    /// Set the tempo of the block playing, and of the blocks to come, in beats a minute.
    pub fn set_bpm(&mut self, bpm: u16) {
        self.player.set_bpm(bpm);
    }

    /// Take a new configuration, built off the audio thread, without stopping what plays: the
    /// block keeps running and the pads map to their new assets. The window keeps its copy of
    /// the old one until [`Engine::generation`] comes back, so no bank is freed here.
    pub fn adopt(&mut self, config: std::sync::Arc<Config>) {
        self.config = config;
    }

    /// The configuration generation adopted now, for the window to release old copies.
    pub fn generation(&self) -> u64 {
        self.config.generation
    }

    /// The player's source number for setup `setup`.
    fn player_source(&self, setup: u8) -> u8 {
        if self.primary == 0 {
            setup.min(1)
        } else {
            0
        }
    }

    /// The setup a player source number names.
    fn setup_of(&self, source: u8) -> u8 {
        if self.primary == 0 {
            source
        } else {
            self.primary
        }
    }

    /// Apply one command. Called on the audio thread: no allocation.
    pub fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::Tap(pad) => self.block_press(pad, false),
            Command::Loop(pad) => self.block_press(pad, true),
            Command::Down(pad) => self.down(pad),
            Command::Up(pad) => self.up(pad),
            Command::StopAll => self.stop_all(),
        }
    }

    fn block_press(&mut self, pad: u8, looping: bool) {
        let Some(Play::Block { setup, block }) =
            self.config.pads.get(pad as usize).copied().flatten()
        else {
            return;
        };
        if self.playing.is_some() && !self.player.is_stopped() {
            self.player
                .queue_block_from(self.player_source(setup), block, looping);
            self.queued = Some(pad);
            self.queued_target = Some((setup, block));
        } else {
            self.player
                .play_block_from(self.player_source(setup), block, looping);
            self.playing = Some(pad);
            self.looping = looping;
            self.queued = None;
            self.queued_target = None;
        }
    }

    fn down(&mut self, pad: u8) {
        let Some(Play::Sample {
            note,
            gate,
            source,
            pad: pad_index,
        }) = self.config.pads.get(pad as usize).copied().flatten()
        else {
            return;
        };
        if self
            .config
            .bank
            .get(pad_index as usize)
            .is_none_or(Option::is_none)
        {
            return;
        }
        let slot = self
            .voices
            .iter()
            .position(|v| !v.active)
            .or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .map(|(i, _)| i)
            })
            .unwrap_or(0);
        self.age += 1;
        self.voices[slot] = Voice {
            active: true,
            pos: 0.0,
            step: 2f64.powf((note - 25) as f64 / 12.0),
            releasing: false,
            env: 1.0,
            pad: pad_index,
            source,
            gated: gate,
            age: self.age,
        };
    }

    fn up(&mut self, pad: u8) {
        for voice in &mut self.voices {
            if voice.active && voice.pad == pad && voice.gated && !voice.releasing {
                voice.releasing = true;
            }
        }
    }

    fn stop_all(&mut self) {
        self.player.stop();
        for voice in &mut self.voices {
            voice.active = false;
        }
        self.playing = None;
        self.queued = None;
        self.queued_target = None;
        self.looping = false;
    }

    /// Fill `out` with interleaved stereo: the block playing plus the sample voices. Allocates
    /// nothing and never blocks.
    pub fn render(&mut self, out: &mut [f32]) {
        self.player.render(out);
        let frames = out.len() / 2;
        let fade = 1.0 / (self.rate as f32 * 0.004).max(1.0);
        for voice in &mut self.voices {
            if !voice.active {
                continue;
            }
            let Some(sample) = self
                .config
                .bank
                .get(voice.pad as usize)
                .and_then(Option::as_ref)
            else {
                voice.active = false;
                continue;
            };
            let data = &sample.data;
            for frame in 0..frames {
                let at = voice.pos as usize;
                if at >= data.len() {
                    voice.active = false;
                    break;
                }
                let s = data[at] * sample.gain * voice.env;
                out[frame * 2] += s;
                out[frame * 2 + 1] += s;
                voice.pos += voice.step;
                if voice.releasing {
                    voice.env -= fade;
                    if voice.env <= 0.0 {
                        voice.active = false;
                        break;
                    }
                }
            }
        }
        // What the player is doing now, for the window: a block ended, a queued one moved in,
        // or stop-all left it silent.
        if self.player.is_stopped() {
            self.playing = None;
            self.queued = None;
            self.queued_target = None;
            self.looping = false;
        } else {
            let setup = self.setup_of(self.player.source());
            let block = self.player.playhead().block;
            if let Some(block) = block {
                if self.queued_target == Some((setup, block)) {
                    if let Some(pad) = self.queued.take() {
                        self.playing = Some(pad);
                    }
                    self.queued_target = None;
                } else if let Some(pad) = self.playing {
                    let same = matches!(
                        self.config.pads.get(pad as usize).copied().flatten(),
                        Some(Play::Block { setup: s, block: b }) if s == setup && b == block
                    );
                    if !same {
                        self.playing = self.config.pads.iter().position(|p| {
                            matches!(p, Some(Play::Block { setup: s, block: b }) if *s == setup && *b == block)
                        }).map(|i| i as u8);
                    }
                } else {
                    self.playing = self
                        .config
                        .pads
                        .iter()
                        .position(|p| {
                            matches!(p, Some(Play::Block { setup: s, block: b }) if *s == setup && *b == block)
                        })
                        .map(|i| i as u8);
                }
            }
            self.looping = self.player.block_looping();
        }
    }

    /// The block pad playing, if any.
    pub fn playing(&self) -> Option<u8> {
        self.playing
    }

    /// The block pad waiting for the block playing to end, if any.
    pub fn queued(&self) -> Option<u8> {
        self.queued
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    /// Bit `pad` set while a sample voice of that pad is sounding.
    pub fn hits(&self) -> u16 {
        let mut mask = 0u16;
        for voice in &self.voices {
            if voice.active {
                mask |= 1 << voice.pad.min(15);
            }
        }
        mask
    }

    /// How many pads from `setup` are running: a block playing or queued from it, and each
    /// sample voice sounding. Zero is when setup `setup` may be unloaded.
    pub fn running(&self, setup: u8) -> usize {
        let mut count = 0;
        if let Some(pad) = self.playing {
            if let Some(play) = self.config.pads.get(pad as usize).copied().flatten() {
                let source = match play {
                    Play::Block { setup, .. } => setup,
                    Play::Sample { source, .. } => source,
                };
                if source == setup {
                    count += 1;
                }
            }
        }
        if let (Some(pad), Some((queued_setup, _))) = (self.queued, self.queued_target) {
            let _ = pad;
            if queued_setup == setup {
                count += 1;
            }
        }
        count
            + self
                .voices
                .iter()
                .filter(|v| v.active && v.source == setup)
                .count()
    }

    /// Whether the block pad playing is still the one at `pad`: for the window's marks.
    pub fn is_playing(&self, pad: u8) -> bool {
        self.playing == Some(pad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rocktamed-live-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_round_trip() {
        let mut settings = Settings::default();
        settings.setups[0] = Some("/songs/Lorelie.rmed".into());
        settings.setups[1] = Some("/songs/Abba Forever.rmed".into());
        settings.pads[0].assign = Some(Assign::Block { setup: 0, block: 4 });
        settings.pads[1].assign = Some(Assign::Instrument {
            setup: 1,
            slot: 2,
            note: 25,
        });
        settings.pads[1].gate = false;
        settings.pads[1].group = 3;
        settings.pads[2].assign = Some(Assign::LiveSample {
            path: "/samples/air horn.wav".into(),
            note: 25,
        });
        settings.pool_folders.push("/samples".into());
        settings.pool.push(PoolEntry {
            path: "/samples/air horn.wav".into(),
            size: 42,
            key: 37,
        });
        let again = Settings::parse(&settings.format());
        assert_eq!(again, settings);
    }

    #[test]
    fn unknown_lines_are_skipped() {
        let settings = Settings::parse("what is this\npad 99 block A 0 0 -\nsetup A\n");
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn a_pool_samples_key_is_kept_across_scans_and_old_lines_still_read() {
        let dir = temp_dir("keys");
        let file = dir.join("kick.wav");
        std::fs::write(&file, b"x").unwrap();
        let mut settings = Settings::default();
        settings
            .pool_folders
            .push(dir.to_string_lossy().into_owned());
        settings.scan_pool();
        assert_eq!(settings.pool[0].key, 25, "C-3 by default");
        settings.pool[0].key = 31;
        settings.scan_pool();
        assert_eq!(settings.pool[0].key, 31, "the key stays with the sample");
        let old = Settings::parse(&format!("pool-entry 42 {}\n", file.display()));
        assert_eq!((old.pool[0].key, old.pool[0].size), (25, 42));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scanning_finds_samples_recursively_and_skips_other_files() {
        let dir = temp_dir("scan");
        std::fs::create_dir_all(dir.join("drums")).unwrap();
        std::fs::write(dir.join("kick.wav"), b"x").unwrap();
        std::fs::write(dir.join("drums/snare.AIFF"), b"y").unwrap();
        std::fs::write(dir.join("notes.txt"), b"z").unwrap();
        std::fs::write(dir.join(".hidden.wav"), b"h").unwrap();
        let mut settings = Settings::default();
        settings
            .pool_folders
            .push(dir.to_string_lossy().into_owned());
        let warnings = settings.scan_pool();
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<_> = settings.pool.iter().map(PoolEntry::name).collect();
        assert_eq!(names, ["kick", "snare"]);
        assert!(settings.pool.iter().all(PoolEntry::exists));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn module() -> Module {
        Module::parse(&crate::mmd::tests::synthetic_mmd0()).expect("parse")
    }

    fn block_pads() -> [Pad; PADS] {
        let mut pads: [Pad; PADS] = std::array::from_fn(|_| Pad::empty(0, None));
        pads[0].assign = Some(Assign::Block { setup: 0, block: 0 });
        pads[1].assign = Some(Assign::Block { setup: 0, block: 0 });
        pads
    }

    fn sounding_module() -> Module {
        let mut module = module();
        module.blocks[0].notes[0] = crate::mmd::Note {
            note: 25,
            instrument: 1,
            command: 0,
            data: 0,
        };
        if let Some(Some(sample)) = module.samples.get_mut(0) {
            if let crate::mmd::SampleData::Pcm8(ref mut data) = sample.data {
                *data = (0..256).map(|i| (i as i8).wrapping_mul(3)).collect();
            }
        }
        module
    }

    /// Loading a module must not start its song or any track by itself; only a pad press does.
    #[test]
    fn a_loaded_module_is_silent_until_a_pad_is_pressed() {
        let mut pads: [Pad; PADS] = std::array::from_fn(|_| Pad::empty(0, None));
        pads[0].assign = Some(Assign::Block { setup: 0, block: 0 });
        let mut engine = Engine::new(44_100, [Some(sounding_module()), None], &pads, &[]);
        let mut out = vec![0.0f32; 2 * 4096];
        engine.render(&mut out);
        assert_eq!(engine.playing(), None, "the loaded module played by itself");
        assert!(out.iter().all(|s| *s == 0.0), "silent before any press");
        engine.apply(Command::Tap(0));
        engine.render(&mut out);
        assert_eq!(engine.playing(), Some(0));
        assert!(out.iter().any(|s| *s != 0.0), "the pressed block sounds");
    }

    /// With a module whose order runs several blocks, a tapped pad plays its block once and
    /// stops: the sequence never runs.
    #[test]
    fn a_tapped_block_does_not_run_the_song_sequence() {
        let mut module = sounding_module();
        module.song.sequences[0].blocks = vec![0, 0, 0];
        let mut pads: [Pad; PADS] = std::array::from_fn(|_| Pad::empty(0, None));
        pads[0].assign = Some(Assign::Block { setup: 0, block: 0 });
        let mut engine = Engine::new(44_100, [Some(module), None], &pads, &[]);
        engine.apply(Command::Tap(0));
        let mut out = vec![0.0f32; 2 * 30_000];
        engine.render(&mut out);
        assert_eq!(engine.playing(), None, "the tap stopped at the block end");
        let tail = &out[out.len() - 2048..];
        assert!(tail.iter().all(|s| *s == 0.0), "silence after the block");
    }

    /// A new configuration adopted while a block loops does not stop it, and its new pads work.
    #[test]
    fn adopting_a_config_while_playing_keeps_the_block_going() {
        let setups = [Some(sounding_module()), None];
        let mut pads: [Pad; PADS] = std::array::from_fn(|_| Pad::empty(0, None));
        pads[0].assign = Some(Assign::Block { setup: 0, block: 0 });
        let mut engine = Engine::new(44_100, setups.clone(), &pads, &[]);
        engine.apply(Command::Loop(0));
        let mut out = vec![0.0f32; 2 * 4096];
        engine.render(&mut out);
        assert_eq!(engine.playing(), Some(0));
        assert!(out.iter().any(|s| *s != 0.0));

        let mut pads = pads.clone();
        pads[1].assign = Some(Assign::LiveSample {
            path: "hit.wav".into(),
            note: 25,
        });
        let config = build_config(
            &setups,
            &pads,
            &[("hit.wav".to_string(), vec![0.5f32; 512])],
            1,
        );
        engine.adopt(config);
        assert_eq!(engine.generation(), 1);
        let mut out = vec![0.0f32; 2 * 4096];
        engine.render(&mut out);
        assert_eq!(engine.playing(), Some(0), "the loop kept playing");
        assert!(out.iter().any(|s| *s != 0.0));
        engine.apply(Command::Down(1));
        let mut out = vec![0.0f32; 2 * 64];
        engine.render(&mut out);
        assert_eq!(engine.hits(), 1 << 1, "the newly dragged sample pad works");
    }

    #[test]
    fn a_block_pad_taps_and_queues_and_loops() {
        let mut engine = Engine::new(44_100, [Some(module()), None], &block_pads(), &[]);
        engine.apply(Command::Tap(0));
        assert_eq!(engine.playing(), Some(0));
        assert!(!engine.looping());
        engine.apply(Command::Tap(1));
        assert_eq!(engine.queued(), Some(1));
        assert_eq!(engine.running(0), 2, "playing and queued");
        // Run past the end of the block (2 lines of 6 ticks at tempo 33, about 10.6k frames),
        // and not so far that the next once-only block ends too.
        let mut out = vec![0.0f32; 2 * 12_000];
        engine.render(&mut out);
        assert_eq!(engine.queued(), None, "the queued block took over");
        assert_eq!(engine.playing(), Some(1));

        let mut looping = Engine::new(44_100, [Some(module()), None], &block_pads(), &[]);
        looping.apply(Command::Loop(0));
        assert!(looping.looping());
        let mut out = vec![0.0f32; 2 * 44_100];
        looping.render(&mut out);
        assert_eq!(looping.playing(), Some(0));
        assert!(looping.looping(), "a loop keeps playing");
    }

    #[test]
    fn stop_all_silences_block_and_voices() {
        let pool = vec![("kick.wav".to_string(), vec![0.5f32; 1000])];
        let mut pads = block_pads();
        pads[2].assign = Some(Assign::LiveSample {
            path: "kick.wav".into(),
            note: 25,
        });
        let mut engine = Engine::new(44_100, [Some(module()), None], &pads, &pool);
        engine.apply(Command::Tap(0));
        engine.apply(Command::Down(2));
        assert_eq!(engine.hits(), 1 << 2);
        let mut out = vec![0.0f32; 2 * 256];
        engine.render(&mut out);
        assert!(out.iter().any(|s| *s != 0.0));
        engine.apply(Command::StopAll);
        assert_eq!(engine.playing(), None);
        assert_eq!(engine.hits(), 0);
        assert_eq!(engine.running(0), 0);
        let mut out = vec![0.0f32; 2 * 256];
        engine.render(&mut out);
        assert!(out.iter().all(|s| *s == 0.0), "silent after stop all");
    }

    #[test]
    fn a_gated_voice_stops_on_up_and_a_one_shot_does_not() {
        let pool = vec![("snare.wav".to_string(), vec![0.5f32; 4096])];
        let mut pads: [Pad; PADS] = std::array::from_fn(|_| Pad::empty(0, None));
        pads[0].assign = Some(Assign::LiveSample {
            path: "snare.wav".into(),
            note: 25,
        });
        pads[1].assign = Some(Assign::LiveSample {
            path: "snare.wav".into(),
            note: 25,
        });
        pads[1].gate = false;
        let mut engine = Engine::new(44_100, [None, None], &pads, &pool);
        engine.apply(Command::Down(0));
        engine.apply(Command::Up(0));
        let mut out = vec![0.0f32; 2 * 2000];
        engine.render(&mut out);
        assert_eq!(engine.hits(), 0, "gated voice faded out");

        engine.apply(Command::Down(1));
        engine.apply(Command::Up(1));
        let mut out = vec![0.0f32; 2 * 2000];
        engine.render(&mut out);
        assert_eq!(engine.hits(), 1 << 1, "one-shot plays to its end");
    }

    #[test]
    fn clear_all_keeps_only_the_pad_playing_on_loop() {
        let mut pads: [Pad; PADS] = std::array::from_fn(|_| Pad::empty(0, None));
        pads[0].key = Some('1');
        pads[0].assign = Some(Assign::Block { setup: 0, block: 0 });
        pads[2].assign = Some(Assign::Block { setup: 0, block: 4 });
        pads[3].assign = Some(Assign::LiveSample {
            path: "hit.wav".into(),
            note: 25,
        });
        clear_all(&mut pads, Some(2));
        assert_eq!(pads[0].assign, None);
        assert!(pads[2].assign.is_some(), "the looping pad stays");
        assert_eq!(pads[3].assign, None);
        assert_eq!(pads[0].key, Some('1'), "keys and groups are kept");
        clear_all(&mut pads, None);
        assert!(pads.iter().all(|p| p.assign.is_none()));
    }

    #[test]
    fn commands_pack_and_unpack() {
        for cmd in [
            Command::Tap(3),
            Command::Loop(200),
            Command::Down(15),
            Command::Up(0),
            Command::StopAll,
        ] {
            assert_eq!(Command::unpack(cmd.pack()), Some(cmd));
        }
        assert_eq!(Command::unpack(0), None);
    }
}
