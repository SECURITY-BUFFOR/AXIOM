//! A minimal ZIP writer (deflate, no ZIP64): enough for exports of a few hundred files.
//! Format: PKWARE APPNOTE (local headers, central directory, end record).

use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;

struct Entry {
    name: String,
    crc: u32,
    compressed: u32,
    size: u32,
    offset: u32,
}

pub struct ZipWriter {
    out: Vec<u8>,
    entries: Vec<Entry>,
    time: u16,
    date: u16,
}

/// MS-DOS time and date fields.
fn dos_time(t: chrono::DateTime<chrono::Utc>) -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let time = ((t.hour() as u16) << 11) | ((t.minute() as u16) << 5) | (t.second() as u16 / 2);
    let year = (t.year().clamp(1980, 2107) - 1980) as u16;
    let date = (year << 9) | ((t.month() as u16) << 5) | t.day() as u16;
    (time, date)
}

impl ZipWriter {
    pub fn new(at: chrono::DateTime<chrono::Utc>) -> Self {
        let (time, date) = dos_time(at);
        ZipWriter {
            out: Vec::new(),
            entries: Vec::new(),
            time,
            date,
        }
    }

    /// Adds a file (`name` with `/` separators, UTF-8).
    pub fn add(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data)?;
        let compressed = enc.finish()?;
        let too_big = || std::io::Error::other("file too large for this ZIP writer");
        let entry = Entry {
            name: name.to_string(),
            crc: crc.sum(),
            compressed: u32::try_from(compressed.len()).map_err(|_| too_big())?,
            size: u32::try_from(data.len()).map_err(|_| too_big())?,
            offset: u32::try_from(self.out.len()).map_err(|_| too_big())?,
        };
        let o = &mut self.out;
        o.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        o.extend_from_slice(&20u16.to_le_bytes()); // version needed
        o.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        o.extend_from_slice(&8u16.to_le_bytes()); // deflate
        o.extend_from_slice(&self.time.to_le_bytes());
        o.extend_from_slice(&self.date.to_le_bytes());
        o.extend_from_slice(&entry.crc.to_le_bytes());
        o.extend_from_slice(&entry.compressed.to_le_bytes());
        o.extend_from_slice(&entry.size.to_le_bytes());
        o.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        o.extend_from_slice(&0u16.to_le_bytes());
        o.extend_from_slice(entry.name.as_bytes());
        o.extend_from_slice(&compressed);
        self.entries.push(entry);
        Ok(())
    }

    pub fn finish(mut self) -> Vec<u8> {
        let start = self.out.len() as u32;
        for e in &self.entries {
            let o = &mut self.out;
            o.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            o.extend_from_slice(&20u16.to_le_bytes()); // made by
            o.extend_from_slice(&20u16.to_le_bytes()); // needed
            o.extend_from_slice(&0x0800u16.to_le_bytes());
            o.extend_from_slice(&8u16.to_le_bytes());
            o.extend_from_slice(&self.time.to_le_bytes());
            o.extend_from_slice(&self.date.to_le_bytes());
            o.extend_from_slice(&e.crc.to_le_bytes());
            o.extend_from_slice(&e.compressed.to_le_bytes());
            o.extend_from_slice(&e.size.to_le_bytes());
            o.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            o.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attributes
            o.extend_from_slice(&0u32.to_le_bytes()); // external attributes
            o.extend_from_slice(&e.offset.to_le_bytes());
            o.extend_from_slice(e.name.as_bytes());
        }
        let size = self.out.len() as u32 - start;
        let n = self.entries.len() as u16;
        let o = &mut self.out;
        o.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        o.extend_from_slice(&[0; 4]); // disk numbers
        o.extend_from_slice(&n.to_le_bytes());
        o.extend_from_slice(&n.to_le_bytes());
        o.extend_from_slice(&size.to_le_bytes());
        o.extend_from_slice(&start.to_le_bytes());
        o.extend_from_slice(&0u16.to_le_bytes());
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_readable_archive() {
        let mut z = ZipWriter::new(chrono::Utc::now());
        z.add("a/readme.md", b"# Hello\n").unwrap();
        z.add("a/images/x.png", &[0u8; 1000]).unwrap();
        let data = z.finish();
        // `AXIOM_ZIP_OUT=<file>` keeps the archive for checking with other tools.
        if let Ok(path) = std::env::var("AXIOM_ZIP_OUT") {
            std::fs::write(path, &data).unwrap();
        }
        assert_eq!(&data[..4], b"PK\x03\x04");
        // End record: two entries.
        let end = &data[data.len() - 22..];
        assert_eq!(&end[..4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        // Central directory: two 46-byte headers plus names, back to back.
        let cd = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        assert_eq!(&data[cd..cd + 4], b"PK\x01\x02");
        let second = cd + 46 + "a/readme.md".len();
        assert_eq!(&data[second..second + 4], b"PK\x01\x02");
        assert_eq!(&data[second + 46..second + 46 + 14], b"a/images/x.png");
        // First entry inflates back.
        let csize = u32::from_le_bytes(data[18..22].try_into().unwrap()) as usize;
        let nlen = u16::from_le_bytes([data[26], data[27]]) as usize;
        let body = &data[30 + nlen..30 + nlen + csize];
        let mut out = String::new();
        std::io::Read::read_to_string(&mut flate2::read::DeflateDecoder::new(body), &mut out)
            .unwrap();
        assert_eq!(out, "# Hello\n");
    }
}
