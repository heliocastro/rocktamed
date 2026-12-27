// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI input: a keyboard that plays the current instrument.
//!
//! A keyboard that speaks MIDI 2.0 is listened to in MIDI 2.0 (on macOS), any other in MIDI 1.0,
//! through midir. Either calls back on a thread of its own for every message. The callback turns
//! note-ons and note-offs, on any channel, into [`Live`] notes for the audio thread, passes on
//! what else a channel sends, and ignores system messages. It never touches the editor: the keys that went down also go on a channel the editor
//! reads each frame, to record them into the block, and the callback only asks for that frame.

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use midir::{MidiInput, MidiInputConnection};
use rocktamed::replay::Playhead;
use rocktamed::ump::{Packet, Upgrade};

use crate::midiout::OWN;
use crate::transport::Live;

/// An open input. Dropped, it closes.
enum Connection {
    Midi1(#[allow(dead_code)] MidiInputConnection<()>),
    #[cfg(target_os = "macos")]
    Midi2(#[allow(dead_code)] crate::ump_port::Input),
}

/// A message as it came, in MIDI 2.0, and where the song was then.
pub type Heard = (Packet, Option<Playhead>);

#[derive(Default)]
pub struct Keyboard {
    ports: Vec<String>,
    connection: Option<(String, Connection)>,
    /// What came, for the editor to record, and how to wake it to read it.
    heard: Option<Receiver<Heard>>,
    wake: Option<eframe::egui::Context>,
}

impl Keyboard {
    pub fn ports(&self) -> &[String] {
        &self.ports
    }

    pub fn set_wake(&mut self, ctx: eframe::egui::Context) {
        self.wake = Some(ctx);
    }

    /// The channel messages that came since the last call.
    pub fn heard(&self) -> Vec<Heard> {
        self.heard
            .as_ref()
            .map(|heard| heard.try_iter().collect())
            .unwrap_or_default()
    }

    pub fn connected(&self) -> Option<&str> {
        self.connection.as_ref().map(|(name, _)| name.as_str())
    }

    /// Whether the connected keyboard speaks MIDI 2.0.
    pub fn midi2(&self) -> bool {
        !matches!(self.connection, None | Some((_, Connection::Midi1(_))))
    }

    /// List the inputs there are now. Devices come and go, so the picker asks again when opened.
    pub fn refresh(&mut self) {
        self.ports = MidiInput::new("rocktamed")
            .map(|input| {
                input
                    .ports()
                    .iter()
                    .filter_map(|p| input.port_name(p).ok())
                    // Not our own, which would play what it is played. ALSA puts the client's
                    // name in front.
                    .filter(|n| n != OWN && !n.starts_with(&format!("{OWN}:")))
                    .collect()
            })
            .unwrap_or_default();
    }

    pub fn connect(
        &mut self,
        name: &str,
        live: Arc<Live>,
        clock: impl Fn() -> Option<Playhead> + Clone + Send + 'static,
    ) -> Result<(), String> {
        self.disconnect();
        let (send, heard) = channel();
        let wake = self.wake.clone();
        let tell = move |packet: Packet| {
            // A closed receiver is an editor that went away; nothing to do.
            let _ = send.send((packet, clock()));
            if let Some(ctx) = &wake {
                ctx.request_repaint();
            }
        };
        #[cfg(target_os = "macos")]
        {
            let (live, tell) = (Arc::clone(&live), tell.clone());
            let input = crate::ump_port::listen(name, move |packet| {
                if packet.kind() == 4 {
                    handle_packet(&packet, &live);
                    tell(packet);
                }
            });
            if let Some(input) = input {
                self.connection = Some((name.to_string(), Connection::Midi2(input)));
                self.heard = Some(heard);
                return Ok(());
            }
        }
        let input = MidiInput::new("rocktamed").map_err(|e| e.to_string())?;
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).is_ok_and(|n| n == name))
            .ok_or_else(|| format!("{name} is gone"))?;
        let mut upgrade = Upgrade::default();
        let connection = input
            .connect(
                &port,
                "rocktamed-in",
                move |_, message, _| {
                    if handle(message, &live) {
                        upgrade.send(0, message, &tell);
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        self.connection = Some((name.to_string(), Connection::Midi1(connection)));
        self.heard = Some(heard);
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.connection = None;
    }
}

/// One message from the keyboard. A note-on with velocity zero is a note-off, as the MIDI
/// specification has it. False for a message that is not a channel's, which is ignored.
fn handle(message: &[u8], live: &Live) -> bool {
    match *message {
        [status, key, velocity] if status & 0xF0 == 0x90 && velocity > 0 => {
            live.note_on(key & 0x7F, velocity & 0x7F);
        }
        [status, key, _] if matches!(status & 0xF0, 0x80 | 0x90) => {
            live.note_off(key & 0x7F);
        }
        // Everything else a channel sends — pressure, controllers, program changes, pitch bend —
        // goes to the instrument as it is. System messages (clock, SysEx) do not.
        [status, first, ref rest @ ..] if (0xA0..0xF0).contains(&status) => {
            let second = rest.first().copied().unwrap_or(0);
            live.message([status, first & 0x7F, second & 0x7F]);
        }
        _ => return false,
    }
    true
}

/// The same for a packet from a MIDI 2.0 keyboard. A velocity of zero is a note-on there, as soft
/// as they come.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn handle_packet(packet: &Packet, live: &Live) {
    let words = packet.pair();
    let [_, status, key, _] = words[0].to_be_bytes();
    let (key, fine) = (key & 0x7F, ((words[1] >> 16) as u16).max(1));
    match status & 0xF0 {
        0x90 => {
            let velocity = ((fine >> 9) as u8).max(1);
            live.note_on_fine(key, velocity, fine);
        }
        0x80 => live.note_off_fine(key, fine),
        _ => live.packet(words),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A virtual source that speaks MIDI 2.0 stands for the keyboard: its 16-bit velocity and one
    /// note's bend get through whole. One that speaks MIDI 1.0 is heard as it always was.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_keyboard_is_heard_in_the_protocol_it_speaks() {
        use coremidi::{EventBuffer, PacketBuffer, Protocol};
        let client = coremidi::Client::new("rocktamed-test").unwrap();
        for midi2 in [true, false] {
            let name = format!("rocktamed-test-keys-{midi2}-{}", std::process::id());
            let source = client.virtual_source(&name).unwrap();
            if midi2 {
                source.set_property_integer("protocol", 2).unwrap();
            }
            let live = Arc::new(Live::default());
            let mut keyboard = Keyboard::default();
            // The system takes a moment to list a new port, and to know what it speaks.
            for _ in 0..50 {
                if keyboard.connect(&name, Arc::clone(&live), || None).is_ok()
                    && keyboard.midi2() == midi2
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(keyboard.connected(), Some(name.as_str()));
            assert_eq!(keyboard.midi2(), midi2);
            let bend = [0x4060_4000, 0x9000_1234];
            if midi2 {
                for words in [[0x4090_4000, 0x1234_0000], bend] {
                    let events = EventBuffer::new(Protocol::Midi20).with_packet(0, &words);
                    source.received(&events).unwrap();
                }
            } else {
                source
                    .received(&PacketBuffer::new(0, &[0x90, 64, 9]))
                    .unwrap();
            }
            let next = || {
                (0..100).find_map(|_| {
                    live.pop().or_else(|| {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        None
                    })
                })
            };
            let key = next().expect("the note gets through");
            let fine = if midi2 { 0x1234 } else { 0 };
            assert_eq!((key.key, key.velocity, key.fine), (64, 9, fine));
            if midi2 {
                assert_eq!(next().and_then(|k| k.packet), Some(bend));
            }
            let heard: Vec<_> = keyboard.heard().iter().map(|(p, _)| p.pair()).collect();
            if midi2 {
                assert_eq!(heard, [[0x4090_4000, 0x1234_0000], bend]);
            } else {
                assert_eq!(heard, [[0x4090_4000, 0x1200_0000]], "scaled up");
            }
        }
    }

    #[test]
    fn note_ons_and_offs_on_any_channel_become_live_notes() {
        let live = Live::default();
        for message in [[0x93, 64, 90], [0x83, 64, 40], [0x9F, 65, 1], [0x9F, 65, 0]] {
            assert!(handle(&message, &live));
        }
        assert!(!handle(&[0xF8], &live), "clock: ignored");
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
