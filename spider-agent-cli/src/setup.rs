//! Turning a command line into a client, a need and a list of addresses.

use std::io::{IsTerminal, Read};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use url::{ParseError, Url};

use spider_cloud_agent::auth::router::{self, StoredRouter};
use spider_cloud_agent::params::{Cache, CacheControl, Country, ProxyPool, RequestMode};
use spider_cloud_agent::DeclaredNeed;
use spider_cloud_agent::{Budget, Credits, Error, Need, Spider, SpiderBuilder};

use crate::cli::{Format, Global, Goal, Mode, Pool, Targets};
use crate::emit::{Emitter, FileRules};
use crate::exit::{Code, Failure, Run};
use crate::progress::Log;

/// Read a file, or stdin when the name is a single dash.
///
/// A byte order mark at the start is dropped. An editor on Windows writes one
/// in front of a list of addresses or a selector map, and it is part of
/// neither: left in, the first address fails to parse and a JSON file is
/// refused at its first byte.
pub fn source(spec: &str) -> Run<String> {
    let text = if spec == "-" && crate::session::active() {
        // Inside the server stdin carries the protocol, so a dash names the
        // text the tool call brought with it and never the real stream.
        crate::session::input()
            .ok_or_else(|| Failure::usage("this tool call carries no input to read"))?
    } else if spec == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| Failure::usage(format!("could not read stdin: {e}")))?;
        text
    } else {
        std::fs::read_to_string(spec)
            .map_err(|e| Failure::usage(format!("could not read {spec}: {e}")))?
    };
    Ok(without_bom(text))
}

/// The text with a leading byte order mark removed.
fn without_bom(text: String) -> String {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => text,
    }
}

/// The addresses to work on.
///
/// Named on the command line, read from a file, or read from stdin when
/// nothing was named and stdin is a pipe. That last case is what makes
/// `cat urls.txt | spider-agent extract ...` work without a shell loop.
pub fn addresses(targets: &Targets) -> Run<Vec<Url>> {
    let mut raw: Vec<String> = targets.urls.clone();
    if let Some(spec) = &targets.urls_from {
        raw.extend(lines(&source(spec)?));
    }
    if raw.is_empty() && !crate::session::active() && !std::io::stdin().is_terminal() {
        raw.extend(lines(&source("-")?));
    }
    if raw.is_empty() {
        return Err(Failure::usage(
            "no address. Name one, pass --urls-from, or pipe a list on stdin.",
        ));
    }
    parse_all(&raw)
}

/// Non-empty lines, with comments and surrounding space removed.
fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Parse every address, naming the one that is not an address.
///
/// A bare word gets the command list pointed at it, because typing a command
/// this version does not have is the ordinary way to land here: anything that
/// is not a known command is read as an address to fetch.
pub fn parse_all(raw: &[String]) -> Run<Vec<Url>> {
    let mut out = Vec::with_capacity(raw.len());
    for one in raw {
        out.push(address(one).map_err(|e| {
            let hint = if one.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                ". If you meant a command, spider-agent --help lists them.".to_string()
            } else if Path::new(one).is_file() {
                format!(". It is a file here. --urls-from {one} reads the links in it.")
            } else {
                String::new()
            };
            Failure::usage(format!("{one} is not an address: {e}{hint}"))
        })?);
    }
    Ok(out)
}

/// The address that a text is for. A person leaves the scheme off.
pub fn address(typed: &str) -> Result<Url, ParseError> {
    // This comes first, because the name of a site before a port reads as a
    // scheme, as in `example.com:8080`.
    if starts_with_a_host(typed) {
        return Url::parse(&format!("https://{typed}"));
    }
    let parsed = Url::parse(typed)?;
    if parsed.scheme().contains('.') {
        return Err(ParseError::InvalidPort);
    }
    Ok(parsed)
}

/// What the name of a file ends with, where no site has such a name.
const FILES: [&str; 37] = [
    "bak", "cfg", "conf", "css", "csv", "doc", "docx", "gif", "gz", "htm", "html", "ini", "jpeg",
    "jpg", "js", "json", "jsonl", "lock", "log", "ndjson", "pdf", "png", "ppt", "pptx", "rtf",
    "sql", "svg", "tar", "toml", "ts", "tsv", "txt", "webp", "xls", "xlsx", "xml", "yaml",
];

