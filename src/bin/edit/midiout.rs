// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI out: MIDI instruments played by a device on the other end of a port — a synth on a cable,
//! a hardware module, another program listening on a virtual port.
//!
//! The audio thread renders the player and, through a [`Device`], drops each message the player
//! sends on a routed channel into a bounded queue; a thread per open [`Port`] takes them off and
//! sends them. So the audio thread never calls into CoreMIDI or ALSA, and a full queue drops a
//! message rather than make the audio thread wait. Messages go out as the player makes them,
//! which is ahead of the audio of the same piece by the output's latency; midir has no timestamps
//! to schedule them with.
//!
//! A port that takes MIDI 2.0 is sent MIDI 2.0, put together from the player's MIDI 1.0 by
//! [`rocktamed::ump::Upgrade`]; any other is sent MIDI 1.0. Only macOS tells the two apart here.

use std::sync::mpsc::{sync_channel, SyncSender};

use midir::MidiOutput;
use rocktamed::midi::{MidiSink, Voice};
use rocktamed::ump::{as_midi1, Packet};

/// Messages a port's queue holds between the audio thread and the port's thread.
const QUEUE: usize = 1024;

/// The port Rocktamed itself puts up, for programs that listen to one and have none of their own.
/// Windows has no such ports.
pub const OWN: &str = "Rocktamed";

/// Where on a port a message goes, besides its channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Route {
    /// 0 to 15. MIDI 1.0 has none.
    pub group: u8,
    /// MIDI 1.0 even where MIDI 2.0 is taken.
    pub midi1: bool,
}

/// One channel message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    pub route: Route,
    pub body: Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// MIDI 1.0: its bytes and how many of them there are.
    Bytes([u8; 3], u8),
    /// MIDI 2.0, from a keyboard that speaks it.
    Packet([u32; 2]),
}

/// The way out of an open port.
enum Wire {
    Midi1(midir::MidiOutputConnection),
    #[cfg(target_os = "macos")]
    Midi2(Box<crate::ump_port::Output>),
}

impl Wire {
    fn send(&mut self, message: &Message) {
        match self {
            Wire::Midi1(connection) => match message.body {
                Body::Bytes(bytes, len) => {
                    let _ = connection.send(&bytes[..len as usize]);
                }
                Body::Packet(words) => as_midi1(&Packet::voice(words), |bytes| {
                    let _ = connection.send(bytes);
                }),
            },
            #[cfg(target_os = "macos")]
            Wire::Midi2(output) => output.send(message),
        }
    }
}

