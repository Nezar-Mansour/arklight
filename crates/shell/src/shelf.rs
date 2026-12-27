//! Floating Dropover-style "Drop Shelf" state and zero-dependency pure-Rust ZIP-Store bundler.

use crate::take::Load;
use smooth_core::stash::{StashItem, StashKind};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Sentinel `take` id recognized by `App::take_out` to drag every staged item on the Drop Shelf at once.
pub const TAKE_SHELF_ALL: u64 = u64::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct ShelfItem {
    pub id: u64,
    pub kind: StashKind,
    pub label: String,
}

#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub items: Vec<ShelfItem>,
    next_id: u64,
}

impl Shelf {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn add_files(&mut self, paths: Vec<String>) -> usize {
        let mut added = 0;
        for path in paths {
            let trimmed = path.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            let key = trimmed.to_ascii_lowercase();
            let exists = self.items.iter().any(|item| match &item.kind {
                StashKind::Files(v) => v.iter().any(|p| p.eq_ignore_ascii_case(&key)),
                StashKind::Image(p) => p.eq_ignore_ascii_case(&key),
                _ => false,
            });
            if exists {
                continue;
            }
            let label = file_basename(&trimmed);
            let kind = if smooth_core::stash::is_picture(&trimmed) {
                StashKind::Image(trimmed)
            } else {
                StashKind::Files(vec![trimmed])
            };
            self.push(kind, label);
            added += 1;
        }
        added
    }

