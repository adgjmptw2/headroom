//! `%LOCALAPPDATA%\headroom\`:
//! - `samples/YYYY-MM-DD.jsonl` — every reading (UTC day), kept [`KEEP_DAYS`] days
//! - `latest.json` — newest reading per account · window
//! - `state.json` — Codex log cursors, agy run times, previous Claude status lines
//! - `lock` — held while any of the above is read or written (several Claude sessions write at once)

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::identity::Login;
use crate::model::{Sample, Vendor};
use crate::time;

pub const KEEP_DAYS: i64 = 30;
/// The same value again within this gap is not written (the status line fires many times a minute).
pub const REPEAT_GAP_MS: i64 = 60_000;
/// How often a login's "last seen" is moved forward (each move rewrites `state.json`).
const SEEN_EVERY_MS: i64 = 10 * 60_000;

/// Readings this version cannot read (a tool added by a newer version) are kept aside as they are and written back
/// unchanged: they never make the whole file unreadable (which would move it aside and lose every other tool's newest
/// reading), and an older version running next to a newer one does not erase them.
#[derive(Clone, Debug, Default)]
pub struct Latest {
    pub samples: BTreeMap<String, Sample>,
    unknown: BTreeMap<String, serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
struct RawLatest {
    #[serde(default)]
    samples: BTreeMap<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for Latest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Latest, D::Error> {
        let mut l = Latest::default();
        for (k, v) in RawLatest::deserialize(d)?.samples {
            match serde_json::from_value::<Sample>(v.clone()) {
                Ok(s) => {
                    l.samples.insert(k, s);
                }
                Err(_) => {
                    l.unknown.insert(k, v);
                }
            }
        }
        Ok(l)
    }
}

impl Serialize for Latest {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut samples = self.unknown.clone();
        for (k, v) in &self.samples {
            samples.insert(k.clone(), serde_json::to_value(v).map_err(serde::ser::Error::custom)?);
        }
        RawLatest { samples }.serialize(s)
    }
}

/// A login seen: a Claude account or an agy Google account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoginMeta {
    pub vendor: Vendor,
    /// The masked email or display name, shown until the user names it.
    pub label: String,
    /// Where it logs in: `claude|<folder id>` or `agy` (the last place it was seen).
    pub scope: String,
    /// Every place it was seen at (one account can be logged in in two Claude folders).
    #[serde(default)]
    pub scopes: BTreeSet<String>,
    /// When it was last seen logged in (epoch ms, moved at most every [`SEEN_EVERY_MS`]).
    pub seen: i64,
}

impl LoginMeta {
    /// It was seen logged in at `scope`.
    pub fn seen_at(&self, scope: &str) -> bool {
        self.scope == scope || self.scopes.contains(scope)
    }
}

/// A `.claude.json` when it was last read: its size and change time, and who it said was logged in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FileStamp {
    pub size: u64,
    pub modified_ms: i64,
    pub login: Option<Login>,
}

/// A Claude 5-hour window as the status line reported it: its reset time (epoch s), and when it was first seen (ms).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Generation {
    pub five_hour_reset: i64,
    pub since: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Newest Codex log event already read, per account id (epoch ms).
    #[serde(default)]
    pub codex_cursor: BTreeMap<String, i64>,
    /// Set while one process runs `agy usage`, so a second one does not start it too.
    #[serde(default)]
    pub agy_started: Option<i64>,
    #[serde(default)]
    pub agy_last_ok: Option<i64>,
    #[serde(default)]
    pub agy_last_fail: Option<i64>,
    #[serde(default)]
    pub agy_error: Option<String>,
    /// OpenCode Go's usage endpoint: when it was last asked and last answered (epoch ms), and why it last failed.
    #[serde(default)]
    pub opencode_asked: Option<i64>,
    #[serde(default)]
    pub opencode_last_ok: Option<i64>,
    #[serde(default)]
    pub opencode_error: Option<String>,
    /// `statusLine` that `setup claude` replaced, per Claude account id (`null` = there was none).
    #[serde(default)]
    pub claude_previous_statusline: BTreeMap<String, serde_json::Value>,
    /// The exact `statusLine` that `setup claude` wrote; `--undo` touches only that.
    #[serde(default)]
    pub claude_installed_statusline: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub pruned_day: Option<String>,
    /// When the status line last started a background `scan` (it refreshes Codex and agy for the line).
    #[serde(default)]
    pub bg_scan_started: Option<i64>,
    /// Logins seen, by `vendor|id`.
    #[serde(default)]
    pub logins: BTreeMap<String, LoginMeta>,
    /// The login each place is on now: `claude|<folder id>` or `agy` → login id.
    #[serde(default)]
    pub active_login: BTreeMap<String, String>,
    /// `.claude.json` per Claude folder id, so the status line reads it again only when it changed.
    #[serde(default)]
    pub claude_json: BTreeMap<String, FileStamp>,
    /// The newest Claude 5-hour window seen per login (`claude|<login id>`) and when it was first seen. A status line
    /// with an older one comes from a session that has not asked since; a weekly reading with the newest one is current
    /// even when it is lower than one read before that window began (a limit reset lowers the week's use).
    #[serde(default)]
    pub claude_generation: BTreeMap<String, Generation>,
    /// Fields a newer version wrote: kept and written back, so running an older version next to it loses nothing.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl State {
    /// Whether any login was seen at `scope`.
    pub fn has_logins(&self, scope: &str) -> bool {
        self.active_login.contains_key(scope) || self.logins.values().any(|m| m.seen_at(scope))
    }
}

