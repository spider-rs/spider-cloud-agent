//! Reading a known site by name, or by its link.
//!
//! `reach` adds no way of fetching. It turns a channel, an action and what the
//! caller typed into the scrape or the search that answers it, and then says
//! no when the page that came back is a wall. A site can answer 200 with a
//! sign-in page, and a caller that reads that as an article is worse off than
//! one that was told.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use url::Url;

use spider_cloud_agent::params::{RequestMode, Timeout, WaitFor};
use spider_cloud_agent::policy::{
    default_rules, Decision, Policy, Rule, Trigger, ASSUMED_MINIMUM_COST,
};
use spider_cloud_agent::response::{Body, Outcome, Page, PageResult, Pages};
use spider_cloud_agent::thrift::{approx_tokens, trim::truncate_to_tokens};
use spider_cloud_agent::{
    Attempt, Budget, BudgetKind, Credits, Error, HeuristicRouter, Need, PageClass, PageStatus,
    RouteDecision, RouteInput, Router, SiteMemory, Spider,
};

use crate::channels::{self, Action, Mode, Raw};
use crate::cli::{Format, Global, Ip, ReachArgs, SearchArgs, Targets};
use crate::commands::{close_caps, finish, Caps};
use crate::emit::{harmless, Emitter, Item};
use crate::exit::{out_of_attempts, Code, Failure, Run};
use crate::progress::{patiently, Log};
use crate::readers::{self, Reader, Record};
use crate::records::{self, Report};
use crate::remote::{Options, Seen, Session};
use crate::setup::{self, pin};

/// How many links are read at a time.
const AT_ONCE: usize = 8;

/// The oldest stored copy of a page to take, in seconds. The service's own
/// limit is two days, which is no answer to what is on a front page now.
const FRESH: u64 = 600;

/// How long a browser waits for the part of a page that its site shows last.
const DRAWN: Timeout = Timeout::from_secs(15);

/// How many pages are read after a shared link, because one can lead to
/// another: a link on X to one that Reddit's app made.
const HOPS: usize = 3;

/// How long an answer may take for a page that loads only sometimes to be
/// asked for again. Each try can take a minute, and a coding agent's shell
/// often stops a command after two.
const QUICK: Duration = Duration::from_secs(40);

/// What to say about a shared link that leads nowhere.
const NOWHERE: &str = "the link did not say where it leads. It may be old or mistyped, or its site may have turned the request away";

/// One link to read.
#[derive(Clone)]
struct Job {
    action: Action,
    /// The link that was given.
    page: Url,
    /// Where its content is read, which can be another address of the site.
    from: Url,
    /// Whether it is a shared link, which is opened to see where it leads.
    shared: bool,
    /// The page a shared link led to.
    to: Option<Url>,
    /// The file its page names for what was asked for, or a place its long text
    /// can be, and what the page says about it. It is asked for after the page.
    file: Option<(Url, Record)>,
    /// What is in the files that its page has and leaves out.
    parts: Vec<(Url, String)>,
}

impl Job {
    /// The job for a link, with the action that reads it. One that a site sends
    /// its visitors out through stands for the page it goes to.
    fn of(table: &[Action], link: Url, way: Way) -> Run<Job> {
        let to = channels::way_out(&link);
        let page = to.as_ref().unwrap_or(&link).clone();
        let action = channels::for_url(table, &page)
            .ok_or_else(|| Failure::new(Code::Failed, "the channel table is empty"))?;
        let job = Job::new(action, page, way)?;
        Ok(match to {
            Some(_) => Job {
                page: link,
                to,
                ..job
            },
            None => job,
        })
    }

    /// In a session the page itself is what a person would see, wherever the
    /// link leads.
    fn new(action: Action, page: Url, way: Way) -> Run<Job> {
        let service = way == Way::Service;
        let from = if service {
            action.source(&page).map_err(Failure::usage)?
        } else {
            page.clone()
        };
        Ok(Job {
            shared: service && action.shares(&page),
            to: None,
            file: None,
            parts: Vec::new(),
            action,
            page,
            from,
        })
    }

    /// What a browser session opens for it.
    fn opens(&self) -> &Url {
        self.to.as_ref().unwrap_or(&self.page)
    }

    /// The jobs for the files with what its page does not say: the one it names
    /// for what was asked for, the places its long text can be, or the ones it
    /// leaves out.
    fn in_files(&self, page: &str, most: usize) -> Vec<Job> {
        let reader = self.action.reader;
        let named = reader.and_then(|reader| reader.file(page));
        let parts = reader.map(|reader| reader.left_out(page, most, self.opens()));
        let parts = parts
            .into_iter()
            .flatten()
            .map(|at| (at, Record::default()));
        let files = named.into_iter().chain(self.action.readmes(page));
        let files = files.chain(parts);
        let job = |file| Job {
            action: self.action.clone(),
            page: self.page.clone(),
            from: self.from.clone(),
            shared: false,
            to: self.to.clone(),
            file: Some(file),
            parts: Vec::new(),
        };
        files.map(job).collect()
    }

    /// What its answer is written in, when that is a file handed over as it came.
    /// A PDF is not one: the service reads it and gives its text.
    fn raw(&self) -> Option<Raw> {
        // Nothing says what that one is, and the service reads either.
        let name = self.name()?;
        let end = name.rsplit('.').next().unwrap_or_default();
        self.action.raw.filter(|_| !end.eq_ignore_ascii_case("pdf"))
    }

    /// What the file is called that it is for, or the one that its page names.
    /// Google Drive's address of one does not say, so that has it after the `#`.
    fn name(&self) -> Option<&str> {
        let at = self.file.as_ref().map_or(&self.from, |(at, _)| at);
        if in_drive(at) {
            return at.fragment();
        }
        at.path_segments()?.next_back()
    }

    /// The lines that its link points to. What a short link leads to can say
    /// that, and so can the link.
    fn mark(&self) -> &str {
        let marks = self.to.iter().chain([&self.page]).filter_map(Url::fragment);
        let points = |mark: &&str| {
            let line = mark.strip_prefix('L');
            line.is_some_and(|line| line.starts_with(|one: char| one.is_ascii_digit()))
        };
        marks.into_iter().find(points).unwrap_or_default()
    }

    /// Whether its link asks for a file as it is, as GitHub's can.
    fn asks_plain(&self) -> bool {
        let mut links = self.to.iter().chain([&self.page]);
        links.any(|link| link.query_pairs().any(|(name, _)| name == "plain"))
    }

    /// The link that gives the file of a notebook as it is.
    fn plain_link(&self) -> Url {
        // Colab's link to a file on GitHub has no place for that.
        let painted = self.action.channel == "github" && self.action.painted;
        let mut link = match &self.to {
            _ if painted => {
                let mut file = self.from.clone();
                file.set_query(None);
                file
            }
            Some(to) if !in_drive(to) => to.clone(),
            _ => self.page.clone(),
        };
        link.set_fragment(None);
        link.query_pairs_mut().append_pair("plain", "1");
        link
    }

    /// Whether its page is a file or the facts of a site, which say nothing
    /// of whether the pages around it need a browser.
    fn is_data(&self) -> bool {
        !self.shared && (self.raw().is_some() || self.file.is_some())
    }

    /// Whether it is for a long text that the facts are an answer without.
    fn is_spare(&self) -> bool {
        self.file.is_some() && !self.action.readme.is_empty()
    }

    /// Whether it is for one of the files that a page has and leaves out.
    fn is_part(&self) -> bool {
        self.file.is_some() && self.action.reader.is_some_and(Reader::leaves_out)
    }

