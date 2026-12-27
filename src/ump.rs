// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Universal MIDI Packets: the MIDI 1.0 stream the player sends, translated into the MIDI 2.0
//! Protocol and back.
//!
//! The player's stream stays MIDI 1.0: it is what the original sends, byte for byte. This is the
//! encoding a MIDI 2.0 receiver would take it in, and the translation back for a MIDI 1.0 one.
//!
//! Sources, both published documentation, checked against CoreMIDI but no MIDI 2.0 device:
//!
//! - **Value scaling** is M2-115-U v1.0.2, *MIDI 2.0 Bit Scaling and Resolution*: the upscaling
//!   pseudo-code of §3.3.1 and the downscaling of §3.4.1, checked against its tables 6 and 7.
//!   Its core rules (§3.2) include that scaling down a previously upscaled value gives the
//!   original, which is what keeps the round trip exact.
//! - **The packet layout and the translation of each message** are M2-104-UM, *UMP Format and
//!   MIDI 2.0 Protocol*. The layout was written from memory and has since been checked against
//!   v1.1.1, §7.4 and Appendix G (2026-12-26).
//!   The two note rules are from Microsoft's Windows MIDI Services notes on data translation,
//!   which cite it: a MIDI 1.0 note-on at velocity 0 becomes a MIDI 2.0 note-off at velocity
//!   `0x8000`, and a MIDI 2.0 note-on whose velocity scales down to 0 goes out at 1.
//!
//! [`from_midi1`] and [`to_midi1`] keep no state: bank select and RPN/NRPN go across as the
//! controllers they are, and come back. [`Upgrade`] is what a MIDI 2.0 device is sent.

/// Scale `value` of `src_bits` up to `dst_bits` the min-center-max way (M2-115 §3.3.1): the
/// minimum, the center and the maximum stay where they are, values up to the center are shifted,
/// those above have their low bits repeated into the new ones. `1 < src_bits < dst_bits <= 32`.
pub fn scale_up(value: u32, src_bits: u32, dst_bits: u32) -> u32 {
    let scale_bits = dst_bits - src_bits;
    let shifted = value << scale_bits;
    if value <= 1 << (src_bits - 1) {
        return shifted;
    }
    let repeat_bits = src_bits - 1;
    let mut repeat = value & ((1 << repeat_bits) - 1);
    if scale_bits > repeat_bits {
        repeat <<= scale_bits - repeat_bits;
    } else {
        repeat >>= repeat_bits - scale_bits;
    }
    let mut out = shifted;
    while repeat != 0 {
        out |= repeat;
        repeat >>= repeat_bits;
    }
    out
}

/// Scale `value` of `src_bits` down to `dst_bits` by dropping the low bits (M2-115 §3.4.1).
pub fn scale_down(value: u32, src_bits: u32, dst_bits: u32) -> u32 {
    value >> (src_bits - dst_bits)
}

/// One Universal MIDI Packet: one, two or four 32-bit words, the first `len` of `words`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    pub words: [u32; 4],
    pub len: u8,
}

impl Packet {
    fn one(word: u32) -> Self {
        Packet {
            words: [word, 0, 0, 0],
            len: 1,
        }
    }

    fn two(first: u32, second: u32) -> Self {
        Packet {
            words: [first, second, 0, 0],
            len: 2,
        }
    }

    /// A channel voice message of the MIDI 2.0 Protocol, from its two words.
    pub fn voice(words: [u32; 2]) -> Self {
        Self::two(words[0], words[1])
    }

    /// The words it has.
    pub fn data(&self) -> &[u32] {
        &self.words[..self.len as usize]
    }

    /// The first two words, which is all of a channel voice message.
    pub fn pair(&self) -> [u32; 2] {
        [self.words[0], self.words[1]]
    }

    /// The message type, the first word's top four bits.
    pub fn kind(&self) -> u8 {
        (self.words[0] >> 28) as u8
    }

    pub fn group(&self) -> u8 {
        (self.words[0] >> 24) as u8 & 0x0F
    }
}

