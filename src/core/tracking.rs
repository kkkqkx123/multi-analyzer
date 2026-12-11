//! Analysis performance tracking.
//!
//! Records timing, success rate, and issue counts for each analysis run.
//! Provides aggregated statistics for monitoring and optimization.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// A single analysis run record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisRecord {
    pub tech_stack: String,
    pub command: String,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub issue_count: usize,
    pub output_bytes: usize,
    pub success: bool,
}

/// Aggregated tracking statistics.
#[derive(Debug, Clone, Default)]
pub struct TrackingStats {
    pub total_runs: usize,
    pub successful_runs: usize,
    pub failed_runs: usize,
    pub total_issues: usize,
    pub total_duration_ms: u64,
    pub total_output_bytes: usize,
}

impl TrackingStats {
    pub fn success_rate(&self) -> f64 {
        if self.total_runs == 0 {
            0.0
        } else {
            self.successful_runs as f64 / self.total_runs as f64
        }
    }

    pub fn avg_duration_ms(&self) -> f64 {
        if self.total_runs == 0 {
            0.0
        } else {
            self.total_duration_ms as f64 / self.total_runs as f64
        }
    }

    pub fn avg_issues_per_run(&self) -> f64 {
        if self.total_runs == 0 {
            0.0
        } else {
            self.total_issues as f64 / self.total_runs as f64
        }
    }

    pub fn avg_output_kb(&self) -> f64 {
        if self.total_runs == 0 {
            0.0
        } else {
            self.total_output_bytes as f64 / self.total_runs as f64 / 1024.0
        }
    }

    /// Format as a summary string for reporting.
    pub fn summary(&self) -> String {
        format!(
            "Runs: {} total ({} success, {} failed) | {:.0}% success rate | Avg: {:.0}ms / {:.1} issues / {:.1}KB output",
            self.total_runs,
            self.successful_runs,
            self.failed_runs,
            self.success_rate() * 100.0,
            self.avg_duration_ms(),
            self.avg_issues_per_run(),
            self.avg_output_kb(),
        )
    }
}

/// Maximum number of records to keep in memory.
const MAX_RECORDS: usize = 100;

/// Internal tracker with ring-buffer storage.
struct Tracker {
    records: Vec<AnalysisRecord>,
    next_index: usize,
}

impl Tracker {
    fn new() -> Self {
        Self {
            records: Vec::with_capacity(MAX_RECORDS),
            next_index: 0,
        }
    }

    /// Load persisted records from the state file, keeping the newest
    /// `MAX_RECORDS` entries when the file holds more.
    fn load() -> Self {
        let mut tracker = Self::new();
        if let Some(path) = storage_path() {
            if let Ok(records) = load_records(&path) {
                tracker.replace_records(records);
            }
        }
        tracker
    }

    fn replace_records(&mut self, records: Vec<AnalysisRecord>) {
        self.records = records;
        if self.records.len() > MAX_RECORDS {
            let excess = self.records.len() - MAX_RECORDS;
            self.records.drain(0..excess);
        }
        self.next_index = if self.records.len() >= MAX_RECORDS {
            0
        } else {
            self.records.len()
        };
    }

    fn record(&mut self, record: AnalysisRecord) {
        if self.records.len() < MAX_RECORDS {
            self.records.push(record);
        } else {
            self.records[self.next_index] = record;
            self.next_index = (self.next_index + 1) % MAX_RECORDS;
        }
        self.save();
    }

    /// Persist the current records. Failures are reported once and never abort
    /// the analysis run.
    fn save(&self) {
        if let Some(path) = storage_path() {
            if let Err(e) = save_records(&path, &self.records) {
                warn_persistence_failure(&e);
            }
        }
    }

    fn stats(&self) -> TrackingStats {
        let mut stats = TrackingStats::default();
        for r in &self.records {
            stats.total_runs += 1;
            if r.success {
                stats.successful_runs += 1;
            } else {
                stats.failed_runs += 1;
            }
            stats.total_issues += r.issue_count;
            stats.total_duration_ms += r.duration_ms;
            stats.total_output_bytes += r.output_bytes;
        }
        stats
    }

    fn records(&self) -> &[AnalysisRecord] {
        &self.records
    }
}

/// Location of the persisted tracking file.
///
/// `ANALYZER_STATE_FILE` overrides the default (useful for tests and for
/// sandboxes). Unit tests never touch the real user state directory.
fn storage_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("ANALYZER_STATE_FILE") {
        if !path.trim().is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    if cfg!(test) {
        return None;
    }
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .map(|dir| dir.join("analyzer").join("stats.json"))
}

