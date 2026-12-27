// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unpacker for PowerPacker data files, `PP20`, which many Amiga songs were kept in.
//!
//! The layout is from its published descriptions. After the letters come four offset widths, the
//! packed bits, and a last long word with the unpacked length and how many bits to skip. Both the
//! bits and what they unpack to run from the end to the start.

struct Bits<'a> {
    data: &'a [u8],
    byte: u8,
    left: u32,
}

impl Bits<'_> {
    fn take(&mut self, count: u32) -> Option<usize> {
        let mut value = 0;
        for _ in 0..count {
            if self.left == 0 {
                let (&last, rest) = self.data.split_last()?;
                (self.byte, self.data) = (last, rest);
                self.left = 8;
            }
            value = value << 1 | (self.byte & 1) as usize;
            self.byte >>= 1;
            self.left -= 1;
        }
        Some(value)
    }

    /// A count that goes on for as long as its digits are all ones.
    fn count(&mut self, width: u32) -> Option<usize> {
        let mut sum = 0;
        loop {
            let digit = self.take(width)?;
            sum += digit;
            if digit != (1 << width) - 1 {
                return Some(sum);
            }
        }
    }
}

pub fn is_packed(data: &[u8]) -> bool {
    data.starts_with(b"PP20")
}

/// Unpack a whole file, `None` when it is damaged.
pub fn unpack(data: &[u8]) -> Option<Vec<u8>> {
    let (widths, rest) = data.strip_prefix(b"PP20")?.split_first_chunk::<4>()?;
    let (packed, &[a, b, c, skip]) = rest.split_last_chunk::<4>()?;
    if widths.iter().any(|w| *w > 16) || skip > 32 {
        return None;
    }
    let length = u32::from_be_bytes([0, a, b, c]) as usize;
    let mut bits = Bits {
        data: packed,
        byte: 0,
        left: 0,
    };
    bits.take(skip as u32)?;

    // Built backwards, and turned round at the end.
    let mut out: Vec<u8> = Vec::new();
    while out.len() < length {
        if bits.take(1)? == 0 {
            let run = bits.count(2)? + 1;
            if run > length - out.len() {
                return None;
            }
            for _ in 0..run {
                out.push(bits.take(8)? as u8);
            }
            if out.len() == length {
                break;
            }
        }
        let kind = bits.take(2)?;
        let mut run = kind + 2;
        let mut width = widths[kind] as u32;
        if kind == 3 && bits.take(1)? == 0 {
            width = 7;
        }
        let back = bits.take(width)? + 1;
        if kind == 3 {
            run += bits.count(3)?;
        }
        if back > out.len() || run > length - out.len() {
            return None;
        }
        for _ in 0..run {
            out.push(out[out.len() - back]);
        }
    }
    out.reverse();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of these fields, each a value and its width, in the order they are read.
    fn pack(length: u8, skip: u8, fields: &[(usize, u32)]) -> Vec<u8> {
        let mut bits = vec![0; skip as usize];
        for &(value, width) in fields {
            bits.extend((0..width).rev().map(|b| (value >> b & 1) as u8));
        }
        let mut packed: Vec<u8> = bits
            .chunks(8)
            .map(|c| c.iter().enumerate().fold(0, |byte, (i, b)| byte | b << i))
            .collect();
        packed.reverse();
        let mut file = b"PP20\x09\x0A\x0B\x0B".to_vec();
        file.extend(packed);
        file.extend([0, 0, length, skip]);
        file
    }

    /// Literals `c`, `b`, `a`, then ten bytes copied from three back, then two from one back.
    const FIELDS: [(usize, u32); 12] = [
        (0, 1),
        (2, 2),
        (b'c' as usize, 8),
        (b'b' as usize, 8),
        (b'a' as usize, 8),
        (3, 2),
        (0, 1),
        (2, 7),
        (5, 3),
        (1, 1),
        (0, 2),
        (0, 9),
    ];

    #[test]
    fn literals_and_copies_unpack() {
        let file = pack(15, 5, &FIELDS);
        assert!(is_packed(&file));
        assert_eq!(unpack(&file).as_deref(), Some(&b"cccabcabcabcabc"[..]));
    }

    #[test]
    fn a_long_literal_run_goes_on() {
        // 3, 3 and 0, and one more: seven.
        let mut fields = vec![(0, 1), (3, 2), (3, 2), (0, 2)];
        fields.extend(b"gfedcba".iter().map(|&b| (b as usize, 8)));
        assert_eq!(
            unpack(&pack(7, 0, &fields)).as_deref(),
            Some(&b"abcdefg"[..])
        );
    }

    #[test]
    fn damage_is_refused() {
        let file = pack(15, 5, &FIELDS);
        for end in 0..file.len() {
            // Whatever a cut file's last bytes happen to say, it must not panic.
            let _ = unpack(&file[..end]);
        }
        assert_eq!(unpack(b"PP20\x09\x0A\x0B\x0B\x00\x00\x10\x00"), None);
        // A copy with nothing yet to copy from.
        assert_eq!(unpack(&pack(5, 0, &[(1, 1), (0, 2), (0, 9)])), None);
    }
}
