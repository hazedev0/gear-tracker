//! A daily log of what the tracker decoded from the game (one JSON event per line), so a run
//! that wasn't counted can be looked into afterwards. Kept for a week, on this computer only.
//! The login packet (account and token) is never decoded, so it's never in here.
//!
//! To keep it small: a power cast is logged only the first time that entity casts that power
//! (that's all monster recognition uses; repeats were most of the size), and past days are
//! gzipped (events-YYYY-MM-DD.jsonl.gz).

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use dbt_core::protocol::Event;
use dbt_core::TimedEvent;

const KEEP_DAYS: i64 = 7;

pub struct EventLog {
    dir: PathBuf,
    day: i64,
    file: Option<BufWriter<File>>,
    /// (entity, power) casts already logged today
    casts: HashSet<(u32, u32)>,
}

impl EventLog {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, day: -1, file: None, casts: HashSet::new() }
    }

    pub fn write(&mut self, events: &[TimedEvent]) {
        let Some(first) = events.first() else { return };
        let day = (first.ts / 86400.0).floor() as i64;
        if day != self.day {
            self.day = day;
            self.casts.clear();
            self.file = self.open(day);
        }
        let Some(f) = self.file.as_mut() else { return };
        for e in events {
            if let Event::PowerCast { ent_id, power_id } = &e.event {
                if !self.casts.insert((*ent_id, *power_id)) {
                    continue;
                }
            }
            if let Ok(line) = serde_json::to_string(e) {
                let _ = writeln!(f, "{line}");
            }
        }
        let _ = f.flush();
    }

    fn open(&self, day: i64) -> Option<BufWriter<File>> {
        fs::create_dir_all(&self.dir).ok()?;
        // drop logs older than a week, and gzip the past days' ones
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(stem) = name.strip_prefix("events-") else { continue };
                let (date_part, plain) = match (stem.strip_suffix(".jsonl"), stem.strip_suffix(".jsonl.gz")) {
                    (Some(d), _) => (d, true),
                    (None, Some(d)) => (d, false),
                    _ => continue,
                };
                let Some(d) = parse_date(date_part) else { continue };
                if d < day - KEEP_DAYS {
                    let _ = fs::remove_file(e.path());
                } else if plain && d < day {
                    let _ = gzip(&e.path());
                }
            }
        }
        let path = self.dir.join(format!("events-{}.jsonl", date(day)));
        OpenOptions::new().create(true).append(true).open(path).ok().map(BufWriter::new)
    }
}

/// Replaces `path` with `path.gz`; the original stays if anything fails.
fn gzip(path: &Path) -> std::io::Result<()> {
    let gz = PathBuf::from(format!("{}.gz", path.display()));
    let result = (|| {
        let mut enc = flate2::write::GzEncoder::new(BufWriter::new(File::create(&gz)?), flate2::Compression::default());
        std::io::copy(&mut File::open(path)?, &mut enc)?;
        enc.finish()?.flush()
    })();
    match result {
        Ok(()) => fs::remove_file(path),
        Err(e) => {
            let _ = fs::remove_file(&gz);
            Err(e)
        }
    }
}

/// Days since 1970-01-01 (UTC) as YYYY-MM-DD.
fn date(days: i64) -> String {
    // Howard Hinnant's civil_from_days
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    // days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        assert_eq!(date(0), "1970-01-01");
        // 2026-11-06
        let d = parse_date("2026-11-06").unwrap();
        assert_eq!(date(d), "2026-11-06");
        assert_eq!(date(d + 25), "2026-12-01");
        assert_eq!(parse_date("2028-02-29").map(date).as_deref(), Some("2028-02-29"));
    }

    #[test]
    fn repeat_casts_skipped_and_past_days_gzipped() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("dbt-eventlog-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let day = parse_date("2026-12-20").unwrap();
        let ts = |d: i64| d as f64 * 86400.0 + 60.0;
        let cast = |d: i64, ent_id| TimedEvent { ts: ts(d), event: Event::PowerCast { ent_id, power_id: 7 } };
        let mut log = EventLog::new(dir.clone());
        log.write(&[cast(day, 1), cast(day, 1), cast(day, 2)]);
        log.write(&[cast(day + 1, 1)]); // next day: yesterday's file is gzipped
        drop(log);
        assert!(!dir.join("events-2026-12-20.jsonl").exists());
        let mut text = String::new();
        flate2::read::GzDecoder::new(File::open(dir.join("events-2026-12-20.jsonl.gz")).unwrap()).read_to_string(&mut text).unwrap();
        assert_eq!(text.lines().count(), 2, "the repeat cast is left out");
        assert!(dir.join("events-2026-12-21.jsonl").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
