// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Universal MIDI Packets: the MIDI 1.0 stream the player sends, translated into the MIDI 2.0
//! Protocol and back.
//!
//! The player's stream stays MIDI 1.0: it is what the original sends, byte for byte. This is the
//! encoding a MIDI 2.0 receiver would take it in, and the translation back for a MIDI 1.0 one.
//!
//! Sources, both published documentation, neither checked against a MIDI 2.0 device:
//!
//! - **Value scaling** is M2-115-U v1.0.2, *MIDI 2.0 Bit Scaling and Resolution*: the upscaling
//!   pseudo-code of §3.3.1 and the downscaling of §3.4.1, checked against its tables 6 and 7.
//!   Its core rules (§3.2) include that scaling down a previously upscaled value gives the
//!   original, which is what keeps the round trip exact.
//! - **The packet layout and the translation of each message** are M2-104-UM, *UMP Format and
//!   MIDI 2.0 Protocol*, which was **not read**: the layout here is from memory of it, unverified.
//!   The two note rules are from Microsoft's Windows MIDI Services notes on data translation,
//!   which cite it: a MIDI 1.0 note-on at velocity 0 becomes a MIDI 2.0 note-off at velocity
//!   `0x8000`, and a MIDI 2.0 note-on whose velocity scales down to 0 goes out at 1.
//!
//! Stateless: bank select and RPN/NRPN controllers go across as the controllers they are, not
//! folded into MIDI 2.0's program change with bank and its registered controllers, which would
//! need state per channel and the part of M2-104 not read.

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

    #[test]
    fn what_is_not_a_whole_message_makes_no_packet() {
        for message in [&[][..], &[0x90, 60], &[0xC0], &[0xF2, 1], &[0x40, 1, 2]] {
            let mut count = 0;
            from_midi1(0, message, |_| count += 1);
            assert_eq!(count, 0, "{message:02x?}");
        }
    }
}