    /// Whether a page came back without what it was asked for, in a way that
    /// asking once more can change.
    fn lost(&self, table: &[Action], came: &PageResult) -> bool {
        if self.shared {
            let came = Came::of(came);
            // A page that is not there will not be a moment later either.
            let open = came.refused.is_none_or(|by| by.class().is_retryable());
            // Google says the same of a file every time.
            let google = self.action.channel == "googledocs";
            let told = channels::drive_file(came.url, came.text).is_some()
                || (google && channels::asks_first(table, came.url));
            return open && !told && self.opened(table, &came).is_none();
        }
        let page = match came {
            PageResult::Ok(page) => page,
            // Only a page on GitLab is taken when it is refused, and at its
            // sign-in page that is the answer.
            PageResult::Failed(page) => return !channels::asks_first(table, &page.url),
        };
        if self.is_spare() || self.is_part() {
            return false;
        }
        let action = &self.action;
        let text = page.text().unwrap_or_default();
        if action.wants_metadata() {
            let said = described(action, &stated(page));
            !said.is_ok_and(|text| action.wall(&text).is_none())
        } else {
            action.turned_away(text)
                && action.elsewhere(text, &self.from).is_none()
                && !channels::gitlab_asks(text)
        }
    }

    /// Whether the page is worth another try, after one that took this long.
    /// What takes GitLab as long as that is a refusal.
    fn again_after(&self, table: &[Action], took: Duration) -> bool {
        let loads = self.action.spider_ip && !channels::on_gitlab(table, &self.from);
        loads || took < QUICK
    }

    /// What a shared link stands for, from the page it was opened to, and
    /// whether that page has the answer in it already.
    fn opened(&self, table: &[Action], came: &Came) -> Option<(Job, bool)> {
        let Came { url, text, refused } = *came;
        let facts = |action: &Action| {
            if refused.is_some() || !action.has_records() {
                Vec::new()
            } else {
                action.records(text, 1)
            }
        };
        let next = |action: Action, from: Url, to: Option<Url>, here: bool| {
            let job = Job {
                shared: !here && action.shares(&from),
                page: self.page.clone(),
                action,
                from,
                to,
                file: None,
                parts: Vec::new(),
            };
            (job, here)
        };
        let lead = channels::lead(table, &self.action, &self.from, url, text);
        // A browser does not say where it went, and then only the page does.
        // Many a site states the same kind of facts about its pages, so this
        // one has to be known to be on the channel that the link is for.
        let found = facts(&self.action);
        let stated = found.first().and_then(Record::url);
        // A site can answer at another form of the same short link, and then
        // the page says more than its address.
        let led = lead.as_ref().map(|(_, to)| to);
        let whole = led.filter(|to| !self.action.shares(to));
        let page = whole.or(stated.as_ref()).or(led).cloned();
        let place = page.as_ref().unwrap_or(url);
        let one = channels::for_url(table, place).filter(|one| !one.shares(place));
        if !found.is_empty() && one.is_some_and(|one| one.channel == self.action.channel) {
            let from = page.as_ref().unwrap_or(&self.from).clone();
            return Some(next(self.action.clone(), from, page, true));
        }
        let (action, page) = lead?;
        // What is said in a video is not what its link alone asks for.
        let action = if self.action.in_parts() && self.action.reads(&page) {
            self.action.clone()
        } else {
            action
        };
        let from = action.source(&page).ok()?;
        // A page that says it has no answer has told all it can, and so has one
        // that names the file with it.
        let told = |reader: Reader| refused.is_none() && reader.answered(text) == Some(true);
        let has = !facts(&action).is_empty() || action.reader.is_some_and(told);
        let here = has && action.elsewhere(text, &from).is_none();
        Some(next(action, from, Some(page), here))
    }
}

/// What came back for a link: the address it was found at, what it says, and
/// the status its site refused it with, when it did.
struct Came<'a> {
    url: &'a Url,
    text: &'a str,
    refused: Option<PageStatus>,
}

