//! Search.

use std::time::Instant;

use serde_json::{json, Value};

use crate::channels::{self, Action};
use crate::cli::{Format, Global, SearchArgs};
use crate::commands::{absorb, finish, Caps};
use crate::exit::{Code, Failure, Run};
use crate::progress::{patiently, Log};
use crate::records::{self, Report};
use crate::setup::{self, pin};

/// Run a query, and read the pages behind the results when asked to.
///
/// A search for one site keeps the results on it, because an engine is free to
/// answer with others.
pub async fn search(
    global: &Global,
    args: &SearchArgs,
    site: Option<&Action>,
    log: Log,
) -> Run<Code> {
    let query = args.query.join(" ");
    if query.trim().is_empty() {
        return Err(Failure::usage("the query is empty."));
    }
    // A bare search is one query and no page request, so only a search that
    // reads its results carries the stored router.
    let spider = if args.fetch_pages {
        setup::fetching_client(global, log)?
    } else {
        setup::client(global)?
    };
    // The search has a country of its own, next to the one its pages load from.
    let country = setup::country(global)?;
    let mut emitter = setup::emitter(global, Format::Ndjson)?;
    let mut report = Report {
        targets: 1,
        ..Report::default()
    };
    let started = Instant::now();
    let caps = Caps::new(global, started, spider.run_budget());
    let mut worst = None;

    if args.fetch_pages {
        log.note(format!("searching for {query} and reading every result"));
        let mut call = pin!(spider.search(&query), global, links);
        call.search_mut().country = country;
        if let Some(limit) = args.limit {
            call = call.limit(limit);
        }
        match patiently(log, &spider, call.send_all()).await {
            Ok(outcome) => absorb(&mut emitter, &mut report, outcome)?,
            Err(error) => {
                let failure = super::failure(&mut report, error);
                caps.record(&mut emitter, &mut report, &mut worst, None, failure)?;
            }
        }
    } else {
        log.note(format!("searching for {query}"));
        let mut call = spider.search(&query);
        call.search_mut().country = country;
        if let Some(limit) = args.limit {
            call = call.limit(limit);
        }
        // The service keeps lists of results as well as pages.
        call.params_mut().cache = global.max_age.map(setup::no_older_than);
        match patiently(log, &spider, call.send()).await {
            Ok(outcome) => {
                report.attempts += outcome.attempts.len();
                report.cost += outcome.cost;
                report.thrift.wire_bytes += outcome.thrift.wire_bytes;
                let hosts = site.map_or_else(Vec::new, |one| channels::hosts(&one.channel));
                for entry in outcome.value.entries() {
                    let (bytes, tokens) = records::weight(entry);
                    report.thrift.approx_tokens_in += tokens;
                    let url = entry.url();
                    let host = url.as_ref().and_then(|url| url.host_str());
                    let there = |known: &String| channels::on_host(host.unwrap_or_default(), known);
                    if !hosts.is_empty() && !hosts.iter().any(there) {
                        continue;
                    }
                    let mut item = records::result(entry);
                    if let (Value::Object(fields), Some(site)) = (&mut item.value, site) {
                        fields.insert("channel".into(), json!(site.channel));
                        fields.insert("action".into(), json!(site.action));
                    }
                    report.served += 1;
                    report.thrift.returned_bytes += bytes;
                    report.thrift.approx_tokens_out += tokens;
                    emitter.write(item)?;
                }
                if report.served == 0 && !hosts.is_empty() {
                    let message = format!(
                        "the search found no page on {}. Other words may.",
                        hosts.join(" or ")
                    );
                    let failure = Failure::new(Code::Failed, message);
                    caps.record(&mut emitter, &mut report, &mut worst, None, failure)?;
                }
            }
            Err(error) => {
                let failure = super::failure(&mut report, error);
                caps.record(&mut emitter, &mut report, &mut worst, None, failure)?;
            }
        }
    }

    report.elapsed_ms = started.elapsed().as_millis() as u64;
    finish(&mut emitter, &report, &log, worst)
}