/// Message types used here.
const SYSTEM: u32 = 0x1;
const SYSEX7: u32 = 0x3;
const MIDI2: u32 = 0x4;

/// A SysEx7 packet's status: the whole message, or its start, a middle part, or its end.
const COMPLETE: u32 = 0x0;
const START: u32 = 0x1;
const CONTINUE: u32 = 0x2;
const END: u32 = 0x3;

/// The first word of a packet: type, group, and the three bytes after them.
fn word(kind: u32, group: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    kind << 28 | (group as u32 & 0x0F) << 24 | (b1 as u32) << 16 | (b2 as u32) << 8 | b3 as u32
}

/// Translate one complete MIDI 1.0 message into MIDI 2.0 Protocol packets on `group`, handing
/// each to `out`. A system exclusive message, `F0` to `F7`, takes as many packets as it needs,
/// six bytes each; a message that is not a whole MIDI 1.0 message gives none.
pub fn from_midi1(group: u8, message: &[u8], mut out: impl FnMut(Packet)) {
    let Some(&status) = message.first() else {
        return;
    };
    let data = |i: usize| message.get(i).map(|b| b & 0x7F);
    match status {
        0xF0 => {
            let body = message[1..].strip_suffix(&[0xF7]).unwrap_or(&message[1..]);
            let parts = body.len().div_ceil(6).max(1);
            for (i, part) in body
                .chunks(6)
                .chain((body.is_empty()).then_some(&[][..]))
                .enumerate()
            {
                let state = match (i, parts) {
                    (_, 1) => COMPLETE,
                    (0, _) => START,
                    (i, n) if i + 1 == n => END,
                    _ => CONTINUE,
                };
                let mut bytes = [0u8; 6];
                bytes[..part.len()].copy_from_slice(part);
                let first = word(
                    SYSEX7,
                    group,
                    (state << 4) as u8 | part.len() as u8,
                    bytes[0],
                    bytes[1],
                );
                out(Packet::two(
                    first,
                    u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]),
                ));
            }
        }
        0xF1..=0xFF => {
            let len = match status {
                0xF1 | 0xF3 => 2,
                0xF2 => 3,
                _ => 1,
            };
            if message.len() < len {
                return;
            }
            let (d1, d2) = (data(1).filter(|_| len > 1), data(2).filter(|_| len > 2));
            out(Packet::one(word(
                SYSTEM,
                group,
                status,
                d1.unwrap_or(0),
                d2.unwrap_or(0),
            )));
        }
        0x80..=0xEF => {
            let kind = status & 0xF0;
            let len = if matches!(kind, 0xC0 | 0xD0) { 2 } else { 3 };
            if message.len() < len {
                return;
            }
            let (d1, d2) = (data(1).unwrap_or(0), data(2).unwrap_or(0));
            let up7 = |v: u8| scale_up(v as u32, 7, 32);
            let (opcode, b2, b3, second) = match kind {
                // A velocity-zero note-on is a note-off (the rule Microsoft's notes cite).
                0x90 if d2 == 0 => (0x80, d1, 0, 0x8000 << 16),
                0x80 | 0x90 => (kind, d1, 0, scale_up(d2 as u32, 7, 16) << 16),
                0xA0 | 0xB0 => (kind, d1, 0, up7(d2)),
                0xC0 => (kind, 0, 0, (d1 as u32) << 24),
                0xD0 => (kind, 0, 0, up7(d1)),
                _ => (kind, 0, 0, scale_up(d1 as u32 | (d2 as u32) << 7, 14, 32)),
            };
            out(Packet::two(
                word(MIDI2, group, opcode | status & 0x0F, b2, b3),
                second,
            ));
        }
        _ => {}
    }
}

