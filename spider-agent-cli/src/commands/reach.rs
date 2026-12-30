//! Reading a known site by name, or by its link.
//!
//! `reach` adds no way of fetching. It turns a channel, an action and what the
//! caller typed into the scrape or the search that answers it, and then says
//! no when the page that came back is a wall. A site can answer 200 with a
//! sign-in page, and a caller that reads that as an article is worse off than
//! one that was told.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use url::Url;

use spider_cloud_agent::params::RequestMode;
use spider_cloud_agent::response::{Body, Page, PageResult};
use spider_cloud_agent::Need;

use crate::channels::{self, Action};
use crate::cli::{Format, Global, Ip, ReachArgs, SearchArgs, Targets};
use crate::commands::{close_caps, finish, record, Caps};
use crate::emit::Item;
use crate::exit::{Code, Failure, Run};
use crate::progress::Log;
use crate::records::{self, Report};
use crate::remote::{Options, Seen, Session};
use crate::setup::{self, pin};

/// Run what the words name.
pub async fn command(global: &Global, args: &ReachArgs, log: Log) -> Run<Code> {
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] if args.urls_from.is_none() => list(global),
        ["channels"] => list(global),
        ["read", urls @ ..] => {
            let targets = Targets {
                urls: urls.iter().map(|one| (*one).to_string()).collect(),
                urls_from: args.urls_from.clone(),
            };
            let mut jobs = Vec::new();
            for url in setup::addresses(&targets)? {
                let action = channels::for_url(&url)
                    .ok_or_else(|| Failure::new(Code::Failed, "the channel table is empty"))?;
                // In a session the page itself is what a person would see.
                let url = if action.rows.is_empty() || Way::of(args) != Way::Service {
                    url
                } else {
                    action.address(url.as_str()).map_err(Failure::usage)?
                };
                jobs.push((action, url));
            }
            open(global, Way::of(args), jobs, log).await
        }
        _ if args.urls_from.is_some() => Err(Failure::usage(
            "--urls-from goes with reach read, which picks the channel from each link.",
        )),
        [channel, action, rest @ ..] => {
            let found = channels::named(channel, action).ok_or_else(|| unknown(channel))?;
            let typed = rest.join(" ");
            if let Some(template) = &found.search {
                if Way::of(args) != Way::Service {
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
                return super::query::search(global, &query, log).await;
            }
            let url = found.address(&typed).map_err(Failure::usage)?;
            open(global, Way::of(args), vec![(found, url)], log).await
        }
        [one] => Err(unknown(one)),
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
        emitter.write(
            Item::structured(json!({
                "type": "channel",
                "channel": one.channel,
                "action": one.action,
                "works": one.spider_ip,
                "about": one.about,
                "example": one.example,
            }))
            .with_text(line, "txt"),
        )?;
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

/// Read each address the way that was asked for.
async fn open(global: &Global, way: Way, jobs: Vec<(Action, Url)>, log: Log) -> Run<Code> {
    match way {
        Way::Service => read(global, jobs, log).await,
        Way::Mine | Way::SignedIn => read_in_session(global, way, jobs, log).await,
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
    jobs: Vec<(Action, Url)>,
    log: Log,
) -> Run<Code> {
    // The caps are read from what a scrape reports, and a session reports
    // nothing until it is billed. Saying so beats a cap that does not hold.
    if global.budget.is_some() {
        return Err(Failure::usage(
            "--budget does not cover browser sessions yet, so it cannot go with --ip mine or --signed-in. --timeout caps each page once it starts to load, and --wall caps the run.",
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
    let mut worst = None;
    if way == Way::Mine {
        log.note("the sites will see this computer's address");
    }
    let mut stopped = None;
    for (action, url) in &jobs {
        let left = global
            .wall
            .map(|cap| Duration::from_secs(cap).saturating_sub(started.elapsed()));
        if left.is_some_and(|left| left.is_zero()) {
            stopped = Some("time");
            break;
        }
        let within = left.map_or(within, |left| left.min(within));
        report.attempts += 1;
        // A transcript is not in the page's text, and the text is not one.
        let page = if action.needs.as_deref() == Some("yt_transcript") {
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
                    emitter.write(from_session(way, action, url, page))?;
                    continue;
                }
                Some(reason) => Failure::new(Code::Refused, format!("{url}: {reason}")),
            },
            Err(failure) => failure,
        };
        if failure.code == Code::Refused {
            report.refused += 1;
        }
        if record(&mut emitter, &mut report, &mut worst, Some(url), failure)? {
            break;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    close_caps(&mut report, stopped, &mut worst);
    finish(&mut emitter, &report, &log, worst)
}

/// The record for a page read in a session.
fn from_session(way: Way, action: &Action, url: &Url, page: Seen) -> Item {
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

/// Read each address the way its channel is read.
async fn read(global: &Global, jobs: Vec<(Action, Url)>, log: Log) -> Run<Code> {
    let spider = setup::scrape_client(global, log)?;
    let mut emitter = setup::emitter(global, Format::Text)?;
    let mut report = Report {
        targets: jobs.len(),
        ..Report::default()
    };
    let started = Instant::now();
    let caps = Caps::new(global, started, &spider);
    let mut worst = None;
    let mut stopped = None;

    for (action, url) in &jobs {
        // Said before the call, because the call costs credits and the answer
        // is already known.
        if !action.spider_ip {
            report.refused += 1;
            record(
                &mut emitter,
                &mut report,
                &mut worst,
                Some(url),
                Failure::new(Code::Refused, closed(action)),
            )?;
            continue;
        }
        if let Some(reason) = caps.spent(&report) {
            stopped = Some(reason);
            break;
        }
        log.note(format!(
            "reading {url} as {} {}",
            action.channel, action.action
        ));
        let need = if action.wants_metadata() {
            Need::Metadata
        } else if !action.rows.is_empty() {
            Need::Raw
        } else {
            Need::Markdown
        };
        let mut call = spider
            .scrape(url.clone())
            .need(need)
            .budget(caps.budget(global, &report));
        if action.mode.as_deref() == Some("browser") {
            call = call.mode(RequestMode::Browser);
        }
        // The caller's own flags go on last, so a mode typed on the command
        // line wins over the one in the table.
        let call = pin!(call, global, links);
        match call.send_all().await {
            Ok(outcome) => {
                report.attempts += outcome.attempts.len();
                report.cost += outcome.cost;
                report.add_thrift(&outcome.thrift);
                for result in outcome.value.0 {
                    match result {
                        PageResult::Ok(page) => match answer(action, &page) {
                            Ok(item) => {
                                report.served += 1;
                                emitter.write(item)?;
                            }
                            Err(reason) => {
                                report.refused += 1;
                                record(
                                    &mut emitter,
                                    &mut report,
                                    &mut worst,
                                    Some(url),
                                    Failure::new(Code::Refused, format!("{url}: {reason}")),
                                )?;
                            }
                        },
                        PageResult::Failed(failed) => {
                            report.refused += 1;
                            emitter.write(records::failed(&failed))?;
                        }
                    }
                }
            }
            Err(error) => {
                let failure = super::failure(&mut report, error);
                if record(&mut emitter, &mut report, &mut worst, Some(url), failure)? {
                    break;
                }
            }
        }
    }

    report.elapsed_ms = started.elapsed().as_millis() as u64;
    close_caps(&mut report, stopped, &mut worst);
    finish(&mut emitter, &report, &log, worst)
}

/// What to say about a site that does not load yet.
fn closed(action: &Action) -> String {
    let search = channels::named(&action.channel, "search")
        .filter(|one| one.spider_ip)
        .map(|one| {
            format!(
                " spider-agent reach {} search still finds pages there.",
                one.channel
            )
        })
        .unwrap_or_default();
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
        "{} {} does not load through Spider yet, so nothing was sent and nothing was spent.{search}{sign_in}",
        action.channel, action.action
    )
}

/// The record for a page, or why it is not an answer.
fn answer(action: &Action, page: &Page) -> Result<Item, String> {
    let mut item = records::page(page);
    let text = if action.wants_metadata() {
        let metadata = page
            .metadata
            .as_ref()
            .and_then(|found| serde_json::to_value(found).ok())
            .unwrap_or(Value::Null);
        described(action, &metadata)?
    } else {
        match &page.body {
            Body::Empty => String::new(),
            _ => page.text().unwrap_or_default().to_string(),
        }
    };
    let rows = !action.rows.is_empty();
    let text = if rows { action.listed(&text)? } else { text };
    if let Some(reason) = action.wall(&text).or_else(|| action.unproven(&text)) {
        return Err(reason.to_string());
    }
    let lean = action.leaned(&text);
    if let Value::Object(value) = &mut item.value {
        value.insert("channel".into(), json!(action.channel));
        value.insert("action".into(), json!(action.action));
        if rows || action.wants_metadata() {
            value.insert("body".into(), json!(text));
        } else if let Some(lean) = &lean {
            value.insert("body".into(), json!(lean));
        }
    }
    if rows || action.wants_metadata() {
        item = item.with_text(text, "txt");
    } else if let Some(lean) = lean {
        item = item.with_text(lean, "md");
    }
    Ok(item)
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
    if let Some(needed) = &action.needs {
        let found = field(needed).ok_or_else(|| match needed.as_str() {
            "yt_transcript" => "no transcript came back for this video".to_string(),
            _ => format!("the page came back without its {needed}"),
        })?;
        if needed == "yt_transcript" {
            return Ok(found);
        }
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
    fn a_missing_transcript_is_a_failure_and_not_the_description() {
        let action = channels::named("youtube", "transcript").unwrap();
        let without = json!({ "title": "T", "description": "D" });
        assert!(described(&action, &without)
            .unwrap_err()
            .contains("no transcript"));
        let with = json!({ "title": "T", "yt_transcript": "words said" });
        assert_eq!(described(&action, &with).unwrap(), "words said");
    }

    #[test]
    fn a_removed_video_is_a_wall_and_not_a_description() {
        let action = channels::named("youtube", "video").unwrap();
        let shell = json!({ "description": "Enjoy the videos and music you love, upload original content, and share it all" });
        let text = described(&action, &shell).unwrap();
        assert!(action.wall(&text).is_some());
    }

    #[test]
    fn a_site_that_does_not_load_says_so_and_names_what_does() {
        let thread = channels::named("reddit", "thread").unwrap();
        assert!(closed(&thread).contains("reach reddit search"));
        assert!(closed(&thread).contains("--signed-in"));
        let post = channels::named("x", "post").unwrap();
        assert!(!closed(&post).contains("search still"));
        // X shows a blank page even to a person, so there is nowhere to sign in.
        assert!(!closed(&post).contains("--signed-in"));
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