/// What the names of sites and those of files both end with. A file with such a
/// name has it in capitals when it is a README or the like.
const SHARED: [&str; 5] = ["md", "py", "rs", "sh", "zip"];

/// Whether it starts with the name of a site, such as `example.com`, or with the
/// four numbers of one. A version has dots as well, and so has the name of a
/// file, whether that is on this machine or not.
fn starts_with_a_host(typed: &str) -> bool {
    let place = typed.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = place.split_once(':').unwrap_or((place, "443"));
    if port.parse::<u16>().is_err() || Path::new(typed).is_file() {
        return false;
    }
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let named = |part: &str| {
        let fits = |one: char| one.is_alphanumeric() || matches!(one, '-' | '_');
        !part.is_empty() && part.chars().all(fits)
    };
    let Some((name, end)) = host.rsplit_once('.') else {
        return false;
    };
    let end = end.to_lowercase();
    // A name in another alphabet can be written in this one, and then it has
    // numbers in it.
    let ends = end.starts_with("xn--") || end.chars().all(char::is_alphabetic);
    let capitals = place == typed && !name.contains(char::is_lowercase);
    let file = FILES.contains(&end.as_str()) || (capitals && SHARED.contains(&end.as_str()));
    host.split('.').all(named) && ends && !file
}

/// What the run asks the service for.
///
/// Passing selectors means fields, whatever the goal said, because a caller
/// who wrote a selector map wanted the fields and not the page.
pub fn need(goal: Goal, selectors: Option<&str>, at: Option<&str>) -> Run<Need> {
    if let Some(spec) = selectors {
        return fields(spec, at);
    }
    Ok(match goal {
        Goal::Text => Need::Text,
        Goal::Markdown => Need::Markdown,
        Goal::Html => Need::Html,
        Goal::Links => Need::Links,
        Goal::Metadata => Need::Metadata,
        Goal::Screenshot => Need::screenshot(),
        Goal::Raw => Need::Raw,
        Goal::Fields => {
            return Err(Failure::usage(
                "--goal fields needs --selectors, a JSON object of field name to selector.",
            ))
        }
    })
}

/// What the router is told the request wants, for the local `route` command.
pub fn declared(goal: Goal) -> DeclaredNeed {
    match goal {
        Goal::Text => DeclaredNeed::Text,
        Goal::Markdown => DeclaredNeed::Markdown,
        Goal::Html => DeclaredNeed::Html,
        Goal::Links => DeclaredNeed::Links,
        Goal::Metadata => DeclaredNeed::Metadata,
        Goal::Fields => DeclaredNeed::Fields,
        Goal::Screenshot => DeclaredNeed::Screenshot,
        Goal::Raw => DeclaredNeed::Raw,
    }
}

/// Read a selector map.
///
/// `{"price": ".price", "title": ["h1", ".product-title"]}`. Several
/// expressions on one name are tried in order, so the precise one goes first.
pub fn fields(spec: &str, at: Option<&str>) -> Run<Need> {
    let text = source(spec)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| Failure::usage(format!("the selector map in {spec} is not JSON: {e}")))?;
    fields_from_value(&value, at)
}

/// The same map, already parsed.
///
/// A plan file carries its selectors inline, and writing them back out to a
/// file so they could be read again would be a round trip for nothing.
pub fn fields_from_value(value: &Value, at: Option<&str>) -> Run<Need> {
    let Value::Object(map) = value.clone() else {
        return Err(Failure::usage(
            "a selector map has to be a JSON object of field name to selector.",
        ));
    };
    if map.is_empty() {
        return Err(Failure::usage(
            "the selector map is empty, so the request would ask for nothing.",
        ));
    }

    let mut pairs: Vec<(String, String)> = Vec::new();
    for (name, selector) in map {
        match selector {
            Value::String(one) => pairs.push((name, one)),
            Value::Array(many) => {
                for one in many {
                    match one {
                        Value::String(one) => pairs.push((name.clone(), one)),
                        other => {
                            return Err(Failure::usage(format!(
                                "the selectors for {name} have to be strings, and one is {other}."
                            )))
                        }
                    }
                }
            }
            other => {
                return Err(Failure::usage(format!(
                    "the selector for {name} has to be a string or a list of strings, and it is {other}."
                )))
            }
        }
    }

    let mut spec = spider_cloud_agent::thrift::FieldSpec::new(Vec::<(String, String)>::new());
    for (name, selector) in pairs {
        spec.push(name, &selector);
    }
    if let Some(path) = at {
        spec = spec.at(path);
    }
    Ok(Need::Fields(spec))
}

