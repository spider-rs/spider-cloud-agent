//! One module per group of commands, and the parts they share.

pub mod account;
pub mod clients;
pub mod local;
pub mod mcp;
pub mod optimize;
pub mod pages;
pub mod query;
pub mod reach;
pub mod router;
pub mod run;
pub mod watch;

use std::cell::Cell;
use std::time::{Duration, Instant};

use serde_json::json;
use url::Url;

use spider_cloud_agent::policy::budget::ASSUMED_MINIMUM_COST;
use spider_cloud_agent::response::{Outcome, PageResult, Pages};
use spider_cloud_agent::{Budget, BudgetKind, RunBudget};

use crate::cli::{Format, Global};
use crate::emit::{Emitter, Item};
use crate::exit::{sign_in, Code, Failure, Run, MORE_WAYS};
use crate::progress;
use crate::records::{self, Report};
use crate::setup;

/// The caps a run over several addresses shares.
///
/// `--budget` and `--wall` are documented as the most the whole run may
/// spend. The library owns credit admission and settlement. This helper keeps
/// the run's wall, checks the shared credit balance between pages, and tells a
/// failure that ends the run from one that is about a single page.
pub struct Caps {
    credits: Option<RunBudget>,
    /// In seconds, as the flag reads it.
    wall: Option<u64>,
    /// Whether each page has a cap of its own as well.
    per_page: bool,
    started: Instant,
    /// Whether to say what an account adds. Once in a run is enough.
    invite: Cell<bool>,
}

impl Caps {
    /// The caps the caller set, counting from now. The credits are the
    /// client's, which a browser session has none of.
    pub fn new(global: &Global, started: Instant, credits: Option<&RunBudget>) -> Caps {
        Caps {
            credits: credits.cloned(),
            wall: global.wall,
            per_page: global.max_per_page.is_some(),
            started,
            invite: Cell::new(false),
        }
    }

    /// The same for a run with no account, when it is one. The first page a
    /// site turns away then says what an account adds.
    pub fn keyless(self, keyless: bool) -> Caps {
        self.invite.set(keyless);
        self
    }

    /// Which cap is spent before the next page goes out, if one is.
    ///
    /// Credit admission also checks the estimate immediately before each send.
    pub fn spent(&self) -> Option<&'static str> {
        if self.out_of_credits() {
            return Some("budget");
        }
        if let Some(seconds) = self.wall {
            if self.started.elapsed() >= Duration::from_secs(seconds) {
                return Some("time");
            }
        }
        None
    }

    /// What the next operation may spend, out of what the run has left.
    pub fn budget(&self, global: &Global) -> Budget {
        let mut budget = setup::budget(global);
        if let Some(seconds) = self.wall {
            let left = Duration::from_secs(seconds).saturating_sub(self.started.elapsed());
            budget = budget.with_wall(left);
        }
        budget
    }

    /// Whether what is left would not pay for one more page.
    fn out_of_credits(&self) -> bool {
        self.credits
            .as_ref()
            .is_some_and(|cap| cap.remaining() < ASSUMED_MINIMUM_COST)
    }

    /// Whether every address after this failure would end the same way.
    ///
    /// A refused key, a destination that cannot be written, a service that
    /// takes no more calls for now and a spent cap on the run all do. A site
    /// that refused says nothing about the next site, and a page that cost
    /// more than one page may says nothing about the next page.
    fn ended_by(&self, failure: &Failure) -> bool {
        match failure.cap {
            Some(BudgetKind::Credits) if self.per_page => self.out_of_credits(),
            Some(BudgetKind::Credits) => self.credits.is_some(),
            Some(BudgetKind::Time) => self.wall.is_some(),
            Some(_) => false,
            None => failure.closed || matches!(failure.code, Code::Auth | Code::Output),
        }
    }

    /// The cap on the run that this failure ran into, if it is one that ends
    /// the run.
    pub fn stopped_by(&self, failure: &Failure) -> Option<&'static str> {
        match failure.cap.filter(|_| self.ended_by(failure))? {
            BudgetKind::Time => Some("time"),
            _ => Some("budget"),
        }
    }

    /// Write a failure against one address, keep the worst, and say whether
    /// the run should stop here.
    ///
    /// A run cap that ended one operation is the same stop as one found spent
    /// between two, and the report says so either way.
    pub fn record(
        &self,
        emitter: &mut Emitter,
        report: &mut Report,
        worst: &mut Option<Failure>,
        url: Option<&Url>,
        failure: Failure,
    ) -> Run<bool> {
        let mut failure = if failure.blocked && self.invite.replace(false) {
            failure.and(MORE_WAYS).and(sign_in())
        } else {
            failure
        };
        let ended = self.ended_by(&failure);
        // Among several links a failure has to say which one it is about. The
        // other formats have a record for each.
        let among = report.targets > 1 && emitter.format() == Format::Text;
        if let Some(url) = url.filter(|_| among && !ended) {
            progress::failed(format!("{url}: {}", failure.message));
            failure.said = true;
        }
        if let Some(reason) = self.stopped_by(&failure) {
            report.stopped = Some(reason);
        }
        if failure.code == Code::Refused {
            report.refused += 1;
        }
        emitter.write(error_item(url, &failure))?;
        worsen(worst, failure);
        Ok(ended)
    }
}

