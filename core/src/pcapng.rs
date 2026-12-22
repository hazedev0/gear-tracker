//! Minimal pcapng reader and writer: enough for Wireshark/pktmon captures and our own recordings.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};

/// One captured frame.
pub struct Frame {
    /// Seconds since the Unix epoch.
    pub ts: f64,
    pub linktype: u16,
    pub data: Vec<u8>,
}

/// Reads every frame of a pcapng file.
pub fn read_file(path: &Path) -> Result<Vec<Frame>> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&data)
}

pub fn parse(data: &[u8]) -> Result<Vec<Frame>> {
    let mut frames = Vec::new();
    let mut pos = 0usize;
    let mut little = true;
    // (linktype, timestamp units per second) per interface
    let mut interfaces: Vec<(u16, f64)> = Vec::new();

    let u32_at = |little: bool, b: &[u8], at: usize| -> u32 {
        let x = [b[at], b[at + 1], b[at + 2], b[at + 3]];
        if little { u32::from_le_bytes(x) } else { u32::from_be_bytes(x) }
    };
    let u16_at = |little: bool, b: &[u8], at: usize| -> u16 {
        let x = [b[at], b[at + 1]];
        if little { u16::from_le_bytes(x) } else { u16::from_be_bytes(x) }
    };

    if data.len() < 12 || u32_at(true, data, 0) != 0x0A0D0D0A {
        bail!("not a pcapng file (classic .pcap is not supported)");
    }

    while pos + 12 <= data.len() {
        let btype_le = u32_at(true, data, pos);
        if btype_le == 0x0A0D0D0A {
            little = data[pos + 8..pos + 12] == [0x4d, 0x3c, 0x2b, 0x1a];
            interfaces.clear();
        }
        let btype = u32_at(little, data, pos);
        let blen = u32_at(little, data, pos + 4) as usize;
        if blen < 12 || pos + blen > data.len() {
            break;
        }
        let body = &data[pos + 8..pos + blen - 4];
        match btype {
            0x0000_0001 if body.len() >= 8 => {
                let linktype = u16_at(little, body, 0);
                let mut per_sec = 1_000_000.0;
                let mut opt = 8;
                while opt + 4 <= body.len() {
                    let code = u16_at(little, body, opt);
                    let olen = u16_at(little, body, opt + 2) as usize;
                    if code == 0 {
                        break;
                    }
                    if code == 9 && olen >= 1 && opt + 4 < body.len() {
                        let r = body[opt + 4];
                        per_sec = if r & 0x80 != 0 { 2f64.powi((r & 0x7F) as i32) } else { 10f64.powi(r as i32) };
                    }
                    opt += 4 + ((olen + 3) & !3);
                }
                interfaces.push((linktype, per_sec));
            }
            0x0000_0006 if body.len() >= 20 => {
                let iface = u32_at(little, body, 0) as usize;
                let th = u32_at(little, body, 4) as u64;
                let tl = u32_at(little, body, 8) as u64;
                let caplen = u32_at(little, body, 12) as usize;
                if let Some(&(linktype, per_sec)) = interfaces.get(iface) {
                    let end = (20 + caplen).min(body.len());
                    frames.push(Frame { ts: ((th << 32) | tl) as f64 / per_sec, linktype, data: body[20..end].to_vec() });
                }
            }
            0x0000_0003 if body.len() >= 4 => {
                if let Some(&(linktype, _)) = interfaces.first() {
                    frames.push(Frame { ts: 0.0, linktype, data: body[4..].to_vec() });
                }
            }
            _ => {}
        }
        pos += blen;
    }
    Ok(frames)
}

/// Writes frames to a pcapng file as they arrive (one interface, microsecond timestamps).
pub struct Writer {
    out: BufWriter<File>,
}

impl Writer {
    pub fn create(path: &Path, linktype: u16) -> Result<Self> {
        let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let mut out = BufWriter::new(file);
        // Section header block
        let mut shb = Vec::new();
        shb.extend_from_slice(&0x0A0D0D0Au32.to_le_bytes());
        shb.extend_from_slice(&28u32.to_le_bytes());
        shb.extend_from_slice(&0x1A2B3C4Du32.to_le_bytes());
        shb.extend_from_slice(&1u16.to_le_bytes());
        shb.extend_from_slice(&0u16.to_le_bytes());
        shb.extend_from_slice(&(-1i64).to_le_bytes());
        shb.extend_from_slice(&28u32.to_le_bytes());
        out.write_all(&shb)?;
        // Interface description block
        let mut idb = Vec::new();
        idb.extend_from_slice(&1u32.to_le_bytes());
        idb.extend_from_slice(&20u32.to_le_bytes());
        idb.extend_from_slice(&linktype.to_le_bytes());
        idb.extend_from_slice(&0u16.to_le_bytes());
        idb.extend_from_slice(&65535u32.to_le_bytes());
        idb.extend_from_slice(&20u32.to_le_bytes());
        out.write_all(&idb)?;
        Ok(Self { out })
    }

    pub fn write(&mut self, ts: f64, data: &[u8]) -> Result<()> {
        let micros = (ts * 1_000_000.0) as u64;
        let padded = (data.len() + 3) & !3;
        let blen = (32 + padded) as u32;
        let mut b = Vec::with_capacity(blen as usize);
        b.extend_from_slice(&6u32.to_le_bytes());
        b.extend_from_slice(&blen.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&((micros >> 32) as u32).to_le_bytes());
        b.extend_from_slice(&(micros as u32).to_le_bytes());
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(data);
        b.resize(28 + padded, 0);
        b.extend_from_slice(&blen.to_le_bytes());
        self.out.write_all(&b)?;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        self.out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_it_reads() {
        let dir = std::env::temp_dir().join(format!("dbt-pcapng-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.pcapng");
        let mut w = Writer::create(&path, 1).unwrap();
        w.write(1.5, &[1, 2, 3]).unwrap();
        w.write(2.25, &[4, 5, 6, 7, 8]).unwrap();
        w.flush().unwrap();
        drop(w);
        let frames = read_file(&path).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].data, vec![1, 2, 3]);
        assert!((frames[1].ts - 2.25).abs() < 1e-6);
        assert_eq!(frames[1].linktype, 1);
        std::fs::remove_dir_all(dir).ok();
    }
}
