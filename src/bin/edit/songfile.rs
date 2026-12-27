// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saving, and what an `.rmed` holds beyond the module: how it becomes the editor's destinations,
//! tones, colours and names, and how those become it again. A `.med` keeps them in its sidecar.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use rocktamed::mmd::Format;
use rocktamed::rmed::{self, Address, Extras, Location, Plugin, Take, Voice, CUSTOM};
#[cfg(feature = "plugins")]
use rocktamed::voices::{find_plugin, may_load, plugin_folders};
use rocktamed::voices::{folder, font_folders};

use super::sidecar::{Dest, Which};
use super::{title, write_file, Editor};

/// By slot: a destination, and all the song says about it.
pub type Voices = BTreeMap<usize, (Dest, Voice)>;

pub fn is_rmed(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rmed"))
}

#[cfg(feature = "plugins")]
impl Editor {
    /// What is known of a plugin in a slot: from this session, or from the song.
    pub(super) fn known_plugin(&self, slot: usize, which: &Which) -> Option<&Plugin> {
        let here = self.plugins.states.get(&(slot, which.clone()));
        here.or_else(|| match self.voices.get(&slot)? {
            (Dest::Plugin(w), Voice::Plugin { plugin, .. }) if w == which => Some(plugin),
            _ => None,
        })
    }

    /// What was noted of a slot's plugin; one without a path plays the plugin picked last.
    fn plugin_now(&self, slot: usize, which: &Which) -> Option<&Plugin> {
        let which = match which.path.as_str() {
            "" => self.settings.plugin.clone()?,
            _ => which.clone(),
        };
        self.plugins.states.get(&(slot, which))
    }

    /// Note what the loaded plugins `which` picks are and remember.
    pub(super) fn capture_plugins(&mut self, which: impl Fn(usize, &super::Loaded) -> bool) {
        let mut taken = Vec::new();
        for (&slot, loaded) in &self.plugins.loaded {
            if !which(slot, loaded) {
                continue;
            }
            let known = self.known_plugin(slot, &loaded.which);
            // One that gives no state now leaves the song with what it has.
            let state = loaded.handle.state().ok();
            let untouched = loaded.before.is_none() || loaded.before == state;
            if known.is_some() && (state.is_none() || loaded.refused && untouched) {
                continue;
            }
            let info = loaded.handle.info();
            let text = |t: &str| Some(t.to_string()).filter(|t| !t.is_empty());
            let state = state.unwrap_or_default();
            taken.push((
                (slot, loaded.which.clone()),
                Plugin {
                    api: loaded.which.api(),
                    class_id: Some(info.uid.clone()),
                    name: text(&info.name),
                    vendor: text(&info.vendor),
                    version: text(&info.version),
                    path: Some(loaded.which.path.clone()),
                    component: Some(state.component)
                        .filter(|c| !c.is_empty())
                        .map(Into::into),
                    controller: state.controller.filter(|c| !c.is_empty()).map(Into::into),
                    patch: loaded
                        .patch
                        .and_then(|at| loaded.patches.get(at))
                        .map(|p| p.name().to_string()),
                },
            ));
        }
        self.plugins.states.extend(taken);
    }

    /// Before the user has a hand in a slot's plugin: what it was, to tell a change by.
    pub(super) fn about_to_change(&mut self, slot: usize) {
        if let Some(loaded) = self.plugins.loaded.get_mut(&slot) {
            if loaded.before.is_none() {
                loaded.before = loaded.handle.state().ok();
            }
        }
    }

    /// Whether a plugin was given another sound since the song was saved.
    pub(super) fn plugins_changed(&self) -> bool {
        self.plugins
            .loaded
            .values()
            .any(|loaded| loaded.before.is_some() && loaded.before != loaded.handle.state().ok())
    }

    /// The song was saved: changes count from here.
    fn plugins_saved(&mut self) {
        for loaded in self.plugins.loaded.values_mut() {
            if loaded.before.is_some() {
                loaded.before = loaded.handle.state().ok();
            }
        }
    }
}

#[cfg(feature = "sf2")]
impl Editor {
    /// Ask where a font is that is not where the song has it.
    pub(super) fn locate_font(&mut self, path: &str) {
        let picked = rfd::FileDialog::new()
            .add_filter("SoundFont", &["sf2", "SF2", "sf3", "SF3"])
            .pick_file();
        if let Some(to) = picked {
            self.font_is_at(path, super::sidecar::absolute(&to));
        }
    }