pub struct Store {
    dir: PathBuf,
}

/// The store with its lock held. Dropping it releases the lock.
pub struct Locked<'a> {
    dir: &'a Path,
    _lock: File,
    pub latest: Latest,
    pub state: State,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn lock(&self) -> io::Result<Locked<'_>> {
        let lock = self.lock_file()?;
        lock.lock()?;
        self.locked(lock)
    }

    /// Like [`Store::lock`], but `None` at once when another process holds the lock.
    pub fn try_lock(&self) -> io::Result<Option<Locked<'_>>> {
        let lock = self.lock_file()?;
        match lock.try_lock() {
            Ok(()) => self.locked(lock).map(Some),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    }

    fn lock_file(&self) -> io::Result<File> {
        fs::create_dir_all(self.dir.join("samples"))?;
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("lock"))
    }

    fn locked(&self, lock: File) -> io::Result<Locked<'_>> {
        let mut latest: Latest = read_json(&self.dir.join("latest.json"))?;
        latest.samples.retain(|_, s| s.sane());
        Ok(Locked {
            dir: &self.dir,
            latest,
            state: read_json(&self.dir.join("state.json"))?,
            _lock: lock,
        })
    }

    /// Adds one line to `decisions.jsonl` (what `route`, `next` and `verify` decided, for tuning the rules later).
    pub fn log_decision(&self, entry: &serde_json::Value) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
        line.push('\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("decisions.jsonl"))?
            .write_all(line.as_bytes())
    }

    /// Every stored reading at or after `since_ms`, oldest first. Day files are append-only, so no lock is needed;
    /// a half-written last line (another process is appending) is skipped.
    pub fn read_samples(&self, since_ms: i64) -> io::Result<Vec<Sample>> {
        let mut out = Vec::new();
        self.for_each_sample(since_ms, |s| out.push(s))?;
        out.sort_by_key(|s| s.t);
        Ok(out)
    }

    /// Calls `f` with every stored reading at or after `since_ms`, a day file at a time (in file order within a day):
    /// only one day is in memory at once. A day file removed meanwhile (pruned) is skipped.
    pub fn for_each_sample(&self, since_ms: i64, mut f: impl FnMut(Sample)) -> io::Result<()> {
        for day in self.day_files(since_ms)? {
            // Bytes, line by line: a half-written line may end inside a multi-byte character.
            let bytes = match fs::read(&day) {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            bytes
                .split(|&b| b == b'\n')
                .filter_map(|l| serde_json::from_slice::<Sample>(l).ok())
                .filter(|s| s.t >= since_ms && s.sane())
                .for_each(&mut f);
        }
        Ok(())
    }

    /// Calls `f` with every reading appended to the day files since the last call with this `cursor` (bytes read per
    /// file), oldest day first. Readings are filed by the day they were taken, so one written late lands in an older
    /// day's file: going by position, not by time, finds it. A half-written last line waits for the next call; a
    /// file that shrank (replaced) is read again from its start.
    pub fn for_each_new_sample(&self, cursor: &mut BTreeMap<String, u64>, mut f: impl FnMut(Sample)) -> io::Result<()> {
        let days = self.day_files(0)?;
        let names: BTreeSet<String> = days
            .iter()
            .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        cursor.retain(|k, _| names.contains(k));
        for day in days {
            let Some(name) = day.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let mut file = match File::open(&day) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let len = file.metadata()?.len();
            let from = match cursor.get(&name) {
                Some(c) if *c <= len => *c,
                _ => {
                    // new, or replaced by a shorter file: from its start
                    cursor.remove(&name);
                    0
                }
            };
            if from == len {
                continue;
            }
            file.seek(io::SeekFrom::Start(from))?;
            let mut bytes = Vec::with_capacity((len - from) as usize);
            file.read_to_end(&mut bytes)?;
            let Some(end) = bytes.iter().rposition(|&b| b == b'\n').map(|i| i + 1) else {
                continue;
            };
            bytes[..end]
                .split(|&b| b == b'\n')
                .filter_map(|l| serde_json::from_slice::<Sample>(l).ok())
                .filter(Sample::sane)
                .for_each(&mut f);
            cursor.insert(name, from + end as u64);
        }
        Ok(())
    }

    /// The day files from `since_ms`'s day on, oldest first.
    fn day_files(&self, since_ms: i64) -> io::Result<Vec<PathBuf>> {
        let first_day = time::day_of(since_ms);
        let mut days: Vec<PathBuf> = match fs::read_dir(self.dir.join("samples")) {
            Ok(rd) => rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.extension().is_some_and(|e| e == "jsonl")
                        && p.file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(|d| d.len() == 10 && d >= first_day.as_str())
                })
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        days.sort();
        Ok(days)
    }
}