    pub fn add_text(&mut self, text: String) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.items.iter().any(|i| matches!(&i.kind, StashKind::Text(t) if t == trimmed)) {
            return false;
        }
        let label = trimmed.lines().next().unwrap_or(trimmed).chars().take(64).collect();
        self.push(StashKind::Text(trimmed.to_string()), label);
        true
    }

    pub fn add_stash(&mut self, item: &StashItem) -> usize {
        match &item.kind {
            StashKind::Files(v) => self.add_files(v.clone()),
            StashKind::Image(p) => self.add_files(vec![p.clone()]),
            StashKind::Text(t) => usize::from(self.add_text(t.clone())),
            StashKind::Code { code, .. } => usize::from(self.add_text(code.clone())),
        }
    }

    fn push(&mut self, kind: StashKind, label: String) {
        self.next_id += 1;
        self.items.push(ShelfItem { id: self.next_id, kind, label });
        if self.items.len() > 64 {
            self.items.remove(0);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|i| i.id != id);
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Collect every distinct existing file path staged on the shelf.
    pub fn file_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for item in &self.items {
            match &item.kind {
                StashKind::Image(p) => {
                    if Path::new(p).exists() && seen.insert(p.to_ascii_lowercase()) {
                        out.push(p.clone());
                    }
                }
                StashKind::Files(v) => {
                    for p in v {
                        if Path::new(p).exists() && seen.insert(p.to_ascii_lowercase()) {
                            out.push(p.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Build a combined drag/copy payload for everything staged on the shelf.
    pub fn load(&self) -> Option<Load> {
        if self.items.is_empty() {
            return None;
        }
        let all_files = self.items.iter().all(|i| matches!(i.kind, StashKind::Image(_) | StashKind::Files(_)));
        if all_files {
            let paths = self.file_paths();
            return (!paths.is_empty()).then_some(Load::Files(paths));
        }
        let lines: Vec<String> = self
            .items
            .iter()
            .map(|i| match &i.kind {
                StashKind::Text(t) | StashKind::Code { code: t, .. } => t.clone(),
                StashKind::Image(p) => p.clone(),
                StashKind::Files(v) => v.join("\n"),
            })
            .collect();
        Some(Load::Text(lines.join("\n")))
    }

    /// Bundle every staged file into a standard ZIP archive in `%USERPROFILE%\Downloads`.
    pub fn zip_to_downloads(&self) -> Result<PathBuf, String> {
        let files: Vec<PathBuf> = self
            .file_paths()
            .into_iter()
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        if files.is_empty() {
            return Err("No files on the Drop Shelf to zip".into());
        }
        let dir = smooth_platform::downloads::downloads_dir()
            .or_else(|| std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Downloads")))
            .unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::create_dir_all(&dir);
        let stamp = smooth_core::date::stamp(smooth_platform::util::local_now());
        let mut dest = dir.join(format!("Arklight Bundle {stamp}.zip"));
        if dest.exists() {
            for n in 1..=99 {
                let cand = dir.join(format!("Arklight Bundle {stamp} ({n}).zip"));
                if !cand.exists() {
                    dest = cand;
                    break;
                }
            }
        }
        write_store_zip(&dest, &files)?;
        Ok(dest)
    }
}

fn file_basename(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_string()
}

/// Write a valid PKZIP (Store / method 0, UTF-8 filenames) archive without spawning any subprocesses.
pub fn write_store_zip(dest: &Path, files: &[PathBuf]) -> Result<(), String> {
    let mut out = std::fs::File::create(dest).map_err(|e| format!("Could not create zip: {e}"))?;
    let mut central: Vec<u8> = Vec::new();
    let mut used_names: HashSet<String> = HashSet::new();
    let mut offset: u32 = 0;
    let mut count: u16 = 0;

    for path in files {
        let data = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        if data.len() > u32::MAX as usize {
            return Err(format!("{} exceeds 4 GB ZIP limit", path.display()));
        }
        let raw_name = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
        let entry_name = dedup_zip_name(&raw_name, &mut used_names);
        let name_bytes = entry_name.as_bytes();
        let crc = crc32_ieee(&data);
        let size = data.len() as u32;
        let flags: u16 = 0x0800; // UTF-8 filename flag

        // Local file header (30 bytes + filename).
        let mut lfh = Vec::with_capacity(30 + name_bytes.len());
        lfh.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        lfh.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        lfh.extend_from_slice(&flags.to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes()); // method 0 = Store
        lfh.extend_from_slice(&0u16.to_le_bytes()); // mod time
        lfh.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        lfh.extend_from_slice(&crc.to_le_bytes());
        lfh.extend_from_slice(&size.to_le_bytes());
        lfh.extend_from_slice(&size.to_le_bytes());
        lfh.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes()); // extra len
        lfh.extend_from_slice(name_bytes);

        out.write_all(&lfh).map_err(|e| format!("Zip write failed: {e}"))?;
        out.write_all(&data).map_err(|e| format!("Zip write failed: {e}"))?;

        // Central directory header (46 bytes + filename).
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // method 0 = Store
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        offset = offset
            .checked_add((lfh.len() + data.len()) as u32)
            .ok_or_else(|| "Archive exceeds 4 GB ZIP limit".to_string())?;
        count = count.checked_add(1).ok_or_else(|| "Too many files in ZIP".to_string())?;
    }

    let cd_size = central.len() as u32;
    out.write_all(&central).map_err(|e| format!("Zip central directory failed: {e}"))?;

    // End of central directory record (22 bytes).
    let mut eocd = Vec::with_capacity(22);
    eocd.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes()); // disk number
    eocd.extend_from_slice(&0u16.to_le_bytes()); // start disk
    eocd.extend_from_slice(&count.to_le_bytes());
    eocd.extend_from_slice(&count.to_le_bytes());
    eocd.extend_from_slice(&cd_size.to_le_bytes());
    eocd.extend_from_slice(&offset.to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out.write_all(&eocd).map_err(|e| format!("Zip finalize failed: {e}"))?;
    Ok(())
}

fn dedup_zip_name(name: &str, used: &mut HashSet<String>) -> String {
    let clean: String = name.chars().map(|c| if matches!(c, '/' | '\\') { '_' } else { c }).collect();
    if used.insert(clean.to_ascii_lowercase()) {
        return clean;
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (clean.as_str(), String::new()),
    };
    for n in 2..=999 {
        let cand = format!("{stem} ({n}){ext}");
        if used.insert(cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    clean
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_standard_check_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn write_store_zip_produces_valid_headers_and_dedups_names() {
        let dir = std::env::temp_dir().join(format!("arklight-zip-test-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let f1 = dir.join("hello.txt");
        let f2 = sub.join("hello.txt");
        std::fs::write(&f1, b"first").unwrap();
        std::fs::write(&f2, b"second").unwrap();
        let zip_path = dir.join("bundle.zip");
        write_store_zip(&zip_path, &[f1, f2]).unwrap();
        let bytes = std::fs::read(&zip_path).unwrap();
        assert_eq!(&bytes[0..4], b"PK\x03\x04", "starts with local file header");
        assert!(bytes.windows(4).any(|w| w == b"PK\x01\x02"), "contains central directory");
        assert!(bytes.windows(4).any(|w| w == b"PK\x05\x06"), "contains EOCD");
        assert!(bytes.windows(13).any(|w| w == b"hello (2).txt"), "deduplicates colliding names");
        let _ = std::fs::remove_dir_all(dir);
    }
}
