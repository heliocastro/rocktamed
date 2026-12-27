// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the editor remembers between runs: the last songs opened, the MIDI input and the audio
//! output.
//!
//! One line per setting, `key value`, in a file in the platform's configuration directory. A
//! missing or unreadable file is no settings, and a line this version does not know is skipped,
//! so neither can stop the editor starting.

use std::path::PathBuf;

use super::sidecar::Which;

/// How many songs the recent list keeps.
pub const RECENT: usize = 5;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Most recent first.
    pub recent: Vec<String>,
    pub midi_input: Option<String>,
    /// The VST3 instrument last picked for a slot, by path: what a slot newly set to VST3 plays.
    pub plugin: Option<Which>,
    /// The audio output picked, by cpal device id; none is the system default.
    pub audio_output: Option<String>,
    /// Its name, for the toolbar, which cannot list every device each frame to find it.
    pub audio_output_name: Option<String>,
    /// SoundFonts opened, most recent first.
    pub recent_fonts: Vec<String>,
    /// The output level in dB, when it has been moved from the editor's default.
    pub output: Option<i8>,
    /// The input takes are recorded from, by cpal device id; none is the system's default input.
    pub take_input: Option<String>,
    /// That input heard through the output.
    pub monitor: bool,
    /// Songs played without their echo.
    pub dry: bool,
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut settings = Settings::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("recent", path)) if settings.recent.len() < RECENT => {
                    settings.recent.push(path.to_string())
                }
                Some(("midi-input", name)) => settings.midi_input = Some(name.to_string()),
                // `vst3` from before there were CLAP ones.
                Some(("plugin" | "vst3", which)) => {
                    let (path, id) = which.split_once('\t').unwrap_or((which, ""));
                    settings.plugin = Some(Which {
                        path: path.into(),
                        id: id.into(),
                    });
                }
                Some(("audio-output", id)) => settings.audio_output = Some(id.to_string()),
                Some(("audio-output-name", name)) => {
                    settings.audio_output_name = Some(name.to_string())
                }
                Some(("recent-sf2", path)) if settings.recent_fonts.len() < RECENT => {
                    settings.recent_fonts.push(path.to_string())
                }
                Some(("take-input", id)) => settings.take_input = Some(id.to_string()),
                Some(("monitor", on)) => settings.monitor = on == "on",
                Some(("echo", on)) => settings.dry = on == "off",
                Some(("output", db)) => {
                    settings.output = db.parse::<i8>().ok().map(|db| db.clamp(-24, 24))
                }
                _ => {}
            }
        }
        settings
    }

    pub fn format(&self) -> String {
        let mut out = String::new();
        for path in &self.recent {
            out += &format!("recent {path}\n");
        }
        if let Some(name) = &self.midi_input {
            out += &format!("midi-input {name}\n");
        }
        if let Some(Which { path, id }) = &self.plugin {
            let tab = if id.is_empty() { "" } else { "\t" };
            out += &format!("plugin {path}{tab}{id}\n");
        }
        if let Some(id) = &self.audio_output {
            out += &format!("audio-output {id}\n");
        }
        if let Some(name) = &self.audio_output_name {
            out += &format!("audio-output-name {name}\n");
        }
        for path in &self.recent_fonts {
            out += &format!("recent-sf2 {path}\n");
        }
        if let Some(db) = self.output {
            out += &format!("output {db}\n");
        }
        if let Some(id) = &self.take_input {
            out += &format!("take-input {id}\n");
        }
        if self.monitor {
            out += "monitor on\n";
        }
        if self.dry {
            out += "echo off\n";
        }
        out
    }

    /// Put `path` at the top of the recent SoundFonts, once, as [`Settings::opened`] does songs.
    #[cfg_attr(not(feature = "sf2"), allow(dead_code))]
    pub fn font_opened(&mut self, path: &str) {
        self.recent_fonts.retain(|p| p != path);
        self.recent_fonts.insert(0, path.to_string());
        self.recent_fonts.truncate(RECENT);
    }

    /// Put `path` at the top of the recent list, once, and drop what falls off the end.
    pub fn opened(&mut self, path: &str) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_string());
        self.recent.truncate(RECENT);
    }

    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn store(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.format())
    }
}

/// Where the settings live: `~/Library/Application Support` on macOS, `%APPDATA%` on Windows,
/// `$XDG_CONFIG_HOME` or `~/.config` elsewhere.
pub fn path() -> Option<PathBuf> {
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
    Some(base.join("rocktamed").join("settings"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_the_file() {
        let mut settings = Settings::default();
        settings.opened("/a/one.med");
        settings.opened("/b/with space.med");
        settings.midi_input = Some("KeyLab mkII 49 MIDI".into());
        settings.plugin = Some(Which {
            path: "/Library/Audio/Plug-Ins/CLAP/Two Synths.clap".into(),
            id: "org.example.second".into(),
        });
        settings.audio_output = Some("coreaudio:BuiltInSpeakerDevice".into());
        settings.audio_output_name = Some("MacBook Pro Speakers".into());
        settings.font_opened("/fonts/Activate.sf2");
        settings.output = Some(-3);
        settings.take_input = Some("coreaudio:AppleUSBAudioEngine:Felucca:1".into());
        settings.monitor = true;
        settings.dry = true;
        assert_eq!(Settings::parse(&settings.format()), settings);
    }

    #[test]
    fn the_recent_list_keeps_five_newest_first_without_repeats() {
        let mut settings = Settings::default();
        for i in 0..7 {
            settings.opened(&format!("/{i}.med"));
        }
        settings.opened("/4.med");
        assert_eq!(
            settings.recent,
            ["/4.med", "/6.med", "/5.med", "/3.med", "/2.med"]
        );
    }

    #[test]
    fn unknown_lines_and_garbage_are_skipped() {
        let settings = Settings::parse("colour blue\n\nrecent /x.med\nnonsense");
        assert_eq!(settings.recent, ["/x.med"]);
        assert_eq!(settings.midi_input, None);
    }
}
