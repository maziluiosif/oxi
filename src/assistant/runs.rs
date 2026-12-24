//! Scheduled runs that were started and not answered yet. A run that fails (no network at 8 in
//! the morning, a provider having a bad minute) or is cut short by a restart is tried again
//! instead of being gone until the next day. Kept on disk with its count of tries, so one that
//! brings the server down is not repeated forever.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Times one run is started before the user is told it failed.
pub const MAX_ATTEMPTS: u32 = 3;
/// Seconds to the next try after the first and the second failure.
const RETRY_AFTER: [i64; 2] = [2 * 60, 10 * 60];
/// Time for the server to settle before it takes up a run a restart cut short.
const AFTER_RESTART: i64 = 20;
/// A run this late is no longer what the user expects to get.
const STALE_AFTER: i64 = 12 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub schedule: String,
    pub title: String,
    /// When it should have run, unix seconds.
    pub due: i64,
    pub attempts: u32,
    /// `None` while it runs.
    #[serde(default)]
    pub retry_at: Option<i64>,
}

impl Run {
    /// Not worth another try.
    pub fn is_over(&self, now: i64) -> bool {
        self.attempts >= MAX_ATTEMPTS || now - self.due > STALE_AFTER
    }
}

pub struct Runs {
    path: PathBuf,
    items: Vec<Run>,
}

impl Runs {
    /// Runs the last server process left open are taken up again shortly after `now`.
    pub fn load(path: PathBuf, now: i64) -> Self {
        let mut items: Vec<Run> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        for run in &mut items {
            run.retry_at = Some(run.retry_at.unwrap_or_default().max(now + AFTER_RESTART));
        }
        Self { path, items }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The run of `schedule` that was due at `due` starts now.
    pub fn begin(&mut self, schedule: &str, title: &str, due: i64) {
        match self.items.iter_mut().find(|r| r.schedule == schedule) {
            Some(run) if run.due == due => {
                run.attempts += 1;
                run.retry_at = None;
            }
            // A newer run makes up for the one still waiting.
            Some(run) => {
                *run = Run {
                    schedule: schedule.into(),
                    title: title.into(),
                    due,
                    attempts: 1,
                    retry_at: None,
                }
            }
            None => self.items.push(Run {
                schedule: schedule.into(),
                title: title.into(),
                due,
                attempts: 1,
                retry_at: None,
            }),
        }
        self.save();
    }

    /// It failed at `now`: when it is tried again, or `None` when that was the last try.
    pub fn failed(&mut self, schedule: &str, now: i64) -> Option<i64> {
        let run = self.items.iter_mut().find(|r| r.schedule == schedule)?;
        if run.is_over(now) {
            self.finish(schedule);
            return None;
        }
        let wait = RETRY_AFTER[(run.attempts.max(1) as usize - 1).min(RETRY_AFTER.len() - 1)];
        run.retry_at = Some(now + wait);
        let at = run.retry_at;
        self.save();
        at
    }

    /// Answered, stopped by the user, or given up on.
    pub fn finish(&mut self, schedule: &str) {
        let before = self.items.len();
        self.items.retain(|r| r.schedule != schedule);
        if self.items.len() != before {
            self.save();
        }
    }

    /// The run whose next try is due the longest.
    pub fn ready(&self, now: i64) -> Option<Run> {
        self.items
            .iter()
            .filter(|r| r.retry_at.is_some_and(|at| at <= now))
            .min_by_key(|r| r.retry_at)
            .cloned()
    }

    /// When the run of `schedule` is tried again, if one waits for that.
    pub fn retry_at(&self, schedule: &str) -> Option<i64> {
        self.items
            .iter()
            .find(|r| r.schedule == schedule)
            .and_then(|r| r.retry_at)
    }

    fn save(&self) {
        let saved = self
            .path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|e| e.to_string())
            .and_then(|()| serde_json::to_vec(&self.items).map_err(|e| e.to_string()))
            .and_then(|bytes| {
                crate::fsutil::write_atomic(&self.path, &bytes).map_err(|e| e.to_string())
            });
        if let Err(e) = saved {
            log::warn!("assistant: saving scheduled runs: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> PathBuf {
        crate::fsutil::unique_temp_path(&crate::app_dirs::test_root(), "runs", "json")
    }

    #[test]
    fn a_failed_run_is_tried_again_and_then_given_up_on() {
        let mut runs = Runs::load(path(), 0);
        runs.begin("s1", "Report", 1000);
        assert!(runs.ready(5000).is_none(), "it runs now");
        assert_eq!(runs.failed("s1", 1010), Some(1010 + 120));
        assert!(runs.ready(1100).is_none());
        let run = runs.ready(1130).unwrap();
        assert_eq!((run.attempts, run.due), (1, 1000));
        runs.begin("s1", "Report", run.due);
        assert_eq!(runs.failed("s1", 1200), Some(1200 + 600));
        runs.begin("s1", "Report", 1000);
        assert_eq!(runs.failed("s1", 1900), None, "the third try was the last");
        assert!(runs.is_empty());
    }

    #[test]
    fn a_run_cut_short_by_a_restart_is_taken_up_again() {
        let path = path();
        Runs::load(path.clone(), 0).begin("s1", "Report", 1000);
        let runs = Runs::load(path.clone(), 2000);
        assert!(runs.ready(2000).is_none());
        let run = runs.ready(2000 + AFTER_RESTART).unwrap();
        assert!(!run.is_over(2000));
        assert!(run.is_over(1000 + STALE_AFTER + 1));

        let mut runs = Runs::load(path.clone(), 2000);
        runs.finish("s1");
        assert!(Runs::load(path, 2000).is_empty());
    }

    #[test]
    fn a_newer_run_of_the_schedule_replaces_the_waiting_one() {
        let mut runs = Runs::load(path(), 0);
        runs.begin("s1", "Report", 1000);
        runs.failed("s1", 1000);
        runs.begin("s1", "Report", 9000);
        assert_eq!(runs.items.len(), 1);
        assert_eq!((runs.items[0].due, runs.items[0].attempts), (9000, 1));
    }
}