    /// Every slot that plays the font at `from` plays the one at `to`, with the patch it has. One
    /// undo.
    fn font_is_at(&mut self, from: &str, to: String) {
        if self.font(&to).is_none() {
            return;
        }
        let before = self.parts();
        for dest in self.dests.values_mut() {
            if let Dest::Font { path, .. } = dest {
                if path == from {
                    *path = to.clone();
                }
            }
        }
        self.record(before, None);
        self.settings.font_opened(&to);
        self.remember();
        #[cfg(feature = "audio")]
        self.idle();
    }
}

impl Editor {
    /// Take in what an `.rmed` holds beyond its module, and say what was wrong with it.
    pub(super) fn adopt(&mut self, extras: Extras, mut warnings: Vec<String>) {
        if self.module.format == Format::Rmed {
            let here = folder(&self.path);
            let mut found: BTreeMap<String, Option<(PathBuf, bool)>> = BTreeMap::new();
            self.dests.clear();
            self.tones.clear();
            self.voices.clear();
            let font_folders = font_folders(&self.settings.recent_fonts);
            for (&slot, voice) in &extras.voices {
                let what = format!("instrument {:02X}", slot + 1);
                let dest = match voice {
                    Voice::Device { name, .. } if name.is_empty() => continue,
                    Voice::Device { name, address, .. } => Dest::Device {
                        port: name.clone(),
                        bank: address.bank.map(|b| (b >> 7) as u8),
                    },
                    Voice::Sloop { port, track } => Dest::Sloop {
                        port: port.clone(),
                        track: *track,
                    },
                    Voice::Font {
                        location,
                        bank,
                        program,
                        tone,
                    } => {
                        // Slots share fonts, and checking one reads the whole of it.
                        let at = found
                            .entry(format!("{location:?}"))
                            .or_insert_with(|| location.find(&here, &font_folders));
                        let path = match at {
                            Some((path, differs)) => {
                                if *differs {
                                    warnings.push(format!(
                                        "{} is not the {} the song was made with",
                                        path.display(),
                                        location.name
                                    ));
                                }
                                path.to_string_lossy().into_owned()
                            }
                            None => {
                                warnings.push(format!("{what}: {} is missing", location.name));
                                location.absolute.as_ref().unwrap_or(&location.name).clone()
                            }
                        };
                        if *tone != Default::default() {
                            self.tones.insert(slot, *tone);
                        }
                        Dest::Font {
                            path,
                            bank: *bank as u8,
                            program: *program,
                        }
                    }
                    Voice::Plugin { plugin, .. } => {
                        let which = |path: &str| Which {
                            path: path.into(),
                            id: match plugin.api {
                                2 => plugin.class_id.clone().unwrap_or_default(),
                                _ => String::new(),
                            },
                        };
                        #[cfg(not(feature = "plugins"))]
                        let path = plugin.path.clone().unwrap_or_default();
                        #[cfg(feature = "plugins")]
                        let mut path = plugin.path.clone().unwrap_or_default();
                        #[cfg(feature = "plugins")]
                        {
                            let found = &self.plugins.found;
                            let known: Vec<String> = found.iter().map(|f| f.path.clone()).collect();
                            let at = find_plugin(plugin, found, &plugin_folders());
                            let named = !path.is_empty() || plugin.class_id.is_some();
                            if let Some(at) = at {
                                path = at;
                            } else if named {
                                let name = plugin.name.as_deref().unwrap_or("a plugin");
                                let by = plugin.vendor.as_ref();
                                let by = by.map_or(String::new(), |v| format!(" by {v}"));
                                warnings.push(format!("{what}: {name}{by} is not installed"));
                                // An empty path would mean the plugin picked last.
                                if path.is_empty() {
                                    path = name.to_string();
                                }
                                self.plugins.failed.insert(slot, which(&path));
                            }
                            let missing = self.plugins.failed.contains_key(&slot);
                            if !missing && !path.is_empty() && !may_load(&path, &known) {
                                warnings.push(format!(
                                    "{what}: {path} is not in a plugin folder, and was not loaded"
                                ));
                                self.plugins.failed.insert(slot, which(&path));
                            }
                        }
                        Dest::Plugin(which(&path))
                    }
                };
                self.dests.insert(slot, dest.clone());
                self.voices.insert(slot, (dest, voice.clone()));
            }
            self.take_offset = extras.take.as_ref().map_or(0, |t| t.offset);
            self.colors = std::array::from_fn(|track| extras.colors.get(&track).copied());
            self.track_names = extras.track_names.clone();
            self.extras = extras;
        }
        #[cfg(feature = "audio")]
        self.idle();
        // Last, as routing has a word to say about each device that is not there.
        if !warnings.is_empty() {
            self.status = format!("{}: {}", self.path, warnings.join("; "));
        }
    }

