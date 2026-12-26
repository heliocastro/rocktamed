// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! A picture of the editor's window, as F12 takes it: a PNG in `rocktamed` in the user's pictures
//! folder, named after the song and numbered.

use std::io::Write;
use std::path::{Path, PathBuf};

use eframe::egui;
use eframe::icon_data::IconDataExt;

/// `Pictures/rocktamed` in the home folder.
pub fn dir() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    (!home.is_empty()).then(|| Path::new(&home).join("Pictures").join("rocktamed"))
}

/// Write `image` to `dir` as `<song>-001.png`, or the first number free: a picture already there
/// is never written over.
pub fn save(dir: &Path, song: &str, image: &egui::ColorImage) -> Result<PathBuf, String> {
    // eframe's icon is only pixels and a size, and brings the PNG encoder it is built with.
    let png = egui::IconData {
        rgba: image.as_raw().to_vec(),
        width: image.width() as u32,
        height: image.height() as u32,
    }
    .to_png_bytes()?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // A song's name may hold what a file's cannot.
    let song = song.replace(|c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c), "_");
    for number in 1.. {
        let path = dir.join(format!("{song}-{number:03}.png"));
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                return file
                    .write_all(&png)
                    .map(|()| path.clone())
                    .map_err(|e| format!("{}: {e}", path.display()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    unreachable!("the numbers do not run out")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_numbered_and_never_written_over() {
        let dir = std::env::temp_dir().join(format!("rocktamed-picture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let image = egui::ColorImage::filled([3, 2], egui::Color32::from_rgb(10, 20, 30));
        let first = save(&dir, "a/b", &image).unwrap();
        let second = save(&dir, "a/b", &image).unwrap();
        assert_eq!(first, dir.join("a_b-001.png"));
        assert_eq!(second, dir.join("a_b-002.png"));
        let back = eframe::icon_data::from_png_bytes(&std::fs::read(&first).unwrap()).unwrap();
        assert_eq!((back.width, back.height), (3, 2));
        assert_eq!(back.rgba, image.as_raw());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
