use anyhow::{Context, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Maximum slice loaded into memory per window so large binary images open instantaneously.
pub const MAX_IN_MEMORY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteClass {
    Null,
    Whitespace,
    Ascii,
    Control,
    High,
}

impl ByteClass {
    #[inline]
    pub fn classify(b: u8) -> Self {
        match b {
            0x00 => Self::Null,
            0x09 | 0x0a | 0x0d | 0x20 => Self::Whitespace,
            0x21..=0x7e => Self::Ascii,
            0x01..=0x1f | 0x7f => Self::Control,
            0x80..=0xff => Self::High,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteInspection {
    pub offset: u64,
    pub byte: u8,
    pub binary: String,
    pub octal: String,
    pub signed_i8: i8,
    pub u16_val: Option<u16>,
    pub i16_val: Option<i16>,
    pub u32_val: Option<u32>,
    pub i32_val: Option<i32>,
    pub u64_val: Option<u64>,
    pub i64_val: Option<i64>,
    pub f32_val: Option<String>,
    pub f64_val: Option<String>,
    pub ascii_repr: String,
    pub utf8_char: Option<String>,
}

impl ByteInspection {
    pub fn decode(bytes: &[u8], base_offset: u64, index: usize, little_endian: bool) -> Option<Self> {
        let slice = bytes.get(index..)?;
        let &byte = slice.first()?;

        let u16_val = if slice.len() >= 2 {
            let arr: [u8; 2] = slice[..2].try_into().ok()?;
            Some(if little_endian {
                u16::from_le_bytes(arr)
            } else {
                u16::from_be_bytes(arr)
            })
        } else {
            None
        };
        let i16_val = u16_val.map(|v| v as i16);

        let u32_val = if slice.len() >= 4 {
            let arr: [u8; 4] = slice[..4].try_into().ok()?;
            Some(if little_endian {
                u32::from_le_bytes(arr)
            } else {
                u32::from_be_bytes(arr)
            })
        } else {
            None
        };
        let i32_val = u32_val.map(|v| v as i32);
        let f32_val = if slice.len() >= 4 {
            let arr: [u8; 4] = slice[..4].try_into().ok()?;
            let f = if little_endian {
                f32::from_le_bytes(arr)
            } else {
                f32::from_be_bytes(arr)
            };
            Some(format_float_compact(f as f64, 6))
        } else {
            None
        };

        let u64_val = if slice.len() >= 8 {
            let arr: [u8; 8] = slice[..8].try_into().ok()?;
            Some(if little_endian {
                u64::from_le_bytes(arr)
            } else {
                u64::from_be_bytes(arr)
            })
        } else {
            None
        };
        let i64_val = u64_val.map(|v| v as i64);
        let f64_val = if slice.len() >= 8 {
            let arr: [u8; 8] = slice[..8].try_into().ok()?;
            let f = if little_endian {
                f64::from_le_bytes(arr)
            } else {
                f64::from_be_bytes(arr)
            };
            Some(format_float_compact(f, 9))
        } else {
            None
        };

        let ascii_repr = match byte {
            0x20..=0x7e => format!("'{}'", byte as char),
            0x00 => "NUL (\\0)".to_string(),
            0x09 => "TAB (\\t)".to_string(),
            0x0a => "LF (\\n)".to_string(),
            0x0d => "CR (\\r)".to_string(),
            0x1b => "ESC".to_string(),
            0x7f => "DEL".to_string(),
            b if b < 0x20 => format!("^{}", (b + b'@') as char),
            _ => format!("0x{byte:02X}"),
        };

        let utf8_char = decode_utf8_at(slice);

        Some(Self {
            offset: base_offset + index as u64,
            byte,
            binary: format!("{byte:08b}"),
            octal: format!("{byte:03o}"),
            signed_i8: byte as i8,
            u16_val,
            i16_val,
            u32_val,
            i32_val,
            u64_val,
            i64_val,
            f32_val,
            f64_val,
            ascii_repr,
            utf8_char,
        })
    }
}

fn format_float_compact(val: f64, sig_digits: usize) -> String {
    if val.is_nan() {
        return "NaN".to_string();
    }
    if val.is_infinite() {
        return if val.is_sign_positive() { "+Inf" } else { "-Inf" }.to_string();
    }
    if val == 0.0 {
        return if val.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    let abs = val.abs();
    if abs >= 1e9 || abs < 1e-5 {
        format!("{val:.3e}")
    } else {
        let s = format!("{val:.*}", sig_digits.min(6));
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" || trimmed.is_empty() {
            "0".to_string()
        } else {
            trimmed.to_string()
        }
    }
}

fn decode_utf8_at(slice: &[u8]) -> Option<String> {
    let take = slice.len().min(4);
    for len in 1..=take {
        if let Ok(s) = std::str::from_utf8(&slice[..len])
            && let Some(ch) = s.chars().next()
        {
            if ch.is_control() {
                return Some(format!("U+{:04X}", ch as u32));
            }
            return Some(format!("'{ch}' (U+{:04X})", ch as u32));
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct HexDocument {
    pub path: PathBuf,
    pub file_size: u64,
    pub window_offset: u64,
    pub bytes: Vec<u8>,
    pub magic_label: Option<&'static str>,
    pub null_count: usize,
    pub ascii_count: usize,
    pub high_count: usize,
}

impl HexDocument {
    pub fn load(path: &Path) -> Result<Self> {
        let mut doc = Self {
            path: path.to_path_buf(),
            file_size: 0,
            window_offset: 0,
            bytes: Vec::new(),
            magic_label: None,
            null_count: 0,
            ascii_count: 0,
            high_count: 0,
        };
        doc.load_window(0)?;
        Ok(doc)
    }

    pub fn load_window(&mut self, offset: u64) -> Result<()> {
        let mut file = File::open(&self.path)
            .with_context(|| format!("Failed to open {}", self.path.display()))?;
        let file_size = file.metadata()?.len();
        self.file_size = file_size;

        let aligned_offset = if file_size == 0 {
            0
        } else {
            (offset.min(file_size.saturating_sub(1))) & !0xF
        };
        let remaining = file_size.saturating_sub(aligned_offset) as usize;
        let to_read = remaining.min(MAX_IN_MEMORY_BYTES);

        file.seek(SeekFrom::Start(aligned_offset))?;
        let mut buf = vec![0u8; to_read];
        let mut read_total = 0usize;
        while read_total < to_read {
            let n = file.read(&mut buf[read_total..])?;
            if n == 0 {
                break;
            }
            read_total += n;
        }
        buf.truncate(read_total);

        self.window_offset = aligned_offset;
        if aligned_offset == 0 {
            self.magic_label = detect_magic(&buf);
        } else if self.magic_label.is_none() {
            let mut hdr = [0u8; 32];
            file.seek(SeekFrom::Start(0))?;
            let n = file.read(&mut hdr)?;
            self.magic_label = detect_magic(&hdr[..n]);
        }

        let (mut nulls, mut ascii, mut high) = (0usize, 0usize, 0usize);
        for &b in &buf {
            match ByteClass::classify(b) {
                ByteClass::Null => nulls += 1,
                ByteClass::Ascii | ByteClass::Whitespace => ascii += 1,
                ByteClass::High => high += 1,
                ByteClass::Control => {}
            }
        }
        self.null_count = nulls;
        self.ascii_count = ascii;
        self.high_count = high;
        self.bytes = buf;
        Ok(())
    }

    pub fn is_windowed(&self) -> bool {
        self.file_size as usize > MAX_IN_MEMORY_BYTES || self.window_offset > 0
    }

    pub fn search_hex(&self, query: &str) -> Result<Vec<(usize, usize)>, String> {
        let pattern = parse_hex_pattern(query)?;
        if pattern.is_empty() || pattern.len() > self.bytes.len() {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        let mut i = 0usize;
        let len = pattern.len();
        while i + len <= self.bytes.len() {
            if self.bytes[i..i + len] == pattern[..] {
                hits.push((i, len));
                if hits.len() >= 10_000 {
                    break;
                }
                i += 1;
            } else {
                i += 1;
            }
        }
        Ok(hits)
    }

    pub fn search_text(&self, query: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let needle_bytes = if case_sensitive {
            query.as_bytes().to_vec()
        } else {
            query.to_ascii_lowercase().into_bytes()
        };
        if needle_bytes.is_empty() || needle_bytes.len() > self.bytes.len() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        let len = needle_bytes.len();
        for i in 0..=self.bytes.len() - len {
            let matched = if case_sensitive {
                self.bytes[i..i + len] == needle_bytes[..]
            } else {
                self.bytes[i..i + len]
                    .iter()
                    .zip(&needle_bytes)
                    .all(|(&a, &b)| a.to_ascii_lowercase() == b)
            };
            if matched {
                hits.push((i, len));
                if hits.len() >= 10_000 {
                    break;
                }
            }
        }
        hits
    }

    pub fn format_xxd_range(&self, start: usize, end: usize, cols: usize) -> String {
        let lo = start.min(self.bytes.len());
        let hi = end.min(self.bytes.len()).max(lo);
        if lo == hi {
            return String::new();
        }
        format_xxd(&self.bytes[lo..hi], self.window_offset + lo as u64, cols)
    }
}

pub fn parse_hex_pattern(query: &str) -> Result<Vec<u8>, String> {
    let compact: String = query
        .split_whitespace()
        .flat_map(|tok| tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")).unwrap_or(tok).chars())
        .filter(|c| !matches!(c, '_' | '-' | ':'))
        .collect();
    if compact.is_empty() {
        return Ok(Vec::new());
    }
    if compact.len() % 2 != 0 {
        return Err("Hex query must have an even number of nibbles".to_string());
    }
    let mut out = Vec::with_capacity(compact.len() / 2);
    for pair in compact.as_bytes().chunks_exact(2) {
        let s = std::str::from_utf8(pair).map_err(|_| "Invalid hex character".to_string())?;
        let byte = u8::from_str_radix(s, 16)
            .map_err(|_| format!("Invalid hex byte '{s}'"))?;
        out.push(byte);
    }
    Ok(out)
}

pub fn parse_offset_input(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u64::from_str_radix(&hex.replace('_', ""), 16).ok()
    } else if trimmed.chars().all(|c| c.is_ascii_digit() || c == '_') {
        trimmed.replace('_', "").parse::<u64>().ok()
    } else if trimmed.chars().all(|c| c.is_ascii_hexdigit() || c == '_') {
        u64::from_str_radix(&trimmed.replace('_', ""), 16).ok()
    } else {
        None
    }
}

pub fn format_xxd(bytes: &[u8], base_offset: u64, cols: usize) -> String {
    let cols = cols.max(1);
    let mut out = String::new();
    for (row_ix, chunk) in bytes.chunks(cols).enumerate() {
        let off = base_offset + (row_ix * cols) as u64;
        out.push_str(&format!("{off:08x}: "));
        for i in 0..cols {
            if let Some(b) = chunk.get(i) {
                out.push_str(&format!("{b:02x}"));
            } else {
                out.push_str("  ");
            }
            if i % 2 == 1 {
                out.push(' ');
            }
        }
        out.push(' ');
        for &b in chunk {
            let ch = if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '.'
            };
            out.push(ch);
        }
        out.push('\n');
    }
    out
}

pub fn detect_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x7fELF") {
        return match bytes.get(4) {
            Some(1) => Some("ELF 32-bit"),
            Some(2) => Some("ELF 64-bit"),
            _ => Some("ELF Binary"),
        };
    }
    if bytes.starts_with(b"MZ") {
        return Some("PE / DOS Executable");
    }
    if bytes.starts_with(b"\xfe\xed\xfa\xce") || bytes.starts_with(b"\xce\xfa\xed\xfe") {
        return Some("Mach-O 32-bit");
    }
    if bytes.starts_with(b"\xfe\xed\xfa\xcf") || bytes.starts_with(b"\xcf\xfa\xed\xfe") {
        return Some("Mach-O 64-bit");
    }
    if bytes.starts_with(b"\x00asm") {
        return Some("WebAssembly");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("PNG Image");
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some("JPEG Image");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("GIF Image");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("WebP Image");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some("WAV Audio");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("PDF Document");
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return Some("ZIP Archive");
    }
    if bytes.starts_with(b"\x1f\x8b") {
        return Some("GZIP Stream");
    }
    if bytes.starts_with(b"\x28\xb5\x2f\xfd") {
        return Some("Zstandard Archive");
    }
    if bytes.starts_with(b"\xfd7zXZ\x00") {
        return Some("XZ Archive");
    }
    if bytes.starts_with(b"BZh") {
        return Some("BZip2 Archive");
    }
    if bytes.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return Some("7-Zip Archive");
    }
    if bytes.starts_with(b"Rar!\x1a\x07") {
        return Some("RAR Archive");
    }
    if bytes.starts_with(b"SQLite format 3\x00") {
        return Some("SQLite 3 Database");
    }
    if bytes.starts_with(b"OggS") {
        return Some("Ogg Container");
    }
    if bytes.starts_with(b"fLaC") {
        return Some("FLAC Audio");
    }
    if bytes.starts_with(b"ID3") {
        return Some("MP3 (ID3)");
    }
    if bytes.starts_with(b"\x00\x01\x00\x00") {
        return Some("TrueType Font (TTF)");
    }
    if bytes.starts_with(b"OTTO") {
        return Some("OpenType Font (OTF)");
    }
    if bytes.starts_with(b"dex\n") {
        return Some("Android DEX");
    }
    if bytes.starts_with(b"\xca\xfe\xba\xbe") {
        return Some("Java Class / Mach-O Fat");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_detection_identifies_common_binary_headers() {
        assert_eq!(detect_magic(b"\x7fELF\x02\x01\x01\x00"), Some("ELF 64-bit"));
        assert_eq!(detect_magic(b"MZ\x90\x00"), Some("PE / DOS Executable"));
        assert_eq!(detect_magic(b"\x00asm\x01\x00\x00\x00"), Some("WebAssembly"));
        assert_eq!(detect_magic(b"SQLite format 3\x00rest"), Some("SQLite 3 Database"));
        assert_eq!(detect_magic(b"\x01\x02\x03\x04"), None);
    }

    #[test]
    fn byte_inspection_decodes_le_and_be_integers_and_floats() {
        let data = [0x00, 0x00, 0x80, 0x3f, 0x41, 0x42, 0x43, 0x44];
        let le = ByteInspection::decode(&data, 0x10, 0, true).unwrap();
        assert_eq!(le.offset, 0x10);
        assert_eq!(le.u32_val, Some(0x3f80_0000));
        assert_eq!(le.f32_val.as_deref(), Some("1"));

        let be = ByteInspection::decode(&data, 0, 4, false).unwrap();
        assert_eq!(be.u16_val, Some(0x4142));
        assert_eq!(be.u32_val, Some(0x4142_4344));
        assert_eq!(be.ascii_repr, "'A'");
    }

    #[test]
    fn search_hex_and_text_and_xxd_work() {
        let doc = HexDocument {
            path: PathBuf::from("test.bin"),
            file_size: 16,
            window_offset: 0,
            bytes: b"\x7fELF\x00\x01HelloWorld\n".to_vec(),
            magic_label: Some("ELF"),
            null_count: 1,
            ascii_count: 14,
            high_count: 0,
        };
        assert_eq!(doc.search_hex("7f 45 4c 46").unwrap(), vec![(0, 4)]);
        assert_eq!(doc.search_hex("0x4865").unwrap(), vec![(6, 2)]);
        assert!(doc.search_hex("4").is_err());
        assert_eq!(doc.search_text("hello", false), vec![(6, 5)]);
        assert_eq!(doc.search_text("hello", true), vec![]);
        let xxd = doc.format_xxd_range(0, 17, 16);
        assert!(xxd.contains("00000000: 7f45 4c46"));
        assert!(xxd.contains(".ELF..HelloWorld"));
    }

    #[test]
    fn load_window_reads_file_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        let payload: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &payload).unwrap();

        let doc = HexDocument::load(&path).unwrap();
        assert_eq!(doc.file_size, 64);
        assert_eq!(doc.bytes, payload);
        assert_eq!(doc.null_count, 1);
    }
}