/// Close a run that a cap stopped.
///
/// A spend cap or a time cap that stopped the run leaves under the budget
/// code, so a caller can tell a run that finished from one that ran out
/// without reading the report. A page limit is not that: it is the run doing
/// what it was told, so it leaves with zero.
pub fn close_caps(report: &mut Report, stopped: Option<&'static str>, worst: &mut Option<Failure>) {
    // A stop already on the report came from a budget failure inside one
    // operation, and nothing here unsays it.
    if stopped.is_some() {
        report.stopped = stopped;
    }
    if let Some(reason @ ("budget" | "time")) = stopped {
        worsen(
            worst,
            Failure::new(
                Code::Budget,
                format!(
                    "stopped on {reason}, after {} page(s) and {:.3} credits",
                    report.served + report.refused,
                    report.cost.get()
                ),
            ),
        );
    }
}

/// Take one operation's result apart into records and totals.
pub fn absorb(emitter: &mut Emitter, report: &mut Report, outcome: Outcome<Pages>) -> Run<()> {
    report.attempts += outcome.attempts.len();
    report.cost += outcome.cost;
    report.add_thrift(&outcome.thrift);
    for result in outcome.value.0 {
        match result {
            PageResult::Ok(page) => {
                report.serve(&page);
                emitter.write(records::page(&page))?;
            }
            PageResult::Failed(failed) => {
                report.refused += 1;
                emitter.write(records::failed(&failed))?;
            }
        }
    }
    Ok(())
}

/// Keep the paid trail before converting the underlying error to the CLI code.
pub fn failure(report: &mut Report, error: spider_cloud_agent::Error) -> Failure {
    report.attempts += error.attempts().len();
    report.cost += error.spent();
    Failure::from(error.into_cause())
}

/// A failure against one address, as a record.
pub fn error_item(url: Option<&Url>, failure: &Failure) -> Item {
    let value = json!({
        "type": "error",
        "url": url.map(Url::as_str),
        "code": failure.code.label(),
        "exit": failure.code.number(),
        "message": failure.message,
    });
    match url {
        Some(url) => Item::structured(value).with_url(url.clone()),
        None => Item::structured(value),
    }
}

/// Close the run: write the report where it belongs, and say how to leave.
///
/// Under text output the report is a stderr line, because stdout carries the
/// payload. Under JSON and NDJSON it is the last record, so a caller that
/// parses lines never has to read prose to learn what a run cost. A
/// destination that cannot take it does not hide the cost, so the line goes to
/// stderr after all.
pub fn finish(
    emitter: &mut Emitter,
    report: &Report,
    log: &crate::progress::Log,
    worst: Option<Failure>,
) -> Run<Code> {
    let written = match emitter.format() {
        Format::Text => {
            if let Some(thin) = report.thin() {
                log.say(thin);
            }
            log.say(report.line());
            emitter.finish()
        }
        Format::Json | Format::Ndjson => {
            let written = emitter.write_report(report.item());
            let written = written.and_then(|()| emitter.finish());
            if written.as_ref().is_err_and(|failure| !failure.is_silent()) {
                log.say(report.line());
            }
            written
        }
    };
    written?;
    match worst {
        Some(failure) => {
            if !failure.is_silent() && !failure.said {
                log.failed(&failure.message);
            }
            Ok(failure.code)
        }
        None => Ok(Code::Ok),
    }
}

/// Keep the most severe failure of a run.
///
/// Severity is the order the codes are written in, which puts a refused key
/// above a refused page. A run that hit both is reported as the one a caller
/// has to act on first. Of two that weigh the same, the one that was not
/// printed yet is kept, so that it is.
pub fn worsen(worst: &mut Option<Failure>, failure: Failure) {
    let rank = |code: Code| match code {
        Code::Ok => 0,
        Code::Failed => 1,
        Code::Refused => 2,
        Code::Transport => 3,
        Code::Usage => 4,
        Code::Output => 5,
        Code::Budget => 6,
        Code::Auth => 7,
    };
    let weight = |one: &Failure| (rank(one.code), !one.said);
    match worst {
        Some(held) if weight(held) >= weight(&failure) => {}
        _ => *worst = Some(failure),
    }
}

#[cfg(test)]
mod tests {
    // A test may unwrap and may panic: a test that cannot set itself up should
    // fail loudly rather than quietly measure nothing.
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn a_stop_from_inside_one_operation_survives_the_close() {
        let mut report = Report {
            stopped: Some("budget"),
            ..Report::default()
        };
        let mut worst = Some(Failure::new(Code::Budget, "the operation said so"));
        close_caps(&mut report, None, &mut worst);
        assert_eq!(report.stopped, Some("budget"));
        assert_eq!(
            worst.as_ref().map(|f| f.message.as_str()),
            Some("the operation said so")
        );
    }

    #[test]
    fn of_two_failures_alike_the_one_not_printed_yet_is_kept() {
        let failure = |code, message: &str, said| Failure {
            said,
            ..Failure::new(code, message)
        };
        for (first, then, kept) in [
            (
                failure(Code::Budget, "first", true),
                failure(Code::Budget, "then", false),
                "then",
            ),
            (
                failure(Code::Refused, "first", false),
                failure(Code::Refused, "then", false),
                "first",
            ),
            (
                failure(Code::Transport, "first", true),
                failure(Code::Refused, "then", false),
                "first",
            ),
        ] {
            let mut worst = Some(first);
            worsen(&mut worst, then);
            assert_eq!(worst.map(|one| one.message).as_deref(), Some(kept));
        }
    }

    #[test]
    fn a_cap_spent_between_two_pages_leaves_under_the_budget_code() {
        let mut report = Report::default();
        let mut worst = None;
        close_caps(&mut report, Some("time"), &mut worst);
        assert_eq!(report.stopped, Some("time"));
        assert_eq!(worst.map(|f| f.code), Some(Code::Budget));

        let mut worst = None;
        close_caps(&mut report, Some("pages"), &mut worst);
        assert!(
            worst.is_none(),
            "a page limit is the run doing what it was told"
        );
    }
}
