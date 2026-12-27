// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Read a song of any format there is a reader for, told apart by its first bytes and never by
//! its name.

use crate::mmd::Module;

/// A song, and what is worth telling the user about how it was read.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub module: Module,
    /// What an `.rmed` holds beyond the module.
    #[cfg(feature = "rmed")]
    pub extras: crate::rmed::Extras,
    pub warnings: Vec<String>,
}

pub fn song(data: &[u8]) -> Result<Loaded, String> {
    let unpacked;
    let data = if crate::powerpacker::is_packed(data) {
        unpacked = crate::powerpacker::unpack(data).ok_or("a damaged PowerPacker file")?;
        &unpacked
    } else {
        data
    };
    if data.starts_with(b"\x89RMED") {
        #[cfg(feature = "rmed")]
        return crate::rmed::read(data)
            .map(|r| Loaded {
                module: r.module,
                extras: r.extras,
                warnings: r.warnings,
            })
            .map_err(|e| e.to_string());
        #[cfg(not(feature = "rmed"))]
        return Err("built without RMED support: rebuild with --features rmed".into());
    }
    let (module, warnings) = if data.starts_with(b"MMD") {
        (Module::parse(data).map_err(|e| e.to_string())?, Vec::new())
    } else if matches!(data, [b'M', b'E', b'D', 0..=4, ..]) {
        crate::med::read(data, data[3])?
    } else if let Some(read) = crate::protracker::read(data) {
        read
    } else {
        return Err(
            "not a song in a format this reads: RMED, MMD0 to MMD3, MED2 to MED4, or MOD".into(),
        );
    };
    Ok(Loaded {
        module,
        #[cfg(feature = "rmed")]
        extras: Default::default(),
        warnings,
    })
}