/// Translate one packet back to MIDI 1.0, appending its bytes to `out`. True when that ends a
/// message: a system exclusive message spans packets, and `out` gathers it until its last.
/// A packet of a type not made here appends nothing.
pub fn to_midi1(packet: &Packet, out: &mut Vec<u8>) -> bool {
    let [_, b1, b2, b3] = packet.words[0].to_be_bytes();
    match packet.kind() as u32 {
        SYSEX7 => {
            let state = (b1 >> 4) as u32;
            let count = (b1 & 0x0F).min(6) as usize;
            let mut bytes = [0u8; 6];
            bytes[..2].copy_from_slice(&[b2, b3]);
            bytes[2..].copy_from_slice(&packet.words[1].to_be_bytes());
            if matches!(state, COMPLETE | START) {
                out.push(0xF0);
            }
            out.extend_from_slice(&bytes[..count]);
            if matches!(state, COMPLETE | END) {
                out.push(0xF7);
                return true;
            }
            false
        }
        SYSTEM => {
            out.push(b1);
            match b1 {
                0xF1 | 0xF3 => out.push(b2),
                0xF2 => out.extend_from_slice(&[b2, b3]),
                _ => {}
            }
            true
        }
        MIDI2 => {
            let kind = b1 & 0xF0;
            let value = packet.words[1];
            let down7 = |v: u32| scale_down(v, 32, 7) as u8;
            match kind {
                0x80 => out.extend_from_slice(&[b1, b2, scale_down(value >> 16, 16, 7) as u8]),
                // Never 0 on a note-on: a MIDI 1.0 receiver would take it for a note-off.
                0x90 => {
                    out.extend_from_slice(&[b1, b2, (scale_down(value >> 16, 16, 7) as u8).max(1)])
                }
                0xA0 | 0xB0 => out.extend_from_slice(&[b1, b2, down7(value)]),
                0xC0 => out.extend_from_slice(&[b1, (value >> 24) as u8 & 0x7F]),
                0xD0 => out.extend_from_slice(&[b1, down7(value)]),
                0xE0 => {
                    let bend = scale_down(value, 32, 14);
                    out.extend_from_slice(&[b1, bend as u8 & 0x7F, (bend >> 7) as u8 & 0x7F]);
                }
                _ => return false,
            }
            true
        }
        _ => false,
    }
}

/// The MIDI 1.0 messages in a run of bytes, such as a dump, each whole with its status byte:
/// running status is filled in, and bytes that belong to no message are left out.
pub fn messages(bytes: &[u8], mut out: impl FnMut(&[u8])) {
    let (mut at, mut running) = (0, 0u8);
    while let Some(&first) = bytes.get(at) {
        if first == 0xF0 {
            running = 0;
            let body = &bytes[at + 1..];
            // Up to its end, or to whatever other status cuts it short; clocks may come between.
            let len = body.iter().position(|b| (0x80..0xF8).contains(b));
            let len = len.unwrap_or(body.len());
            let ended = body.get(len) == Some(&0xF7);
            if ended {
                out(&bytes[at..at + len + 2]);
            }
            at += len + 1 + ended as usize;
            continue;
        }
        let status = if first >= 0x80 {
            at += 1;
            first
        } else {
            running
        };
        let data = match status {
            0xF1 | 0xF3 | 0xC0..=0xDF => 1,
            0x80..=0xEF | 0xF2 => 2,
            0xF4.. => 0,
            _ => {
                at += 1;
                continue;
            }
        };
        match status {
            0xF8.. => {}
            0xF0.. => running = 0,
            _ => running = status,
        }
        let Some(rest) = bytes
            .get(at..at + data)
            .filter(|r| r.iter().all(|b| *b < 0x80))
        else {
            // Cut short: on from the next status byte.
            running = 0;
            let next = bytes[at..].iter().position(|b| *b >= 0x80);
            at = next.map_or(bytes.len(), |n| at + n);
            continue;
        };
        if status != 0xF7 {
            let mut message = [status, 0, 0];
            message[1..=data].copy_from_slice(rest);
            out(&message[..=data]);
        }
        at += data;
    }
}

