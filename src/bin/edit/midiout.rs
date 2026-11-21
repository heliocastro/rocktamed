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

use std::sync::mpsc::{sync_channel, SyncSender};

use midir::MidiOutput;
use rocktamed::midi::{MidiSink, Voice};

/// Messages a port's queue holds between the audio thread and the port's thread.
const QUEUE: usize = 1024;

/// One channel message: its bytes and how many of them there are.
pub type Message = ([u8; 3], u8);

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
}

impl Port {
    pub fn open(name: &str) -> Result<Self, String> {
        let output = MidiOutput::new("rocktamed").map_err(|e| e.to_string())?;
        let port = output
            .ports()
            .into_iter()
            .find(|p| output.port_name(p).is_ok_and(|n| n == name))
            .ok_or_else(|| format!("{name} is not there"))?;
        let mut connection = output
            .connect(&port, "rocktamed-out")
            .map_err(|e| e.to_string())?;
        let (queue, messages) = sync_channel::<Message>(QUEUE);
        std::thread::spawn(move || {
            for (bytes, len) in messages {
                let _ = connection.send(&bytes[..len as usize]);
            }
            connection.close();
        });
        Ok(Port { queue })
    }

    /// What the audio thread is given to queue messages with.
    pub fn queue(&self) -> SyncSender<Message> {
        self.queue.clone()
    }

    /// Send a message now, from the editor rather than the player: a patch picked, or silence.
    pub fn send(&self, message: &[u8]) {
        queue(&self.queue, message);
    }

    /// The bank select and program change that put `channel` (0-15) on a patch: the bank only
    /// when one is set, since MED sends none and most devices keep their own.
    pub fn patch(&self, channel: u8, bank: Option<u8>, program: u8) {
        if let Some(bank) = bank {
            self.send(&[0xB0 | channel, 0, bank & 0x7F]);
        }
        self.send(&[0xC0 | channel, program & 0x7F]);
    }
}

/// A message into a queue, dropped if the queue is full or its thread is gone.
fn queue(queue: &SyncSender<Message>, message: &[u8]) {
    let mut bytes = [0u8; 3];
    let len = message.len().min(3);
    bytes[..len].copy_from_slice(&message[..len]);
    let _ = queue.try_send((bytes, len as u8));
}

/// What the audio thread holds for one port: the channels routed to it, the bank each takes its
/// programs from, and the queue to the port's thread.
#[derive(Clone)]
pub struct Device {
    pub channels: u16,
    pub banks: [Option<u8>; 16],
    pub queue: SyncSender<Message>,
}

impl Device {
    /// Every note off and every sound off on its channels, from the editor when playback stops:
    /// a device keeps sounding what the player no longer plays, and the player cannot release
    /// what it no longer runs.
    pub fn silence(&self) {
        for channel in (0..16u8).filter(|c| self.channels >> c & 1 != 0) {
            queue(&self.queue, &[0xB0 | channel, 123, 0]);
            queue(&self.queue, &[0xB0 | channel, 120, 0]);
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
        if status & 0xF0 == 0xC0 {
            if let Some(bank) = self.banks[channel as usize] {
                queue(&self.queue, &[0xB0 | channel, 0, bank & 0x7F]);
            }
        }
        queue(&self.queue, message);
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
            queue,
        };
        device.event(0, &[0x92, 60, 100]);
        device.event(0, &[0x93, 60, 100]);
        device.event(0, &[0xC2, 7]);
        device.event(0, &[0xF0, 1, 2]);
        let got: Vec<Vec<u8>> = sent
            .try_iter()
            .map(|(b, n): Message| b[..n as usize].to_vec())
            .collect();
        assert_eq!(
            got,
            [vec![0x92, 60, 100], vec![0xB2, 0, 5], vec![0xC2, 7]],
            "channel 3's note, then bank 5 and program 7; not channel 4, not a system message"
        );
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
        // The system takes a moment to list a new port.
        let port = (0..50)
            .find_map(|_| {
                Port::open(&name).ok().or_else(|| {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    None
                })
            })
            .expect("the virtual port is listed");
        port.patch(1, Some(3), 9);
        port.send(&[0x91, 64, 90]);
        Device {
            channels: 1 << 1,
            banks: [None; 16],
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
