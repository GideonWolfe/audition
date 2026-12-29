//! Incremental, silent tempo analysis and a disposable SQLite metadata cache.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::catalog::Sample;
use crate::waveform;

pub const MIN_BPM: f64 = 70.0;
pub const MAX_BPM: f64 = 180.0;
const MAX_SECONDS: usize = 60;
// This score compares the two strongest lags, not probability of correctness.
// Reject near ties, but retain the 160 BPM click-track score of 0.524.
const MIN_CONFIDENCE: f64 = 0.51;
// Change this when the algorithm, input conditioning, or parameters change.
const ANALYZER: &str = "bpm-finder-tools-0.1.0/abs-channels/70-180/60s/0.51/v1";

#[derive(Clone, Debug, PartialEq)]
pub enum BpmResult {
    Estimated { bpm: f64, confidence: f64 },
    Unavailable(String),
}

impl BpmResult {
    pub fn tempo(&self) -> Option<f64> {
        match self {
            Self::Estimated { bpm, .. } => Some(*bpm),
            Self::Unavailable(_) => None,
        }
    }

    pub fn tooltip(&self) -> String {
        match self {
            Self::Estimated { confidence, .. } => format!(
                "Estimated tempo · heuristic confidence {confidence:.2}\n\
                 Search range: {MIN_BPM:.0}–{MAX_BPM:.0} BPM · first {MAX_SECONDS} seconds\n\
                 Half-/double-time errors are possible; this is not an embedded file tag."
            ),
            Self::Unavailable(reason) => reason.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BpmFilterKind {
    #[default]
    All,
    Estimated,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BpmFilter {
    pub kind: BpmFilterKind,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl BpmFilter {
    pub fn is_active(self) -> bool {
        self != Self::default()
    }

    pub fn matches(self, result: Option<&BpmResult>) -> bool {
        let tempo = result.and_then(BpmResult::tempo);
        let kind_matches = match self.kind {
            BpmFilterKind::All => true,
            BpmFilterKind::Estimated => tempo.is_some(),
            // Pending is not unknown: the result has not arrived yet.
            BpmFilterKind::Unknown => matches!(result, Some(BpmResult::Unavailable(_))),
        };
        kind_matches
            && (self.min.is_none() && self.max.is_none()
                || tempo.is_some_and(|bpm| {
                    // Match what the one-decimal column actually displays.
                    let bpm = (bpm * 10.0).round() / 10.0;
                    self.min.is_none_or(|min| bpm >= min) && self.max.is_none_or(|max| bpm <= max)
                }))
    }
}

#[derive(Clone, Debug)]
pub struct BpmUpdate {
    pub path: PathBuf,
    pub result: BpmResult,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScanStats {
    pub completed: usize,
    pub cached: usize,
}

#[derive(Debug, PartialEq)]
struct Fingerprint {
    size: String,
    modified: String,
}

impl Fingerprint {
    fn read(path: &Path) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            return Err("The sample is no longer a regular file.".into());
        }
        let modified = metadata.modified().map_err(|error| error.to_string())?;
        let modified = match modified.duration_since(UNIX_EPOCH) {
            Ok(time) => time.as_nanos().to_string(),
            Err(error) => format!("-{}", error.duration().as_nanos()),
        };
        Ok(Self {
            size: metadata.len().to_string(),
            modified,
        })
    }
}

pub struct BpmCache(Connection);

impl BpmCache {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let connection = Connection::open(path).map_err(|error| error.to_string())?;
        connection
            .busy_timeout(Duration::from_secs(2))
            .map_err(|error| error.to_string())?;
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE IF NOT EXISTS bpm_cache (
                    path BLOB PRIMARY KEY,
                    size TEXT NOT NULL,
                    modified TEXT NOT NULL,
                    analyzer TEXT NOT NULL,
                    bpm REAL,
                    confidence REAL,
                    reason TEXT
                 );",
            )
            .map_err(|error| error.to_string())?;
        Ok(Self(connection))
    }

    fn lookup(&self, path: &Path, fingerprint: &Fingerprint) -> Result<Option<BpmResult>, String> {
        self.0
            .query_row(
                "SELECT bpm, confidence, reason FROM bpm_cache
                 WHERE path = ?1 AND size = ?2 AND modified = ?3 AND analyzer = ?4",
                params![
                    path.as_os_str().as_encoded_bytes(),
                    fingerprint.size,
                    fingerprint.modified,
                    ANALYZER,
                ],
                |row| {
                    let bpm: Option<f64> = row.get(0)?;
                    let confidence: Option<f64> = row.get(1)?;
                    Ok(match (bpm, confidence) {
                        (Some(bpm), Some(confidence))
                            if bpm.is_finite()
                                && (MIN_BPM..=MAX_BPM).contains(&bpm)
                                && (MIN_CONFIDENCE..=1.0).contains(&confidence) =>
                        {
                            BpmResult::Estimated { bpm, confidence }
                        }
                        _ => BpmResult::Unavailable(
                            row.get::<_, Option<String>>(2)?
                                .unwrap_or_else(|| "No reliable tempo estimate.".into()),
                        ),
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    fn store(
        &self,
        path: &Path,
        fingerprint: &Fingerprint,
        result: &BpmResult,
    ) -> Result<(), String> {
        let (bpm, confidence, reason) = match result {
            BpmResult::Estimated { bpm, confidence } => (Some(*bpm), Some(*confidence), None),
            BpmResult::Unavailable(reason) => (None, None, Some(reason.as_str())),
        };
        self.0
            .execute(
                "INSERT INTO bpm_cache (path, size, modified, analyzer, bpm, confidence, reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(path) DO UPDATE SET size=excluded.size, modified=excluded.modified,
                    analyzer=excluded.analyzer, bpm=excluded.bpm,
                    confidence=excluded.confidence, reason=excluded.reason",
                params![
                    path.as_os_str().as_encoded_bytes(),
                    fingerprint.size,
                    fingerprint.modified,
                    ANALYZER,
                    bpm,
                    confidence,
                    reason,
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// Called on one background worker. Cache hits and unknown results are emitted
/// incrementally, without touching GTK or writing to the source audio files.
pub fn scan(
    database: &Path,
    samples: &[Sample],
    cancelled: &AtomicBool,
    mut emit: impl FnMut(BpmUpdate, ScanStats),
) -> Result<ScanStats, String> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(ScanStats::default());
    }
    let cache = BpmCache::open(database)?;
    let mut stats = ScanStats::default();
    let mut pending = Vec::new();
    // Restore every unchanged cached tag before decoding any new file.
    for sample in samples {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let result = match Fingerprint::read(&sample.path) {
            Ok(fingerprint) => {
                if let Some(result) = cache.lookup(&sample.path, &fingerprint)? {
                    stats.cached += 1;
                    result
                } else {
                    pending.push((sample, fingerprint));
                    continue;
                }
            }
            Err(error) => BpmResult::Unavailable(error),
        };
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        stats.completed += 1;
        emit(
            BpmUpdate {
                path: sample.path.clone(),
                result,
            },
            stats,
        );
    }
    for (sample, fingerprint) in pending {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let result = analyze_path(&sample.path, cancelled).unwrap_or_else(BpmResult::Unavailable);
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        // Do not publish or cache a tempo for an edited/deleted file.
        let result = if Fingerprint::read(&sample.path).as_ref() != Ok(&fingerprint) {
            BpmResult::Unavailable("The sample changed during analysis. Rescan to retry.".into())
        } else {
            cache.store(&sample.path, &fingerprint, &result)?;
            result
        };
        stats.completed += 1;
        emit(
            BpmUpdate {
                path: sample.path.clone(),
                result,
            },
            stats,
        );
    }
    Ok(stats)
}

pub fn analyze_path(path: &Path, cancelled: &AtomicBool) -> Result<BpmResult, String> {
    let mut samples = Vec::new();
    let (_, sample_rate) =
        waveform::decode_frames_until(path, cancelled, |bytes, rate, channels| {
            let limit = rate as usize * MAX_SECONDS;
            for frame in bytes
                .chunks_exact(channels * 4)
                .take(limit.saturating_sub(samples.len()))
            {
                // The detector only uses amplitude envelopes. Averaging magnitudes
                // preserves rhythmic energy even for opposite-phase stereo.
                let value = frame
                    .chunks_exact(4)
                    .map(|sample| {
                        let value = f32::from_le_bytes(sample.try_into().unwrap());
                        if value.is_finite() {
                            value.clamp(-1.0, 1.0).abs()
                        } else {
                            0.0
                        }
                    })
                    .sum::<f32>()
                    / channels as f32;
                samples.push(value);
            }
            Ok(samples.len() < limit)
        })?;
    if cancelled.load(Ordering::Relaxed) {
        return Err("BPM analysis cancelled.".into());
    }
    let result = bpm_finder_tools::file::analyze_samples(&samples, sample_rate, MIN_BPM, MAX_BPM)
        .map_err(|error| error.to_string())?;
    if result.confidence < MIN_CONFIDENCE
        || !result.bpm.is_finite()
        || !(MIN_BPM..=MAX_BPM).contains(&result.bpm)
    {
        return Ok(BpmResult::Unavailable(format!(
            "Uncertain tempo candidate: {:.1} BPM (heuristic confidence {:.3}).",
            result.bpm, result.confidence,
        )));
    }
    Ok(BpmResult::Estimated {
        bpm: result.bpm,
        confidence: result.confidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_track(path: &Path, bpm: f64, seconds: f64, channels: u16) {
        let rate = 44_100;
        let mut writer = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        let interval = (f64::from(rate) * 60.0 / bpm).round() as usize;
        for index in 0..(f64::from(rate) * seconds) as usize {
            let offset = index % interval;
            let value = if offset < 512 {
                (24_000.0 * (1.0 - offset as f64 / 512.0)) as i16
            } else {
                0
            };
            for channel in 0..channels {
                writer
                    .write_sample(if channel % 2 == 0 { value } else { -value })
                    .unwrap();
            }
        }
        writer.finalize().unwrap();
    }

    #[test]
    fn estimates_rhythmic_loops_and_preserves_opposite_phase_stereo() {
        let directory = tempfile::tempdir().unwrap();
        for bpm in [100.0, 120.0, 160.0] {
            let mono = directory.path().join("mono.wav");
            let stereo = directory.path().join("stereo.wav");
            click_track(&mono, bpm, 8.0, 1);
            click_track(&stereo, bpm, 8.0, 2);
            let result = analyze_path(&mono, &AtomicBool::new(false)).unwrap();
            let detected = result
                .tempo()
                .unwrap_or_else(|| panic!("{bpm} BPM: {result:?}"));
            assert!((detected - bpm).abs() < 2.0, "{bpm} BPM: {result:?}");
            assert_eq!(
                analyze_path(&stereo, &AtomicBool::new(false)).unwrap(),
                result
            );
            assert!(result.tooltip().contains("heuristic"));
        }
    }

    #[test]
    fn short_silent_invalid_and_cancelled_audio_remain_untagged() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("clip.wav");
        click_track(&path, 120.0, 2.0, 1);
        assert!(
            analyze_path(&path, &AtomicBool::new(false))
                .unwrap_err()
                .contains("too short")
        );
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..44_100 * 4 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        assert!(analyze_path(&path, &AtomicBool::new(false)).is_err());
        fs::write(&path, b"invalid audio").unwrap();
        assert!(analyze_path(&path, &AtomicBool::new(false)).is_err());
        assert!(
            analyze_path(&path, &AtomicBool::new(true))
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(
            analyze_path(
                &directory.path().join("missing.wav"),
                &AtomicBool::new(false)
            )
            .is_err()
        );
    }

    #[test]
    fn persists_successes_and_unknowns_and_invalidates_edited_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("samples");
        fs::create_dir(&root).unwrap();
        let loop_path = root.join("loop.wav");
        click_track(&loop_path, 120.0, 8.0, 1);
        fs::write(root.join("broken.wav"), b"invalid audio").unwrap();
        let samples = crate::catalog::scan(&[root]).samples;
        let database = directory.path().join("data/analysis.sqlite3");
        let mut first = Vec::new();
        let stats = scan(&database, &samples, &AtomicBool::new(false), |update, _| {
            first.push(update)
        })
        .unwrap();
        assert_eq!(
            stats,
            ScanStats {
                completed: 2,
                cached: 0
            }
        );
        assert!(first.iter().any(|update| update.result.tempo().is_some()));
        assert!(
            first
                .iter()
                .any(|update| matches!(update.result, BpmResult::Unavailable(_)))
        );
        let original = fs::read(&loop_path).unwrap();
        let stats = scan(&database, &samples, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert_eq!(
            stats,
            ScanStats {
                completed: 2,
                cached: 2
            }
        );
        assert_eq!(
            fs::read(&loop_path).unwrap(),
            original,
            "source files must not be tagged in place"
        );

        // Same-size edits still invalidate by nanosecond modification time.
        click_track(&loop_path, 160.0, 8.0, 1);
        assert_eq!(
            fs::metadata(&loop_path).unwrap().len() as usize,
            original.len()
        );
        let file = fs::File::options().write(true).open(&loop_path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1)))
            .unwrap();
        let mut edited = None;
        let stats = scan(&database, &samples, &AtomicBool::new(false), |update, _| {
            if update.path == loop_path {
                edited = update.result.tempo();
            }
        })
        .unwrap();
        assert_eq!(stats.cached, 1);
        assert!((edited.unwrap() - 160.0).abs() < 2.0);

        let cache = BpmCache::open(&database).unwrap();
        cache
            .0
            .execute("UPDATE bpm_cache SET analyzer='old-version'", [])
            .unwrap();
        assert_eq!(
            scan(&database, &samples, &AtomicBool::new(false), |_, _| {})
                .unwrap()
                .cached,
            0
        );
    }

    #[test]
    fn cancels_between_files_without_caching_unprocessed_samples() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.wav", "b.wav"] {
            fs::write(directory.path().join(name), b"invalid audio").unwrap();
        }
        let samples = crate::catalog::scan(&[directory.path().to_owned()]).samples;
        let database = directory.path().join("analysis.sqlite3");
        let cancelled = AtomicBool::new(false);
        let stats = scan(&database, &samples, &cancelled, |_, _| {
            cancelled.store(true, Ordering::Relaxed)
        })
        .unwrap();
        assert_eq!(
            stats,
            ScanStats {
                completed: 1,
                cached: 0
            }
        );
        assert_eq!(
            scan(&database, &samples, &AtomicBool::new(false), |_, _| {}).unwrap(),
            ScanStats {
                completed: 2,
                cached: 1
            }
        );
    }

    #[test]
    fn reports_corrupt_database_without_overwriting_it() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("analysis.sqlite3");
        fs::write(&database, b"not a database").unwrap();
        assert!(BpmCache::open(&database).is_err());
        assert_eq!(fs::read(database).unwrap(), b"not a database");
    }

    #[cfg(unix)]
    #[test]
    fn cache_keys_preserve_non_utf8_paths() {
        use std::os::unix::ffi::OsStringExt;
        let directory = tempfile::tempdir().unwrap();
        let cache = BpmCache::open(&directory.path().join("analysis.sqlite3")).unwrap();
        for byte in [0xfe, 0xff] {
            let path = directory.path().join(std::ffi::OsString::from_vec(vec![
                byte, b'.', b'w', b'a', b'v',
            ]));
            fs::write(&path, b"audio").unwrap();
            let fingerprint = Fingerprint::read(&path).unwrap();
            let result = BpmResult::Unavailable(format!("{byte}"));
            cache.store(&path, &fingerprint, &result).unwrap();
            assert_eq!(cache.lookup(&path, &fingerprint).unwrap(), Some(result));
        }
        assert_eq!(
            cache
                .0
                .query_row("SELECT COUNT(*) FROM bpm_cache", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn range_and_state_filters_handle_pending_unknown_and_display_rounding() {
        let tempo = BpmResult::Estimated {
            bpm: 120.04,
            confidence: 0.7,
        };
        let unknown = BpmResult::Unavailable("short".into());
        let all = BpmFilter::default();
        assert!(all.matches(None));
        assert!(all.matches(Some(&unknown)));
        let estimated = BpmFilter {
            kind: BpmFilterKind::Estimated,
            ..all
        };
        assert!(estimated.matches(Some(&tempo)));
        assert!(!estimated.matches(None));
        assert!(!estimated.matches(Some(&unknown)));
        let unknown_filter = BpmFilter {
            kind: BpmFilterKind::Unknown,
            ..all
        };
        assert!(unknown_filter.matches(Some(&unknown)));
        assert!(!unknown_filter.matches(None));
        assert!(!unknown_filter.matches(Some(&tempo)));
        let exact = BpmFilter {
            min: Some(120.0),
            max: Some(120.0),
            ..all
        };
        assert!(exact.matches(Some(&tempo)));
        assert!(!exact.matches(None));
        assert!(!exact.matches(Some(&unknown)));
        assert!(
            !BpmFilter {
                min: Some(130.0),
                max: Some(100.0),
                ..all
            }
            .matches(Some(&tempo))
        );
    }
}