/// The packets in a run of words, as a port delivers them. One cut short at the end is left out.
pub fn packets(mut words: &[u32]) -> impl Iterator<Item = Packet> + '_ {
    std::iter::from_fn(move || {
        // How many words each message type has (M2-104 §2.1.4).
        const SIZE: [usize; 16] = [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4];
        let size = SIZE[(*words.first()? >> 28) as usize];
        let (packet, rest) = words.split_at_checked(size)?;
        words = rest;
        let mut out = [0; 4];
        out[..size].copy_from_slice(packet);
        Some(Packet {
            words: out,
            len: size as u8,
        })
    })
}

/// A channel voice message of the MIDI 2.0 Protocol as the MIDI 1.0 messages that say the same:
/// a program change with its bank is three, a registered or assignable controller four. One
/// MIDI 1.0 has no form for, such as the bend of a single note, gives none. Allocates nothing.
pub fn as_midi1(packet: &Packet, mut out: impl FnMut(&[u8])) {
    if packet.kind() as u32 != MIDI2 {
        return;
    }
    let [_, b1, b2, b3] = packet.words[0].to_be_bytes();
    let (kind, channel, value) = (b1 & 0xF0, b1 & 0x0F, packet.words[1]);
    let control = 0xB0 | channel;
    let (key, down7) = (b2 & 0x7F, scale_down(value, 32, 7) as u8);
    match kind {
        0x20 | 0x30 => {
            let (high, low) = if kind == 0x20 { (101, 100) } else { (99, 98) };
            let data = scale_down(value, 32, 14);
            out(&[control, high, key]);
            out(&[control, low, b3 & 0x7F]);
            out(&[control, 6, (data >> 7) as u8]);
            out(&[control, 38, data as u8 & 0x7F]);
        }
        0x80 => out(&[b1, key, down7]),
        // Never 0 on a note-on: a MIDI 1.0 receiver would take it for a note-off.
        0x90 => out(&[b1, key, down7.max(1)]),
        0xA0 | 0xB0 => out(&[b1, key, down7]),
        0xC0 => {
            if b3 & 1 != 0 {
                out(&[control, 0, (value >> 8) as u8 & 0x7F]);
                out(&[control, 32, value as u8 & 0x7F]);
            }
            out(&[b1, (value >> 24) as u8 & 0x7F]);
        }
        0xD0 => out(&[b1, down7]),
        0xE0 => {
            let bend = scale_down(value, 32, 14);
            out(&[b1, bend as u8 & 0x7F, (bend >> 7) as u8 & 0x7F]);
        }
        _ => {}
    }
}

/// What a channel has been sent and that MIDI 2.0 says in one message with what follows.
#[derive(Debug, Clone, Copy, Default)]
struct Gathered {
    /// Controllers 0 and 32, until the program change they are for.
    bank: [Option<u8>; 2],
    /// The parameter picked by 101 and 100 (registered) or 99 and 98 (assignable).
    registered: bool,
    parameter: [Option<u8>; 2],
    /// The last data entry's high half.
    data: u8,
}

/// A MIDI 1.0 stream into a MIDI 2.0 one, message by message: [`from_midi1`], and the messages
/// MIDI 1.0 spreads over several controllers put together. A bank goes with its program change,
/// and a parameter number with its value, which is sent again if its low half follows. That is
/// what CoreMIDI makes of them too, which besides passes the controllers on (seen 2026-12-27).
#[derive(Debug, Clone, Default)]
pub struct Upgrade {
    channels: [Gathered; 16],
}

