//! Version stamps: a hybrid logical clock (wall time, a counter, the
//! computer), so changes made on different computers always have an order,
//! and an edit made after seeing another computer's change is always later
//! than it, whatever the two clocks say.
//!
//! The clock's state is one value in the database (`sync_state.clock`, the
//! highest stamp made or seen here), never memory: the app, `dandipost`,
//! `dandipost daemon` and the MCP server all write to the same database.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use crate::clock::Clock;
use crate::error::Result;

/// The counter has six digits in a stamp's text.
const MAX_COUNTER: u32 = 999_999;

/// When a record was last changed, and where. Its text sorts like the stamp.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    /// Milliseconds since 1970.
    pub ms: i64,
    pub counter: u32,
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a sync stamp: {0}")]
pub struct StampError(String);

impl Stamp {
    /// The next stamp made on `device`: now, or just after `last` (the
    /// highest stamp made or seen here) when the wall clock is behind it.
    pub fn after(last: Option<&Stamp>, wall_ms: i64, device: &str) -> Stamp {
        let (ms, counter) = match last {
            Some(l) if l.ms >= wall_ms && l.counter < MAX_COUNTER => (l.ms, l.counter + 1),
            Some(l) if l.ms >= wall_ms => (l.ms + 1, 0),
            _ => (wall_ms, 0),
        };
        Stamp {
            ms,
            counter,
            device: device.into(),
        }
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:013}-{:06}-{}", self.ms, self.counter, self.device)
    }
}

impl FromStr for Stamp {
    type Err = StampError;

    fn from_str(s: &str) -> std::result::Result<Self, StampError> {
        let bad = || StampError(s.chars().take(60).collect());
        let digits = |t: &str, n: usize| t.len() == n && t.bytes().all(|b| b.is_ascii_digit());
        let mut parts = s.splitn(3, '-');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(ms), Some(counter), Some(device))
                if digits(ms, 13) && digits(counter, 6) && !device.is_empty() =>
            {
                Ok(Stamp {
                    ms: ms.parse().map_err(|_| bad())?,
                    counter: counter.parse().map_err(|_| bad())?,
                    device: device.into(),
                })
            }
            _ => Err(bad()),
        }
    }
}

/// Adds the SQL function `posta_stamp(last, device)`, which the sync
/// triggers call: the text of [`Stamp::after`] at `clock`'s time. A program
/// from before sync has no such function, so its writes to synced tables
/// fail instead of going past the outbox.
pub(crate) fn register_stamp(
    conn: &Connection,
    clock: Arc<dyn Clock>,
    media_dir: &std::path::Path,
) -> Result<()> {
    conn.create_scalar_function("posta_stamp", 2, FunctionFlags::SQLITE_UTF8, move |ctx| {
        let last = ctx
            .get::<Option<String>>(0)?
            .map(|s| s.parse::<Stamp>())
            .transpose()
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        let device: String = ctx.get(1)?;
        let wall = clock.now().timestamp_millis();
        Ok(Stamp::after(last.as_ref(), wall, &device).to_string())
    })?;
    let dir = media_dir.to_string_lossy().into_owned();
    conn.create_scalar_function(
        "posta_media_dir",
        0,
        FunctionFlags::SQLITE_UTF8,
        move |_| Ok(dir.clone()),
    )?;
    // A post's media list with file names instead of this computer's paths.
    conn.create_scalar_function(
        "posta_media_names",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let list: String = ctx.get(0)?;
            Ok(super::merge::with_paths(&list, |p| {
                let name = std::path::Path::new(p).file_name();
                name.map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }))
        },
    )?;
    Ok(())
}
