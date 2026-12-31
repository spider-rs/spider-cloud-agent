//! Reading a known site by name, or by its link.
//!
//! `reach` adds no way of fetching. It turns a channel, an action and what the
//! caller typed into the scrape or the search that answers it, and then says
//! no when the page that came back is a wall. A site can answer 200 with a
//! sign-in page, and a caller that reads that as an article is worse off than
//! one that was told.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use url::Url;

use spider_cloud_agent::params::RequestMode;
use spider_cloud_agent::policy::budget::ASSUMED_MINIMUM_COST;
use spider_cloud_agent::response::{Body, Outcome, Page, PageResult, Pages};
use spider_cloud_agent::thrift::{approx_tokens, trim::truncate_to_tokens};
use spider_cloud_agent::{
    Budget, Credits, Error, HeuristicRouter, Need, RouteDecision, RouteInput, Router, Spider,
};

use crate::channels::{self, Action, Mode};
use crate::cli::{Format, Global, Ip, ReachArgs, SearchArgs, Targets};
use crate::commands::{close_caps, finish, Caps};
use crate::emit::{Emitter, Item};
use crate::exit::{Code, Failure, Run};
use crate::progress::Log;
use crate::readers::{self, Record};
use crate::records::{self, Report};
use crate::remote::{Options, Seen, Session};
use crate::setup::{self, pin};

/// How many links are read at a time.
const AT_ONCE: usize = 8;

/// The oldest stored copy of a page to take, in seconds. The service's own
/// limit is two days, which is no answer to what is on a front page now.
const FRESH: u64 = 600;

/// One link to read.
struct Job {
    action: Action,
    /// The page a person would open.
    page: Url,
    /// Where its content is read, which can be another address of the site.
    from: Url,
}

impl Job {
    /// In a session the page itself is what a person would see.
    fn new(action: Action, page: Url, way: Way) -> Run<Job> {
        let from = match way {
            Way::Service => action.source(&page).map_err(Failure::usage)?,
            Way::Mine | Way::SignedIn => page.clone(),
        };
        Ok(Job { action, page, from })
    }
}

/// Sends a plain request first to the pages the table marks as plain.
///
/// That is a first choice and not the caller's, so a site that refuses it is
/// still asked another way. Where the run has met refusals on the site, what it
/// learned from them says more than the table does. A page that is asked for
/// again got no answer that way, so then it is not the choice either.
struct PlainFirst {
    /// The plain pages, with whether each was asked for yet.
    pages: HashMap<Url, AtomicBool>,
    other: HeuristicRouter,
}

impl PlainFirst {
    fn of(jobs: &[Job]) -> PlainFirst {
        let plain = |job: &&Job| job.action.mode == Some(Mode::Http);
        PlainFirst {
            pages: jobs
                .iter()
                .filter(plain)
                .map(|job| (job.from.clone(), AtomicBool::new(false)))
                .collect(),
            other: HeuristicRouter::new(),
        }
    }
}

impl Router for PlainFirst {
    fn route(&self, input: &RouteInput<'_>) -> RouteDecision {
        let mut decision = self.other.route(input);
        let open = input.pins.mode.is_none() && decision.mode() == RequestMode::Smart;
        let asked = self.pages.get(input.url).filter(|_| open);
        if asked.is_some_and(|asked| !asked.swap(true, Ordering::Relaxed)) {
            decision.action.mode = RequestMode::Http;
        }
        decision
    }
}