/// The output ports there are now. Devices come and go, so the picker asks again when opened.
pub fn ports() -> Vec<String> {
    MidiOutput::new("rocktamed")
        .map(|output| {
            output
                .ports()
                .iter()
                .filter_map(|p| output.port_name(p).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// An open output port, and the thread that sends what is queued for it. Dropping the last
/// sender ends the thread and closes the port.
pub struct Port {
    queue: SyncSender<Message>,
    /// Whether it takes MIDI 2.0.
    pub midi2: bool,
}

impl Port {
    pub fn open(name: &str) -> Result<Self, String> {
        #[cfg(unix)]
        if name == OWN {
            return Self::publish(name);
        }
        #[cfg(target_os = "macos")]
        if let Some(output) = crate::ump_port::open(name) {
            return Ok(Self::run(Wire::Midi2(Box::new(output)), true));
        }
        let output = MidiOutput::new("rocktamed").map_err(|e| e.to_string())?;
        let port = output
            .ports()
            .into_iter()
            .find(|p| output.port_name(p).is_ok_and(|n| n == name))
            .ok_or_else(|| format!("{name} is not there"))?;
        let connection = output
            .connect(&port, "rocktamed-out")
            .map_err(|e| e.to_string())?;
        Ok(Self::run(Wire::Midi1(connection), false))
    }

    /// Put up a port called `name`. It is there until the last sender is dropped.
    #[cfg(target_os = "macos")]
    fn publish(name: &str) -> Result<Self, String> {
        crate::ump_port::publish(name)
            .map(|output| Self::run(Wire::Midi2(Box::new(output)), true))
            .ok_or_else(|| "CoreMIDI refused it".into())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn publish(name: &str) -> Result<Self, String> {
        use midir::os::unix::VirtualOutput;
        let output = MidiOutput::new(OWN).map_err(|e| e.to_string())?;
        let connection = output.create_virtual(name).map_err(|e| e.to_string())?;
        Ok(Self::run(Wire::Midi1(connection), false))
    }

    fn run(mut wire: Wire, midi2: bool) -> Self {
        let (queue, messages) = sync_channel::<Message>(QUEUE);
        std::thread::spawn(move || {
            for message in messages {
                wire.send(&message);
            }
        });
        Port { queue, midi2 }
    }

    /// What the audio thread is given to queue messages with.
    pub fn queue(&self) -> SyncSender<Message> {
        self.queue.clone()
    }

    /// Send a message now, from the editor rather than the player: a patch picked, or silence.
    pub fn send(&self, route: Route, message: &[u8]) {
        queue(&self.queue, route, message);
    }

    /// The bank select and program change that put `channel` (0-15) on a patch: the bank only
    /// when one is set, since MED sends none and most devices keep their own.
    pub fn patch(&self, route: Route, channel: u8, bank: Option<u8>, program: u8) {
        if let Some(bank) = bank {
            self.send(route, &[0xB0 | channel, 0, bank & 0x7F]);
        }
        self.send(route, &[0xC0 | channel, program & 0x7F]);
    }
}

/// A message into a queue, dropped if the queue is full or its thread is gone.
fn queue(queue: &SyncSender<Message>, route: Route, message: &[u8]) {
    let mut bytes = [0u8; 3];
    let len = message.len().min(3);
    bytes[..len].copy_from_slice(&message[..len]);
    let _ = queue.try_send(Message {
        route,
        body: Body::Bytes(bytes, len as u8),
    });
}

/// What the audio thread holds for one port: the channels routed to it, the bank each takes its
/// programs from, and the queue to the port's thread.
#[derive(Clone)]
pub struct Device {
    pub channels: u16,
    pub banks: [Option<u8>; 16],
    pub routes: [Route; 16],
    pub queue: SyncSender<Message>,
}

impl Device {
    /// Every note off and every sound off on its channels, from the editor when playback stops:
    /// a device keeps sounding what the player no longer plays, and the player cannot release
    /// what it no longer runs.
    pub fn silence(&self) {
        for channel in (0..16u8).filter(|c| self.channels >> c & 1 != 0) {
            let route = self.routes[channel as usize];
            queue(&self.queue, route, &[0xB0 | channel, 123, 0]);
            queue(&self.queue, route, &[0xB0 | channel, 120, 0]);
        }
    }
}

impl MidiSink for Device {
    fn event(&mut self, _frame: u64, message: &[u8]) {
        // Channel messages only: a MIDI dump (system exclusive) does not fit the queue's three
        // bytes, and is not sent.
        let Some(&status) = message.first() else {
            return;
        };
        if !(0x80..0xF0).contains(&status) || !rocktamed::midi::on(self.channels, message) {
            return;
        }
        let channel = status & 0x0F;
        let route = self.routes[channel as usize];
        if status & 0xF0 == 0xC0 {
            if let Some(bank) = self.banks[channel as usize] {
                queue(&self.queue, route, &[0xB0 | channel, 0, bank & 0x7F]);
            }
        }
        queue(&self.queue, route, message);
    }

    fn packet(&mut self, _frame: u64, packet: &Packet) {
        let [mut first, mut second] = packet.pair();
        let channel = (first >> 16) as usize & 0x0F;
        if self.channels >> channel & 1 == 0 {
            return;
        }
        // A program without a bank takes the instrument's, as one from the song does.
        if let (0xC, 0, Some(bank)) = (first >> 20 & 0x0F, first & 1, self.banks[channel]) {
            first |= 1;
            second = second & 0xFF00_0000 | (bank as u32 & 0x7F) << 8;
        }
        let _ = self.queue.try_send(Message {
            route: self.routes[channel],
            body: Body::Packet([first, second]),
        });
    }
}

impl Voice for Device {
    /// A device makes its own sound, on its own outputs: nothing to add to the mix.
    fn play(&mut self, _piece: &mut [f32]) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a device is given: its channels' messages only, a program change led by the bank
    /// select, and nothing that is not a channel message.
    #[test]
    fn a_device_takes_its_channels_and_a_bank_before_a_program() {
        let (queue, sent) = sync_channel(16);
        let mut banks = [None; 16];
        banks[2] = Some(5);
        let mut device = Device {
            channels: 1 << 2,
            banks,
            routes: Default::default(),
            queue,
        };
        device.event(0, &[0x92, 60, 100]);
        device.event(0, &[0x93, 60, 100]);
        device.event(0, &[0xC2, 7]);
        device.event(0, &[0xF0, 1, 2]);
        let got: Vec<Vec<u8>> = sent
            .try_iter()
            .map(|message: Message| match message.body {
                Body::Bytes(b, n) => b[..n as usize].to_vec(),
                Body::Packet(words) => panic!("{words:08X?}"),
            })
            .collect();
        assert_eq!(
            got,
            [vec![0x92, 60, 100], vec![0xB2, 0, 5], vec![0xC2, 7]],
            "channel 3's note, then bank 5 and program 7; not channel 4, not a system message"
        );
    }

    /// Open a port just made: the system takes a moment to list it.
    #[cfg(unix)]
    fn open(name: &str) -> Port {
        (0..50)
            .find_map(|_| {
                Port::open(name).ok().or_else(|| {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    None
                })
            })
            .expect("the virtual port is listed")
    }

    /// A port of our own, heard by a program that listens in MIDI 1.0 and, on macOS, by one that
    /// listens in MIDI 2.0.
    #[cfg(unix)]
    #[test]
    fn a_port_of_our_own_is_heard_in_either_protocol() {
        let name = format!("rocktamed-test-own-{}", std::process::id());
        let port = Port::publish(&name).unwrap();
        let (got, received) = std::sync::mpsc::channel();
        let _listening = (0..50)
            .find_map(|_| {
                let input = midir::MidiInput::new("rocktamed-test").unwrap();
                let found = input
                    .ports()
                    .into_iter()
                    .find(|p| input.port_name(p).is_ok_and(|n| n.contains(&name)));
                let Some(found) = found else {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    return None;
                };
                let got = got.clone();
                let heard = move |_, message: &[u8], _: &mut ()| {
                    let _ = got.send(message.to_vec());
                };
                input.connect(&found, "in", heard, ()).ok()
            })
            .expect("the port is listed");
        #[cfg(all(target_os = "macos", feature = "midi-input"))]
        let (_input, packets) = {
            let (got, packets) = std::sync::mpsc::channel();
            let input = crate::ump_port::listen(&name, move |packet| {
                let _ = got.send(packet.pair());
            });
            (input.expect("it speaks MIDI 2.0"), packets)
        };
        port.patch(Route::default(), 1, Some(3), 9);
        port.send(Route::default(), &[0x91, 64, 100]);
        // A driver may join messages; the bytes are what counts.
        let mut bytes = Vec::new();
        while bytes.len() < 11 {
            match received.recv_timeout(std::time::Duration::from_secs(2)) {
                Ok(message) => bytes.extend(message),
                Err(_) => break,
            }
        }
        #[cfg(target_os = "macos")]
        assert_eq!(bytes, [0xB1, 0, 3, 0xB1, 32, 0, 0xC1, 9, 0x91, 64, 100]);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(bytes, [0xB1, 0, 3, 0xC1, 9, 0x91, 64, 100]);
        #[cfg(all(target_os = "macos", feature = "midi-input"))]
        {
            let wait = std::time::Duration::from_secs(2);
            assert_eq!(packets.recv_timeout(wait), Ok([0x40C1_0001, 0x0900_0300]));
            assert_eq!(packets.recv_timeout(wait), Ok([0x4091_4000, 0xC924_0000]));
        }
    }

    /// The same end to end with a virtual destination that takes MIDI 2.0: MIDI 2.0 packets
    /// arrive, on the group asked for, the bank in the program change; and what is to go as
    /// MIDI 1.0 has no more in it than MIDI 1.0 says.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_midi_2_port_is_sent_midi_2() {
        let name = format!("rocktamed-test-ump-{}", std::process::id());
        let (got, received) = std::sync::mpsc::channel();
        let client = coremidi::Client::new("rocktamed-test").unwrap();
        let _listening = client
            .virtual_destination_with_protocol(&name, coremidi::Protocol::Midi20, move |list| {
                for event in list.iter() {
                    for packet in rocktamed::ump::packets(event.data()) {
                        let _ = got.send(packet.pair());
                    }
                }
            })
            .unwrap();
        let port = open(&name);
        assert!(port.midi2);
        let route = Route {
            group: 2,
            midi1: false,
        };
        port.patch(route, 1, Some(3), 9);
        port.send(route, &[0x91, 64, 100]);
        let mut routes = [route; 16];
        routes[4].midi1 = true;
        let mut device = Device {
            channels: 1 << 1 | 1 << 4,
            banks: [None; 16],
            routes,
            queue: port.queue(),
        };
        let bend = 0x9000_1234;
        device.packet(0, &Packet::voice([0x4091_4000, 0x1234_0000]));
        device.packet(0, &Packet::voice([0x4061_4000, bend]));
        device.packet(0, &Packet::voice([0x4062_4000, bend])); // not one of its channels
        device.packet(0, &Packet::voice([0x40E4_0000, bend]));
        let mut packets = Vec::new();
        while let Ok(packet) = received.recv_timeout(std::time::Duration::from_secs(2)) {
            packets.push(packet);
            if packets.len() == 5 {
                break;
            }
        }
        assert_eq!(
            packets[..4],
            [
                [0x42C1_0001, 0x0900_0300],
                [0x4291_4000, 0xC924_0000],
                [0x4291_4000, 0x1234_0000],
                [0x4261_4000, bend],
            ],
            "{packets:08X?}"
        );
        assert_eq!(packets[4][0], 0x42E4_0000);
        assert_eq!(packets[4][1] >> 18, bend >> 18);
        assert_ne!(packets[4][1], bend, "14 bits of it went");
    }

    /// End to end through the system's MIDI: a virtual input stands for the device, and what the
    /// port sends arrives there byte for byte.
    #[cfg(unix)]
    #[test]
    fn a_port_sends_through_the_system() {
        use midir::os::unix::VirtualInput;
        let name = format!("rocktamed-test-{}", std::process::id());
        let (got, received) = std::sync::mpsc::channel();
        let input = midir::MidiInput::new("rocktamed-test").unwrap();
        let _listening = input
            .create_virtual(
                &name,
                move |_, message, _| {
                    let _ = got.send(message.to_vec());
                },
                (),
            )
            .unwrap();
        let port = open(&name);
        assert!(!port.midi2);
        let route = Route::default();
        port.patch(route, 1, Some(3), 9);
        port.send(route, &[0x91, 64, 90]);
        Device {
            channels: 1 << 1,
            banks: [None; 16],
            routes: Default::default(),
            queue: port.queue(),
        }
        .silence();
        let mut messages = Vec::new();
        while let Ok(message) = received.recv_timeout(std::time::Duration::from_secs(2)) {
            messages.push(message);
            if messages.len() == 5 {
                break;
            }
        }
        assert_eq!(
            messages,
            [
                vec![0xB1, 0, 3],
                vec![0xC1, 9],
                vec![0x91, 64, 90],
                vec![0xB1, 123, 0],
                vec![0xB1, 120, 0],
            ]
        );
    }
}
