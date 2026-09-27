// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI input: a keyboard that plays the current instrument.
//!
//! midir calls back on a thread of its own for every message. The callback turns note-ons and
//! note-offs, on any channel, into [`Live`] notes for the audio thread and ignores everything
//! else; it never touches the editor.

use std::sync::Arc;

use midir::{MidiInput, MidiInputConnection};

use crate::transport::Live;

#[derive(Default)]
pub struct Keyboard {
    ports: Vec<String>,
    connection: Option<(String, MidiInputConnection<()>)>,
}

impl Keyboard {
    pub fn ports(&self) -> &[String] {
        &self.ports
    }

    pub fn connected(&self) -> Option<&str> {
        self.connection.as_ref().map(|(name, _)| name.as_str())
    }

    /// List the inputs there are now. Devices come and go, so the picker asks again when opened.
    pub fn refresh(&mut self) {
        self.ports = MidiInput::new("rocktamed")
            .map(|input| {
                input
                    .ports()
                    .iter()
                    .filter_map(|p| input.port_name(p).ok())
                    .collect()
            })
            .unwrap_or_default();
    }

    pub fn connect(&mut self, name: &str, live: Arc<Live>) -> Result<(), String> {
        self.disconnect();
        let input = MidiInput::new("rocktamed").map_err(|e| e.to_string())?;
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).is_ok_and(|n| n == name))
            .ok_or_else(|| format!("{name} is gone"))?;
        let connection = input
            .connect(
                &port,
                "rocktamed-in",
                move |_, message, _| handle(message, &live),
                (),
            )
            .map_err(|e| e.to_string())?;
        self.connection = Some((name.to_string(), connection));
        Ok(())
    }

    pub fn disconnect(&mut self) {
        if let Some((_, connection)) = self.connection.take() {
            connection.close();
        }
    }
}

/// One message from the keyboard. A note-on with velocity zero is a note-off, as the MIDI
/// specification has it.
fn handle(message: &[u8], live: &Live) {
    match *message {
        [status, key, velocity] if status & 0xF0 == 0x90 && velocity > 0 => {
            live.note_on(key & 0x7F, velocity & 0x7F)
        }
        [status, key, _] if matches!(status & 0xF0, 0x80 | 0x90) => live.note_off(key & 0x7F),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_ons_and_offs_on_any_channel_become_live_notes() {
        let live = Live::default();
        handle(&[0x93, 64, 90], &live);
        handle(&[0x83, 64, 40], &live);
        handle(&[0x9F, 65, 1], &live);
        handle(&[0x9F, 65, 0], &live);
        handle(&[0xB0, 1, 64], &live); // a controller: ignored
        handle(&[0xF8], &live); // clock: ignored
        let got: Vec<_> = std::iter::from_fn(|| live.pop())
            .map(|k| (k.on, k.key, k.velocity))
            .collect();
        assert_eq!(
            got,
            vec![
                (true, 64, 90),
                (false, 64, 0),
                (true, 65, 1),
                (false, 65, 0)
            ]
        );
    }
}