impl Locked<'_> {
    /// Appends new readings to the day files and moves `latest` forward. Returns how many were written.
    pub fn record(&mut self, samples: &[Sample]) -> io::Result<usize> {
        self.record_trusting(samples, &[])
    }

    /// `record`, with readings under `trusted` keys taken even when lower inside their window (see
    /// `collectors::claude::generation`: a weekly reading from after a limit reset).
    pub fn record_trusting(&mut self, samples: &[Sample], trusted: &[String]) -> io::Result<usize> {
        let mut by_day: BTreeMap<String, String> = BTreeMap::new();
        let mut written = 0;
        for s in samples.iter().filter(|s| s.sane()) {
            let key = s.key();
            if let Some(prev) = self.latest.samples.get(&key) {
                let same = prev.used_percent == s.used_percent && prev.resets_at == s.resets_at;
                if same && (s.t <= prev.t || s.t - prev.t < REPEAT_GAP_MS) {
                    continue;
                }
                // Within one window a Claude status line's use only goes up: a newer reading that is lower is an
                // older value another Claude Code window is still showing. Other tools report real decreases (a
                // rate-limited meter read as 100 % recovers); older readings arriving late stay history. A limit
                // reset is a real decrease too: the caller says which readings come from after one.
                if s.source == "statusline"
                    && s.t >= prev.t
                    && prev.resets_at.is_some()
                    && prev.resets_at == s.resets_at
                    && s.used_percent + 0.5 < prev.used_percent
                    && !trusted.contains(&key)
                {
                    continue;
                }
            }
            let mut line = serde_json::to_string(s).map_err(io::Error::other)?;
            line.push('\n');
            by_day.entry(time::day_of(s.t)).or_default().push_str(&line);
            written += 1;
            if self.latest.samples.get(&key).is_none_or(|p| s.t >= p.t) {
                self.latest.samples.insert(key, s.clone());
            }
        }
        for (day, text) in by_day {
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join("samples").join(format!("{day}.jsonl")))?;
            f.write_all(text.as_bytes())?;
        }
        if written > 0 {
            write_json(&self.dir.join("latest.json"), &self.latest)?;
        }
        Ok(written)
    }

    /// `scope` is on `login` now. The readings `scope` had before logins were told apart (account `legacy`) leave
    /// `latest`, so they never show as one more account; the day files keep them. Returns whether the state changed
    /// (the caller saves it).
    pub fn note_login(
        &mut self,
        vendor: Vendor,
        scope: &str,
        login: &Login,
        legacy: &str,
        now: i64,
    ) -> io::Result<bool> {
        let key = format!("{}|{}", vendor.as_str(), login.id);
        let mut changed = false;
        match self.state.logins.get_mut(&key) {
            Some(m) => {
                if m.label != login.label || m.scope != scope {
                    m.label = login.label.clone();
                    m.scope = scope.to_owned();
                    changed = true;
                }
                if now - m.seen >= SEEN_EVERY_MS {
                    m.seen = now;
                    changed = true;
                }
                changed |= m.scopes.insert(scope.to_owned());
            }
            None => {
                self.state.logins.insert(
                    key,
                    LoginMeta {
                        vendor,
                        label: login.label.clone(),
                        scope: scope.to_owned(),
                        scopes: [scope.to_owned()].into(),
                        seen: now,
                    },
                );
                changed = true;
            }
        }
        if self.state.active_login.get(scope) != Some(&login.id) {
            self.state.active_login.insert(scope.to_owned(), login.id.clone());
            changed = true;
        }
        let before = self.latest.samples.len();
        self.latest
            .samples
            .retain(|_, s| !(s.vendor == vendor && s.account == legacy));
        if self.latest.samples.len() != before {
            write_json(&self.dir.join("latest.json"), &self.latest)?;
        }
        Ok(changed)
    }

    pub fn save_state(&self) -> io::Result<()> {
        write_json(&self.dir.join("state.json"), &self.state)
    }

    /// Deletes day files older than [`KEEP_DAYS`]; runs at most once a day.
    pub fn prune(&mut self, now_ms: i64) -> io::Result<usize> {
        let today = time::day_of(now_ms);
        if self.state.pruned_day.as_deref() == Some(today.as_str()) {
            return Ok(0);
        }
        let oldest = time::day_of(now_ms - KEEP_DAYS * 86_400_000);
        let mut removed = 0;
        for entry in fs::read_dir(self.dir.join("samples"))? {
            let path = entry?.path();
            let Some(day) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // Day names sort as dates; anything that is not a day file is left alone.
            if day.len() == 10 && path.extension().is_some_and(|e| e == "jsonl") && day < oldest.as_str() {
                fs::remove_file(&path)?;
                removed += 1;
            }
        }
        self.state.pruned_day = Some(today);
        self.save_state()?;
        Ok(removed)
    }
}