/// The caps one operation runs under.
pub fn budget(global: &Global) -> Budget {
    let mut budget = Budget::default();
    if let Some(credits) = global.budget {
        budget = budget.with_credits(Credits::new(credits));
    }
    if let Some(credits) = global.max_per_page {
        budget = budget.with_per_page_credits(Credits::new(credits));
    }
    if let Some(attempts) = global.attempts {
        budget = budget.with_attempts(attempts);
    }
    if let Some(seconds) = global.wall {
        budget = budget.with_wall(Duration::from_secs(seconds));
    }
    budget
}

/// A client carrying the caps, for a command that fetches no page.
///
/// The stored router is not read here. It only ever reaches a page request, and
/// a broken router file has no business failing a balance read.
pub fn client(global: &Global) -> Run<Spider> {
    build_client(global, global.budget, None, false, |builder| builder)
}

/// A client for `scrape` and for what `reach` reads, which the service answers
/// for a caller with no account. With no key on the machine it is built anyway and says so
/// once, unless this run turned that off.
pub fn scrape_client(global: &Global, log: Log) -> Run<Spider> {
    scrape_client_with(global, log, |builder| builder)
}

/// The same, with what the command sets on it itself.
pub fn scrape_client_with(
    global: &Global,
    log: Log,
    own: impl FnOnce(SpiderBuilder) -> SpiderBuilder,
) -> Run<Spider> {
    let keyless = !keyless_refused() && !credentials_file_present();
    let spider = build_client(global, global.budget, Some(log), keyless, own)?;
    if !spider.raw().has_key() && !KEYLESS_NOTED.swap(true, Ordering::Relaxed) {
        log.say("no key found, so this runs without an account, at a limited rate. Run spider-agent login for anything more");
    }
    Ok(spider)
}

/// The environment variable that makes `scrape` and `reach` refuse without a
/// key, set to any value.
pub const NO_KEYLESS_ENV: &str = "SPIDER_AGENT_NO_KEYLESS";

/// Whether this run refuses to send a call with no key.
fn keyless_refused() -> bool {
    std::env::var_os("SPIDER_AGENT_NO_KEYLESS").is_some_and(|v| !v.is_empty())
}

/// Whether this machine has a credentials file, readable or not.
///
/// A file that is there and gave no key is a key that could not be read, and
/// that is a failure to report. Going out with no account instead would turn
/// a broken sign in into a quiet change of who the call is made as.
fn credentials_file_present() -> bool {
    let name = std::path::Path::new(spider_cloud_agent::auth::CREDENTIALS_PATH).file_name();
    match (spider_cloud_agent::auth::store::spider_dir(), name) {
        (Some(dir), Some(name)) => dir.join(name).exists(),
        _ => false,
    }
}

/// Said once per run, however many clients the run builds.
static KEYLESS_NOTED: AtomicBool = AtomicBool::new(false);

/// A client for a command that fetches pages, carrying the stored router
/// unless this run skips it.
pub fn fetching_client(global: &Global, log: Log) -> Run<Spider> {
    build_client(global, global.budget, Some(log), false, |builder| builder)
}

/// The same, with the shared run cap a plan supplied.
pub fn client_with_credits(global: &Global, credits: Option<f64>, log: Log) -> Run<Spider> {
    build_client(global, credits, Some(log), false, |builder| builder)
}

/// The environment variable that skips the stored router, set to any value.
pub const NO_ROUTER_ENV: &str = "SPIDER_AGENT_NO_ROUTER";

