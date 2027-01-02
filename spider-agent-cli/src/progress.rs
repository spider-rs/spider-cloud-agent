//! Diagnostics, on stderr, always.
//!
//! Nothing here reaches stdout. There is no spinner and no escape code, on a
//! terminal or off it, so a line that appears in a terminal is the same line
//! that appears in a log file.
//!
//! Every line is written on a best effort basis. `eprintln!` panics when
//! stderr cannot be written, and stderr is a pipe as often as stdout is, so a
//! reader that closed it would have turned a progress note into a panic and,
//! under the release profile, into an abort. A note nobody is reading is
//! dropped instead.

use std::future::Future;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use spider_cloud_agent::{RateLimit, Spider};

/// What gets printed while a run is going.
#[derive(Debug, Clone, Copy)]
pub struct Log {
    quiet: bool,
    verbose: bool,
}

impl Log {
    /// Build from the two flags.
    pub const fn new(quiet: bool, verbose: bool) -> Log {
        Log { quiet, verbose }
    }

    /// A line only a caller who asked for detail wants.
    pub fn note(&self, message: impl AsRef<str>) {
        if self.verbose && !self.quiet {
            line(message.as_ref());
        }
    }

    /// A line worth printing unless the caller asked for silence.
    pub fn say(&self, message: impl AsRef<str>) {
        if !self.quiet {
            line(message.as_ref());
        }
    }

    /// A failure. Printed whatever the flags say, because a caller who
    /// silenced progress did not silence what went wrong.
    pub fn failed(&self, message: impl AsRef<str>) {
        failed(message);
    }
}

/// The same, for a place that has no flags to read.
pub fn failed(message: impl AsRef<str>) {
    line(message.as_ref());
}

/// How long an answer takes before the wait for it is worth a line. Most pages
/// are here well before that.
const SLOW: Duration = Duration::from_secs(10);

/// Said once in a run, however many pages are slow.
static SLOW_NOTED: AtomicBool = AtomicBool::new(false);

/// Wait for an answer, and say why if it is slow to come.
///
/// A page that fights back can take a minute, and so can the pause the service
/// asks for between calls. A program that says nothing for that long looks
/// stuck.
pub async fn patiently<T>(log: Log, spider: &Spider, answer: impl Future<Output = T>) -> T {
    or_say(SLOW, answer, || {
        if !SLOW_NOTED.swap(true, Ordering::Relaxed) {
            log.say(waiting(spider.rate_limit(), spider.raw().has_key()));
        }
    })
    .await
}

/// What a run that has no answer yet is waiting for.
///
/// The client keeps the last wait it was asked for after calls go through
/// again, so a wait counts while there is no call left.
fn waiting(limit: RateLimit, account: bool) -> String {
    match limit.retry_after.filter(|_| limit.remaining == Some(0)) {
        None => "still waiting for an answer. Some pages take a minute or longer".to_string(),
        Some(pause) if account => {
            format!("waiting {} seconds, as the service asked", pause.as_secs())
        }
        Some(pause) => format!(
            "waiting {} seconds. Without an account the service takes a few reads a minute, and spider-agent login lifts that",
            pause.as_secs()
        ),
    }
}

/// Wait for an answer, and call `late` once when it is not there in time.
async fn or_say<T>(after: Duration, answer: impl Future<Output = T>, late: impl FnOnce()) -> T {
    tokio::pin!(answer);
    match tokio::time::timeout(after, &mut answer).await {
        Ok(out) => out,
        Err(_) => {
            late();
            answer.await
        }
    }
}

/// One line on stderr, and nothing said if it cannot be written.
fn line(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(message.as_bytes());
    let _ = err.write_all(b"\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_wait_says_what_it_is_for() {
        let limit = |left| RateLimit {
            remaining: Some(left),
            retry_after: Some(Duration::from_secs(43)),
            ..RateLimit::default()
        };
        let free = waiting(limit(0), false);
        assert!(free.starts_with("waiting 43 seconds"), "{free}");
        assert!(free.contains("spider-agent login"), "{free}");
        let paid = waiting(limit(0), true);
        assert!(paid.starts_with("waiting 43 seconds"), "{paid}");
        assert!(!paid.contains("login"), "{paid}");
        // Calls go through again, so the pause the client still holds is over.
        for now in [limit(3), RateLimit::default()] {
            let page = waiting(now, false);
            assert!(page.starts_with("still waiting"), "{page}");
        }
    }

    #[tokio::test]
    async fn a_slow_answer_is_mentioned_once_and_a_quick_one_is_not() {
        let said = Cell::new(0);
        let note = || said.set(said.get() + 1);
        let quick = or_say(Duration::from_secs(60), async { "quick" }, note).await;
        assert_eq!((quick, said.get()), ("quick", 0));
        let late = async {
            tokio::time::sleep(Duration::from_millis(60)).await;
            "late"
        };
        let late = or_say(Duration::from_millis(5), late, note).await;
        assert_eq!((late, said.get()), ("late", 1));
    }
}