    /// What goes into an `.rmed` at `path` beside the module.
    fn extras_for(&self, path: &str) -> Extras {
        let here = folder(path);
        let mut fonts: BTreeMap<&str, Location> = BTreeMap::new();
        let mut voices = BTreeMap::new();
        for (&slot, dest) in &self.dests {
            // What the song said of this very destination: the bank's low half, a device's
            // identity, a plugin's state, none of which is shown here.
            let known = self.voices.get(&slot).filter(|(d, _)| d == dest);
            let known = known.map(|(_, voice)| voice);
            let voice = match (dest, known) {
                (
                    Dest::Font {
                        path,
                        bank,
                        program,
                    },
                    _,
                ) => {
                    let before = self
                        .voices
                        .values()
                        .find_map(|(d, voice)| match (d, voice) {
                            (Dest::Font { path: p, .. }, Voice::Font { location, .. })
                                if p == path =>
                            {
                                Some(location)
                            }
                            _ => None,
                        });
                    let location = fonts.entry(path).or_insert_with(|| match before {
                        // Not there now: what the song knew of it is all there is.
                        Some(location) if !Path::new(path).is_file() => location.clone(),
                        _ => Location::of(Path::new(path), &here, before),
                    });
                    Voice::Font {
                        location: location.clone(),
                        bank: *bank as u16,
                        program: *program,
                        tone: self.tones.get(&slot).copied().unwrap_or_default(),
                    }
                }
                #[cfg(feature = "plugins")]
                (Dest::Plugin(which), known) if self.plugin_now(slot, which).is_some() => {
                    Voice::Plugin {
                        plugin: self.plugin_now(slot, which).cloned().unwrap_or_default(),
                        address: match known {
                            Some(Voice::Plugin { address, .. }) => *address,
                            _ => Address::default(),
                        },
                    }
                }
                (_, Some(voice)) => voice.clone(),
                (Dest::Device { port, bank }, None) => Voice::Device {
                    name: port.clone(),
                    id: None,
                    address: Address {
                        bank: bank.map(|b| (b as u16) << 7),
                        ..Address::default()
                    },
                },
                (Dest::Sloop { port, track }, None) => Voice::Sloop {
                    port: port.clone(),
                    track: *track,
                },
                (Dest::Plugin(which @ Which { path, id }), None) => Voice::Plugin {
                    plugin: Plugin {
                        api: which.api(),
                        class_id: Some(id.clone()).filter(|id| !id.is_empty()),
                        name: Path::new(path)
                            .file_stem()
                            .map(|n| n.to_string_lossy().into_owned()),
                        path: Some(path.clone()).filter(|p| !p.is_empty()),
                        ..Plugin::default()
                    },
                    address: Address::default(),
                },
            };
            voices.insert(slot, voice);
        }
        // A MIDI slot whose device was never picked has no destination here, but may have an
        // address of its own.
        for (slot, voice) in &self.extras.voices {
            let unnamed = matches!(voice, Voice::Device { name, .. } if name.is_empty());
            let midi = self.module.song.instruments.get(*slot);
            if unnamed && midi.is_some_and(|i| i.is_midi()) {
                voices.entry(*slot).or_insert_with(|| voice.clone());
            }
        }
        let wav = rocktamed::take::path(path);
        let known = self.extras.take.as_ref().and_then(|t| t.location.as_ref());
        let location = if wav.is_file() {
            Some(Location::of(&wav, &here, known))
        } else {
            known.cloned()
        };
        Extras {
            track_names: self.track_names.clone(),
            colors: self
                .colors
                .iter()
                .enumerate()
                .filter_map(|(track, c)| Some((track, (*c)?)))
                .collect(),
            voices,
            take: Some(Take {
                location,
                offset: self.take_offset,
            }),
            ..self.extras.clone()
        }
    }