impl Upgrade {
    pub fn send(&mut self, group: u8, message: &[u8], mut out: impl FnMut(Packet)) {
        let status = message.first().copied().unwrap_or(0);
        let channel = status & 0x0F;
        let held = &mut self.channels[channel as usize];
        match *message {
            [_, number @ (0 | 32), value] if status & 0xF0 == 0xB0 => {
                held.bank[(number == 32) as usize] = Some(value & 0x7F);
            }
            [_, number @ 98..=101, value] if status & 0xF0 == 0xB0 => {
                let registered = number >= 100;
                if registered != held.registered {
                    held.parameter = [None; 2];
                }
                held.registered = registered;
                held.parameter[(number & 1 == 0) as usize] = Some(value & 0x7F);
                held.data = 0;
            }
            [_, number @ (6 | 38), value] if status & 0xF0 == 0xB0 => {
                let [Some(high), Some(low)] = held.parameter else {
                    return from_midi1(group, message, out);
                };
                // 127, 127 is no parameter: what follows is for nothing.
                if (high, low) == (127, 127) {
                    return;
                }
                let value = value & 0x7F;
                let mut data = 0;
                if number == 6 {
                    held.data = value;
                } else {
                    data = value;
                }
                let kind = if held.registered { 0x20 } else { 0x30 };
                let data = (held.data as u32) << 7 | data as u32;
                out(Packet::two(
                    word(MIDI2, group, kind | channel, high, low),
                    scale_up(data, 14, 32),
                ));
            }
            [_, program, ref rest @ ..] if status & 0xF0 == 0xC0 => {
                let bank = std::mem::take(&mut held.bank);
                let valid = bank.iter().any(Option::is_some);
                let [high, low] = bank.map(|b| b.unwrap_or(0));
                out(Packet::two(
                    word(MIDI2, group, status, 0, valid as u8),
                    u32::from_be_bytes([program & 0x7F, 0, high, low]),
                ));
                // The player sends a preset past 99 as two programs under one status byte.
                if let Some(&second) = rest.first() {
                    out(Packet::two(
                        word(MIDI2, group, status, 0, 0),
                        (second as u32 & 0x7F) << 24,
                    ));
                }
            }
            _ => from_midi1(group, message, out),
        }
    }
}

