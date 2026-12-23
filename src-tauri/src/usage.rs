//! How often each app is opened, so that search can put the usual ones first.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const DAY: f64 = 24.0 * 60.0 * 60.0;
/// One launch counts half as much after this time.
const HALF_LIFE: f64 = 30.0 * DAY;
/// Less than the gap between a name that starts with the query and the exact
/// name, see `matching::AppKeys::score`.
pub const MAX_BONUS: u32 = 19;

#[derive(Serialize, Deserialize, Clone, Copy)]
struct Launches {
    /// Launches up to `last`, older ones counting less.
    count: f64,
    /// Seconds since 1970.
    last: u64,
}

impl Launches {
    fn count_at(&self, now: u64) -> f64 {
        self.count * 0.5f64.powf(now.saturating_sub(self.last) as f64 / HALF_LIFE)
    }
}

/// App path -> launches.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Usage(HashMap<String, Launches>);

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Usage {
    pub fn record(&mut self, path: &str, now: u64) {
        let before = self.0.get(path);
        let count = before.map_or(0.0, |l| l.count_at(now)) + 1.0;
        // With an empty battery the clock starts years back until Windows has
        // asked for the time. The launches before are not that old.
        let last = before.map_or(now, |l| l.last.max(now));
        self.0.insert(path.to_string(), Launches { count, last });
        // One launch is forgotten after about four months.
        self.0.retain(|_, l| l.count_at(now) >= 0.05);
    }

    /// Points on top of the match score: 6 after one launch, 12 after three.
    pub fn bonus(&self, path: &str, now: u64) -> u32 {
        let count = self.0.get(path).map_or(0.0, |l| l.count_at(now));
        ((6.0 * (1.0 + count).log2()).round() as u32).min(MAX_BONUS)
    }

    /// The bonus, and the launches in hundredths: every app opened a few times
    /// a month has the highest bonus.
    pub fn rank(&self, path: &str, now: u64) -> (u32, u32) {
        let launches = self.0.get(path).map_or(0.0, |l| l.count_at(now));
        (self.bonus(path, now), (launches * 100.0) as u32)
    }

    fn file(app: &AppHandle) -> Option<PathBuf> {
        Some(app.path().app_config_dir().ok()?.join("app_usage.json"))
    }

    pub fn load(app: &AppHandle) -> Self {
        Self::file(app)
            .and_then(|path| fs::read(path).ok())
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, app: &AppHandle) -> Result<(), String> {
        let path = Self::file(app).ok_or("no config folder")?;
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        // On the disk before it replaces the old one: this runs just after a
        // program was started, and a game that freezes the computer can
        // leave a file of zeros, and nothing of what was learned.
        fs::File::create(&tmp)
            .and_then(|mut file| {
                file.write_all(&json)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&tmp, &path))
            .map_err(|e| e.to_string())
    }
}

/// For apps whose path has changed.
impl Usage {
    pub fn paths(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    /// The app at `old` is now at `new`.
    pub fn rename(&mut self, old: &str, new: &str, now: u64) {
        if let Some(launches) = self.0.remove(old) {
            let count = launches.count_at(now) + self.0.get(new).map_or(0.0, |l| l.count_at(now));
            self.0
                .insert(new.to_string(), Launches { count, last: now });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_add_up_and_fade() {
        let month = HALF_LIFE as u64;
        let mut usage = Usage::default();
        assert_eq!(usage.bonus("a", 0), 0);
        usage.record("a", 0);
        assert_eq!(usage.bonus("a", 0), 6);
        usage.record("a", 0);
        usage.record("a", 0);
        assert_eq!(usage.bonus("a", 0), 12);
        assert_eq!(usage.bonus("a", month), 8);
        for _ in 0..50 {
            usage.record("b", month);
        }
        assert_eq!(usage.bonus("b", month), MAX_BONUS);
        usage.record("b", 12 * month);
        assert_eq!(usage.0.len(), 1, "a is forgotten");
    }

    #[test]
    fn a_launch_while_the_clock_is_wrong_forgets_nothing() {
        let (today, wrong) = (1_766_000_000, 1_262_304_000);
        let mut usage = Usage::default();
        for _ in 0..20 {
            usage.record("a", today);
        }
        usage.record("a", wrong);
        assert_eq!(usage.bonus("a", today + 60), MAX_BONUS);
        usage.record("b", today + 60);
        assert_eq!(usage.bonus("a", today + 60), MAX_BONUS);
    }

    #[test]
    fn the_file_round_trips() {
        let mut usage = Usage::default();
        usage.record("C:\\a.lnk", 5);
        let json = serde_json::to_string(&usage).unwrap();
        assert_eq!(json, r#"{"C:\\a.lnk":{"count":1.0,"last":5}}"#);
        let read: Usage = serde_json::from_str(&json).unwrap();
        assert_eq!(read.bonus("C:\\a.lnk", 5), 6);
    }

    #[test]
    fn a_new_path_takes_over_the_launches() {
        let mut usage = Usage::default();
        for path in ["old", "old", "new"] {
            usage.record(path, 0);
        }
        usage.rename("old", "new", 0);
        assert_eq!((usage.bonus("old", 0), usage.bonus("new", 0)), (0, 12));
        usage.rename("old", "new", 0);
        assert_eq!(usage.bonus("new", 0), 12);
    }
}