/// Whether this run leaves the stored router alone.
pub fn router_skipped(global: &Global) -> bool {
    global.no_router || std::env::var_os("SPIDER_AGENT_NO_ROUTER").is_some_and(|v| !v.is_empty())
}

/// Said once per run, however many clients the run builds.
static ROUTER_NOTED: AtomicBool = AtomicBool::new(false);

/// The same, for the optimizer.
#[cfg(feature = "optimize")]
static OPTIMIZER_NOTED: AtomicBool = AtomicBool::new(false);

fn build_client(
    global: &Global,
    credits: Option<f64>,
    fetching: Option<Log>,
    keyless: bool,
    own: impl FnOnce(SpiderBuilder) -> SpiderBuilder,
) -> Run<Spider> {
    let mut builder = own(Spider::builder().budget(budget(global)).keyless(keyless));
    // Inside the server every call shares one client, so the second call
    // reuses the connection the first one opened.
    if let Some(shared) = crate::session::http_client() {
        builder = builder.http_client(shared);
    }
    if let Some(cap) = credits {
        builder = builder.run_budget(spider_cloud_agent::RunBudget::new(Credits::new(cap)));
    }
    // Read here rather than through the builder's own switch, so a file that
    // cannot be used is reported as the router file and not as the client.
    if fetching.is_some() && !router_skipped(global) {
        if let Some(stored) = stored_router()? {
            builder = builder.provider_router(stored);
        }
    }
    // The weights are read here too, so a file that cannot be used stops the
    // run before the first page is paid for.
    #[cfg(feature = "optimize")]
    let mut optimizer_note: Option<String> = None;
    if fetching.is_some() {
        let settings = crate::optimize::settings(global)?;
        #[cfg(feature = "optimize")]
        if let Some(ready) = crate::optimize::build(&settings)? {
            builder = builder.optimizer(ready.optimizer);
            optimizer_note = Some(ready.note);
        }
        #[cfg(not(feature = "optimize"))]
        crate::optimize::build(&settings)?;
    }
    let spider = builder.build().map_err(Failure::from)?;
    if let (Some(log), Some(stored)) = (fetching, spider.provider_router()) {
        if !ROUTER_NOTED.swap(true, Ordering::Relaxed) {
            log.say(router_note(stored));
        }
    }
    #[cfg(feature = "optimize")]
    if let (Some(log), Some(note)) = (fetching, optimizer_note) {
        if !OPTIMIZER_NOTED.swap(true, Ordering::Relaxed) {
            log.say(note);
        }
    }
    Ok(spider)
}

/// The stored router, or `None` when there is none, with a file that cannot be
/// used reported under the code its failure belongs to and the way past it.
pub fn stored_router() -> Run<Option<StoredRouter>> {
    router::load().map_err(|error| {
        let code = match &error {
            Error::Config(_) => Code::Usage,
            _ => Code::Output,
        };
        Failure::new(
            code,
            format!(
                "the stored router cannot be used: {error}. Replace it with spider-agent router set, remove it with spider-agent router clear, or pass --no-router"
            ),
        )
    })
}

/// The stderr line for a run that carries the stored router. It names the
/// provider, the mode and the funding rule, and nothing that is a key.
pub fn router_note(stored: &StoredRouter) -> String {
    let router = &stored.router;
    let parts: Vec<String> = [
        ("provider", &router.provider),
        ("mode", &router.mode),
        ("funding", &router.funding),
    ]
    .into_iter()
    .filter_map(|(name, value)| value.as_ref().map(|value| format!("{name} {value}")))
    .collect();
    if parts.is_empty() {
        "using stored router".to_string()
    } else {
        format!("using stored router: {}", parts.join(", "))
    }
}

/// The fetch mode the caller fixed, when they fixed one.
pub fn mode(global: &Global) -> Option<RequestMode> {
    // The router modes and the optimizer modes share the type and never parse
    // on this flag.
    global.mode.and_then(|mode| match mode {
        Mode::Http => Some(RequestMode::Http),
        Mode::Smart => Some(RequestMode::Smart),
        Mode::Browser => Some(RequestMode::Browser),
        Mode::Fallback | Mode::First | Mode::Off | Mode::Shadow | Mode::Apply => None,
    })
}

