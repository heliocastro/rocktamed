// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an `.rmed` says its instruments play through, found on this machine: its SoundFonts and
//! plugins, for the editor, which asks about each, and for the renderer, which plays them all.

#[cfg(feature = "plugins")]
use std::path::Component;
use std::path::{Path, PathBuf};

#[cfg(feature = "plugins")]
use crate::plugin::{self, is_clap};
#[cfg(feature = "plugins")]
use crate::rmed::Plugin;
use crate::rmed::{Extras, Voice};
use crate::{midi, mmd::Module};

/// The folder of the song at `path`, absolute.
pub fn folder(path: &str) -> PathBuf {
    let parent = Path::new(path).parent().unwrap_or(Path::new(""));
    std::path::absolute(parent.join(".")).unwrap_or_else(|_| parent.to_path_buf())
}

/// The folders this system keeps plugins in, by Steinberg's published convention for VST3 and
/// CLAP's for its own.
#[cfg(feature = "plugins")]
pub fn plugin_folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let found = if cfg!(target_os = "macos") {
        let own = home.map(|h| h.join("Library/Audio/Plug-Ins/VST3"));
        vec![Some("/Library/Audio/Plug-Ins/VST3".into()), own]
    } else if cfg!(windows) {
        vec![
            var("CommonProgramFiles").map(|p| p.join("VST3")),
            var("LOCALAPPDATA").map(|p| p.join(r"Programs\Common\VST3")),
        ]
    } else {
        vec![
            Some("/usr/lib/vst3".into()),
            Some("/usr/local/lib/vst3".into()),
            home.map(|h| h.join(".vst3")),
        ]
    };
    let found = found.into_iter().flatten();
    #[cfg(feature = "clap")]
    let found = found.chain(crate::clap::folders());
    found.collect()
}

/// Where the plugin a song names is on this machine: where the song says, or wherever the scan or
/// the plugin folders have it (RMED §5.8.3). Loading it checks the class ID.
#[cfg(feature = "plugins")]
pub fn find_plugin(
    plugin: &Plugin,
    found: &[plugin::Found],
    folders: &[PathBuf],
) -> Option<String> {
    let class = plugin.class_id.as_deref();
    // One of another interface than the song names is another plugin, or damage.
    let kind = match plugin.api {
        1 if cfg!(feature = "vst3") => false,
        2 if cfg!(feature = "clap") => true,
        _ => return None,
    };
    let own = plugin.path.as_deref();
    let own = own.filter(|p| is_clap(p) == kind && Path::new(p).exists());
    let is = |uid: &str| uid.is_empty() || class.is_none_or(|c| c.eq_ignore_ascii_case(uid));
    // A file may hold several.
    let replaced = |path: &str| {
        let mut there = found.iter().filter(|f| f.path == path).peekable();
        there.peek().is_some() && !there.any(|f| is(&f.uid))
    };
    if let Some(path) = own.filter(|p| !replaced(p)) {
        return Some(path.into());
    }
    let same = found
        .iter()
        .filter(|f| is_clap(&f.path) == kind)
        .find(|f| class.is_some_and(|c| c.eq_ignore_ascii_case(&f.uid)));
    if let Some(found) = same.filter(|f| Path::new(&f.path).exists()) {
        return Some(found.path.clone());
    }
    // The file name, whichever system's path it was: not a folder of the song's choosing.
    let name = plugin.path.as_deref()?.rsplit(['/', '\\']).next()?;
    if name.is_empty() || name == ".." || is_clap(name) != kind {
        return own.map(Into::into);
    }
    let moved = folders.iter().map(|f| f.join(name)).find(|p| p.exists());
    moved
        .map(|p| p.to_string_lossy().into_owned())
        .or(own.map(Into::into))
}

/// The state a song has for a plugin, if any.
#[cfg(feature = "plugins")]
pub fn state_of(plugin: &Plugin) -> Option<plugin::State> {
    let (component, controller) = (plugin.component.as_ref(), plugin.controller.as_ref());
    component.or(controller)?;
    Some(plugin::State {
        component: component.map(|c| c.to_vec()).unwrap_or_default(),
        controller: controller.map(|c| c.to_vec()),
    })
}

#[cfg(feature = "plugins")]
/// Whether a plugin a song names may be loaded without being asked for: a song comes from anyone,
/// and a plugin is a program (RMED §7.2). `known` are those this machine's own scan found.
pub fn may_load(path: &str, known: &[String]) -> bool {
    let path = Path::new(path);
    let plain = !path.components().any(|c| c == Component::ParentDir);
    known.iter().any(|k| Path::new(k) == path)
        || plain && plugin_folders().iter().any(|f| path.starts_with(f))
}

