// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Ports that speak MIDI 2.0, on macOS: CoreMIDI says which protocol each endpoint takes, and
//! carries Universal MIDI Packets to and from the ones that take MIDI 2.0. `open` and `listen`
//! give nothing for any other endpoint, and midir has it, in MIDI 1.0.

use std::sync::OnceLock;

use coremidi::{
    Client, Destination, Destinations, Endpoint, EventBuffer, OutputPort, Properties, Protocol,
    VirtualSource,
};
#[cfg(feature = "midi-input")]
use coremidi::{InputPortWithContext, Sources};
#[cfg(feature = "midi-input")]
use rocktamed::ump::packets;
use rocktamed::ump::{as_midi1, messages, Packet, Upgrade};

use crate::midiout::{Body, Message};

/// The program's one client. CoreMIDI keeps it until the program ends, so one per port would pile up.
fn client() -> Option<&'static Client> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| Client::new("rocktamed").ok())
        .as_ref()
}

/// Whether an endpoint takes the MIDI 2.0 Protocol.
fn takes_midi2(endpoint: &Endpoint) -> bool {
    endpoint
        .get_property::<i32>(&Properties::protocol_id())
        .is_ok_and(|id| Protocol::from(id) == Protocol::Midi20)
}

/// Where packets go: to a destination there is, or out of a source of our own.
enum Target {
    Destination(OutputPort, Destination),
    Source(VirtualSource),
}

pub struct Output {
    target: Target,
    /// One per group.
    upgrades: [Upgrade; 16],
}

/// The output `name`, if it takes MIDI 2.0. Of two with one name it is the first, as for midir.
pub fn open(name: &str) -> Option<Output> {
    let destination = Destinations
        .into_iter()
        .find(|d| d.display_name().as_deref() == Some(name))
        .filter(|d| takes_midi2(d))?;
    Some(Output {
        target: Target::Destination(client()?.output_port("rocktamed-out").ok()?, destination),
        upgrades: Default::default(),
    })
}

/// A new source called `name`, for other programs to listen to. It speaks MIDI 2.0, and CoreMIDI
/// translates for a program that listens in MIDI 1.0.
pub fn publish(name: &str) -> Option<Output> {
    /// What other programs know the port by from one run to the next, "ROCK". A second Rocktamed
    /// cannot have it too, and keeps the one the system gave.
    const ID: i32 = 0x524F_434B;
    let source = client()?.virtual_source(name).ok()?;
    let _ = source.set_property_integer("uniqueID", ID);
    source
        .set_property_integer("protocol", i32::from(Protocol::Midi20))
        .ok()?;
    Some(Output {
        target: Target::Source(source),
        upgrades: Default::default(),
    })
}

impl Output {
    pub fn send(&mut self, message: &Message) {
        let Output { target, upgrades } = self;
        let target = &*target;
        let group = message.route.group & 0x0F;
        let send = |protocol, words: &[u32]| {
            let events = EventBuffer::new(protocol).with_packet(0, words);
            let _ = match target {
                Target::Destination(port, destination) => port.send(destination, events),
                Target::Source(source) => source.received(events),
            };
        };
        // MIDI 1.0 asked for: its own bytes, in the packet type UMP has for them.
        let old = |bytes: &[u8]| {
            let at = |i| bytes.get(i).copied().unwrap_or(0);
            let word = u32::from_be_bytes([0x20 | group, at(0), at(1), at(2)]);
            send(Protocol::Midi10, &[word]);
        };
        match (&message.body, message.route.midi1) {
            (Body::Bytes(bytes, len), true) => match bytes[..*len as usize] {
                // Two programs under one status byte.
                [status, first, second] if status & 0xF0 == 0xC0 => {
                    old(&[status, first]);
                    old(&[status, second]);
                }
                ref bytes => old(bytes),
            },
            (Body::Bytes(bytes, len), false) => {
                upgrades[group as usize].send(group, &bytes[..*len as usize], |packet| {
                    send(Protocol::Midi20, packet.data());
                });
            }
            (Body::Packet(words), true) => as_midi1(&Packet::voice(*words), old),
            (Body::Packet([first, second]), false) => {
                let first = first & 0xF0FF_FFFF | (group as u32) << 24;
                send(Protocol::Midi20, &[first, *second]);
            }
            // System exclusive is the same in either protocol.
            (Body::Dump(data), midi1) => messages(data, |bytes| {
                if midi1 && bytes[0] < 0xF0 {
                    old(bytes);
                } else {
                    upgrades[group as usize].send(group, bytes, |packet| {
                        send(Protocol::Midi20, packet.data());
                    });
                }
            }),
            (Body::Forget, _) => {}
        }
    }
}

/// Dropped, it stops listening.
#[cfg(feature = "midi-input")]
pub type Input = InputPortWithContext<()>;

/// Listen to the input `name`, if it speaks MIDI 2.0, handing `heard` each packet on a thread of
/// CoreMIDI's.
#[cfg(feature = "midi-input")]
pub fn listen(name: &str, mut heard: impl FnMut(Packet) + Send + 'static) -> Option<Input> {
    let source = Sources
        .into_iter()
        .find(|s| s.display_name().as_deref() == Some(name))
        .filter(|s| takes_midi2(s))?;
    let mut port = client()?
        .input_port_with_protocol("rocktamed-in", Protocol::Midi20, move |list, _: &mut ()| {
            for event in list.iter() {
                packets(event.data()).for_each(&mut heard);
            }
        })
        .ok()?;
    port.connect_source(&source, ()).ok()?;
    Some(port)
}