/// The pool the caller fixed, when they fixed one.
pub fn pool(global: &Global) -> Option<ProxyPool> {
    global.proxy.map(|pool| match pool {
        Pool::Isp => ProxyPool::Isp,
        Pool::Residential => ProxyPool::Residential,
    })
}

/// The country the caller asked to appear to be in.
pub fn country(global: &Global) -> Run<Option<Country>> {
    match &global.country {
        None => Ok(None),
        Some(code) if code.trim().is_empty() => Err(Failure::usage("the country is empty.")),
        Some(code) => match Country::new(code) {
            Some(country) => Ok(Some(country)),
            None => Err(Failure::usage(format!(
                "{code} is not a two letter country code."
            ))),
        },
    }
}

/// Take a stored copy of a page only when it is this young.
pub fn no_older_than(seconds: u64) -> Cache {
    Cache::Control(CacheControl {
        max_age: Some(seconds.saturating_mul(1_000)),
        // Without it the service never looks for a stored page.
        skip_browser: Some(true),
        ..CacheControl::default()
    })
}

/// Apply the settings the caller fixed, and nothing else.
///
/// One macro rather than one function per builder, because the curated surface
/// is the same shape on every operation without being a trait.
macro_rules! pin {
    ($builder:expr, $global:expr) => {{
        let mut builder = $builder;
        if let Some(mode) = $crate::setup::mode($global) {
            builder = builder.mode(mode);
        }
        if let Some(pool) = $crate::setup::pool($global) {
            builder = builder.proxy(pool);
        }
        if let Some(country) = $crate::setup::country($global)? {
            builder = builder.country(country);
        }
        if let Some(seconds) = $global.timeout {
            builder = builder.timeout(std::time::Duration::from_secs(seconds));
        }
        if let Some(seconds) = $global.max_age {
            builder.params_mut().cache = Some($crate::setup::no_older_than(seconds));
        }
        if $global.session {
            builder = builder.session(true);
        }
        if let Some(tokens) = $global.max_tokens {
            builder = builder.max_tokens(tokens);
        }
        builder
    }};
    // The operations that fetch a page and can hand its links back with it.
    // Separate from the common form because the links operation already
    // returns them and the transform operation fetches nothing.
    ($builder:expr, $global:expr, links) => {{
        let mut builder = $crate::setup::pin!($builder, $global);
        if $global.with_links {
            builder = builder.page_links(true);
        }
        builder
    }};
}

pub(crate) use pin;

/// The shape to write, from the flags and the command's own default.
pub fn format(global: &Global, default: Format) -> Format {
    if global.json {
        return Format::Json;
    }
    if global.ndjson {
        return Format::Ndjson;
    }
    global.format.unwrap_or(default)
}

/// Open the destination the caller named.
pub fn emitter(global: &Global, default: Format) -> Run<Emitter> {
    // Inside the server stdout carries the protocol. The results go to the
    // tool call's own buffer, and the server sends them as its answer.
    if let Some(sink) = crate::session::sink() {
        return Ok(Emitter::to_stream(format(global, default), Box::new(sink)));
    }
    Emitter::open(
        format(global, default),
        global.output.as_deref(),
        global.output_dir.as_deref(),
        FileRules {
            force: global.force,
            mkdir: global.mkdir,
            append: global.append,
        },
    )
}