impl<'a> Came<'a> {
    fn of(page: &'a PageResult) -> Came<'a> {
        let (url, text, refused) = match page {
            PageResult::Ok(page) => (&page.url, page.text(), None),
            PageResult::Failed(page) => (&page.url, page.text(), Some(page.status)),
        };
        let text = text.unwrap_or_default();
        Came { url, text, refused }
    }
}

/// Whether an address is one that Google Drive hands a file over at.
fn in_drive(at: &Url) -> bool {
    at.host_str() == Some("drive.usercontent.google.com")
}

/// The ways a site refuses a page for good.
const REFUSED: [PageClass; 5] = [
    PageClass::BadRequest,
    PageClass::NeedsLogin,
    PageClass::Blocked,
    PageClass::NotFound,
    PageClass::Other,
];

/// The ways it refuses one for now.
const BUSY: [PageClass; 2] = [PageClass::TargetRateLimited, PageClass::ServerError];

/// The policy for a shared link, which is opened to see where it leads. A page
/// that came back blank or refused the request can say that as well, whatever
/// it refused it with, and a heavier request for it takes up to a minute. What
/// is not among these gets what any other page does, such as a pause.
fn opening(refused: &[PageClass]) -> Policy {
    let enough = refused.iter().copied().map(Trigger::Page);
    taking(enough.chain([Trigger::EmptyContent]))
}

/// The policy that takes what came back as these, and does not ask for it
/// another way.
fn taking(enough: impl Iterator<Item = Trigger>) -> Policy {
    let enough = enough.map(|one| Rule::new(one, Decision::Accept));
    Policy::standard().with_rules(enough.chain(default_rules()).collect())
}

/// The ways GitLab refuses a page that can turn out to be its sign-in page.
const CLOSED: [PageClass; 2] = [PageClass::Blocked, PageClass::ServerError];

/// Sends a plain request first to the pages the table marks as plain.
///
/// That is a first choice and not the caller's, so a site that refuses it is
/// still asked another way. Where the run has met refusals on the site, what it
/// learned from them says more of a page than the table does. It says nothing of
/// a file or of a site's own data, which a browser has no more of. A page that
/// is asked for again got no answer that way, so then it is not the choice
/// either.
struct PlainFirst {
    pages: HashMap<Url, First>,
    led: Led,
    other: HeuristicRouter,
}

/// A page that gets a plain request first.
struct First {
    kind: Kind,
    /// Whether it was asked for yet.
    asked: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Page,
    /// Data that a site keeps for programs.
    Facts,
    File,
}

impl First {
    fn of(job: &Job) -> First {
        let kind = if job.shared {
            Kind::Page
        } else if job.raw().is_some() {
            Kind::File
        } else if job.action.rows.is_empty() {
            Kind::Page
        } else {
            Kind::Facts
        };
        First {
            kind,
            asked: AtomicBool::new(false),
        }
    }
}

/// The same for the plain pages that shared links lead to. Each takes a place
/// once it is known.
type Led = Arc<[OnceLock<(Url, First)>]>;

/// Whether a plain request is tried first. It is all a shared link needs.
fn plain(job: &Job) -> bool {
    job.shared || job.action.mode == Some(Mode::Http)
}

impl PlainFirst {
    fn of(jobs: &[Job]) -> PlainFirst {
        let shared = jobs.iter().filter(|job| job.shared).count();
        PlainFirst {
            pages: jobs
                .iter()
                .filter(|job| plain(job))
                .map(|job| (job.from.clone(), First::of(job)))
                .collect(),
            led: (0..shared * HOPS).map(|_| OnceLock::new()).collect(),
            other: HeuristicRouter::new(),
        }
    }
}

impl Router for PlainFirst {
    fn route(&self, input: &RouteInput<'_>) -> RouteDecision {
        let mut decision = self.other.route(input);
        let led = || {
            let mut known = self.led.iter().filter_map(OnceLock::get);
            known
                .find(|(url, _)| url == input.url)
                .map(|(_, first)| first)
        };
        let first = self.pages.get(input.url).or_else(led);
        let Some(first) = first.filter(|_| input.pins.mode.is_none()) else {
            return decision;
        };
        if first.kind == Kind::Page && decision.mode() != RequestMode::Smart {
            return decision;
        }
        let again = first.asked.swap(true, Ordering::Relaxed);
        if again && first.kind != Kind::File {
            return decision;
        }
        if first.kind != Kind::Page {
            // What the run learned also says how far up to start.
            let mut bare = *input;
            bare.memory = None;
            decision = self.other.route(&bare);
        }
        decision.action.mode = RequestMode::Http;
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
                jobs.push(Job::of(&table, url, way)?);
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
    let table = channels::all();
    if way == Way::Mine {
        log.note("the sites will see this computer's address");
    }
    let mut stopped = None;
    for job in jobs {
        let (action, url) = (&job.action, job.opens());
        let left = global
            .wall
            .map(|cap| Duration::from_secs(cap).saturating_sub(started.elapsed()));
        if left.is_some_and(|left| left.is_zero()) {
            stopped = Some("time");
            break;
        }
        let within = left.map_or(within, |left| left.min(within));
        report.attempts += 1;
        // The page alone has something else on it.
        let page = if action.in_parts() {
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
            Ok(page) => match shut(&table, job, &page) {
                None => {
                    report.served += 1;
                    let to = landed(&table, job, &page);
                    emitter.write(from_session(way, job, to, page, global.max_tokens))?;
                    continue;
                }
                Some(reason) => Failure::new(
                    Code::Refused,
                    format!(
                        "{url}: {reason}{}",
                        sign_in_step(&table, way, url, &page, reason)
                    ),
                ),
            },
            Err(failure) => failure,
        };
        let link = Some(&job.page);
        if caps.record(&mut emitter, &mut report, &mut worst, link, failure)? {
            break;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    close_caps(&mut report, stopped, &mut worst);
    finish(&mut emitter, &report, &log, worst)
}

/// Why a session shows something else than the page that was asked for, when it
/// does. The title is apart from the text there, and the address can say it too.
/// A sign-in page can also be what was asked for.
fn shut(table: &[Action], job: &Job, page: &Seen) -> Option<&'static str> {
    let asks = |url: &Url| channels::asks_first(table, url);
    let reason = job.action.wall(&page.text);
    if reason.is_some() || asks(job.opens()) {
        return reason;
    }
    let at = Url::parse(&page.url).ok();
    // A link that stands for nothing any more opens the front page.
    let shared = job.action.shares(job.opens());
    let aside = |at: &Url| shared && channels::stands_in(table, &job.action, at);
    if at.as_ref().is_some_and(aside) {
        return Some(NOWHERE);
    }
    let sent = at.as_ref().is_some_and(asks);
    (sent || channels::walls_off(&page.title)).then_some(channels::WALLED)
}

/// What a person can do when a session ends at a sign-in page. They sign in to
/// the site that the browser was sent to, which for a shared link is not always
/// the one in its address.
fn sign_in_step(table: &[Action], way: Way, link: &Url, page: &Seen, reason: &str) -> String {
    if reason != channels::WALLED {
        return String::new();
    }
    if way == Way::SignedIn {
        return ". Sign in to the site in the watch window, then read the link again".to_string();
    }
    let sent = Url::parse(&page.url).ok();
    let sent = sent.filter(|to| channels::asks_first(table, to));
    let site = sent.as_ref().unwrap_or(link);
    let front = site.join("/").ok();
    format!(".{}", signed_in(front.as_ref().unwrap_or(site), link))
}

/// How a person with an account gets a page that asks for one.
///
/// What they share is a session for one host, and a link can be on another one
/// of its site. That is not read there, and its page is.
fn signed_in(at: &Url, link: &Url) -> String {
    let host = at.host_str().unwrap_or_default();
    let then = if crate::share::on_site(at, link) {
        "the link again".to_string()
    } else {
        format!("that page at its address on {host}")
    };
    let flag = if crate::session::active() {
        "signed_in"
    } else {
        "--signed-in"
    };
    format!(
        " A person with an account can try it signed in: run spider-agent watch {at} --share --ip mine in a terminal, sign in, press Ctrl-G, then read {then} with {flag}."
    )
}

/// The page that a link to another one opened in a session, and what it is.
fn landed(table: &[Action], job: &Job, page: &Seen) -> Option<(Action, Url)> {
    let to = Url::parse(&page.url).ok()?;
    let moved = job.to.is_some() || job.action.shares(&job.page);
    let moved = moved && !channels::same(&to, &job.page);
    Some((channels::for_url(table, &to).filter(|_| moved)?, to))
}

/// The record for a page read in a session.
fn from_session(
    way: Way,
    job: &Job,
    to: Option<(Action, Url)>,
    mut page: Seen,
    tokens: Option<usize>,
) -> Item {
    if let Some(tokens) = tokens {
        page.text = truncate_to_tokens(&page.text, tokens).0;
    }
    let action = to.as_ref().map_or(&job.action, |(action, _)| action);
    let mut value = json!({
        "type": "page",
        "url": page.url,
        "title": page.title,
        "channel": action.channel,
        "action": action.action,
        "session": way.label(),
        "body": page.text,
    });
    if let (Some((_, to)), Value::Object(fields)) = (&to, &mut value) {
        fields.insert("url".to_string(), json!(job.page.as_str()));
        fields.insert("leads_to".to_string(), json!(to.as_str()));
    }
    Item::structured(value)
        .with_url(job.page.clone())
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
    let router = PlainFirst::of(jobs);
    let led = router.led.clone();
    let spider = setup::scrape_client_with(global, log, |builder| builder.router(router))?;
    let mut emitter = setup::emitter(global, Format::Text)?;
    let mut report = Report {
        targets: jobs.len(),
        ..Report::default()
    };
    let started = Instant::now();
    let keyless = !spider.raw().has_key();
    let caps = Caps::new(global, started, spider.run_budget()).keyless(keyless);
    // Links on their way together can pass a budget together, and a caller
    // with no account is served one page at a time.
    let at_once = if global.budget.is_some() || keyless {
        1
    } else {
        AT_ONCE
    };
    let text = emitter.format() == Format::Text;
    let run = Reading {
        global,
        opener: &spider.with_policy(opening(&[&REFUSED[..], &BUSY].concat())),
        reopener: &spider.with_policy(opening(&REFUSED)),
        filer: &spider.with_policy(opening(&[])),
        gitlab: (
            &spider.with_policy(taking(CLOSED.map(Trigger::Page).into_iter())),
            &spider.with_policy(opening(&CLOSED)),
        ),
        spider: &spider,
        caps: &caps,
        halt: Cell::new(None),
        table: channels::all(),
        led,
        most,
        log,
    };
    let shape = Shape {
        most,
        tokens: global.max_tokens,
        brief: text || crate::session::active(),
        table: &run.table,
    };
    let halt = &run.halt;
    let mut replies = stream::iter(jobs)
        .map(|job| run.send(job))
        .buffered(at_once);
    let mut worst: Option<Failure> = None;
    let mut told: Vec<String> = Vec::new();

    let ended = async {
        for job in jobs {
            let Some(reply) = patiently(log, &spider, replies.next()).await else {
                break;
            };
            let served = report.served;
            let mut note = job.action.note.clone();
            let failure = match reply? {
                Some(Ok(mut reply)) => {
                    let read = reply.job.take();
                    let read = read.as_ref().unwrap_or(job);
                    note.clone_from(&read.action.note);
                    take(&mut emitter, &mut report, read, reply, shape, &mut note)?
                }
                Some(Err(error)) => {
                    let reason = job.action.unopened(error.attempts());
                    let failure = super::failure(&mut report, error);
                    Some(reason.map_or(failure, |reason| refused(job, reason)))
                }
                // Known before the call, which would have cost credits.
                None if !job.action.spider_ip && !job.shared => {
                    let reason = why(job, &closed(&job.action, &job.page));
                    Some(Failure::new(Code::Refused, reason))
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
            let note = note.filter(|note| text && report.served > served && !told.contains(note));
            if let Some(note) = note {
                log.say(&note);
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

/// Write what came back for one link, or say why it is not an answer. What a
/// file's record says of itself takes the place of the note on all of its kind.
fn take(
    emitter: &mut Emitter,
    report: &mut Report,
    job: &Job,
    reply: Reply,
    shape: Shape<'_>,
    note: &mut Option<String>,
) -> Run<Option<Failure>> {
    let action = &job.action;
    let Reply { outcome, .. } = reply;
    report.attempts += outcome.attempts.len();
    report.cost += outcome.cost;
    let mut thrift = outcome.thrift;
    let pages = outcome.value.0;
    if reply.failed.is_some() {
        // None of it is handed over.
        (thrift.returned_bytes, thrift.approx_tokens_out) = (0, 0);
        report.add_thrift(&thrift);
        return Ok(reply.failed);
    }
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
                        let own = action.reader.is_some_and(Reader::leaves_out);
                        if job.raw().is_some() || own {
                            let said = item.value.get("note").and_then(Value::as_str);
                            *note = said.map(str::to_string);
                        }
                        report.serve(&page);
                        if action.is_whole() {
                            // Its facts are what it has, however few they are.
                            report.undrawn -= usize::from(page.undrawn);
                        }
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
    Ok(refusal.map(|reason| Failure {
        blocked: reason == channels::WALLED,
        ..refused(job, &reason)
    }))
}

/// What the links of one run are read with.
struct Reading<'a> {
    global: &'a Global,
    spider: &'a Spider,
    /// The same client, except that it takes a refused page for what came back
    /// and does not ask for it another way.
    opener: &'a Spider,
    /// The opener for the second time, which gives a busy site a moment.
    reopener: &'a Spider,
    /// The client for a file, which can have nothing in it.
    filer: &'a Spider,
    /// The clients for a page and a file on GitLab, for the first time. Each
    /// takes a refusal for what came back, to see where that was.
    gitlab: (&'a Spider, &'a Spider),
    caps: &'a Caps,
    /// Why no more links go out, once there is a reason.
    halt: Cell<Option<Halt>>,
    table: Vec<Action>,
    led: Led,
    /// The most entries of a list.
    most: usize,
    log: Log,
}

impl Reading<'_> {
    /// Read one link, or nothing when its site is known not to load or the run
    /// is over.
    ///
    /// A shared link is opened first, and then the page it leads to is read.
    async fn send(&self, job: &Job) -> Run<Option<Result<Reply, Error>>> {
        let loads = job.shared || job.action.spider_ip;
        if !loads || self.ended() {
            return Ok(None);
        }
        self.log.note(format!(
            "reading {} as {} {}",
            job.from, job.action.channel, job.action.action
        ));
        let began = Instant::now();
        let budget = self.caps.budget(self.global);
        let mut reply = match self.page(budget, job, false).await? {
            Ok(reply) => reply,
            Err(error) => return Ok(Some(Err(error))),
        };
        let mut opened = vec![job.from.clone()];
        loop {
            let asked = reply.job.as_ref().unwrap_or(job);
            let (true, None, Some(came)) = (asked.shared, &reply.failed, reply.came()) else {
                break;
            };
            let made = &reply.outcome.attempts;
            let Some((next, here)) = asked.opened(&self.table, &came) else {
                reply.failed = Some(match channels::drive_file(came.url, came.text) {
                    Some(file) => refused(asked, &file.no_text()),
                    None => self.no_page(asked, &came, made, NOWHERE),
                });
                break;
            };
            if here {
                reply.job = Some(next);
                break;
            }
            // The site took the plain request on to this page and then showed
            // something else there, so it is asked for the other way.
            let again = next.shared && *came.url == next.from;
            let reason = next.action.missing(came.text);
            let came = again.then(|| self.no_page(&next, &came, made, reason));
            let left = match self.stops(&next, &opened, came, began.elapsed()) {
                Some(failure) => Err(failure),
                None => self.rest(
                    budget,
                    &next,
                    made.len(),
                    reply.outcome.cost,
                    began.elapsed(),
                ),
            };
            let left = match left {
                Ok(left) => left,
                Err(failure) => {
                    reply.failed = Some(failure);
                    break;
                }
            };
            if let Some(to) = &next.to {
                self.log.note(format!("it leads to {to}"));
            }
            if plain(&next) && !again {
                if let Some(place) = self.led.iter().find(|place| place.get().is_none()) {
                    let _ = place.set((next.from.clone(), First::of(&next)));
                }
            }
            opened.push(next.from.clone());
            let page = self.page(left, &next, again).await?;
            reply.follow(next, page);
        }
        let read = reply.job.as_ref().unwrap_or(job);
        let refused = reply.came().filter(|came| came.refused.is_some());
        if let Some(came) = refused.filter(|_| reply.failed.is_none()) {
            let made = &reply.outcome.attempts;
            let failure = self.no_page(read, &came, made, channels::WALLED);
            reply.failed = Some(failure);
        }
        let read = reply.job.as_ref().unwrap_or(job);
        let came = reply.came().filter(|_| reply.failed.is_none());
        let files = came.map(|came| read.in_files(came.text, self.most));
        let files = files.unwrap_or_default();
        let mut parts = Vec::new();
        for next in files {
            let (made, cost) = (reply.outcome.attempts.len(), reply.outcome.cost);
            let (spare, part) = (next.is_spare(), next.is_part());
            match self.rest(budget, &next, made, cost, began.elapsed()) {
                Ok(left) => {
                    self.log.note(if part {
                        "its page leaves out a file, so that is asked for"
                    } else if spare {
                        "the rest of it can be in its readme"
                    } else {
                        "its page names a file with what was asked for"
                    });
                    let file = self.page(left, &next, false).await?;
                    if part {
                        parts.extend(reply.keep(next, file));
                    } else if !spare {
                        reply.follow(next, file);
                    } else if reply.complete(next, file) {
                        break;
                    }
                }
                Err(_) if spare || part => break,
                Err(failure) => reply.failed = Some(failure),
            }
        }
        if !parts.is_empty() {
            let read = reply.job.take().unwrap_or_else(|| job.clone());
            reply.job = Some(Job { parts, ..read });
        }
        Ok(Some(Ok(reply)))
    }

    /// Why what came back for a link is not its page: a wall that is known, the
    /// status its site refused it with, or else what the caller makes of it.
    fn no_page(&self, job: &Job, came: &Came, made: &[Attempt], otherwise: &str) -> Failure {
        let walled = channels::asks_first(&self.table, came.url)
            || job.action.missing(came.text) == channels::WALLED;
        if came.refused.is_some() && !walled {
            return beyond(job, out_of_attempts(made));
        }
        let reason = if walled {
            channels::shut(&self.table, &job.action, came.url)
        } else {
            otherwise
        };
        Failure {
            // No other way gets a page that is not open to everyone.
            blocked: !walled || reason == channels::WALLED,
            ..refused(job, reason)
        }
    }

    /// Why the page that a shared link leads to is not asked for, whatever is
    /// left to spend. `again` is why it is no answer, when it came back already.
    /// Some of those reasons are the same the second time.
    fn stops(
        &self,
        next: &Job,
        opened: &[Url],
        again: Option<Failure>,
        took: Duration,
    ) -> Option<Failure> {
        let action = &next.action;
        if !next.shared && !action.spider_ip {
            let (channel, name) = (&action.channel, &action.action);
            let works = instead(action, &next.page);
            let reason = format!("{channel} {name} does not load through Spider yet.{works}");
            return Some(refused(next, &reason));
        }
        if opened.contains(&next.from) {
            let reason = "that link was opened already, so there is no page behind it";
            return Some(refused(next, reason));
        }
        if opened.len() > HOPS {
            let reason = "that is one link too many in a row. Read that link to go on";
            return Some(refused(next, reason));
        }
        again.filter(|why| !why.blocked || !next.again_after(&self.table, took))
    }

    /// What the next page of a link may spend, or why it is not asked for.
    fn rest(
        &self,
        budget: Budget,
        next: &Job,
        made: usize,
        cost: Credits,
        took: Duration,
    ) -> Result<Budget, Failure> {
        if !self.ended() {
            return left(budget, made, cost, took).map_err(|cap| unread(next, Some(cap)));
        }
        Err(unread(
            next,
            match self.halt.get() {
                Some(Halt::Cap("time")) => Some(BudgetKind::Time),
                Some(Halt::Cap(_)) => Some(BudgetKind::Credits),
                Some(Halt::Failure) | None => None,
            },
        ))
    }

    /// The client to ask with. Asked for again, a shared link gets the whole
    /// ladder, unless its page loads only sometimes: each step takes up to a
    /// minute there.
    fn client(&self, job: &Job, again: bool) -> &Spider {
        match (job.shared, again) {
            (true, false) => self.opener,
            (true, true) if !job.action.spider_ip => self.reopener,
            (false, false) if channels::on_gitlab(&self.table, &job.from) => {
                let (page, file) = self.gitlab;
                job.raw().map_or(page, |_| file)
            }
            _ if job.raw().is_some() || job.is_spare() || job.is_part() => self.filer,
            _ => self.spider,
        }
    }

    /// Whether no more pages are asked for, because of a cap that is spent or
    /// something that went wrong.
    fn ended(&self) -> bool {
        if let (None, Some(reason)) = (self.halt.get(), self.caps.spent()) {
            self.halt.set(Some(Halt::Cap(reason)));
        }
        self.halt.get().is_some()
    }

    /// Ask for one page, and once more when it comes back without its answer,
    /// unless this is that time already.
    async fn page(&self, budget: Budget, job: &Job, again: bool) -> Run<Result<Reply, Error>> {
        let began = Instant::now();
        let spider = self.client(job, again);
        let at = job.file.as_ref().map_or(&job.from, |(at, _)| at);
        let known = spider.site_memory().get(at);
        let mut first = match ask(self.global, spider, budget, job, again).await? {
            Ok(first) => first,
            Err(error) => return Ok(Err(error)),
        };
        let blank = |one: &PageResult| {
            let text = Came::of(one).text;
            matches!(one, PageResult::Ok(_)) && text.trim().is_empty()
        };
        if job.is_data() && first.value.0.iter().all(blank) {
            // A file can have nothing in it, and that is not how its site
            // answers for a page.
            let known = known.unwrap_or_else(SiteMemory::cold);
            spider.site_memory().remember(at, known);
        }
        let mut failed = None;
        let pages = &first.value.0;
        let lost = pages.iter().any(|one| job.lost(&self.table, one));
        // The run can have ended while this page was on its way.
        let open = self.halt.get().is_none() && self.caps.spent().is_none();
        let made = first.attempts.len();
        let once_more = lost && !again && open && job.again_after(&self.table, began.elapsed());
        let left = once_more.then(|| left(budget, made, first.cost, began.elapsed()));
        if let Some(Ok(left)) = left {
            self.log
                .note("the page came back without its answer, so it is asked for once more");
            let second = ask(self.global, self.client(job, true), left, job, true).await?;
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
                // The first answer says what became of the link, unless this
                // call did not get as far as the site. A cap that ended it
                // still ends the run.
                Err(error) => {
                    let failure = Failure::from(error.into_cause());
                    let reason = self.caps.stopped_by(&failure);
                    self.halt.set(self.halt.get().or(reason.map(Halt::Cap)));
                    let short = failure.cap.is_none() && failure.code != Code::Refused;
                    failed = short.then_some(failure);
                }
            }
        }
        Ok(Ok(Reply {
            outcome: first,
            job: None,
            failed,
        }))
    }
}

/// What came back for one link.
struct Reply {
    outcome: Outcome<Pages>,
    /// What was read in the end, when that is the page a shared link leads to.
    job: Option<Job>,
    /// Why there is no answer in it, when the page that came back does not say.
    failed: Option<Failure>,
}

impl Reply {
    /// What came back, when anything did.
    fn came(&self) -> Option<Came<'_>> {
        self.outcome.value.0.first().map(Came::of)
    }

    /// Go on to what came back for the page a shared link leads to. What both
    /// of them took is counted together.
    fn follow(&mut self, job: Job, page: Result<Reply, Error>) {
        let before = &mut self.outcome;
        match page {
            Ok(Reply {
                mut outcome,
                failed,
                ..
            }) => {
                before.attempts.append(&mut outcome.attempts);
                outcome.attempts = std::mem::take(&mut before.attempts);
                outcome.cost += before.cost;
                outcome.thrift.wire_bytes += before.thrift.wire_bytes;
                outcome.thrift.approx_tokens_in += before.thrift.approx_tokens_in;
                let failed = failed.map(|failure| beyond(&job, failure));
                (self.outcome, self.failed) = (outcome, failed);
            }
            Err(error) => {
                before.attempts.extend_from_slice(error.attempts());
                before.cost += error.spent();
                // The page that was read has a status of its own, and the link
                // can be another site's.
                let reason = job.action.unopened(error.attempts());
                let failure = Failure::from(error.into_cause());
                self.failed = Some(match reason {
                    Some(reason) => refused(&job, reason),
                    None => beyond(&job, failure),
                });
            }
        }
        self.job = Some(job);
    }

    /// Go on to the long text of a record, and say whether it was there. Of one
    /// that was not, all that counts is what asking for it took.
    fn complete(&mut self, job: Job, page: Result<Reply, Error>) -> bool {
        let has = |reply: &Reply| {
            let said = reply.came().is_some_and(|came| !came.text.is_empty());
            said && reply.failed.is_none()
        };
        if page.as_ref().is_ok_and(has) {
            self.follow(job, page);
            return true;
        }
        self.count(&page);
        false
    }

    /// Add what asking for another page took, and nothing of the page.
    fn count(&mut self, page: &Result<Reply, Error>) {
        let (attempts, cost) = match page {
            Ok(reply) => (reply.outcome.attempts.as_slice(), reply.outcome.cost),
            Err(error) => (error.attempts(), error.spent()),
        };
        self.outcome.attempts.extend_from_slice(attempts);
        self.outcome.cost += cost;
    }

    /// What is in a file that the page leaves out, when it came. The page stays
    /// the answer, and what the file took is counted with it.
    fn keep(&mut self, job: Job, page: Result<Reply, Error>) -> Option<(Url, String)> {
        self.count(&page);
        let reply = page.ok().filter(|reply| reply.failed.is_none())?;
        let text = reply.came()?.text;
        let text = Some(text).filter(|text| readers::is_text(text) && !text.trim().is_empty())?;
        if job.action.no_page(job.name()?, text).is_some() {
            return None;
        }
        let (at, _) = job.file?;
        let (before, now) = (&mut self.outcome.thrift, &reply.outcome.thrift);
        before.wire_bytes += now.wire_bytes;
        before.approx_tokens_in += now.approx_tokens_in;
        Some((at, text.to_string()))
    }
}

/// The failure for a link whose site did not give the page.
fn refused(job: &Job, reason: &str) -> Failure {
    let message = format!("{}: {}", job.page, why(job, reason));
    Failure::new(Code::Refused, message)
}

/// What went wrong with a page that a shared link leads to, after the link that
/// was given. What is about the whole run, such as a refused key, is said the
/// same way for every link, and then it is said once.
fn beyond(job: &Job, failure: Failure) -> Failure {
    if failure.cap.is_some() {
        return unread(job, failure.cap);
    }
    let about_it = matches!(failure.code, Code::Refused | Code::Transport);
    if failure.closed || !about_it {
        return failure;
    }
    Failure {
        message: refused(job, &failure.message).message,
        ..failure
    }
}

/// The failure for a page that a link leads to, or a file that a page names,
/// when the run ends or a cap on it is reached first.
fn unread(job: &Job, cap: Option<BudgetKind>) -> Failure {
    let (code, ended) = match cap {
        Some(kind) => (Code::Budget, format!("the cap on {kind} was reached")),
        None => (Code::Failed, "the run ended".to_string()),
    };
    let unread = match &job.file {
        Some(_) => "the file that its page names was read",
        None => "that page was read. Read that link to go on",
    };
    let reason = format!("{ended} before {unread}");
    Failure {
        code,
        cap,
        ..refused(job, &reason)
    }
}

/// Why there is no page, after where a shared link leads.
fn why(job: &Job, reason: &str) -> String {
    match &job.to {
        Some(to) => format!("it leads to {to}, and {reason}"),
        None => reason.to_string(),
    }
}

/// What a page may still spend after its first answer, or the cap that answer
/// used up. The caps are on the page, and not on each time it is asked for.
fn left(
    mut budget: Budget,
    made: usize,
    cost: Credits,
    took: Duration,
) -> Result<Budget, BudgetKind> {
    let made = u8::try_from(made).unwrap_or(u8::MAX);
    budget.attempts = budget.attempts.saturating_sub(made);
    budget.wall = budget.wall.map(|wall| wall.saturating_sub(took));
    if let Some(cap) = &mut budget.per_page_credits {
        *cap = Credits::new(cap.get() - cost.get());
        if *cap < ASSUMED_MINIMUM_COST {
            return Err(BudgetKind::Credits);
        }
    }
    if budget.wall.is_some_and(|wall| wall.is_zero()) {
        return Err(BudgetKind::Time);
    }
    if budget.attempts == 0 {
        return Err(BudgetKind::Attempts);
    }
    Ok(budget)
}

/// Ask for one page the way its action reads it. When it is asked for again the
/// service loads it, because a stored copy could be the one without an answer.
/// So it does for a shared link, because a copy does not say where it leads, and
/// for a page that a browser has to draw, because a copy can be from before that.
async fn ask(
    global: &Global,
    spider: &Spider,
    budget: Budget,
    job: &Job,
    again: bool,
) -> Run<Result<Outcome<Pages>, Error>> {
    let action = &job.action;
    let at = job.file.as_ref().map_or(&job.from, |(file, _)| file);
    let need = if action.wants_metadata() && !job.shared {
        Need::Metadata
    } else if job.is_spare() && !at.path().ends_with(".html") {
        Need::Markdown
    } else if action.has_records() || job.raw().is_some() || job.shared {
        // A readme that is a page of markup is read here.
        Need::Raw
    } else {
        Need::Markdown
    };
    let whole = matches!(need, Need::Markdown);
    let drawn = !job.shared && setup::mode(global).is_none() && action.mode == Some(Mode::Browser);
    let mut call = spider.scrape(at.clone()).need(need).budget(budget);
    if whole && !job.shared && in_drive(at) {
        // With them a file that is only pictures is known for one, and it is
        // not asked for another way.
        call.params_mut().return_headers = Some(true);
    }
    call.params_mut().cache = Some(setup::no_older_than(if drawn { 0 } else { FRESH }));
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
    if let Some(agent) = &action.agent {
        call.params_mut().user_agent = Some(agent.clone());
    }
    let browsed = setup::mode(global) != Some(RequestMode::Http);
    if let Some(element) = action.waits_for.as_ref().filter(|_| browsed) {
        call = call.wait_for(WaitFor::selector(element, DRAWN));
    }
    let mut call = pin!(call, global, links);
    if again || job.shared {
        call.params_mut().cache = Some(setup::no_older_than(0));
    }
    if let Some(script) = action.script {
        // Any other mode could hand back the page without running it.
        call = call.mode(RequestMode::Browser);
        let script = script.source().to_string();
        call.params_mut().execution_scripts = Some([("/".to_string(), script)].into());
    } else if job.file.is_some() {
        // There is nothing in it for a browser to draw.
        call = call.mode(RequestMode::Http);
    } else if drawn {
        call = call.mode(RequestMode::Browser);
    }
    // The cap is on what is handed over. Cut at the source, a page would lose
    // the part its facts are in, and a long one could pass for a short check.
    call = call.max_tokens(usize::MAX);
    Ok(call.send_all().await)
}

/// What to say about a link to a page that does not load yet.
fn closed(action: &Action, link: &Url) -> String {
    format!(
        "{} {} does not load through Spider yet, so nothing was sent and nothing was spent.{}",
        action.channel,
        action.action,
        instead(action, link)
    )
}

/// What a person can do about a page that does not load yet.
fn instead(action: &Action, link: &Url) -> String {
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
    let at = action.sign_in.as_deref().and_then(|at| Url::parse(at).ok());
    let sign_in = at.map(|at| signed_in(&at, link)).unwrap_or_default();
    works + &sign_in
}

/// What of an answer is handed over.
#[derive(Debug, Clone, Copy)]
struct Shape<'a> {
    /// The most entries of a list.
    most: usize,
    /// The most tokens.
    tokens: Option<usize>,
    /// Whether an entry whose link has the rest is cut short. A person and an
    /// agent read every word of a list, and a program that asked for JSON does
    /// not.
    brief: bool,
    /// What says which page is one where a site asks for something first.
    table: &'a [Action],
}

/// What a page states about itself in its head.
fn stated(page: &Page) -> Value {
    page.metadata
        .as_ref()
        .and_then(|found| serde_json::to_value(found).ok())
        .unwrap_or(Value::Null)
}

/// The record for a file, which is handed over as it came. Only a notebook is
/// not, unless its link asks for that.
fn filed(job: &Job, page: &Page, raw: Raw, text: &str, shape: Shape<'_>) -> Result<Item, String> {
    if let Some(reason) = job.action.no_file(text) {
        return Err(reason.to_string());
    }
    let text = readers::file(text);
    let name = job.name().unwrap_or_default();
    let empty = text.is_empty();
    if !readers::is_text(&text) || (empty && channels::has_no_text(name)) {
        return Err("there is no text in that file to read".to_string());
    }
    if let Some(reason) = job.action.no_page(name, &text) {
        return Err(reason.to_string());
    }
    let (text, pictures) = match job.action.leaned(&text) {
        // Each picture of a document is a line of its own at the end.
        Some(lean) => {
            let gone = text.lines().count() - lean.lines().count();
            (Cow::Owned(lean), gone)
        }
        None => (text, 0),
    };
    let mark = job.mark();
    // GitHub shows such a file as it is when its link has this, and only then
    // does it have lines to point to.
    let whole = readers::lines(mark).is_some() || job.asks_plain();
    let book = (!whole).then(|| readers::notebook(&text)).flatten();
    let (mut text, mut note, raw) = match book {
        Some((text, pictures)) => (text, Some(noted_book(job, pictures)), Raw::Markdown),
        None => {
            let (read, mut note) = pointed(&text, mark);
            if !whole && readers::is_notebook(&text) {
                let said = "This is the file of a notebook, which could not be read as one.";
                note = note.or_else(|| Some(said.to_string()));
            }
            (read, note, raw)
        }
    };
    if empty {
        note = Some("The file is empty.".to_string());
    } else if job.from.query_pairs().any(|(name, _)| name == "tab") {
        note = Some(format!(
            "This is one tab of the document{}. The link without its tab gives all tabs.",
            without(pictures)
        ));
    } else if pictures > 0 {
        note = Some(format!("This is the document{}.", without(pictures)));
    } else if job.action.named.is_some() && job.from.path().ends_with("/gviz/tq") {
        let said = "This is the sheet with the name in the link. Google gives the first sheet when none has that name.";
        note = Some(said.to_string());
    }
    if let Some(tokens) = shape.tokens {
        text = truncate_to_tokens(&text, tokens).0;
    }
    let mut item = unasked(job, stating(page));
    if let Value::Object(fields) = &mut item.value {
        fields.insert("content".to_string(), json!(raw.name()));
        fields.insert("body".to_string(), json!(text));
        if let Some(note) = note {
            fields.insert("note".to_string(), json!(note));
        }
    }
    Ok(item.with_text(text, raw.extension()))
}

/// The record for a page that is read for what it states. One that states
/// little has little to say, and that is no sign of a page that did not load.
fn stating(page: &Page) -> Item {
    let mut item = records::page(page);
    if let Value::Object(fields) = &mut item.value {
        fields.retain(|name, _| name != "note");
    }
    item
}

/// The record without the headers that nobody asked for but this.
fn unasked(job: &Job, mut item: Item) -> Item {
    if let Value::Object(fields) = &mut item.value {
        fields.retain(|name, _| name != "headers" || !in_drive(&job.from));
    }
    item
}

/// What to say about a notebook that is not handed over as its file.
fn noted_book(job: &Job, pictures: usize) -> String {
    format!(
        "This is the notebook as Markdown{}. The file itself is at {}",
        without(pictures),
        job.plain_link()
    )
}

/// What a text has lost on its way, as the end of a sentence about it.
fn without(pictures: usize) -> String {
    match pictures {
        0 => String::new(),
        1 => ", without its picture".to_string(),
        many => format!(", without its {many} pictures"),
    }
}

/// The lines of a file that a link is for, and what to say about them. A single
/// line says little by itself, so a link to one gives all of the file.
fn pointed(text: &str, mark: &str) -> (String, Option<String>) {
    let Some((from, to)) = readers::lines(mark) else {
        let said = format!("#{mark} in the link names no lines, so this is the whole file.");
        return (text.to_string(), (!mark.is_empty()).then_some(said));
    };
    let count = text.lines().count();
    let Some(line) = text.lines().nth(from - 1) else {
        let said = format!("The link points to line {from}, and the file has {count} now.");
        return (text.to_string(), Some(said));
    };
    if from == to {
        let line: String = line.trim().chars().take(200).collect();
        // The note is written on a screen as it is.
        let line = harmless(&line);
        let said = format!("The link points to line {from}: {line}");
        return (text.to_string(), Some(said));
    }
    let to = to.min(count);
    // Each keeps the end that it has in the file.
    let lines = text.split_inclusive('\n').skip(from - 1);
    let lines: String = lines.take(to - from + 1).collect();
    let lines = lines.strip_suffix('\n').unwrap_or(&lines);
    let lines = lines.strip_suffix('\r').unwrap_or(lines);
    let said = format!(
        "Lines {from} to {to} of {count}. The link without its # part gives the whole file."
    );
    (lines.to_string(), Some(said))
}

/// The record for a page, or why it is not an answer.
fn answer(job: &Job, page: &Page, shape: Shape<'_>) -> Result<Item, String> {
    let action = &job.action;
    let mut item = if action.is_whole() {
        stating(page)
    } else {
        records::page(page)
    };
    item = unasked(job, item);
    let text = match &page.body {
        Body::Empty => "",
        _ => page.text().unwrap_or_default(),
    };
    // A site can send a plain request on to where it asks for a sign-in, and
    // that page comes with a 200 as well.
    let asks = |url: &Url| channels::asks_first(shape.table, url);
    if asks(&page.url) && !asks(&job.from) {
        return Err(channels::shut(shape.table, action, &page.url).to_string());
    }
    if let Some(raw) = job.raw() {
        return filed(job, page, raw, text, shape);
    }
    let mut set = |name: &str, value: Value| {
        if let Value::Object(fields) = &mut item.value {
            fields.insert(name.to_string(), value);
        }
    };
    if action.has_records() {
        if let Some(reason) = action.elsewhere(text, &job.from) {
            return Err(reason);
        }
        let about = job.file.as_ref().map(|(_, about)| about.clone());
        let mut found = match about {
            Some(about) if job.is_spare() => {
                let page = job
                    .file
                    .as_ref()
                    .is_some_and(|(at, _)| at.path().ends_with(".html"));
                let text = if page {
                    readers::marked(text)
                } else {
                    text.to_string()
                };
                vec![about.with("text", Some(text))]
            }
            Some(about) => {
                let mut found = action.records(text, shape.most);
                if let Some(first) = found.first_mut() {
                    *first = about.and(std::mem::take(first));
                }
                found
            }
            None => action.records(text, shape.most),
        };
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
        if action.reader.is_some_and(Reader::leaves_out) {
            let said = readers::completed(&mut found, &job.parts);
            let lines = readers::in_gist(job.opens());
            let lines = lines.and_then(|(file, mark)| {
                let mark = mark?;
                readers::only(&mut found, &file, |text| Some(pointed(text, &mark)))
            });
            if let Some(said) = lines.or(said) {
                set("note", json!(said));
            }
        }
        if let Some(said) = unread_part(job) {
            set("note", json!(said));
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
    let closed = channels::gitlab_asks(text).then_some(channels::GITLAB_CLOSED);
    let wall = closed.or_else(|| action.wall(text));
    let wall = wall.or_else(|| action.unproven(text));
    if let Some(reason) = wall.or_else(|| action.no_file(text)) {
        return Err(reason.to_string());
    }
    let lean = action.leaned(text);
    let text = action.begun(lean.as_deref().unwrap_or(text));
    let text = action.listed(&text, shape.most);
    let text = shape.tokens.map_or_else(
        || text.to_string(),
        |tokens| truncate_to_tokens(text, tokens).0,
    );
    set("body", json!(text));
    Ok(item.with_text(text, "md"))
}

/// What the record of a package leaves out that its link or its page has.
fn unread_part(job: &Job) -> Option<String> {
    let mut query = job.opens().query_pairs();
    let tab = query.find(|(name, _)| name == "activeTab" && job.action.channel == "npm");
    let tab = tab.map(|(_, tab)| tab).filter(|tab| tab != "readme");
    if let Some(tab) = tab {
        let tab = harmless(&tab).into_owned();
        return Some(format!(
            "The link opens the {tab} tab of the package's page, and that is not in here."
        ));
    }
    let bare = !job.action.readme.is_empty() && !job.is_spare();
    bare.then(|| "No readme came with it.".to_string())
}

/// Add what the answer leaves out, unless it says something of its own.
fn noted(value: &mut Value, action: &Action) {
    if let (Value::Object(fields), Some(note)) = (value, &action.note) {
        fields.entry("note").or_insert_with(|| json!(note));
    }
}

/// Say which link an answer is for, where it was read when that is somewhere
/// else, and the page that a shared link leads to. The table can name another
/// address, and a site can send a link on to one.
fn placed(mut item: Item, job: &Job) -> Item {
    if let Value::Object(fields) = &mut item.value {
        fields.insert("channel".to_string(), json!(job.action.channel));
        fields.insert("action".to_string(), json!(job.action.action));
        let from = fields.insert("url".to_string(), json!(job.page.as_str()));
        let from = from.as_ref().and_then(Value::as_str);
        // The address of a file is long and good for a day or two, and the page
        // that names it is where it was read, or the one that leads to it.
        let in_file = job.file.is_some() || job.action.raw.is_some();
        let from = if in_file {
            Some(job.from.as_str())
        } else {
            from
        };
        let said = |from: &str| {
            let mut pages = std::iter::once(&job.page).chain(&job.to);
            pages.any(|page| page.as_str().trim_end_matches('/') == from.trim_end_matches('/'))
        };
        if let Some(from) = from.filter(|from| !said(from)) {
            fields.insert("read_from".to_string(), json!(from));
        }
        if let Some(to) = &job.to {
            fields.insert("leads_to".to_string(), json!(to.as_str()));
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
        assert_eq!(after(whole, 5, 1.0, 1), Err(BudgetKind::Attempts));
        assert_eq!(after(whole, 1, 1.0, 15), Err(BudgetKind::Time));
        assert!(after(whole.without_wall(), 1, 1.0, 99).is_ok());
        let capped = whole.with_per_page_credits(Credits::new(3.0));
        let rest = after(capped, 1, 1.0, 1).unwrap();
        assert_eq!(rest.per_page_credits, Some(Credits::new(2.0)));
        assert_eq!(after(capped, 1, 2.95, 1), Err(BudgetKind::Credits));
    }

    /// In a session the browser goes where the link leads, and what it shows
    /// is that page. An ordinary link's address is where the browser ended.
    #[test]
    fn a_session_says_which_page_a_shared_link_opened() {
        for (link, at, want) in [
            (
                "https://t.co/a",
                "https://github.com/ann/b",
                "github repo https://t.co/a https://github.com/ann/b",
            ),
            ("https://t.co/a", "https://t.co/a", "x post https://t.co/a"),
            (
                "https://example.org/a",
                "https://example.org/b",
                "web read https://example.org/b",
            ),
        ] {
            let (table, page) = (channels::all(), Url::parse(link).unwrap());
            let job = Job::new(channels::for_url(&table, &page).unwrap(), page, Way::Mine).unwrap();
            let seen = Seen::from_parts(at.to_string(), "T".to_string(), "Words.".to_string());
            let to = landed(&table, &job, &seen);
            let item = from_session(Way::Mine, &job, to, seen, None).value;
            let said = ["channel", "action", "url", "leads_to"].map(|name| item.get(name));
            let said: Vec<&str> = said
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            assert_eq!(said.join(" "), want, "{item}");
        }
    }

    /// The browser of a session goes straight to the page that such a link is
    /// for, and the answer still names both.
    #[test]
    fn a_session_opens_the_page_that_a_way_out_goes_to() {
        let (table, link) = (
            channels::all(),
            "https://l.facebook.com/l.php?u=https%3A%2F%2Fgithub.com%2Fann%2Fb",
        );
        let job = Job::of(&table, Url::parse(link).unwrap(), Way::Mine).unwrap();
        assert_eq!(job.opens().as_str(), "https://github.com/ann/b");
        let at = job.opens().to_string();
        let seen = Seen::from_parts(at.clone(), "T".to_string(), "Words.".to_string());
        assert!(shut(&table, &job, &seen).is_none());
        let to = landed(&table, &job, &seen);
        let item = from_session(Way::Mine, &job, to, seen, None).value;
        for (name, want) in [("channel", "github"), ("url", link), ("leads_to", &at)] {
            assert_eq!(item.get(name).and_then(Value::as_str), Some(want), "{item}");
        }
        // A page of the site itself is opened as it is.
        let own = Url::parse("https://www.facebook.com/NASA").unwrap();
        let job = Job::of(&table, own.clone(), Way::Mine).unwrap();
        assert!(job.to.is_none() && *job.opens() == own);
    }

    /// A site can take the browser to its sign-in page, or show it at the
    /// address that was asked for. Neither is the page.
    #[test]
    fn a_session_that_ends_at_a_sign_in_page_says_so() {
        let login = "https://www.tiktok.com/login?redirect_url=https%3A%2F%2Fwww.tiktok.com%2F";
        for (link, at, title, want) in [
            ("https://www.tiktok.com/t/a/", login, "T", true),
            ("https://www.tiktok.com/@nasa", login, "T", true),
            (
                "https://www.tiktok.com/@nasa",
                "https://www.tiktok.com/@nasa",
                "Log in | TikTok",
                true,
            ),
            (
                "https://www.tiktok.com/@nasa",
                "https://www.tiktok.com/@nasa",
                "NASA | TikTok",
                false,
            ),
            // Asked for by name, it is the answer.
            (login, login, "Log in | TikTok", false),
            (
                "https://www.tiktok.com/",
                "https://www.tiktok.com/",
                "TikTok",
                false,
            ),
            // What another site has at such an address is not known.
            (
                "https://example.org/",
                "https://example.org/login",
                "T",
                false,
            ),
        ] {
            let (table, page) = (channels::all(), Url::parse(link).unwrap());
            let job = Job::new(channels::for_url(&table, &page).unwrap(), page, Way::Mine).unwrap();
            let words = "Words of the page.".to_string();
            let seen = Seen::from_parts(at.to_string(), title.to_string(), words);
            let said = shut(&table, &job, &seen);
            assert_eq!(said, want.then_some(channels::WALLED), "{link} {title}");
        }

        let step = |way, link: &str, at: &str, reason| {
            let page = Seen::from_parts(at.to_string(), "T".to_string(), "Words.".to_string());
            let link = Url::parse(link).unwrap();
            sign_in_step(&channels::all(), way, &link, &page, reason)
        };
        let nasa = "https://www.tiktok.com/@nasa";
        let open = "watch https://www.tiktok.com/ --share --ip mine";
        assert!(step(Way::SignedIn, nasa, login, channels::WALLED).contains("in the watch window"));
        assert_eq!(step(Way::Mine, nasa, nasa, "the page came back empty"), "");
        // A session is for one host, and a shared link can be on another.
        let there = "that page at its address on www.tiktok.com";
        for (link, at, then) in [
            (nasa, login, "the link again"),
            (nasa, nasa, "the link again"),
            ("https://tiktok.com/t/a/", login, "the link again"),
            ("https://vm.tiktok.com/a/", login, there),
        ] {
            let said = step(Way::Mine, link, at, channels::WALLED);
            let read = format!("then read {then} with --signed-in");
            assert!(
                said.contains(open) && said.contains(&read),
                "{link}: {said}"
            );
        }
    }

    #[test]
    fn a_page_that_loads_only_sometimes_is_asked_for_again_after_a_quick_answer() {
        let table = channels::all();
        let again = |link: &str, (channel, action): (&str, &str), took: u64| {
            let page = Url::parse(link).unwrap();
            let job = Job {
                action: channels::named(channel, action).unwrap(),
                from: page.clone(),
                page,
                shared: true,
                to: None,
                file: None,
                parts: Vec::new(),
            };
            job.again_after(&table, Duration::from_secs(took))
        };
        let reddit = "https://www.reddit.com/r/rust/s/a";
        assert!(again(reddit, ("reddit", "thread"), 30));
        assert!(!again(reddit, ("reddit", "thread"), 60));
        assert!(again(reddit, ("reddit", "post"), 60));
        // GitLab loads, and takes as long as that only to refuse.
        let gitlab = "https://gitlab.com/g/p";
        assert!(again(gitlab, ("web", "read"), 30));
        assert!(!again(gitlab, ("web", "read"), 60));
        assert!(!again(gitlab, ("gitlab", "file"), 60));
        assert!(again("https://example.com/", ("web", "read"), 60));
    }

    #[test]
    fn a_site_that_does_not_load_says_so_and_names_what_does() {
        let link = |link: &str| Url::parse(link).unwrap();
        let named = |channel, action| channels::named(channel, action).unwrap();
        let long = link("https://www.reddit.com/r/rust/comments/a/");
        let thread = closed(&named("reddit", "thread"), &long);
        assert!(
            thread.contains("reach reddit with comment, post, subreddit, search."),
            "{thread}"
        );
        assert!(thread.contains("read the link again with --signed-in"));
        let short = instead(&named("reddit", "thread"), &link("https://redd.it/a"));
        let there = "read that page at its address on www.reddit.com with --signed-in";
        assert!(short.contains(there), "{short}");
        let profile = closed(&named("x", "profile"), &link("https://x.com/ann"));
        assert!(profile.contains("reach x with post, search."), "{profile}");
        // X shows a blank page even to a person, so there is nowhere to sign in.
        assert!(!profile.contains("--signed-in"));
    }

    /// An agent that reads through the tools has an argument, and no flag.
    #[tokio::test]
    async fn a_tool_call_hears_the_name_of_its_argument() {
        let link = Url::parse("https://www.reddit.com/r/rust/comments/a/").unwrap();
        let thread = channels::named("reddit", "thread").unwrap();
        let (client, command) = (reqwest::Client::new(), async { closed(&thread, &link) });
        let (said, _) = crate::session::scope(client, None, command).await;
        assert!(
            said.ends_with("read the link again with signed_in."),
            "{said}"
        );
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