/// Where fonts are kept: the folders the last ones came from, and the system's.
pub fn font_folders(recent: &[String]) -> Vec<PathBuf> {
    let recent = recent.iter().filter_map(|p| Path::new(p).parent());
    let mut folders: Vec<PathBuf> = recent.map(Path::to_path_buf).collect();
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        folders.extend(home.map(|h| h.join("Library/Audio/Sounds/Banks")));
        folders.push("/Library/Audio/Sounds/Banks".into());
    } else if cfg!(unix) {
        folders.push("/usr/share/soundfonts".into());
        folders.push("/usr/share/sounds/sf2".into());
    }
    folders
}

/// A song's own SoundFonts and plugins, ready to play it through [`midi::render`].
pub struct Voices<'a> {
    pub voices: Vec<Box<dyn midi::Voice + 'a>>,
    /// The slots that are SoundFonts, for [`crate::replay::Player::set_font_slots`].
    pub font_slots: u64,
    /// What does not play, and why.
    pub warnings: Vec<String>,
    /// The plugins' other halves, which outlive those in `voices`.
    #[cfg(feature = "plugins")]
    _plugins: Vec<plugin::Handle>,
}

/// Load what `extras` says the instruments of `module` play through, for a song in the folder
/// `here`. Only a plugin in the system's plugin folders is loaded.
#[cfg_attr(
    not(all(feature = "sf2", feature = "plugins")),
    allow(unused_variables)
)]
pub fn load(extras: &Extras, module: &Module, here: &Path, rate: u32) -> Voices<'static> {
    let mut out = Voices {
        voices: Vec::new(),
        font_slots: 0,
        warnings: Vec::new(),
        #[cfg(feature = "plugins")]
        _plugins: Vec::new(),
    };
    #[cfg(feature = "sf2")]
    let mut fonts = std::collections::BTreeMap::new();
    #[cfg(feature = "sf2")]
    let mut parts = std::collections::BTreeSet::new();
    for (&slot, voice) in &extras.voices {
        let played: Result<(), String> = match voice {
            #[cfg(feature = "sf2")]
            Voice::Font {
                location,
                bank,
                program,
                tone,
            } => (|| {
                let (path, differs) = location
                    .find(here, &font_folders(&[]))
                    .ok_or_else(|| format!("{} is missing", location.name))?;
                if differs {
                    out.warnings.push(format!(
                        "{} is not the {} the song was made with",
                        path.display(),
                        location.name
                    ));
                }
                // A MIDI instrument's plays its channel; any other's, its slot's own notes.
                let channel = module.song.instruments.get(slot).map(|i| i.midi_channel);
                let channel = channel.filter(|c| (1..=16).contains(c));
                // Two on one channel of one font are one part, as on any MIDI port.
                if channel.is_some_and(|c| !parts.insert((path.clone(), c))) {
                    return Ok(());
                }
                let font = match fonts.get(&path) {
                    Some(font) => std::sync::Arc::clone(font),
                    None => {
                        let font = crate::sf2::load(&path)?;
                        fonts.insert(path, std::sync::Arc::clone(&font));
                        font
                    }
                };
                let mut synth = match channel {
                    Some(c) => crate::sf2::Synth::for_channel(&font, rate, c - 1)?,
                    None => crate::sf2::Synth::for_slot(&font, rate, slot as u8)?,
                };
                synth.set_patch(*bank as u8, *program);
                synth.set_tone(*tone);
                out.voices.push(Box::new(synth));
                if channel.is_none() {
                    out.font_slots |= 1 << slot.min(63);
                }
                Ok(())
            })(),
            #[cfg(not(feature = "sf2"))]
            Voice::Font { .. } => Err("a SoundFont: rebuild with --features sf2".into()),
            #[cfg(feature = "plugins")]
            Voice::Plugin { plugin, .. } => {
                load_plugin(plugin, slot, module, rate).map(|(handle, synth)| {
                    out.voices.push(Box::new(synth));
                    out._plugins.push(handle);
                })
            }
            #[cfg(not(feature = "plugins"))]
            Voice::Plugin { .. } => Err("a plugin: rebuild with --features vst3,clap".into()),
            Voice::Device { name, .. } if name.is_empty() => Ok(()),
            Voice::Device { name, .. } => Err(format!("on the device {name}, not in a render")),
            Voice::Sloop { port, .. } => Err(format!("on the device {port}, not in a render")),
        };
        if let Err(e) = played {
            out.warnings
                .push(format!("instrument {:02X}: {e}", slot + 1));
        }
    }
    out
}