/// Read records from `path`. A missing file is an empty history, not an error.
fn load_records(path: &Path) -> std::io::Result<Vec<AnalysisRecord>> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Persist records to `path` atomically (write temp file, then rename).
fn save_records(path: &Path, records: &[AnalysisRecord]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let text = serde_json::to_string_pretty(records)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn warn_persistence_failure(error: &std::io::Error) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "Warning: failed to persist analysis statistics: {}",
            error
        );
    }
}

/// Thread-safe tracking state, loaded from disk on first access.
fn tracker() -> &'static Mutex<Tracker> {
    static TRACKER: OnceLock<Mutex<Tracker>> = OnceLock::new();
    TRACKER.get_or_init(|| Mutex::new(Tracker::load()))
}

/// Timing guard that records a measurement on drop.
pub struct TimingGuard {
    start: Instant,
    tech_stack: String,
    command: String,
    output_bytes: usize,
}

impl TimingGuard {
    /// Start timing a new analysis run. Does NOT record until `complete` is called.
    pub fn start(tech_stack: &str, command: &str) -> Self {
        Self {
            start: Instant::now(),
            tech_stack: tech_stack.to_string(),
            command: command.to_string(),
            output_bytes: 0,
        }
    }

    pub fn set_output_bytes(&mut self, bytes: usize) {
        self.output_bytes = bytes;
    }

    /// Record the completed analysis. Returns the duration.
    pub fn complete(self, exit_code: Option<i32>, issue_count: usize, success: bool) -> Duration {
        let duration = self.start.elapsed();
        let record = AnalysisRecord {
            tech_stack: self.tech_stack,
            command: self.command,
            duration_ms: duration.as_millis() as u64,
            exit_code,
            issue_count,
            output_bytes: self.output_bytes,
            success,
        };
        if let Ok(mut t) = tracker().lock() {
            t.record(record);
        }
        duration
    }
}

/// Get aggregated tracking statistics for all recorded runs.
pub fn stats() -> TrackingStats {
    tracker()
        .lock()
        .map(|t| t.stats())
        .unwrap_or_default()
}

/// Get all recorded analysis runs.
pub fn records() -> Vec<AnalysisRecord> {
    tracker()
        .lock()
        .map(|t| t.records().to_vec())
        .unwrap_or_default()
}

/// Reset all tracking data (memory and persisted state).
pub fn reset() {
    if let Ok(mut t) = tracker().lock() {
        *t = Tracker::new();
        t.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The tracker is a process-wide singleton. Rust executes tests in parallel,
    // so tests that reset/inspect the global state must be serialized to avoid
    // cross-test contamination (e.g. one test's `complete()` leaking into another
    // test's post-`reset()` window and skewing the aggregate counts).
    static TRACKING_TEST_LOCK: Mutex<()> = Mutex::new(());
    fn lock_tracker() -> std::sync::MutexGuard<'static, ()> {
        TRACKING_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn test_timing_guard_basic() {
        let _guard = lock_tracker();
        reset();
        let mut guard = TimingGuard::start("cargo", "cargo check");
        guard.set_output_bytes(1000);
        let duration = guard.complete(Some(0), 3, true);
        assert!(duration >= Duration::ZERO);

        let s = stats();
        assert_eq!(s.total_runs, 1);
        assert_eq!(s.successful_runs, 1);
        assert_eq!(s.total_issues, 3);
    }

    #[test]
    fn test_stats_aggregation() {
        let _guard = lock_tracker();
        reset();
        for i in 0..5 {
            let mut guard = TimingGuard::start("cargo", "cargo check");
            guard.set_output_bytes(1000);
            guard.complete(Some(0), i * 2, i % 2 == 0);
        }

        let s = stats();
        assert_eq!(s.total_runs, 5);
        assert_eq!(s.successful_runs, 3);
        assert_eq!(s.failed_runs, 2);
        assert_eq!(s.total_issues, 20);
        assert!((s.success_rate() - 0.6).abs() < 0.01);
    }

    #[test]
    fn test_stats_empty() {
        let _guard = lock_tracker();
        reset();
        let s = stats();
        assert_eq!(s.total_runs, 0);
        assert_eq!(s.success_rate(), 0.0);
        assert_eq!(s.avg_duration_ms(), 0.0);
    }

    #[test]
    fn test_summary_format() {
        let _guard = lock_tracker();
        reset();
        let mut guard = TimingGuard::start("cargo", "cargo check");
        guard.set_output_bytes(2048);
        guard.complete(Some(0), 5, true);

        let summary = stats().summary();
        assert!(summary.contains("1 total"));
        assert!(summary.contains("5.0 issues"));
        assert!(summary.contains("2.0KB"));
    }
}
