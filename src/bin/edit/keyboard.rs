// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI input: a keyboard that plays the current instrument.
//!
//! midir calls back on a thread of its own for every message. The callback turns note-ons and
//! note-offs, on any channel, into [`Live`] notes for the audio thread and ignores everything
//! else. It never touches the editor: the keys that went down also go on a channel the editor
//! reads each frame, to record them into the block, and the callback only asks for that frame.

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use midir::{MidiInput, MidiInputConnection};

use crate::transport::Live;

#[derive(Default)]
pub struct Keyboard {
    ports: Vec<String>,
    connection: Option<(String, MidiInputConnection<()>)>,
    /// Keys that went down, for the editor, and how to wake it to read them.
    keys: Option<Receiver<(u8, u8)>>,
    wake: Option<eframe::egui::Context>,
}

impl Keyboard {
    pub fn ports(&self) -> &[String] {
        &self.ports
    }

    pub fn set_wake(&mut self, ctx: eframe::egui::Context) {
        self.wake = Some(ctx);
    }

    /// The keys that went down since the last call, with their velocities.
    pub fn keys(&self) -> Vec<(u8, u8)> {
        self.keys
            .as_ref()
            .map(|keys| keys.try_iter().collect())
            .unwrap_or_default()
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
        let (send, keys) = channel();
        let wake = self.wake.clone();
        let connection = input
            .connect(
                &port,
                "rocktamed-in",
                move |_, message, _| {
                    if let Some(key) = handle(message, &live) {
                        // A closed receiver is an editor that went away; nothing to do.
                        let _ = send.send(key);
                        if let Some(ctx) = &wake {
                            ctx.request_repaint();
                        }
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        self.connection = Some((name.to_string(), connection));
        self.keys = Some(keys);
        Ok(())
    }

    pub fn disconnect(&mut self) {
        if let Some((_, connection)) = self.connection.take() {
            connection.close();
        }
    }
}

/// One message from the keyboard. A note-on with velocity zero is a note-off, as the MIDI
/// specification has it. Returns the key and velocity of a key that went down.
fn handle(message: &[u8], live: &Live) -> Option<(u8, u8)> {
    match *message {
        [status, key, velocity] if status & 0xF0 == 0x90 && velocity > 0 => {
            live.note_on(key & 0x7F, velocity & 0x7F);
            Some((key & 0x7F, velocity & 0x7F))
        }
        [status, key, _] if matches!(status & 0xF0, 0x80 | 0x90) => {
            live.note_off(key & 0x7F);
            None
        }
        // Everything else a channel sends — pressure, controllers, program changes, pitch bend —
        // goes to the instrument as it is. System messages (clock, SysEx) do not.
        [status, first, ref rest @ ..] if (0xA0..0xF0).contains(&status) => {
            let second = rest.first().copied().unwrap_or(0);
            live.message([status, first & 0x7F, second & 0x7F]);
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_ons_and_offs_on_any_channel_become_live_notes() {
        let live = Live::default();
        assert_eq!(handle(&[0x93, 64, 90], &live), Some((64, 90)));
        assert_eq!(handle(&[0x83, 64, 40], &live), None);
        assert_eq!(handle(&[0x9F, 65, 1], &live), Some((65, 1)));
        assert_eq!(handle(&[0x9F, 65, 0], &live), None);
        assert_eq!(handle(&[0xF8], &live), None, "clock: ignored");
        let got: Vec<_> = std::iter::from_fn(|| live.pop())
            .filter(|k| k.message.is_none())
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

    #[test]
    fn controllers_bends_and_programs_pass_through_and_clock_does_not() {
        let live = Live::default();
        for message in [
            &[0xB2, 1, 64][..],
            &[0xE2, 0, 0x50],
            &[0xC2, 7],
            &[0xD2, 90],
            &[0xF8],
        ] {
            handle(message, &live);
        }
        let got: Vec<_> = std::iter::from_fn(|| live.pop())
            .filter_map(|k| k.message)
            .collect();
        assert_eq!(
            got,
            [[0xB2, 1, 64], [0xE2, 0, 0x50], [0xC2, 7, 0], [0xD2, 90, 0]]
        );
    }
}