/// A missing file is empty. A file that cannot be read right now (another program holds it) is an error — starting
/// empty would overwrite saved state on the next write. A file that is not valid JSON is moved aside, not lost.
fn read_json<T: Default + DeserializeOwned>(path: &Path) -> io::Result<T> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => Ok(v),
        Err(e) => {
            let aside = path.with_extension(format!("bad-{}", time::now_ms()));
            fs::rename(path, &aside)?;
            eprintln!(
                "headroom: {} was not valid JSON ({e}); moved to {}",
                path.display(),
                aside.display()
            );
            Ok(T::default())
        }
    }
}

/// Temp file, then rename — readers never see half a file. The rename is retried briefly because a virus scanner
/// or indexer can hold the target for a moment on Windows.
fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, serde_json::to_vec_pretty(value).map_err(io::Error::other)?)?;
    replace_file(&tmp, path)
}

/// Moves `tmp` over `path`, retrying briefly; removes `tmp` if it still fails.
pub fn replace_file(tmp: &Path, path: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(_) if tries < 5 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => {
                let _ = fs::remove_file(tmp);
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reading_of_an_unknown_tool_does_not_lose_the_others() {
        let text = r#"{"samples":{
            "claude|a||five_hour":{"t":1,"vendor":"claude","account":"a","window":"five_hour","used_percent":5.0,"source":"x"},
            "future|b||five_hour":{"t":1,"vendor":"future","account":"b","window":"five_hour","used_percent":9.0,"source":"x"}}}"#;
        let l: Latest = serde_json::from_str(text).unwrap();
        assert_eq!(l.samples.keys().collect::<Vec<_>>(), ["claude|a||five_hour"]);
        // written back, the unknown one is still there for the version that knows it
        let st: State = serde_json::from_str(r#"{"agy_error":"x","from_a_newer_version":{"a":1}}"#).unwrap();
        let back = serde_json::to_string(&st).unwrap();
        assert!(
            back.contains("from_a_newer_version") && back.contains("\"agy_error\":\"x\""),
            "{back}"
        );
        let again = serde_json::to_string(&l).unwrap();
        assert!(
            again.contains("future|b||five_hour") && again.contains("claude|a||five_hour"),
            "{again}"
        );
    }

    use super::*;
    use crate::model::Vendor;

    fn s(t: i64, used: f64) -> Sample {
        Sample {
            t,
            vendor: Vendor::Codex,
            account: "c:\\a\\.codex".into(),
            window: "five_hour".into(),
            group: None,
            used_percent: used,
            resets_at: Some(1_796_484_242),
            source: "rollout".into(),
        }
    }

    fn lines(dir: &Path) -> usize {
        fs::read_dir(dir.join("samples"))
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path()).unwrap().lines().count())
            .sum()
    }

    #[test]
    fn skips_repeats_and_keeps_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let t0 = 1_796_400_000_000;
        let mut l = store.lock().unwrap();
        assert_eq!(
            l.record(&[
                s(t0, 10.0),
                s(t0 + 5_000, 10.0),
                s(t0 + 70_000, 10.0),
                s(t0 + 80_000, 12.0)
            ])
            .unwrap(),
            3
        );
        // older event with a different value: kept in history, latest stays newest
        assert_eq!(l.record(&[s(t0 - 1_000, 9.0)]).unwrap(), 1);
        drop(l);
        let l = store.lock().unwrap();
        let newest = l.latest.samples.values().next().unwrap();
        assert_eq!((newest.t, newest.used_percent), (t0 + 80_000, 12.0));
        assert_eq!(lines(tmp.path()), 4);
    }

    #[test]
    fn one_login_in_two_folders_is_remembered_in_both() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let mut l = store.lock().unwrap();
        let a = Login {
            id: "id:a".into(),
            label: "a…@x.com".into(),
        };
        assert!(l.note_login(Vendor::Claude, "claude|one", &a, "one", 1).unwrap());
        assert!(l.note_login(Vendor::Claude, "claude|two", &a, "two", 2).unwrap());
        let m = &l.state.logins["claude|id:a"];
        assert_eq!(m.scope, "claude|two", "the last place");
        assert!(m.seen_at("claude|one") && m.seen_at("claude|two"));
        assert!(l.state.has_logins("claude|one") && !l.state.has_logins("claude|three"));
        assert!(
            !l.note_login(Vendor::Claude, "claude|two", &a, "two", 3).unwrap(),
            "nothing new"
        );
    }

    #[test]
    fn a_stale_lower_value_from_another_session_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let t0 = 1_796_400_000_000;
        let mut l = store.lock().unwrap();
        let line = |t, used| Sample {
            vendor: Vendor::Claude,
            account: "id:a".into(),
            source: "statusline".into(),
            ..s(t, used)
        };
        // one session asked just now (13 %), another still shows what it saw before (0 %), same window
        assert_eq!(l.record(&[line(t0, 13.0)]).unwrap(), 1);
        assert_eq!(l.record(&[line(t0 + 6_000, 0.0)]).unwrap(), 0);
        assert_eq!(l.record(&[line(t0 + 9_000, 15.0)]).unwrap(), 1);
        // a new window may start lower
        let next = Sample {
            resets_at: Some(1_796_500_000),
            ..line(t0 + 20_000, 1.0)
        };
        assert_eq!(l.record(&[next]).unwrap(), 1);
        // other tools' decreases are real (Codex here)
        assert_eq!(l.record(&[s(t0, 50.0), s(t0 + 70_000, 40.0)]).unwrap(), 2);
        let codex = l.latest.samples.values().find(|x| x.vendor == Vendor::Codex).unwrap();
        assert_eq!(codex.used_percent, 40.0);
    }

    #[test]
    fn reads_history_across_days_and_skips_a_half_line() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let day = 86_400_000;
        let t0 = time::parse_rfc3339_ms("2026-12-05T23:59:00Z").unwrap();
        let mut l = store.lock().unwrap();
        l.record(&[s(t0 - 2 * day, 1.0), s(t0, 2.0), s(t0 + 120_000, 3.0)])
            .unwrap();
        drop(l);
        let mut f = OpenOptions::new()
            .append(true)
            .open(tmp.path().join("samples").join("2026-12-06.jsonl"))
            .unwrap();
        // another process is mid-write, cut inside a Korean character (U+AC00 = EA B0 80)
        f.write_all(b"{\"t\":17964,\"account\":\"\xEA\xB0").unwrap();
        let got: Vec<f64> = store
            .read_samples(t0 - 1_000)
            .unwrap()
            .iter()
            .map(|s| s.used_percent)
            .collect();
        assert_eq!(got, [2.0, 3.0]);
    }

    #[test]
    fn invalid_json_is_moved_aside() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        fs::write(tmp.path().join("state.json"), "{ half").unwrap();
        let l = store.lock().unwrap();
        assert!(l.state.codex_cursor.is_empty());
        drop(l);
        let aside: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("state.bad-"))
            .collect();
        assert_eq!(aside.len(), 1);
    }

    #[test]
    fn prunes_old_day_files_once_a_day() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let now = time::parse_rfc3339_ms("2026-12-07T00:00:00Z").unwrap();
        let mut l = store.lock().unwrap();
        for day in ["2026-10-01", "2026-11-06", "2026-11-08", "notes"] {
            fs::write(tmp.path().join("samples").join(format!("{day}.jsonl")), "{}\n").unwrap();
        }
        assert_eq!(l.prune(now).unwrap(), 2);
        fs::write(tmp.path().join("samples").join("2026-09-01.jsonl"), "{}\n").unwrap();
        assert_eq!(l.prune(now).unwrap(), 0, "already pruned today");
    }
}