/// Run what the words name.
pub async fn command(global: &Global, args: &ReachArgs, log: Log) -> Run<Code> {
    let way = Way::of(args);
    let most = args.limit.map_or(usize::MAX, |most| {
        usize::try_from(most).unwrap_or(usize::MAX)
    });
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] if args.urls_from.is_none() => list(global),
        ["channels"] => list(global),
        ["read", urls @ ..] => {
            let targets = Targets {
                urls: urls.iter().map(|one| (*one).to_string()).collect(),
                urls_from: args.urls_from.clone(),
            };
            let table = channels::all();
            let mut jobs = Vec::new();
            for url in setup::addresses(&targets)? {
                let action = channels::for_url(&table, &url)
                    .ok_or_else(|| Failure::new(Code::Failed, "the channel table is empty"))?;
                jobs.push(Job::new(action, url, way)?);
            }
            open(global, way, &jobs, most, log).await
        }
        _ if args.urls_from.is_some() => Err(Failure::usage(
            "--urls-from goes with reach read, which picks the channel from each link.",
        )),
        [channel, action, rest @ ..] => {
            let channel = channels::channel_name(channel);
            let found = channels::named(&channel, action).ok_or_else(|| unknown(&channel))?;
            let typed = rest.join(" ");
            if let Some(template) = &found.search {
                if way != Way::Service {
                    return Err(Failure::usage(format!(
                        "{channel} {action} is a web search that Spider runs, so --ip mine and --signed-in do not apply to it."
                    )));
                }
                if typed.trim().is_empty() {
                    return Err(Failure::usage(format!(
                        "{channel} {action} needs a query, such as {}",
                        found.example
                    )));
                }
                let query = SearchArgs {
                    query: vec![template.replace("{}", &typed)],
                    limit: args.limit,
                    fetch_pages: false,
                };
                return super::query::search(global, &query, Some(&found), log).await;
            }
            let page = found.address(&typed).map_err(Failure::usage)?;
            let found = match (channel.as_str(), *action) {
                ("web", "read") => channels::web(&channels::all(), &page).unwrap_or(found),
                _ => found,
            };
            open(global, way, &[Job::new(found, page, way)?], most, log).await
        }
        [one] => Err(unknown(&channels::channel_name(one))),
        [] => Err(Failure::usage("--urls-from goes with reach read.")),
    }
}

/// The failure for a channel or an action that is not in the table.
fn unknown(channel: &str) -> Failure {
    let actions: Vec<String> = channels::all()
        .into_iter()
        .filter(|one| one.channel == channel)
        .map(|one| one.action)
        .collect();
    if actions.is_empty() {
        Failure::usage(format!(
            "{channel} is not a channel. spider-agent reach channels lists them, and spider-agent reach read URL takes any link."
        ))
    } else {
        Failure::usage(format!("{channel} can: {}", actions.join(", ")))
    }
}

/// Write the table.
fn list(global: &Global) -> Run<Code> {
    let mut emitter = setup::emitter(global, Format::Text)?;
    for one in channels::all() {
        let status = if one.spider_ip { "works" } else { "not yet" };
        let line = format!(
            "{:<12} {:<11} {:<8} {}",
            one.channel, one.action, status, one.about
        );
        let mut value = json!({
            "type": "channel",
            "channel": one.channel,
            "action": one.action,
            "works": one.spider_ip,
            "about": one.about,
            "example": one.example,
        });
        noted(&mut value, &one);
        emitter.write(Item::structured(value).with_text(line, "txt"))?;
    }
    emitter.finish()?;
    Ok(Code::Ok)
}

/// How pages are reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// From Spider's addresses.
    Service,
    /// A session of its own that leaves from this computer.
    Mine,
    /// The session a person signed in to and shares.
    SignedIn,
}

impl Way {
    fn of(args: &ReachArgs) -> Way {
        match (args.signed_in, args.ip) {
            (true, _) => Way::SignedIn,
            (false, Ip::Mine) => Way::Mine,
            (false, Ip::Remote) => Way::Service,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Way::Service => "service",
            Way::Mine => "mine",
            Way::SignedIn => "signed_in",
        }
    }
}

/// Read each link the way that was asked for.
async fn open(global: &Global, way: Way, jobs: &[Job], most: usize, log: Log) -> Run<Code> {
    match way {
        Way::Service => read(global, jobs, most, log).await,
        Way::Mine | Way::SignedIn => {
            read_in_session(global, way, jobs, most < usize::MAX, log).await
        }
    }
}