    /// Write the song to `path`: always as an `.rmed`, whatever it was read from.
    fn write_song(&mut self, path: &str) -> Result<(), String> {
        if let Some(problem) = self.extras.licence.as_ref().and_then(|l| l.problem()) {
            return Err(problem);
        }
        #[cfg(feature = "plugins")]
        self.capture_plugins(|_, _| true);
        let extras = self.extras_for(path);
        let bytes = rmed::write(&self.module, &extras).map_err(|e| e.to_string())?;
        write_file(Path::new(path), &bytes)?;
        self.voices = self
            .dests
            .iter()
            .filter_map(|(slot, dest)| {
                Some((*slot, (dest.clone(), extras.voices.get(slot)?.clone())))
            })
            .collect();
        self.extras = extras;
        Ok(())
    }

    /// Ask where to save, then save there. The song keeps the new path.
    pub(super) fn save_as(&mut self) {
        let name = Path::new(&self.path)
            .file_stem()
            .map_or("untitled".into(), |n| n.to_string_lossy().into_owned());
        let mut dialog = rfd::FileDialog::new().add_filter("Rocktamed song", &["rmed"]);
        if !self.path.is_empty() {
            dialog = dialog.set_directory(folder(&self.path));
        }
        let Some(path) = dialog.set_file_name(format!("{name}.rmed")).save_file() else {
            return;
        };
        self.save_to(path.to_string_lossy().into_owned());
    }

    pub(super) fn save_to(&mut self, mut path: String) {
        if !is_rmed(&path) {
            for old in [".med", ".mod"] {
                let end = path.len().saturating_sub(old.len());
                if path.get(end..).is_some_and(|e| e.eq_ignore_ascii_case(old)) {
                    path.truncate(end);
                }
            }
            path += ".rmed";
            // The dialog asked about the name typed, not about this one.
            if Path::new(&path).exists() {
                self.status = format!("not saved: {path} is there already");
                return;
            }
        }
        // The song's take comes along, unless there is one there already.
        let (old, new) = (
            rocktamed::take::path(&self.path),
            rocktamed::take::path(&path),
        );
        let mut trouble = None;
        if !self.path.is_empty() && old.is_file() && !new.exists() {
            trouble = std::fs::copy(&old, &new).err();
        }
        let before = std::mem::replace(&mut self.path, path.clone());
        if !self.save_here() {
            self.path = before;
            return;
        }
        if let Some(e) = trouble {
            self.status = format!("saved {path}, but not its take: {e}");
        }
        self.settings.opened(&path);
        self.remember();
        self.retitle = Some(title(&self.module, &path));
    }

    pub(super) fn save(&mut self) {
        // The older formats are only read, so a song from one asks where its .rmed goes.
        if !is_rmed(&self.path) {
            self.save_as();
        } else {
            self.save_here();
        }
    }

    /// Save to the path the song has; false when it could not be.
    fn save_here(&mut self) -> bool {
        let path = self.path.clone();
        if let Err(e) = self.write_song(&path) {
            self.status = format!("cannot save: {e}");
            return false;
        }
        self.saved = Some(self.applied);
        self.status = format!("saved {path}");
        #[cfg(feature = "plugins")]
        self.plugins_saved();
        #[cfg(feature = "audio")]
        if let Some(take) = self.unsaved_take.take() {
            self.keep_take(take);
        }
        true
    }