#[cfg(feature = "plugins")]
fn load_plugin(
    plugin: &Plugin,
    slot: usize,
    module: &Module,
    rate: u32,
) -> Result<(plugin::Handle, plugin::Synth), String> {
    let name = plugin.name.as_deref().unwrap_or("a plugin");
    let path = find_plugin(plugin, &[], &plugin_folders())
        .ok_or_else(|| format!("{name} is not installed"))?;
    if !may_load(&path, &[]) {
        return Err(format!("{path} is not in a plugin folder"));
    }
    let channel = module.song.instruments.get(slot).map(|i| i.midi_channel);
    let channel = channel
        .filter(|c| (1..=16).contains(c))
        .ok_or("no MIDI channel")?;
    let (handle, mut synth) = plugin::load(&path, plugin.class_id.as_deref(), rate)
        .map_err(|e| format!("{name}: {e}"))?;
    synth.set_channels(1 << (channel - 1));
    if let Some(state) = state_of(plugin) {
        handle
            .restore(&state)
            .map_err(|e| format!("{name} did not take its saved sound: {e}"))?;
    }
    handle.serve();
    Ok((handle, synth))
}

#[cfg(all(test, feature = "sf2"))]
mod tests {
    use super::*;
    use crate::rmed::Location;

    /// A song's font is found and plays its slot; what is missing is said, by slot.
    #[test]
    fn a_song_brings_its_own_voices() {
        let dir = std::env::temp_dir().join(format!("rocktamed-voices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.sf2"), crate::sf2::tiny_font(0)).unwrap();
        let font = |name: &str| Voice::Font {
            location: Location {
                name: name.into(),
                relative: Some(name.into()),
                ..Location::default()
            },
            bank: 0,
            program: 0,
            tone: Default::default(),
        };
        let mut extras = Extras::default();
        extras.voices.insert(2, font("a.sf2"));
        extras.voices.insert(3, font("gone.sf2"));
        let mut module = Module::new_song().unwrap();
        module.blocks[0].notes[0].note = 25;
        module.blocks[0].notes[0].instrument = 3;
        let mut own = load(&extras, &module, &dir, 44_100);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(own.warnings, ["instrument 04: gone.sf2 is missing"]);
        assert_eq!(own.font_slots, 1 << 2);
        let mut player = crate::replay::Player::new(module, 44_100);
        player.set_font_slots(own.font_slots);
        let mut out = vec![0.0; 44_100];
        let mut voices: Vec<_> = own.voices.iter_mut().map(|v| &mut **v as _).collect();
        midi::render(&mut player, &mut out, &mut voices);
        assert!(out.iter().any(|s| s.abs() > 0.01), "it sounds");
    }

    /// Two MIDI instruments on one channel of one font are one part of it; on two, two.
    #[test]
    fn a_font_is_a_midi_port() {
        let dir = std::env::temp_dir().join(format!("rocktamed-port-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.sf2"), crate::sf2::tiny_font(0)).unwrap();
        let voice = Voice::Font {
            location: Location {
                name: "a.sf2".into(),
                relative: Some("a.sf2".into()),
                ..Location::default()
            },
            bank: 0,
            program: 0,
            tone: Default::default(),
        };
        let mut extras = Extras::default();
        let mut module = Module::new_song().unwrap();
        for (slot, channel) in [(2, 5), (3, 5), (4, 6)] {
            extras.voices.insert(slot, voice.clone());
            module.song.instruments[slot].midi_channel = channel;
        }
        module.blocks[0].notes[0].note = 49;
        module.blocks[0].notes[0].instrument = 4;
        let mut own = load(&extras, &module, &dir, 44_100);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(own.warnings.is_empty(), "{:?}", own.warnings);
        assert_eq!((own.voices.len(), own.font_slots), (2, 0));
        let mut player = crate::replay::Player::new(module, 44_100);
        let mut out = vec![0.0; 44_100];
        let mut voices: Vec<_> = own.voices.iter_mut().map(|v| &mut **v as _).collect();
        midi::render(&mut player, &mut out, &mut voices);
        assert!(out.iter().any(|s| s.abs() > 0.01), "it sounds");
    }
}