/// Read one page in a browser session.
async fn in_session(way: Way, url: &Url, within: Duration) -> Run<Seen> {
    if way == Way::SignedIn {
        return crate::share::ask(url, within).await;
    }
    let options = Options {
        url: url.clone(),
        ip: Ip::Mine,
        private: true,
        grid: None,
    };
    let mut session = Session::open(&options).await?;
    let mut page = session.read(within).await;
    if page.is_err() && session.never_started() {
        session = Session::open(&options).await?;
        page = session.read(within).await;
    }
    session.close().await;
    page
}

/// Read each address in a remote browser, one page at a time.
///
/// The person's address is the one a site would slow down or block, so there
/// is no parallel version of this.
async fn read_in_session(
    global: &Global,
    way: Way,
    jobs: &[Job],
    limited: bool,
    log: Log,
) -> Run<Code> {
    // The caps are read from what a scrape reports, and a session reports
    // nothing until it is billed. Saying so beats a cap that does not hold.
    if global.budget.is_some() {
        return Err(Failure::usage(
            "--budget does not cover browser sessions yet, so it cannot go with --ip mine or --signed-in. --timeout caps each page once it starts to load, and --wall caps the run.",
        ));
    }
    // A session hands over the page's text, which does not say where an entry
    // of a list ends.
    if limited {
        return Err(Failure::usage(
            "--limit counts the entries of a list, and a browser session reads a page as text, so it cannot go with --ip mine or --signed-in. --max-tokens caps the text.",
        ));
    }
    let within = global
        .timeout
        .map_or(super::watch::READ_WITHIN, Duration::from_secs);
    let mut emitter = setup::emitter(global, Format::Text)?;
    let mut report = Report {
        targets: jobs.len(),
        ..Report::default()
    };
    let started = Instant::now();
    let caps = Caps::new(global, started, None);
    let mut worst = None;
    if way == Way::Mine {
        log.note("the sites will see this computer's address");
    }
    let mut stopped = None;
    for job in jobs {
        let (action, url) = (&job.action, &job.page);
        let left = global
            .wall
            .map(|cap| Duration::from_secs(cap).saturating_sub(started.elapsed()));
        if left.is_some_and(|left| left.is_zero()) {
            stopped = Some("time");
            break;
        }
        let within = left.map_or(within, |left| left.min(within));
        report.attempts += 1;
        // Without its script the page has something else on it.
        let page = if action.script.is_some() {
            Err(Failure::usage(format!(
                "{} {} works without --ip mine or --signed-in only.",
                action.channel, action.action
            )))
        } else {
            let page = in_session(way, url, within);
            match left {
                None => page.await,
                Some(left) => match tokio::time::timeout(left, page).await {
                    Ok(page) => page,
                    Err(_) => {
                        stopped = Some("time");
                        break;
                    }
                },
            }
        };
        let failure = match page {
            Ok(page) => match action.wall(&page.text) {
                None => {
                    report.served += 1;
                    emitter.write(from_session(way, action, url, page, global.max_tokens))?;
                    continue;
                }
                Some(reason) => Failure::new(Code::Refused, format!("{url}: {reason}")),
            },
            Err(failure) => failure,
        };
        if caps.record(&mut emitter, &mut report, &mut worst, Some(url), failure)? {
            break;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    close_caps(&mut report, stopped, &mut worst);
    finish(&mut emitter, &report, &log, worst)
}

/// The record for a page read in a session.
fn from_session(
    way: Way,
    action: &Action,
    url: &Url,
    mut page: Seen,
    tokens: Option<usize>,
) -> Item {
    if let Some(tokens) = tokens {
        page.text = truncate_to_tokens(&page.text, tokens).0;
    }
    Item::structured(json!({
        "type": "page",
        "url": page.url,
        "title": page.title,
        "channel": action.channel,
        "action": action.action,
        "session": way.label(),
        "body": page.text,
    }))
    .with_url(url.clone())
    .with_text(page.text, "txt")
}

/// Why no more links go out.
#[derive(Debug, Clone, Copy)]
enum Halt {
    /// A cap the caller set is spent.
    Cap(&'static str),
    /// Every link after this one would fail the same way.
    Failure,
}

/// Read each link the way its channel is read, a few at a time.
///
/// The answers are written in the order the links came in. Once a cap is
/// spent, the key is refused or an answer cannot be written, no more links go
/// out. The ones on their way are still waited for, because they can cost
/// credits and the report counts those.
async fn read(global: &Global, jobs: &[Job], most: usize, log: Log) -> Run<Code> {
    let plain = PlainFirst::of(jobs);
    let spider = setup::scrape_client_with(global, log, |builder| builder.router(plain))?;
    let mut emitter = setup::emitter(global, Format::Text)?;
    let mut report = Report {
        targets: jobs.len(),
        ..Report::default()
    };
    let started = Instant::now();
    let caps = Caps::new(global, started, spider.run_budget());
    // Links on their way together can pass a budget together, and a caller
    // with no account is served one page at a time.
    let at_once = if global.budget.is_some() || !spider.raw().has_key() {
        1
    } else {
        AT_ONCE
    };
    let text = emitter.format() == Format::Text;
    let shape = Shape {
        most,
        tokens: global.max_tokens,
        brief: text || crate::session::active(),
    };
    let halt = Cell::new(None);
    let mut replies = stream::iter(jobs)
        .map(|job| send(global, &spider, &caps, &halt, job, log))
        .buffered(at_once);
    let mut worst: Option<Failure> = None;
    let mut told: Vec<&str> = Vec::new();

    let ended = async {
        for job in jobs {
            let Some(reply) = replies.next().await else {
                break;
            };
            let served = report.served;
            let failure = match reply? {
                Some(Ok(reply)) => {
                    let refused = take(&mut emitter, &mut report, job, reply.outcome, shape)?;
                    refused.map(|first| reply.again.unwrap_or(first))
                }
                Some(Err(error)) => Some(super::failure(&mut report, error)),
                // Known before the call, which would have cost credits.
                None if !job.action.spider_ip => {
                    Some(Failure::new(Code::Refused, closed(&job.action)))
                }
                None => None,
            };
            if let Some(failure) = failure {
                // The links on their way when a key is refused all come back
                // saying so, and once is enough.
                let ended = matches!(halt.get(), Some(Halt::Failure));
                let held = worst.as_ref().filter(|_| ended);
                if held.is_some_and(|held| held.message == failure.message) {
                    continue;
                }
                let page = Some(&job.page);
                if caps.record(&mut emitter, &mut report, &mut worst, page, failure)? {
                    halt.set(halt.get().or(Some(Halt::Failure)));
                }
            }
            let note = job.action.note.as_deref();
            let note = note.filter(|note| text && report.served > served && !told.contains(note));
            if let Some(note) = note {
                log.say(note);
                told.push(note);
            }
        }
        Ok::<(), Failure>(())
    }
    .await;
    if let Err(failure) = ended {
        // Nobody is reading any more, so nothing is waited for.
        if failure.is_silent() {
            return Err(failure);
        }
        halt.set(Some(Halt::Failure));
        while let Some(reply) = replies.next().await {
            match reply {
                Ok(Some(Ok(Reply { outcome, .. }))) => {
                    report.attempts += outcome.attempts.len();
                    report.cost += outcome.cost;
                }
                Ok(Some(Err(error))) => {
                    super::failure(&mut report, error);
                }
                Ok(None) | Err(_) => {}
            }
        }
        report.elapsed_ms = started.elapsed().as_millis() as u64;
        if report.attempts > 0 {
            log.say(report.line());
        }
        return Err(failure);
    }

    report.elapsed_ms = started.elapsed().as_millis() as u64;
    let stopped = match halt.get() {
        Some(Halt::Cap(reason)) => Some(reason),
        Some(Halt::Failure) | None => None,
    };
    close_caps(&mut report, stopped, &mut worst);
    finish(&mut emitter, &report, &log, worst)
}

/// Write what came back for one link, or say why it is not an answer.
fn take(
    emitter: &mut Emitter,
    report: &mut Report,
    job: &Job,
    outcome: Outcome<Pages>,
    shape: Shape,
) -> Run<Option<Failure>> {
    let action = &job.action;
    report.attempts += outcome.attempts.len();
    report.cost += outcome.cost;
    let mut thrift = outcome.thrift;
    let pages = outcome.value.0;
    let mut refusal = pages
        .is_empty()
        .then(|| "the page came back empty".to_string());
    for result in pages {
        match result {
            PageResult::Ok(page) => {
                // The report counted the page as it came, and what is handed
                // over is written here.
                let came = page.text().unwrap_or_default();
                let (bytes, tokens) = (&mut thrift.returned_bytes, &mut thrift.approx_tokens_out);
                *bytes = bytes.saturating_sub(came.len());
                *tokens = tokens.saturating_sub(approx_tokens(came));
                match answer(job, &page, shape) {
                    Ok(mut item) => {
                        let said = item.text.as_deref().unwrap_or_default();
                        *bytes += said.len();
                        *tokens += approx_tokens(said);
                        noted(&mut item.value, action);
                        report.served += 1;
                        emitter.write(placed(item, job))?;
                    }
                    Err(reason) => refusal = Some(reason),
                }
            }
            PageResult::Failed(failed) => {
                report.refused += 1;
                emitter.write(placed(records::failed(&failed), job))?;
            }
        }
    }
    report.add_thrift(&thrift);
    Ok(refusal.map(|reason| Failure::new(Code::Refused, format!("{}: {reason}", job.page))))
}

/// Read one link, or nothing when its site is known not to load or the run is
/// over.
async fn send(
    global: &Global,
    spider: &Spider,
    caps: &Caps,
    halt: &Cell<Option<Halt>>,
    job: &Job,
    log: Log,
) -> Run<Option<Result<Reply, Error>>> {
    let action = &job.action;
    if !action.spider_ip || halt.get().is_some() {
        return Ok(None);
    }
    if let Some(reason) = caps.spent() {
        halt.set(Some(Halt::Cap(reason)));
        return Ok(None);
    }
    log.note(format!(
        "reading {} as {} {}",
        job.from, action.channel, action.action
    ));
    let began = Instant::now();
    let budget = caps.budget(global);
    let mut first = match ask(global, spider, budget, job, false).await? {
        Ok(first) => first,
        Err(error) => return Ok(Some(Err(error))),
    };
    let mut failed = None;
    let lost = first.value.0.iter().any(|one| match one {
        PageResult::Ok(page) if action.wants_metadata() => {
            let said = described(action, &stated(page));
            !said.is_ok_and(|text| action.wall(&text).is_none())
        }
        PageResult::Ok(page) => {
            let text = page.text().unwrap_or_default();
            action.turned_away(text) && action.elsewhere(text, &job.from).is_none()
        }
        PageResult::Failed(_) => false,
    });
    // The run can have ended while this page was on its way.
    let again = lost && halt.get().is_none() && caps.spent().is_none();
    let made = first.attempts.len();
    let left = again.then(|| left(budget, made, first.cost, began.elapsed()));
    if let Some(left) = left.flatten() {
        log.note("the page came back without its answer, so it is asked for once more");
        let second = ask(global, spider, left, job, true).await?;
        let (attempts, cost) = match &second {
            Ok(second) => (second.attempts.as_slice(), second.cost),
            Err(error) => (error.attempts(), error.spent()),
        };
        first.attempts.extend_from_slice(attempts);
        first.cost += cost;
        match second {
            Ok(second) => {
                let (before, now) = (&mut first.thrift, second.thrift);
                before.wire_bytes += now.wire_bytes;
                before.approx_tokens_in += now.approx_tokens_in;
                before.returned_bytes = now.returned_bytes;
                before.approx_tokens_out = now.approx_tokens_out;
                first.value = second.value;
            }
            // The first answer says what became of the link, unless this call
            // did not get as far as the site. A cap that ended it still ends
            // the run.
            Err(error) => {
                let failure = Failure::from(error.into_cause());
                let reason = caps.stopped_by(&failure);
                halt.set(halt.get().or(reason.map(Halt::Cap)));
                let short = failure.cap.is_none() && failure.code != Code::Refused;
                failed = short.then_some(failure);
            }
        }
    }
    Ok(Some(Ok(Reply {
        outcome: first,
        again: failed,
    })))
}

/// What came back for one link.
struct Reply {
    outcome: Outcome<Pages>,
    /// What went wrong when a page without its answer was asked for again, if
    /// that was not the site's doing.
    again: Option<Failure>,
}

/// What a page may still spend after its first answer, or nothing when that
/// answer took all of it. The caps are on the page, and not on each time it is
/// asked for.
fn left(mut budget: Budget, made: usize, cost: Credits, took: Duration) -> Option<Budget> {
    let made = u8::try_from(made).unwrap_or(u8::MAX);
    budget.attempts = budget.attempts.saturating_sub(made);
    budget.wall = budget.wall.map(|wall| wall.saturating_sub(took));
    if let Some(cap) = &mut budget.per_page_credits {
        *cap = Credits::new(cap.get() - cost.get());
        if *cap < ASSUMED_MINIMUM_COST {
            return None;
        }
    }
    let time = budget.wall.is_none_or(|wall| !wall.is_zero());
    (time && budget.attempts > 0).then_some(budget)
}

/// Ask for one page the way its action reads it. When it is asked for again the
/// service loads it, because a stored copy could be the one without an answer.
async fn ask(
    global: &Global,
    spider: &Spider,
    budget: Budget,
    job: &Job,
    again: bool,
) -> Run<Result<Outcome<Pages>, Error>> {
    let action = &job.action;
    let need = if action.wants_metadata() {
        Need::Metadata
    } else if action.has_records() {
        Need::Raw
    } else {
        Need::Markdown
    };
    let whole = matches!(need, Need::Markdown);
    let mut call = spider.scrape(job.from.clone()).need(need).budget(budget);
    call.params_mut().cache = Some(setup::no_older_than(FRESH));
    if whole {
        // Asked for the article, the service leaves out what does not look
        // like one: the comments of an issue, and the headings of a page of
        // documentation. The price is the same either way.
        call.params_mut().readability = Some(false);
        call.params_mut().clean_html = Some(false);
    }
    if let Some(cookies) = &action.cookies {
        call.params_mut().cookies = Some(cookies.clone());
    }
    let mut call = pin!(call, global, links);
    if again {
        call.params_mut().cache = Some(setup::no_older_than(0));
    }
    if let Some(script) = action.script {
        // Any other mode could hand back the page without running it.
        call = call.mode(RequestMode::Browser);
        let script = script.source().to_string();
        call.params_mut().execution_scripts = Some([("/".to_string(), script)].into());
    }
    // The cap is on what is handed over. Cut at the source, a page would lose
    // the part its facts are in, and a long one could pass for a short check.
    call = call.max_tokens(usize::MAX);
    Ok(call.send_all().await)
}

/// What to say about a site that does not load yet.
fn closed(action: &Action) -> String {
    let works: Vec<String> = channels::all()
        .into_iter()
        .filter(|one| one.channel == action.channel && one.spider_ip)
        .map(|one| one.action)
        .collect();
    let works = if works.is_empty() {
        String::new()
    } else {
        format!(
            " What works there is spider-agent reach {} with {}.",
            action.channel,
            works.join(", ")
        )
    };
    let sign_in = action
        .sign_in
        .as_deref()
        .map(|page| {
            format!(
                " A person with an account can try it signed in: run spider-agent watch {page} --share --ip mine in a terminal, sign in, press Ctrl-G, then read the link again with --signed-in."
            )
        })
        .unwrap_or_default();
    format!(
        "{} {} does not load through Spider yet, so nothing was sent and nothing was spent.{works}{sign_in}",
        action.channel, action.action
    )
}

/// What of an answer is handed over.
#[derive(Debug, Clone, Copy)]
struct Shape {
    /// The most entries of a list.
    most: usize,
    /// The most tokens.
    tokens: Option<usize>,
    /// Whether an entry whose link has the rest is cut short. A person and an
    /// agent read every word of a list, and a program that asked for JSON does
    /// not.
    brief: bool,
}

/// What a page states about itself in its head.
fn stated(page: &Page) -> Value {
    page.metadata
        .as_ref()
        .and_then(|found| serde_json::to_value(found).ok())
        .unwrap_or(Value::Null)
}

/// The record for a page, or why it is not an answer.
fn answer(job: &Job, page: &Page, shape: Shape) -> Result<Item, String> {
    let action = &job.action;
    let mut item = records::page(page);
    let text = match &page.body {
        Body::Empty => "",
        _ => page.text().unwrap_or_default(),
    };
    let mut set = |name: &str, value: Value| {
        if let Value::Object(fields) = &mut item.value {
            fields.insert(name.to_string(), value);
        }
    };
    if action.has_records() {
        if let Some(reason) = action.elsewhere(text, &job.from) {
            return Err(reason);
        }
        let mut found = action.records(text, shape.most);
        if found.is_empty() {
            let Some(said) = action.nothing(text) else {
                return Err(action.missing(text).to_string());
            };
            set("content", json!("records"));
            set("body", Value::Null);
            set("records", json!([]));
            set("note", json!(said));
            return Ok(item.with_text(said.to_string(), "txt"));
        }
        if shape.brief {
            readers::shorten(&mut found);
        }
        let cut = shape
            .tokens
            .map_or(0, |tokens| readers::fit(&mut found, tokens));
        let mut text = readers::written(&found);
        // One form of it, because an agent pays for each.
        set("content", json!("records"));
        set("body", Value::Null);
        set("records", found.iter().map(Record::json).collect());
        if cut > 0 {
            set("left_out", json!(cut));
            text.push_str(&format!("\n\n...[{cut} more left out]"));
        }
        return Ok(item.with_text(text, "txt"));
    }
    if action.wants_metadata() {
        let metadata = stated(page);
        let mut text = described(action, &metadata)?;
        if let Some(reason) = action.wall(&text) {
            return Err(reason.to_string());
        }
        if let Some(tokens) = shape.tokens {
            text = truncate_to_tokens(&text, tokens).0;
        }
        set("content", json!("text"));
        set("body", json!(text));
        if metadata.is_object() {
            set("metadata", metadata);
        }
        return Ok(item.with_text(text, "txt"));
    }
    if let Some(reason) = action.wall(text).or_else(|| action.unproven(text)) {
        return Err(reason.to_string());
    }
    let text = action.begun(text);
    let lean = action.leaned(&text);
    let text = action.listed(lean.as_deref().unwrap_or(&text), shape.most);
    let text = shape.tokens.map_or_else(
        || text.to_string(),
        |tokens| truncate_to_tokens(text, tokens).0,
    );
    set("body", json!(text));
    Ok(item.with_text(text, "md"))
}

/// Add what the answer leaves out, unless it says something of its own.
fn noted(value: &mut Value, action: &Action) {
    if let (Value::Object(fields), Some(note)) = (value, &action.note) {
        fields.entry("note").or_insert_with(|| json!(note));
    }
}

/// Say which link an answer is for, and where it was read when that is
/// somewhere else. The table can name another address, and a site can send a
/// link on to one.
fn placed(mut item: Item, job: &Job) -> Item {
    if let Value::Object(fields) = &mut item.value {
        fields.insert("channel".to_string(), json!(job.action.channel));
        fields.insert("action".to_string(), json!(job.action.action));
        let page = job.page.as_str();
        let from = fields.insert("url".to_string(), json!(page));
        let from = from.as_ref().and_then(Value::as_str);
        let same = |from: &str| from.trim_end_matches('/') == page.trim_end_matches('/');
        if let Some(from) = from.filter(|from| !same(from)) {
            fields.insert("read_from".to_string(), json!(from));
        }
    }
    item.with_url(job.page.clone())
}

/// The part of the metadata that answers the action.
fn described(action: &Action, metadata: &Value) -> Result<String, String> {
    let field = |name: &str| {
        metadata.get(name).and_then(|value| match value {
            Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
            Value::Null | Value::String(_) => None,
            other => Some(other.to_string()),
        })
    };
    if let Some(needed) = action.needs.as_deref().filter(|name| field(name).is_none()) {
        return Err(format!("the page came back without its {needed}"));
    }
    let parts: Vec<String> = ["title", "description"]
        .into_iter()
        .filter_map(field)
        .collect();
    Ok(parts.join("\n\n"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn metadata_without_the_field_it_is_read_for_is_no_answer() {
        let action = channels::named("bilibili", "video").unwrap();
        let without = json!({ "description": "D" });
        assert!(described(&action, &without).unwrap_err().contains("title"));
        let with = json!({ "title": "T", "description": "D" });
        assert_eq!(described(&action, &with).unwrap(), "T\n\nD");
    }

    #[test]
    fn a_page_asked_for_again_has_what_its_first_answer_left() {
        let minutes = |count: u64| Duration::from_secs(count * 60);
        let after = |budget: Budget, made: usize, cost: f64, took: u64| {
            left(budget, made, Credits::new(cost), minutes(took))
        };
        let whole = Budget::default();
        let rest = after(whole, 2, 1.0, 10).unwrap();
        assert_eq!((rest.attempts, rest.wall), (3, Some(minutes(5))));
        assert!(after(whole, 5, 1.0, 1).is_none());
        assert!(after(whole, 1, 1.0, 15).is_none());
        assert!(after(whole.without_wall(), 1, 1.0, 99).is_some());
        let capped = whole.with_per_page_credits(Credits::new(3.0));
        let rest = after(capped, 1, 1.0, 1).unwrap();
        assert_eq!(rest.per_page_credits, Some(Credits::new(2.0)));
        assert!(after(capped, 1, 2.95, 1).is_none());
    }

    #[test]
    fn a_site_that_does_not_load_says_so_and_names_what_does() {
        let thread = closed(&channels::named("reddit", "thread").unwrap());
        assert!(
            thread.contains("reach reddit with comment, post, subreddit, search."),
            "{thread}"
        );
        assert!(thread.contains("--signed-in"));
        let profile = closed(&channels::named("x", "profile").unwrap());
        assert!(profile.contains("reach x with post, search."), "{profile}");
        // X shows a blank page even to a person, so there is nowhere to sign in.
        assert!(!profile.contains("--signed-in"));
    }

    #[test]
    fn signed_in_is_its_own_way_and_not_the_default() {
        use clap::Parser;
        let way = |words: &[&str]| {
            let line = ["spider-agent", "reach", "read", "https://example.org"];
            match crate::cli::Cli::try_parse_from(line.iter().chain(words)) {
                Ok(cli) => match cli.command {
                    Some(crate::cli::Command::Reach(args)) => Some(Way::of(&args)),
                    _ => None,
                },
                Err(_) => None,
            }
        };
        assert_eq!(way(&[]), Some(Way::Service));
        assert_eq!(way(&["--ip", "mine"]), Some(Way::Mine));
        assert_eq!(way(&["--signed-in"]), Some(Way::SignedIn));
        assert_eq!(way(&["--signed-in", "--ip", "mine"]), None);
    }

    #[test]
    fn an_unknown_name_lists_what_the_channel_can_do() {
        assert!(unknown("github").message.contains("issues"));
        assert!(unknown("nowhere").message.contains("not a channel"));
    }
}