/// Refuse to write bytes into a terminal.
///
/// A picture printed to a tty is a scrambled prompt and nothing else, so this
/// is a usage failure rather than a surprise.
pub fn refuse_bytes_on_a_terminal(global: &Global) -> Run<()> {
    if global.output.is_none() && global.output_dir.is_none() && std::io::stdout().is_terminal() {
        return Err(Failure::new(
            Code::Usage,
            "a picture needs somewhere to go. Pass --output or --output-dir, or redirect stdout.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // A test may unwrap and may panic: a test that cannot set itself up should
    // fail loudly rather than quietly measure nothing.
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn comments_and_blank_lines_are_not_addresses() {
        let read = lines("# a note\n\nhttps://example.com\n  https://example.com/a  \n");
        assert_eq!(
            read,
            vec![
                "https://example.com".to_string(),
                "https://example.com/a".to_string()
            ]
        );
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_text() {
        assert_eq!(
            without_bom("\u{feff}https://example.com\n".to_string()),
            "https://example.com\n"
        );
        assert_eq!(
            without_bom("https://example.com\n".to_string()),
            "https://example.com\n"
        );
        // Only the one at the start. One inside the text is the file's own.
        assert_eq!(without_bom("a\u{feff}b".to_string()), "a\u{feff}b");
    }

    #[test]
    fn an_address_that_is_not_one_names_itself() {
        let failed = parse_all(&["not a url".to_string()]).expect_err("a usage failure");
        assert_eq!(failed.code, Code::Usage);
        assert!(failed.message.contains("not a url"), "{failed}");
    }

    #[test]
    fn an_address_can_leave_its_scheme_off() {
        for (typed, want) in [
            ("example.com", "https://example.com/"),
            (
                "Docs.Example.com/a?b=c#d",
                "https://docs.example.com/a?b=c#d",
            ),
            (
                "my_shop.example.co.uk?a",
                "https://my_shop.example.co.uk/?a",
            ),
            ("http://example.com/a", "http://example.com/a"),
            ("example.com:8080/a?b", "https://example.com:8080/a?b"),
            ("example.com:443", "https://example.com/"),
            ("203.0.113.7:8080/x", "https://203.0.113.7:8080/x"),
            ("198.51.100.1/admin", "https://198.51.100.1/admin"),
            ("docs.rs/tokio", "https://docs.rs/tokio"),
            ("obsidian.md", "https://obsidian.md/"),
            ("Example.sh", "https://example.sh/"),
            ("README.md/x", "https://readme.md/x"),
            ("example.com/report.pdf", "https://example.com/report.pdf"),
            ("b\u{fc}cher.de", "https://xn--bcher-kva.de/"),
            ("xn--e1afmkfd.xn--p1ai", "https://xn--e1afmkfd.xn--p1ai/"),
            // These have a scheme, or what reads as one.
            ("intranet:3000", "intranet:3000"),
            ("mailto:ann@example.com", "mailto:ann@example.com"),
        ] {
            let parsed = address(typed).map(|url| url.to_string());
            assert_eq!(parsed.as_deref(), Ok(want), "{typed}");
        }
        for typed in [
            "scrap",
            "a b.com",
            "ann@example.com",
            ".com",
            "example..com",
            "./a.b",
            "a/b.c",
            "",
            // A version, a number, and too many or too large ones for a host.
            "1.5",
            "0.12.0",
            "v1.5",
            "1.2.3.4.5",
            "256.1.1.1",
            // A file that is not there.
            "report.pdf",
            "node.js",
            "file.tar.gz",
            "Urls.TXT",
            "README.md",
            "NOTES.md",
            "SETUP.PY",
            "a.7z",
            "page.html/a",
            // No port.
            "example.com:",
            "example.com:a",
            "example.com:99999",
        ] {
            assert!(address(typed).is_err(), "{typed}");
        }
        // The tests run in the folder of this crate, which has that file.
        let failed = parse_all(&["Cargo.toml".to_string()]).expect_err("a usage failure");
        assert!(
            failed.message.contains("--urls-from Cargo.toml"),
            "{failed}"
        );
        let failed = parse_all(&["scrap".to_string()]).expect_err("a usage failure");
        assert!(failed.message.contains("--help"), "{failed}");
    }

    #[test]
    fn a_goal_of_fields_without_selectors_is_a_usage_failure() {
        let failed = need(Goal::Fields, None, None).expect_err("a usage failure");
        assert_eq!(failed.code, Code::Usage);
    }

    #[test]
    fn every_other_goal_needs_nothing_else() {
        for goal in [
            Goal::Text,
            Goal::Markdown,
            Goal::Html,
            Goal::Links,
            Goal::Metadata,
            Goal::Screenshot,
            Goal::Raw,
        ] {
            assert!(need(goal, None, None).is_ok(), "{goal:?}");
        }
    }
}