/// Whether `back`, a message that went to MIDI 2.0 and returned, is what `sent` means: the same
/// bytes, or for a velocity-zero note-on, the note-off at velocity 64 it comes back as.
pub fn same_meaning(sent: &[u8], back: &[u8]) -> bool {
    match (sent, back) {
        (&[s, note, 0], &[b, n, 64]) if s & 0xF0 == 0x90 => b == (s & 0x0F | 0x80) && n == note,
        _ => sent == back,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M2-115 table 6: 7 to 32 bits.
    #[test]
    fn upscaling_seven_bits_matches_the_specifications_table() {
        for (from, to) in [
            (0, 0x00000000),
            (5, 0x0A000000),
            (30, 0x3C000000),
            (32, 0x40000000),
            (64, 0x80000000),
            (70, 0x8C30C30C),
            (96, 0xC1041041),
            (120, 0xF1C71C71),
            (127, 0xFFFFFFFF),
        ] {
            assert_eq!(scale_up(from, 7, 32), to, "{from}");
        }
    }

    /// M2-115 table 7: 16 to 32 bits.
    #[test]
    fn upscaling_sixteen_bits_matches_the_specifications_table() {
        for (from, to) in [
            (0, 0x00000000),
            (5, 0x00050000),
            (0x4000, 0x40000000),
            (0x8000, 0x80000000),
            (0x9C40, 0x9C403880),
            (0xC000, 0xC0008001),
            (0xFDE8, 0xFDE8FBD1),
            (0xFFFF, 0xFFFFFFFF),
        ] {
            assert_eq!(scale_up(from, 16, 32), to, "{from:#x}");
        }
    }

    #[test]
    fn scaling_down_gives_back_every_value_scaled_up() {
        for (bits, wide) in [(7, 16), (7, 32), (14, 32), (16, 32)] {
            for v in 0..1u32 << bits {
                assert_eq!(
                    scale_down(scale_up(v, bits, wide), wide, bits),
                    v,
                    "{v} {bits}→{wide}"
                );
            }
        }
    }

    fn there_and_back(message: &[u8]) -> (Vec<Packet>, Vec<u8>) {
        let mut packets = Vec::new();
        from_midi1(3, message, |p| packets.push(p));
        let mut back = Vec::new();
        let ends: Vec<bool> = packets.iter().map(|p| to_midi1(p, &mut back)).collect();
        assert_eq!(
            ends.last(),
            Some(&true),
            "{message:02x?} ends with its last packet"
        );
        assert!(ends[..ends.len() - 1].iter().all(|e| !e), "and not before");
        (packets, back)
    }

    #[test]
    fn every_channel_message_comes_back_as_it_was_sent() {
        for message in [
            vec![0x80, 60, 0],
            vec![0x81, 60, 127],
            vec![0x92, 60, 1],
            vec![0x93, 127, 100],
            vec![0xA4, 60, 77],
            vec![0xB5, 7, 127],
            vec![0xB5, 0, 3],
            vec![0xC6, 99],
            vec![0xD7, 64],
            vec![0xE8, 0x00, 0x40],
            vec![0xE8, 0x7F, 0x7F],
            vec![0xEF, 0x01, 0x00],
        ] {
            let (packets, back) = there_and_back(&message);
            assert_eq!(packets.len(), 1);
            assert_eq!(
                (packets[0].kind(), packets[0].group()),
                (4, 3),
                "MIDI 2.0, group 3"
            );
            assert_eq!(back, message);
        }
    }

    #[test]
    fn a_velocity_zero_note_on_is_a_note_off() {
        let (packets, back) = there_and_back(&[0x92, 60, 0]);
        assert_eq!(packets[0].words, [0x4382_3C00, 0x8000_0000, 0, 0]);
        assert_eq!(back, [0x82, 60, 64]);
        assert!(same_meaning(&[0x92, 60, 0], &back));
        assert!(!same_meaning(&[0x92, 61, 0], &back), "another note");
    }

    #[test]
    fn a_note_on_never_comes_back_at_velocity_zero() {
        let packet = Packet::two(0x4090_3C00, 0x0001_0000);
        let mut back = Vec::new();
        assert!(to_midi1(&packet, &mut back));
        assert_eq!(back, [0x90, 60, 1]);
    }

    #[test]
    fn system_messages_come_back_as_they_were_sent() {
        for message in [
            vec![0xF8],
            vec![0xFA],
            vec![0xF2, 0x10, 0x20],
            vec![0xF3, 5],
            vec![0xF1, 0x31],
        ] {
            let (packets, back) = there_and_back(&message);
            assert_eq!(packets[0].kind(), 1);
            assert_eq!(back, message);
        }
    }

    #[test]
    fn a_dump_is_cut_into_packets_of_six_and_put_back_together() {
        for len in [0, 1, 6, 7, 12, 13, 100] {
            let mut message = vec![0xF0];
            message.extend((0..len).map(|i| i as u8 & 0x7F));
            message.push(0xF7);
            let (packets, back) = there_and_back(&message);
            assert_eq!(
                packets.len(),
                (len as usize).div_ceil(6).max(1),
                "{len} bytes"
            );
            assert!(packets.iter().all(|p| p.kind() == 3 && p.len == 2));
            assert_eq!(back, message);
        }
    }

    /// The words CoreMIDI made of the same messages, sent to a virtual MIDI 2.0 port on macOS 27
    /// (2026-12-27), without the controllers it passes on beside them.
    #[test]
    fn a_stream_is_put_together_as_coremidi_does() {
        let mut upgrade = Upgrade::default();
        let mut send = |message: &[u8]| {
            let mut out = Vec::new();
            upgrade.send(0, message, |p| out.push(p.pair()));
            out
        };
        assert_eq!(send(&[0x91, 60, 100]), [[0x40913C00, 0xC9240000]]);
        assert!(send(&[0xB1, 0, 3]).is_empty());
        assert!(send(&[0xB1, 32, 4]).is_empty());
        assert_eq!(send(&[0xC1, 9]), [[0x40C10001, 0x09000304]]);
        assert_eq!(send(&[0xC1, 10]), [[0x40C10000, 0x0A000000]]);
        assert_eq!(
            send(&[0xC1, 100, 7]),
            [[0x40C10000, 0x64000000], [0x40C10000, 0x07000000]]
        );
        assert!(send(&[0xB1, 101, 0]).is_empty());
        assert!(send(&[0xB1, 100, 1]).is_empty());
        assert_eq!(send(&[0xB1, 6, 64]), [[0x40210001, 0x80000000]]);
        assert_eq!(send(&[0xB1, 38, 5]), [[0x40210001, 0x801400A0]]);
        assert!(send(&[0xB1, 99, 1]).is_empty());
        assert!(send(&[0xB1, 98, 2]).is_empty());
        assert_eq!(send(&[0xB1, 6, 7]), [[0x40310102, 0x0E000000]]);
        assert_eq!(send(&[0xE1, 0, 0x50]), [[0x40E10000, 0xA0010008]]);
        assert_eq!(send(&[0xB1, 7, 100]), [[0x40B10700, 0xC9249249]]);
        // Another channel has gathered nothing; no parameter picked, no parameter message.
        assert_eq!(send(&[0xB2, 6, 7]).len(), 1);
        assert!(send(&[0xB2, 101, 127]).is_empty());
        assert!(send(&[0xB2, 100, 127]).is_empty());
        assert!(send(&[0xB2, 6, 7]).is_empty(), "the null parameter");
    }

    /// And what CoreMIDI gave a MIDI 1.0 port for MIDI 2.0 packets.
    #[test]
    fn packets_become_the_midi_1_messages_that_say_the_same() {
        let down = |words: [u32; 2]| {
            let mut out = Vec::new();
            as_midi1(&Packet::voice(words), |m| out.push(m.to_vec()));
            out
        };
        assert_eq!(down([0x40913C00, 0x12340000]), [[0x91, 60, 9]]);
        assert_eq!(down([0x40913C00, 0x00010000]), [[0x91, 60, 1]]);
        assert!(down([0x40613C00, 0x90000000]).is_empty(), "one note's bend");
        assert_eq!(down([0x40E10000, 0x90001234]), [[0xE1, 0, 0x48]]);
        assert_eq!(
            down([0x40C10001, 0x09000304]),
            [vec![0xB1, 0, 3], vec![0xB1, 32, 4], vec![0xC1, 9]]
        );
        assert_eq!(
            down([0x40210001, 0x81400000]),
            [
                [0xB1, 101, 0],
                [0xB1, 100, 1],
                [0xB1, 6, 64],
                [0xB1, 38, 80]
            ]
        );
    }

    #[test]
    fn a_dump_is_cut_where_its_messages_end() {
        let cut = |bytes: &[u8]| {
            let mut out = Vec::new();
            messages(bytes, |m| out.push(m.to_vec()));
            out
        };
        assert_eq!(
            cut(&[0xF0, 1, 2, 0xF7, 0x90, 60, 1, 61, 2, 0xC1, 5, 6, 0xF8]),
            [
                vec![0xF0, 1, 2, 0xF7],
                vec![0x90, 60, 1],
                vec![0x90, 61, 2],
                vec![0xC1, 5],
                vec![0xC1, 6],
                vec![0xF8]
            ]
        );
        assert_eq!(
            cut(&[7, 0xF0, 1, 0x90, 60, 0xB0, 7, 9, 0xF7]),
            [[0xB0, 7, 9]],
            "strays and what is cut short"
        );
        assert_eq!(cut(&[0xF0, 1, 2]), [[0u8; 0]; 0]);
    }

    #[test]
    fn a_run_of_words_is_cut_where_its_packets_end() {
        let words = [0x10F80000, 0x40913C00, 5, 0x50000000, 1, 2, 3, 0x40913C00];
        let kinds: Vec<_> = packets(&words).map(|p| (p.kind(), p.len)).collect();
        assert_eq!(kinds, [(1, 1), (4, 2), (5, 4)], "the last is cut short");
    }

    #[test]
    fn what_is_not_a_whole_message_makes_no_packet() {
        for message in [&[][..], &[0x90, 60], &[0xC0], &[0xF2, 1], &[0x40, 1, 2]] {
            let mut count = 0;
            from_midi1(0, message, |_| count += 1);
            assert_eq!(count, 0, "{message:02x?}");
        }
    }
}