    /// The song's licence, for the song panel.
    pub(super) fn licence(&mut self, ui: &mut egui::Ui) {
        /// Those offered in the menu: the rest of the list can be typed.
        const COMMON: [&str; 9] = [
            "CC0-1.0",
            "CC-BY-4.0",
            "CC-BY-SA-4.0",
            "CC-BY-NC-4.0",
            "CC-BY-NC-SA-4.0",
            "CC-BY-ND-4.0",
            "GPL-3.0-or-later",
            "MIT",
            CUSTOM,
        ];
        ui.collapsing("Licence", |ui| {
            let mut licence = self.extras.licence.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut licence.id)
                        .hint_text("none stated")
                        .desired_width(150.0),
                )
                .on_hover_text("an SPDX licence identifier, or Custom for a text of your own");
                ui.menu_button("pick", |ui| {
                    for id in COMMON {
                        if ui.button(id).clicked() {
                            licence.id = id.into();
                            ui.close();
                        }
                    }
                });
            });
            // Typed in any case, it is the one the list has.
            if let Some(id) = rmed::licences()
                .chain([CUSTOM])
                .find(|id| id.eq_ignore_ascii_case(&licence.id))
            {
                licence.id = id.into();
            }
            if licence.id == CUSTOM {
                ui.add(
                    egui::TextEdit::multiline(&mut licence.text)
                        .hint_text("the whole text of the licence")
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
            }
            if !licence.id.is_empty() {
                ui.add(
                    egui::TextEdit::singleline(&mut licence.copyright)
                        .hint_text("copyright: year and name")
                        .desired_width(f32::INFINITY),
                );
                if let Some(problem) = licence.problem() {
                    ui.colored_label(ui.visuals().warn_fg_color, problem);
                }
            }
            let licence = (!licence.id.is_empty()).then_some(licence);
            if licence != self.extras.licence {
                let before = self.parts();
                self.extras.licence = licence;
                self.record(before, Some("licence".into()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_song;
    use rocktamed::mmd::Module;
    use rocktamed::rmed::Licence;

    fn open(path: &str) -> Editor {
        let song = read_song(path).unwrap();
        let mut editor = Editor::new(song.module, path.into());
        editor.adopt(song.extras, song.warnings);
        editor
    }

    /// All that the editor knows about a song and a `.med` does not hold is in the `.rmed`, and
    /// nothing is left beside it.
    #[test]
    fn an_rmed_holds_what_took_a_sidecar() {
        let dir = std::env::temp_dir().join(format!("rocktamed-rmed-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("songs")).unwrap();
        let font = dir.join("a font.sf2");
        std::fs::write(&font, b"not really a font").unwrap();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();

        let mut editor = Editor::new(Module::new_song().unwrap(), String::new());
        editor.add_midi();
        let dests = [
            (
                0,
                Dest::Device {
                    port: "Synth".into(),
                    bank: Some(3),
                },
            ),
            (
                1,
                Dest::Font {
                    path: path("a font.sf2"),
                    bank: 8,
                    program: 12,
                },
            ),
            (2, Dest::Plugin(Which::at(path("songs/Evil.vst3")))),
        ];
        std::fs::create_dir(path("songs/Evil.vst3")).unwrap();
        editor.dests.extend(dests.clone());
        editor.tones.insert(
            1,
            rocktamed::tone::Tone {
                gain: -6,
                ..Default::default()
            },
        );
        // Not one of the palette's.
        editor.colors[3] = Some([1, 2, 3]);
        editor.track_names.insert(3, "Bass".into());
        editor.take_offset = 12;
        editor.extras.licence = Some(Licence {
            id: "CC-BY-4.0".into(),
            text: String::new(),
            copyright: "2026 Someone".into(),
        });
        let first = path("songs/one.rmed");
        editor.save_to(first.clone());
        assert_eq!(editor.status, format!("saved {first}"));
        assert!(!editor.dirty());
        assert!(!Path::new(&format!("{first}.instruments")).exists());

        let opened = open(&first);
        assert_eq!(opened.dests, editor.dests);
        assert_eq!(opened.tones, editor.tones);
        assert_eq!(opened.colors, editor.colors);
        assert_eq!(opened.track_names, editor.track_names);
        assert_eq!(opened.take_offset, 12);
        assert_eq!(opened.extras.licence, editor.extras.licence);
        #[cfg(feature = "plugins")]
        assert!(
            opened
                .status
                .contains("Evil.vst3 is not in a plugin folder"),
            "{}",
            opened.status
        );

        // The folder moves, and the font with it: found by the relative path, and the same one.
        let moved = std::env::temp_dir().join(format!("rocktamed-moved-{}", std::process::id()));
        std::fs::rename(&dir, &moved).unwrap();
        let opened = open(&moved.join("songs/one.rmed").to_string_lossy());
        let Some(Dest::Font { path, .. }) = opened.dests.get(&1) else {
            panic!("no font");
        };
        assert_eq!(Path::new(path), moved.join("a font.sf2"));
        std::fs::write(moved.join("a font.sf2"), b"another font here").unwrap();
        let opened = open(&moved.join("songs/one.rmed").to_string_lossy());
        assert!(
            opened.status.contains("is not the a font.sf2"),
            "{}",
            opened.status
        );
        std::fs::remove_dir_all(&moved).unwrap();
    }

    /// What the editor does not show is still there after a save.
    #[test]
    fn a_save_keeps_what_the_editor_does_not_show() {
        let path = std::env::temp_dir()
            .join(format!("rocktamed-kept-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let state = std::sync::Arc::new(vec![1, 2, 3]);
        let mut extras = Extras::default();
        extras.voices.insert(
            0,
            Voice::Plugin {
                plugin: Plugin {
                    api: 1,
                    class_id: Some("0123456789ABCDEF0123456789ABCDEF".into()),
                    component: Some(state),
                    ..Plugin::default()
                },
                address: Address {
                    group: 3,
                    midi1: true,
                    bank: Some(0x1234),
                },
            },
        );
        let mut module = Module::new_song().unwrap();
        module.song.instruments[0].midi_channel = 1;
        std::fs::write(&path, rmed::write(&module, &extras).unwrap()).unwrap();
        let mut editor = open(&path);
        editor.track_names.insert(0, "Lead".into());
        editor.save();
        let read = rmed::read(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(format!("{path}.bak")).ok();
        assert_eq!(read.extras.voices, extras.voices);
        assert_eq!(read.extras.track_names[&0], "Lead");
    }

    /// A song from a `.med` is saved as an `.rmed` beside it, which is not touched.
    #[test]
    fn a_med_is_saved_as_an_rmed() {
        let dir = std::env::temp_dir().join(format!("rocktamed-from-med-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let old = Module::new_song().unwrap().save().unwrap();
        std::fs::write(path("song.med"), &old).unwrap();
        std::fs::write(path("song.med.instruments"), "track 1 Bass\ncolor 1 2\n").unwrap();

        let mut editor = open(&path("song.med"));
        assert_eq!(editor.track_names[&1], "Bass");
        editor.save_to(path("song.med"));
        assert_eq!(editor.path, path("song.rmed"));
        assert_eq!(editor.status, format!("saved {}", path("song.rmed")));
        assert_eq!(std::fs::read(path("song.med")).unwrap(), old);
        let opened = open(&path("song.rmed"));
        assert_eq!(opened.track_names, editor.track_names);
        assert_eq!(opened.colors, editor.colors);

        // One that is there already is not written over without being asked about.
        editor.save_to(path("song.MED"));
        assert!(editor.status.starts_with("not saved"), "{}", editor.status);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A font that moved is found by its name only where fonts are kept and only if it is the
    /// same; otherwise the user says where it is, and every slot follows.
    #[cfg(feature = "sf2")]
    #[test]
    fn a_soundfont_that_moved_is_found_or_named() {
        let dir = std::env::temp_dir().join(format!("rocktamed-moved-font-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("banks")).unwrap();
        let (old, new) = (dir.join("tiny.sf2"), dir.join("banks/tiny.sf2"));
        std::fs::write(&old, rocktamed::sf2::tiny_font(5)).unwrap();
        let location = Location::of(&old, &dir, None);
        std::fs::rename(&old, &new).unwrap();
        let banks = [dir.join("banks")];
        assert_eq!(location.find(&dir, &[]), None);
        assert_eq!(location.find(&dir, &banks), Some((new.clone(), false)));
        std::fs::write(&new, rocktamed::sf2::tiny_font(6)).unwrap();
        assert_eq!(
            location.find(&dir, &banks),
            None,
            "another font of that name"
        );

        let mut editor = Editor::new(Module::new_song().unwrap(), String::new());
        let dest = |path: &Path, program| Dest::Font {
            path: path.to_string_lossy().into_owned(),
            bank: 0,
            program,
        };
        editor.dests.insert(0, dest(&old, 6));
        editor.dests.insert(3, dest(&old, 7));
        editor.font_is_at(&old.to_string_lossy(), new.to_string_lossy().into_owned());
        assert_eq!(editor.dests[&0], dest(&new, 6));
        assert_eq!(editor.dests[&3], dest(&new, 7), "with their patches");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(feature = "vst3")]
    #[test]
    fn a_plugin_is_found_by_its_class_wherever_it_is() {
        let dir = std::env::temp_dir().join(format!("rocktamed-find-{}", std::process::id()));
        let (here, there) = (dir.join("a/Synth.vst3"), dir.join("b/Renamed.vst3"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&there).unwrap();
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let found = |path: &Path, uid: &str| rocktamed::plugin::Found {
            name: "Synth".into(),
            vendor: String::new(),
            path: text(path),
            uid: uid.into(),
        };
        let plugin = |path: &str| Plugin {
            api: 1,
            class_id: Some("AA".into()),
            path: Some(path.into()),
            ..Plugin::default()
        };
        let folders = [dir.join("a")];
        let list = [found(&there, "aa")];
        assert_eq!(
            find_plugin(&plugin(&text(&here)), &list, &[]),
            Some(text(&here))
        );
        assert_eq!(
            find_plugin(&plugin("/gone/Synth.vst3"), &list, &[]),
            Some(text(&there))
        );
        let list = [found(&here, "BB"), found(&there, "AA")];
        assert_eq!(
            find_plugin(&plugin(&text(&here)), &list, &[]),
            Some(text(&there))
        );
        assert_eq!(
            find_plugin(&plugin(r"C:\VST3\Synth.vst3"), &[], &folders),
            Some(text(&here))
        );
        assert_eq!(
            find_plugin(&plugin("/gone/Other.vst3"), &[], &folders),
            None
        );
        assert_eq!(find_plugin(&plugin("/gone/.."), &[], &folders), None);
        // A file of another interface is not it, whatever its name.
        let clap = Plugin {
            api: 2,
            ..plugin(&text(&here))
        };
        assert_eq!(find_plugin(&clap, &list, &folders), None);
        // One of several in a file is still there.
        let list = [found(&here, "BB"), found(&here, "AA")];
        assert_eq!(
            find_plugin(&plugin(&text(&here)), &list, &[]),
            Some(text(&here))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The same with a CLAP one, `ROCKTAMED_CLAP`, which has to be Osirus, as a message of its own
    /// changes its sound: all it remembers is there again.
    #[cfg(feature = "clap")]
    #[test]
    #[ignore]
    fn a_clap_plugin_sounds_the_same_when_its_song_is_opened_again() {
        let synth = std::env::var("ROCKTAMED_CLAP").expect("ROCKTAMED_CLAP, a plugin's path");
        let path = std::env::temp_dir()
            .join(format!("rocktamed-clap-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let ctx = egui::Context::default();
        let load = |editor: &mut Editor| {
            for _ in 0..4 {
                editor.poll_plugins(&ctx);
            }
            assert!(editor.plugins.loaded.contains_key(&0), "{}", editor.status);
            assert!(!editor.plugins.loaded[&0].refused, "{}", editor.status);
        };
        let play = |editor: &Editor, message: &[u8]| {
            let mut synth = editor.plugins.loaded[&0].synth.lock().unwrap();
            for _ in 0..30 {
                rocktamed::midi::Voice::play(&mut *synth, &mut [0.0; 4096]);
            }
            synth.set_channels(0xFFFF);
            rocktamed::midi::MidiSink::event(&mut *synth, 0, message);
            for _ in 0..30 {
                rocktamed::midi::Voice::play(&mut *synth, &mut [0.0; 4096]);
            }
        };
        let mut module = Module::new_song().unwrap();
        module.song.instruments[0].midi_channel = 1;
        let mut editor = Editor::new(module, String::new());
        editor.dests.insert(0, Dest::Plugin(Which::at(synth)));
        load(&mut editor);
        play(&editor, &[]);
        editor.about_to_change(0);
        assert!(!editor.plugins_changed());
        // A Virus's filter cutoff, by its published SysEx.
        let cutoff = [0xF0, 0, 0x20, 0x33, 1, 0x10, 0x70, 0, 0x28, 0, 0xF7];
        play(&editor, &cutoff);
        assert!(editor.plugins_changed());
        let state = editor.plugins.loaded[&0].handle.state().unwrap();
        editor.save_to(path.clone());
        assert!(!editor.plugins_changed(), "{}", editor.status);
        editor.open(&path);
        assert!(editor.plugins.loaded.is_empty());
        load(&mut editor);
        let Some(Voice::Plugin { plugin, .. }) = editor.extras.voices.get(&0) else {
            panic!("the song lost its plugin");
        };
        assert_eq!(plugin.api, 2);
        assert!(plugin.class_id.is_some());
        let again = editor.plugins.loaded[&0].handle.state().unwrap();
        assert!(again == state, "it remembers the same");
        std::fs::remove_file(&path).ok();
    }

    /// With a real plugin, `ROCKTAMED_VST3`, and an audio device: its sound is changed, saved,
    /// and there again when the song is opened, in a new instance.
    #[cfg(feature = "vst3")]
    #[test]
    #[ignore]
    fn a_plugin_sounds_the_same_when_its_song_is_opened_again() {
        let synth = std::env::var("ROCKTAMED_VST3").expect("ROCKTAMED_VST3, a plugin's path");
        let path = std::env::temp_dir()
            .join(format!("rocktamed-state-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let ctx = egui::Context::default();
        let load = |editor: &mut Editor| {
            for _ in 0..4 {
                editor.poll_plugins(&ctx);
            }
            assert!(editor.plugins.loaded.contains_key(&0), "{}", editor.status);
            assert!(!editor.plugins.loaded[&0].refused, "{}", editor.status);
        };
        let handle = |editor: &Editor| match &editor.plugins.loaded[&0].handle {
            rocktamed::plugin::Handle::Vst3(plugin) => std::sync::Arc::clone(plugin),
            #[allow(unreachable_patterns)]
            _ => panic!("not a VST3 plugin"),
        };
        let value = |editor: &Editor, id: u32| {
            let handle = handle(editor);
            let plugin = handle.lock().unwrap();
            let all = plugin.get_parameters().unwrap();
            all.iter().find(|p| p.id == id).unwrap().value
        };
        let mut module = Module::new_song().unwrap();
        module.song.instruments[0].midi_channel = 1;
        let mut editor = Editor::new(module, String::new());
        editor.dests.insert(0, Dest::Plugin(Which::at(synth)));
        load(&mut editor);
        assert!(!editor.plugins_changed());
        let (id, first) = {
            let handle = handle(&editor);
            let plugin = handle.lock().unwrap();
            let all = plugin.get_parameters().unwrap();
            let one = all
                .iter()
                .find(|p| p.can_automate && !p.is_read_only && !p.is_bypass && p.step_count == 0);
            one.map(|p| (p.id, p.value)).unwrap()
        };
        let to = if first < 0.5 { 0.75 } else { 0.25 };
        editor.about_to_change(0);
        handle(&editor)
            .lock()
            .unwrap()
            .set_parameter(id, to)
            .unwrap();
        // The change reaches the component with the next buffer.
        let synth = std::sync::Arc::clone(&editor.plugins.loaded[&0].synth);
        rocktamed::midi::Voice::play(&mut *synth.lock().unwrap(), &mut [0.0; 4096]);
        assert!(editor.plugins_changed());
        assert!(
            !editor.may_discard("open"),
            "a new sound is an unsaved edit"
        );
        editor.save_to(path.clone());
        assert!(!editor.plugins_changed(), "{}", editor.status);

        // The same song in the same editor: the instance is not the one that was there.
        editor.open(&path);
        assert!(editor.plugins.loaded.is_empty());
        load(&mut editor);
        assert!((value(&editor, id) - to).abs() < 0.01);

        // Taken off the slot and put back by an undo, it comes back as it was.
        let before = editor.parts();
        editor.dests.remove(&0);
        editor.record(before, None);
        editor.idle();
        assert!(editor.plugins.loaded.is_empty());
        editor.undo();
        load(&mut editor);
        assert!((value(&editor, id) - to).abs() < 0.01);
        std::fs::remove_file(&path).ok();
    }

    /// A plugin that is not here is named, never replaced by another, and saved as it came.
    #[cfg(feature = "plugins")]
    #[test]
    fn a_missing_plugin_is_said_and_kept() {
        let path = std::env::temp_dir()
            .join(format!("rocktamed-missing-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let mut extras = Extras::default();
        extras.voices.insert(
            0,
            Voice::Plugin {
                plugin: Plugin {
                    api: 1,
                    class_id: Some("0123456789ABCDEF0123456789ABCDEF".into()),
                    name: Some("Synth".into()),
                    vendor: Some("Someone".into()),
                    component: Some(vec![1, 2, 3].into()),
                    ..Plugin::default()
                },
                address: Address::default(),
            },
        );
        let mut module = Module::new_song().unwrap();
        module.song.instruments[0].midi_channel = 1;
        std::fs::write(&path, rmed::write(&module, &extras).unwrap()).unwrap();
        let mut editor = open(&path);
        editor.settings.plugin = Some(Which::at("/some/Other.vst3"));
        assert!(
            editor.status.contains("Synth by Someone is not installed"),
            "{}",
            editor.status
        );
        editor.poll_plugins(&egui::Context::default());
        assert!(editor.plugins.loading.is_none(), "nothing stands in for it");
        editor.save();
        let read = rmed::read(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(format!("{path}.bak")).ok();
        assert_eq!(read.extras.voices, extras.voices);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn a_song_cannot_have_a_plugin_loaded_from_anywhere() {
        let inside = plugin_folders()[0].join("Synth.vst3");
        let inside = inside.to_string_lossy();
        assert!(may_load(&inside, &[]));
        assert!(!may_load("/songs/Synth.vst3", &[]));
        assert!(may_load("/songs/Synth.vst3", &["/songs/Synth.vst3".into()]));
        let around = plugin_folders()[0].join("../../songs/Synth.vst3");
        assert!(!may_load(&around.to_string_lossy(), &[]));
    }
}
