//! How far an update's download has got, and how long it still takes.
//! Times are seconds on any one clock.

use std::collections::VecDeque;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub received: u64,
    /// `None` when the server doesn't say.
    pub total: Option<u64>,
    /// `None` until the speed is steady.
    pub seconds_left: Option<f64>,
}

impl UpdateProgress {
    /// Every byte is in. Never, when the size isn't known.
    pub fn is_complete(&self) -> bool {
        self.total.is_some_and(|t| t > 0 && self.received >= t)
    }
}

/// At most this often is a progress worth drawing.
const REDRAW: f64 = 0.25;
/// The speed is measured over the last few seconds.
const WINDOW: f64 = 5.0;
/// This long without data is a stall (or a sleeping computer): the speed
/// before it says nothing any more.
const STALL: f64 = 5.0;
/// The speed needs this much data behind it before a time left is shown.
const STEADY_AFTER: f64 = 2.0;

/// Turns the chunks of a download into the progress worth showing.
#[derive(Debug)]
pub struct DownloadMeter {
    total: Option<u64>,
    received: u64,
    /// (time, bytes received by then): the moments inside the window and the
    /// last one before it, oldest first. Never empty.
    window: VecDeque<(f64, u64)>,
    drawn_at: Option<f64>,
}

impl DownloadMeter {
    pub fn new(started_at: f64) -> Self {
        Self {
            total: None,
            received: 0,
            window: VecDeque::from([(started_at, 0)]),
            drawn_at: None,
        }
    }

    /// Counts a chunk. `None` when it is too soon to redraw; the chunk that
    /// completes the download never is.
    pub fn add(&mut self, bytes: u64, total: Option<u64>, at: f64) -> Option<UpdateProgress> {
        self.total = total.filter(|t| *t > 0);
        let before = self.received;
        self.received += bytes;
        if self.window.back().is_some_and(|(t, _)| at - t >= STALL) {
            // Nobody knows how long these bytes took: measure from them on.
            self.window.clear();
        } else {
            while self.window.len() > 1 && self.window[1].0 <= at - WINDOW {
                self.window.pop_front();
            }
        }
        self.window.push_back((at, self.received));

        let completes = self.total.is_some_and(|t| before < t && self.received >= t);
        if !completes && self.drawn_at.is_some_and(|d| at - d < REDRAW) {
            return None;
        }
        self.drawn_at = Some(at);
        Some(UpdateProgress {
            received: self.received,
            total: self.total,
            seconds_left: self.seconds_left(at),
        })
    }

    fn seconds_left(&self, at: f64) -> Option<f64> {
        let total = self.total.filter(|t| self.received < *t)?;
        let (since, had) = *self.window.front()?;
        let elapsed = at - since;
        if elapsed < STEADY_AFTER || self.received <= had {
            return None;
        }
        let speed = (self.received - had) as f64 / elapsed;
        Some((total - self.received) as f64 / speed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    #[test]
    fn draws_at_most_four_times_a_second() {
        let mut m = DownloadMeter::new(0.0);
        assert!(m.add(MB, Some(20 * MB), 0.1).is_some());
        assert!(m.add(MB, Some(20 * MB), 0.2).is_none());
        let p = m.add(MB, Some(20 * MB), 0.4).unwrap();
        assert_eq!(p.received, 3 * MB, "chunks that weren't drawn still count");
    }

    #[test]
    fn the_last_chunk_is_always_drawn() {
        let mut m = DownloadMeter::new(0.0);
        m.add(MB, Some(2 * MB), 1.0);
        let p = m.add(MB, Some(2 * MB), 1.01).unwrap();
        assert!(p.is_complete());
        assert_eq!(p.seconds_left, None);
    }

    #[test]
    fn time_left_waits_for_a_steady_speed() {
        let mut m = DownloadMeter::new(0.0);
        assert_eq!(m.add(MB, Some(20 * MB), 1.0).unwrap().seconds_left, None);
        m.add(MB, Some(20 * MB), 2.0);
        let left = m.add(MB, Some(20 * MB), 3.0).unwrap().seconds_left.unwrap();
        assert!((left - 17.0).abs() < 0.01, "{left}");
    }

    #[test]
    fn a_stall_forgets_the_old_speed() {
        let mut m = DownloadMeter::new(0.0);
        for i in 1..=4 {
            m.add(MB, Some(20 * MB), i as f64);
        }
        assert_eq!(m.add(MB, Some(20 * MB), 60.0).unwrap().seconds_left, None);
        m.add(MB, Some(20 * MB), 61.0);
        let left = m
            .add(MB, Some(20 * MB), 62.0)
            .unwrap()
            .seconds_left
            .unwrap();
        assert!((left - 13.0).abs() < 0.01, "{left}");
    }

    #[test]
    fn an_unknown_size_is_never_complete() {
        let mut m = DownloadMeter::new(0.0);
        let p = m.add(MB, None, 3.0).unwrap();
        assert_eq!((p.total, p.seconds_left), (None, None));
        assert!(!p.is_complete());
        assert_eq!(m.add(MB, Some(0), 4.0).unwrap().total, None);
    }
}
