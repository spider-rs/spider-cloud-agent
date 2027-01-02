//! A fetched page, a fetch that failed, and the advice that comes with a failure.

use crate::response::content::Body;
use crate::response::costs::{Costs, Credits};
use crate::response::metadata::Metadata;
use crate::status::{PageClass, PageStatus};
use spider_route::features::{extension_of, ExtClass};
use std::collections::BTreeMap;
use std::time::Duration;
use url::Url;

/// Everything the transport read out of one response, before it is sorted into a
/// success or a failure.
#[derive(Debug, Clone)]
pub(crate) struct PageParts {
    pub url: Url,
    pub status: PageStatus,
    pub body: Body,
    pub duration: Option<Duration>,
    pub call_elapsed: Duration,
    pub json_data: Option<serde_json::Value>,
    pub request_map: Option<serde_json::Value>,
    pub response_map: Option<serde_json::Value>,
    pub trace: Option<serde_json::Value>,
    pub costs: Costs,
    pub metadata: Option<Metadata>,
    pub links: Option<Vec<Url>>,
    pub headers: Option<BTreeMap<String, String>>,
    pub cookies: Option<BTreeMap<String, String>>,
    pub error: Option<String>,
}

#[cfg(test)]
// Test-only helper: a test that cannot build its own fixture should stop
// loudly rather than quietly assert nothing.
#[allow(clippy::expect_used)]
impl PageParts {
    /// A minimal set of parts, for tests that only care about the status.
    pub(crate) fn for_test(url: &str, code: u16) -> Self {
        PageParts {
            url: Url::parse(url).expect("a test url"),
            status: PageStatus::new(code),
            body: Body::Text("hello".into()),
            duration: Some(Duration::from_millis(80)),
            call_elapsed: Duration::from_millis(120),
            json_data: None,
            request_map: None,
            response_map: None,
            trace: None,
            costs: Costs {
                total_cost: Credits::new(4.0).into(),
                ..Costs::default()
            },
            metadata: None,
            links: None,
            headers: None,
            cookies: None,
            error: None,
        }
    }
}

/// A page the target site served.
///
/// A fetched `Page` exists only for a 2xx target status. That is a guarantee of the type, not a
/// convention: the constructor checks the status and hands back a [`FailedPage`] when it
/// is anything else, and the fields cannot be filled in from outside the crate. So code
/// holding a `Page` does not have to check whether the fetch worked. Converted
/// documents from `transform` are the explicit exception: nothing was fetched,
/// so their target status can be unknown (zero).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Page {
    /// The address the content was served from, after redirects.
    pub url: Url,
    /// The status the site returned, or unknown for a converted document.
    pub status: PageStatus,
    /// The content.
    pub body: Body,
    /// How long the service spent on this page, when the reply said.
    ///
    /// Read from the wire's `duration_elasped_ms`, which the service writes on
    /// every page it fetches and leaves off a converted document. Before
    /// 0.4 this held the whole call's wall time, which is now
    /// [`Page::call_elapsed`].
    pub duration: Option<Duration>,
    /// Wall time of the API call this page arrived in. Every page in one
    /// reply shares it, so on a crawl it is the time for the batch and not
    /// for the page.
    pub call_elapsed: Duration,
    /// The structured data the page declared, such as its JSON-LD blocks.
    /// Present when the request set `return_json_data`. Keyed by where the
    /// data came from, and the values keep the shape the page gave them.
    pub json_data: Option<serde_json::Value>,
    /// The requests the page made while it rendered, keyed by address, with
    /// the time each went out. Present when the request set the event
    /// tracker's `requests`.
    pub request_map: Option<serde_json::Value>,
    /// The responses the page received while it rendered, keyed by address,
    /// with the byte count of each. Present when the request set the event
    /// tracker's `responses`.
    pub response_map: Option<serde_json::Value>,
    /// The phase trace of the fetch, as the service records it: a list of
    /// `[name, at_ms, duration_ms]` rows with an optional fourth detail
    /// string. Present when the request set the event tracker's
    /// `automation` and the account is switched on for tracing.
    pub trace: Option<serde_json::Value>,
    /// What the service said went wrong, when it said anything. A served page
    /// can still carry one: a fetch that fell back or a step that was
    /// skipped is reported here without changing the status.
    pub error: Option<String>,
    /// What the fetch cost.
    pub costs: Costs,
    /// Page metadata, when the request asked for it.
    pub metadata: Option<Metadata>,
    /// Links found on the page, when the request asked for them.
    pub links: Option<Vec<Url>>,
    /// Response headers, when the request asked for them.
    pub headers: Option<BTreeMap<String, String>>,
    /// Cookies set on the response, as names and values. Legacy wire strings
    /// are split at semicolons and the first equals sign in each pair.
    pub cookies: Option<BTreeMap<String, String>>,
    /// Whether it came back the way a page is before its scripts have run:
    /// its title with next to nothing under it, or a few words that ask for
    /// JavaScript. Read off a page asked for as text or as Markdown.
    ///
    /// A request for one page that leaves the mode open asks for such a page
    /// once more, in a browser, and this stays set when that brought nothing
    /// better. A page that has next to nothing to say looks the same.
    pub undrawn: bool,
}

/// The most letters and digits under a title on a page that says no more than
/// its title. Grafana has 39 there while it starts, and example.com has 130 on
/// a page that is complete.
const UNDER_TITLE: usize = 60;

/// The most on a page that asks for JavaScript in place of what it is about, or
/// that says it is loading.
const ASKING: usize = 400;

/// The most bytes that so few letters can take with the links around them, so
/// a long page costs nothing to tell apart.
const ASKING_BYTES: usize = 8 * 1024;

/// What a page that asks says, in small letters. The first is the same in every
/// language, and the second is what Trello shows.
const ASKS: [&str; 2] = ["javascript", "browser was unable to load"];

/// What a line says for a part that has yet to come, in small letters. It can
/// stand for all that a page is about, as on an issue of Chromium, or for the
/// README under the facts of a GitLab project.
const TO_COME: &str = "loading";

/// What a person sees of a page in Markdown, which is all but the addresses of
/// its links and pictures. One address can be longer than such a page.
fn shown(text: &str) -> String {
    let mut parts = text.split("](");
    let first = parts.next().unwrap_or_default().to_string();
    parts.fold(first, |mut seen, part| {
        seen.push(']');
        seen.push_str(part.split_once(')').map_or(part, |(_, after)| after));
        seen
    })
}

/// Whether a text is what a page says before its scripts have run.
fn undrawn(text: &str) -> bool {
    if text.len() > ASKING_BYTES {
        return false;
    }
    let letters = |text: &str| text.chars().filter(|one| one.is_alphanumeric()).count();
    let text = shown(text);
    let small = text.to_lowercase();
    let waits = |line: &str| line.trim_matches([' ', '.', '\u{2026}', '*', '_']) == TO_COME;
    let asks = ASKS.iter().any(|one| small.contains(one)) || small.lines().any(waits);
    if letters(&text) <= ASKING && asks {
        return true;
    }
    let text = text.trim();
    let (title, under) = text.split_once('\n').unwrap_or((text, ""));
    // A title has a word in it, which is two characters in Chinese and is more
    // than the OK of a health check or the go1.27 of a version file.
    let word: usize = title
        .chars()
        .filter(|one| one.is_alphabetic())
        .map(char::len_utf8)
        .sum();
    // Data is no title, and a heading stands on the page itself.
    let other = title.starts_with(['{', '[', '<', '"', '#']);
    word > 2 && !other && letters(title) <= TITLE && letters(under) <= UNDER_TITLE
}

/// The most letters and digits in a title. More than that on one line is a text.
const TITLE: usize = 160;

/// Whether a text begins with the name of the file in its address, as the title
/// of a page about that file does. A file seldom begins with its own name.
fn is_about(at: &Url, text: &str) -> bool {
    let name = at.path().rsplit('/').next().unwrap_or_default();
    // The name can have a space in it, which an address writes as a mark.
    let name = url::form_urlencoded::parse(name.as_bytes()).next();
    let title = text.trim_start().lines().next().unwrap_or_default();
    name.is_some_and(|(name, _)| title.contains(name.as_ref()))
}

/// The characters at the beginning of a text that tell whether it is one.
const BEGINNING: usize = 4_000;

/// Whether a text is the bytes of a file, as far as its beginning says. One
/// character in twenty may stand for nothing, because a page in an old
/// encoding has some of those as well.
fn is_bytes(text: &str) -> bool {
    let (mut seen, mut odd) = (0usize, 0usize);
    for one in text.chars().take(BEGINNING) {
        let plain = matches!(one, '\n' | '\r' | '\t' | '\u{c}' | '\u{1b}');
        let nothing = one == char::REPLACEMENT_CHARACTER || (one.is_control() && !plain);
        seen += 1;
        odd += usize::from(nothing);
    }
    odd * 20 > seen
}

impl Page {
    /// Sort one response into a page or a failure.
    ///
    /// The status is the only thing that decides. A non-2xx target status can never
    /// produce a `Page`.
    // Both sides of this result are whole responses, so one is always going to be large.
    // Boxing either would buy an allocation on every fetch to quiet a lint.
    #[allow(clippy::result_large_err)]
    pub(crate) fn try_from_parts(parts: PageParts) -> Result<Page, FailedPage> {
        if !parts.status.is_ok() {
            return Err(FailedPage::from_parts(parts));
        }
        Ok(Self::document_from_parts(parts))
    }

    /// Transform has no target HTTP response. Keep its unknown status explicit.
    pub(crate) fn document_from_parts(parts: PageParts) -> Page {
        Page {
            url: parts.url,
            status: parts.status,
            body: parts.body,
            duration: parts.duration,
            call_elapsed: parts.call_elapsed,
            json_data: parts.json_data,
            request_map: parts.request_map,
            response_map: parts.response_map,
            trace: parts.trace,
            error: parts.error,
            costs: parts.costs,
            metadata: parts.metadata,
            links: parts.links,
            headers: parts.headers,
            cookies: parts.cookies,
            undrawn: false,
        }
    }

    /// What the fetch cost.
    pub fn cost(&self) -> Credits {
        self.costs.total()
    }

    /// The content as text, when the body is text.
    pub fn text(&self) -> Option<&str> {
        self.body.as_str()
    }

    /// Whether the site answered with a 2xx and nothing in it.
    ///
    /// This is the failure that does not look like one. A heavier request usually fixes
    /// it.
    pub fn is_blank(&self) -> bool {
        self.body.is_empty()
    }
}

/// A fetch the target site did not serve.
///
/// Most of these still cost credits, which is why the cost is carried here and not only
/// on the success. See [`crate::status::PageStatus::consumes_credits`].
///
/// The site's answer travels with the failure. A 403 comes with the block
/// page, a 401 with the sign-in form, and a 404 with whatever the site shows
/// for a missing page, and the service sends that body, its metadata, headers,
/// cookies and links exactly as it would for a 200. They are kept here, filtered
/// by what the request asked for, because the body is how a caller tells a
/// captcha from a login wall, and a hint alone cannot say which one it saw.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FailedPage {
    /// The address that was asked for.
    pub url: Url,
    /// The status the site returned.
    pub status: PageStatus,
    /// What the API said went wrong, when it said anything.
    pub error: Option<String>,
    /// What the attempt cost. A 403, a 404 and a 429 are all billed.
    pub costs: Costs,
    /// What to change before trying again.
    pub hint: Hint,
    /// What the site answered with, in the format the request asked for.
    /// [`Body::Empty`] when the request asked for no page bytes or the site
    /// sent none.
    pub body: Body,
    /// How long the service spent on this page, when the reply said.
    pub duration: Option<Duration>,
    /// Wall time of the API call this page arrived in.
    pub call_elapsed: Duration,
    /// The structured data the page declared, when the request asked for it.
    pub json_data: Option<serde_json::Value>,
    /// The requests the page made while it rendered, when the request asked.
    pub request_map: Option<serde_json::Value>,
    /// The responses the page received while it rendered, when the request asked.
    pub response_map: Option<serde_json::Value>,
    /// The phase trace of the fetch, when the request asked and the account
    /// is switched on for tracing.
    pub trace: Option<serde_json::Value>,
    /// Page metadata, when the request asked for it.
    pub metadata: Option<Metadata>,
    /// Links found on the page, when the request asked for them.
    pub links: Option<Vec<Url>>,
    /// Response headers, when the request asked for them.
    pub headers: Option<BTreeMap<String, String>>,
    /// Cookies set on the response, when the request asked for them.
    pub cookies: Option<BTreeMap<String, String>>,
}

impl FailedPage {
    fn from_parts(parts: PageParts) -> FailedPage {
        FailedPage {
            url: parts.url,
            hint: Hint::for_class(parts.status.class()),
            status: parts.status,
            error: parts.error,
            costs: parts.costs,
            body: parts.body,
            duration: parts.duration,
            call_elapsed: parts.call_elapsed,
            json_data: parts.json_data,
            request_map: parts.request_map,
            response_map: parts.response_map,
            trace: parts.trace,
            metadata: parts.metadata,
            links: parts.links,
            headers: parts.headers,
            cookies: parts.cookies,
        }
    }

    /// The content as text, when the body is text.
    pub fn text(&self) -> Option<&str> {
        self.body.as_str()
    }

    /// What the attempt cost.
    pub fn cost(&self) -> Credits {
        self.costs.total()
    }

    /// Whether this attempt was billed.
    pub fn was_billed(&self) -> bool {
        self.status.consumes_credits()
    }
}

/// What to change before asking for the same page again.
///
/// Every variant names a public request parameter and nothing else, so acting on a hint
/// is a change the caller can make and read back.
///
/// New variants can appear as the escalation ladder grows, so match with a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Hint {
    /// Set `request` to `browser`. The page needs scripts to run before it has content.
    TryBrowser,
    /// Switch the proxy pool to residential.
    TryResidentialProxy,
    /// Keep the settings and ask from another country.
    TryDifferentCountry,
    /// The page is behind a login. Supply a session.
    NeedsSession,
    /// Nothing in the request will change this answer.
    Permanent,
    /// Wait, then send the same request again. Spending more here makes it worse.
    SlowDown {
        /// How long to wait before the next attempt.
        after: Duration,
    },
}

impl Hint {
    /// The first thing to change for a given failure.
    ///
    /// A hint is one step, not a plan. The policy engine reads the same class and may go
    /// further, for instance to [`Hint::TryDifferentCountry`] once a residential attempt
    /// has already failed.
    pub fn for_class(class: PageClass) -> Hint {
        match class {
            // A 2xx that reached here had nothing in it, and content that is not there
            // usually needs scripts to run.
            PageClass::Ok => Hint::TryBrowser,
            PageClass::Blocked => Hint::TryResidentialProxy,
            PageClass::NeedsLogin => Hint::NeedsSession,
            PageClass::TargetRateLimited => Hint::SlowDown {
                after: DEFAULT_SLOW_DOWN,
            },
            PageClass::BadRequest | PageClass::NotFound => Hint::Permanent,
            PageClass::ServerError => Hint::TryBrowser,
            _ => Hint::TryBrowser,
        }
    }

    /// Whether acting on this hint is worth an attempt.
    pub fn is_actionable(self) -> bool {
        !matches!(self, Hint::Permanent)
    }
}

/// How long to wait after a target rate limit, when the site did not say.
const DEFAULT_SLOW_DOWN: Duration = Duration::from_secs(5);

/// One fetch, sorted by whether the site served it.
///
/// Matching on this is how a caller gets a [`Page`], and it is the only way.
// A served page carries more than a refused one does. That size gap is the shape of the
// data, not something to hide behind a box on the hot path.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum PageResult {
    /// The site served the page.
    Ok(Page),
    /// The site did not.
    Failed(FailedPage),
}

impl PageResult {
    /// Sort one response.
    pub(crate) fn from_parts(parts: PageParts) -> PageResult {
        match Page::try_from_parts(parts) {
            Ok(page) => PageResult::Ok(page),
            Err(failed) => PageResult::Failed(failed),
        }
    }

    /// Whether the site served the page.
    pub fn is_ok(&self) -> bool {
        matches!(self, PageResult::Ok(_))
    }

    /// The page, when there is one.
    pub fn ok(&self) -> Option<&Page> {
        match self {
            PageResult::Ok(page) => Some(page),
            PageResult::Failed(_) => None,
        }
    }

    /// The failure, when there was one.
    pub fn failed(&self) -> Option<&FailedPage> {
        match self {
            PageResult::Failed(failed) => Some(failed),
            PageResult::Ok(_) => None,
        }
    }

    /// Take the page, dropping the failure.
    pub fn into_ok(self) -> Option<Page> {
        match self {
            PageResult::Ok(page) => Some(page),
            PageResult::Failed(_) => None,
        }
    }

    /// The status the site returned, either way.
    pub fn status(&self) -> PageStatus {
        match self {
            PageResult::Ok(page) => page.status,
            PageResult::Failed(failed) => failed.status,
        }
    }

    /// The address, either way.
    pub fn url(&self) -> &Url {
        match self {
            PageResult::Ok(page) => &page.url,
            PageResult::Failed(failed) => &failed.url,
        }
    }

    /// What this fetch cost, either way.
    pub fn cost(&self) -> Credits {
        match self {
            PageResult::Ok(page) => page.cost(),
            PageResult::Failed(failed) => failed.cost(),
        }
    }

    /// What to change before trying again, for a failure.
    pub fn hint(&self) -> Option<Hint> {
        self.failed().map(|f| f.hint)
    }
}

/// The pages from one crawl or one batch.
#[derive(Debug, Clone, Default)]
pub struct Pages(pub Vec<PageResult>);

impl Pages {
    /// Mark the pages that came back the way a page is before its scripts have
    /// run. Before anything is cut from them, because a page cut short can look
    /// like one.
    pub(crate) fn mark_undrawn(&mut self) {
        for result in &mut self.0 {
            if let PageResult::Ok(page) = result {
                page.undrawn = match &page.body {
                    // There is nothing to draw in a file of text, and there
                    // is in a page that shows one.
                    Body::Text(text) | Body::Markdown(text) => {
                        (extension_of(&page.url).can_need_rendering() || is_about(&page.url, text))
                            && undrawn(text)
                            && !is_bytes(text)
                    }
                    _ => false,
                };
            }
        }
    }

    /// Whether every page is one of those.
    pub(crate) fn is_undrawn(&self) -> bool {
        !self.is_empty() && self.failed().next().is_none() && self.ok().all(|page| page.undrawn)
    }

    /// Whether every page is a file that gave no text: its bytes came, or
    /// nothing came from an address that names such a file. `asked` is the one
    /// that was asked for, which may lead to another without an ending. A
    /// heavier request gets the same file again.
    pub(crate) fn is_without_text(&self, asked: &Url) -> bool {
        use ExtClass::{Archive, Image, Media, Office};
        let named = |at: &Url| matches!(extension_of(at), Archive | Image | Media | Office);
        let file = |page: &Page| match &page.body {
            Body::Text(text) | Body::Markdown(text) if !page.is_blank() => is_bytes(text),
            _ => page.is_blank() && (named(asked) || named(&page.url)),
        };
        !self.is_empty() && self.failed().next().is_none() && self.ok().all(file)
    }

    /// Keep what the effective request asked for and drop the rest, on served
    /// and refused pages alike, before the policy engine measures them.
    ///
    /// The plan for a [`crate::Need`] switches the optional returns off, and
    /// the service honours that, so most of this is a second line for a
    /// reply that carried more than it was asked for. Two rules differ by
    /// design. A return switch left unset, which is what [`crate::Need::Raw`]
    /// does, keeps whatever the service chose to send. The event tracker's
    /// maps and the trace are kept only when their switch is set, because the
    /// service sends them only on request and a caller who did not ask has no
    /// use for a request log. Extractions and page content are sorted by the
    /// same rule: fields stay when a selector map was sent, content stays
    /// unless the return format was `empty`.
    pub(crate) fn retain_requested(&mut self, params: &crate::params::RequestParams) {
        macro_rules! retain {
            ($page:expr) => {{
                let page = $page;
                if params.metadata == Some(false) {
                    page.metadata = None;
                }
                if params.return_headers == Some(false) {
                    page.headers = None;
                }
                if params.return_cookies == Some(false) {
                    page.cookies = None;
                }
                if params.return_page_links == Some(false) {
                    page.links = None;
                }
                if params.return_json_data == Some(false) {
                    page.json_data = None;
                }
                if params.return_embeddings == Some(false) {
                    if let Some(meta) = &mut page.metadata {
                        meta.embedding = None;
                        for value in meta.extra.values_mut() {
                            if let Some(object) = value.as_object_mut() {
                                object.remove("embedding");
                            }
                        }
                    }
                }
                let tracker = params.event_tracker.unwrap_or_default();
                if tracker.requests != Some(true) {
                    page.request_map = None;
                }
                if tracker.responses != Some(true) {
                    page.response_map = None;
                }
                if tracker.automation != Some(true) {
                    page.trace = None;
                }
                let no_content = params.return_format.as_ref().is_some_and(|f| {
                    f.formats()
                        .iter()
                        .all(|f| *f == crate::params::ReturnFormat::Empty)
                });
                let fields = params.css_extraction_map.is_some();
                page.body = match std::mem::take(&mut page.body) {
                    Body::WithFields {
                        content,
                        fields: values,
                    } => match (no_content, fields) {
                        (true, true) => Body::Fields(values),
                        (true, false) => Body::Empty,
                        (false, true) => Body::WithFields {
                            content,
                            fields: values,
                        },
                        (false, false) => *content,
                    },
                    Body::Fields(_) if !fields => Body::Empty,
                    body @ Body::Fields(_) => body,
                    _ if no_content => Body::Empty,
                    body => body,
                };
            }};
        }
        for result in &mut self.0 {
            match result {
                PageResult::Ok(page) => retain!(page),
                PageResult::Failed(page) => retain!(page),
            }
        }
    }

    /// The pages the sites served.
    pub fn ok(&self) -> impl Iterator<Item = &Page> {
        self.0.iter().filter_map(PageResult::ok)
    }

    /// The fetches that failed.
    pub fn failed(&self) -> impl Iterator<Item = &FailedPage> {
        self.0.iter().filter_map(PageResult::failed)
    }

    /// Take just the pages that were served.
    pub fn into_ok(self) -> Vec<Page> {
        self.0.into_iter().filter_map(PageResult::into_ok).collect()
    }

    /// The first page that was served.
    pub fn first_ok(&self) -> Option<&Page> {
        self.ok().next()
    }

    /// Every link found across the set, in the order they were seen, with
    /// repeats removed.
    ///
    /// Empty unless the request asked for links, which the links operation does
    /// on its own and any page operation does through `page_links`.
    pub fn links(&self) -> Vec<Url> {
        let mut out: Vec<Url> = Vec::new();
        for page in self.ok() {
            for link in page.links.iter().flatten() {
                if !out.contains(link) {
                    out.push(link.clone());
                }
            }
        }
        out
    }

    /// What the whole set cost, failures included.
    pub fn total_cost(&self) -> Credits {
        self.0.iter().map(PageResult::cost).sum()
    }

    /// How many fetches are in the set.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<PageResult>> for Pages {
    fn from(results: Vec<PageResult>) -> Pages {
        Pages(results)
    }
}

impl IntoIterator for Pages {
    type Item = PageResult;
    type IntoIter = std::vec::IntoIter<PageResult>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(test)]
mod tests {
    // A test may unwrap and may panic: a test that cannot set itself up should
    // fail loudly rather than quietly measure nothing.
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::indexing_slicing,
        clippy::string_slice
    )]
    use super::*;

    /// What the service gave for these pages on 2027-01-01, in its own mode.
    #[test]
    fn a_page_from_before_its_scripts_have_run_is_told_from_a_short_one() {
        for shell in [
            "crates.io: Rust Package Registry",
            "Swagger UI",
            "Notion",
            "Titanic Dataset | Kaggle",
            "DartPad\n\nCookies management controls",
            "Grafana\n\nGrafana is starting up...\n\nError loading Grafana",
            "BOSS直聘\n\n加载中，请稍候",
            "行情",
            "View | Apple Developer Documentation\n\n# This page requires JavaScript.\n\nPlease turn on JavaScript in your browser and refresh the page to view its content.",
            "X\n\n# JavaScript is not available.\n\nWe've detected that JavaScript is disabled in this browser. Please enable JavaScript or switch to a supported browser to continue using x.com.",
            "Trello\n\nYour browser was unable to load all of Trello's resources. They may have been blocked by your firewall, proxy or browser configuration. Press Ctrl+F5 or Ctrl+Shift+R to have your browser try again and if that doesn't work, check out our troubleshooting guide.",
            // Something stands for the part that is still to come.
            "[40095713] - Chromium\n## Issue 40095713\nLoading...\nTheme: System default (click to switch to Light)\nHelp",
            "GitLab.org / gitlab-runner \u{b7} GitLab\n# gitlab-runner\n## Project information\nProject ID: 250833\nGitLab Runner is the open source project that is used to run your CI/CD jobs and send the results back to GitLab\n *Loading\u{2026}* ",
            // An address is longer than all that is to be seen here.
            "Chromium\n[Sign in](https://accounts.google.com/ServiceLogin?passive=1209600&osid=1&continue=https%3A%2F%2Fissues.chromium.org%2Fissues%2F40095713)",
            "A document - Google Docs\n[](https://docs.google.com/document/?usp=docs_web)\nShare\n![](https://example.com/a/very/long/address/of/a/picture/on/the/page.png \"One\")",
        ] {
            assert!(undrawn(shell), "{shell}");
        }
        let long = format!("A page on JavaScript\n\n{}", "All of it. ".repeat(60));
        let still = format!("Notes\nLoading\n{}", "All of it. ".repeat(60));
        for page in [
            "Example Domain\n\n# Example Domain\n\nThis domain is for use in documentation examples without needing permission. This is not a service; avoid relying on it for testing and monitoring purposes.\n\n[Learn more](https://iana.org/domains/example)",
            "# Hello\n",
            "OK",
            "go1.27\ntime 2026-12-04T18:06:46Z",
            "203.0.113.7",
            r#"{"message":"Not Found"}"#,
            r#"["rust","go"]"#,
            "<svg></svg>",
            "",
            "  \n ",
            long.as_str(),
            // The word is in a heading or beside others, or the page goes on.
            "# Loading\nThe word has been said of ships for longer than of pages, and it still is today.",
            "Loading dock\nIt is open from six in the morning until four in the afternoon on every day but Sunday",
            still.as_str(),
            // What its links are called counts.
            "Index\n[The first of the letters](a)\n[The second of the letters](b)\n[And the third one of them](c)",
            // So does all that follows a mark without an end.
            "Code\nlet one = two[three](four, and the text goes on for as long as it takes to get to the end",
            // The script is in an address only.
            "# Menu\n[Open](javascript:void)",
        ] {
            assert!(!undrawn(page), "{page}");
        }
    }

    /// GitLab and Sourcegraph show a file on a page whose address ends like the
    /// file's own.
    #[test]
    fn a_page_about_a_file_is_told_from_the_file() {
        let marked = |url: &str, text: &str| {
            let mut parts = PageParts::for_test(url, 200);
            parts.body = Body::Markdown(text.into());
            let mut pages = Pages(vec![PageResult::from_parts(parts)]);
            pages.mark_undrawn();
            pages.is_undrawn()
        };
        for (url, text, want) in [
            (
                "https://example.com/a/blob/READ.md",
                "READ.md \u{b7} main \u{b7} Ann\nLoading",
                true,
            ),
            (
                "https://example.com/a/blob/READ%20ME.md?b=1#L1",
                "\n READ ME.md at main\n",
                true,
            ),
            (
                "https://example.com/a/blob/READ.md",
                "read.md at main\nLoading",
                false,
            ),
            ("https://example.com/a/raw/READ.md", "Read me first", false),
            // A file can name itself further down.
            (
                "https://example.com/a/raw/READ.md",
                "Read me first\nThis is READ.md",
                false,
            ),
            (
                "https://example.com/a/raw/READ.md",
                "# READ.md\n\nNothing yet",
                false,
            ),
            ("https://example.com/a/notes", "Notes\nLoading", true),
            ("https://example.com/", "Notes\nLoading", true),
        ] {
            assert_eq!(marked(url, text), want, "{url} {text}");
        }
    }

    /// One picture in a crawl does not end it, and no pages are not a file.
    #[test]
    fn only_an_answer_of_files_is_without_text() {
        let zip = Url::parse("https://example.com/a.zip").unwrap();
        let came = |body: Body| {
            let mut parts = PageParts::for_test("https://example.com/a", 200);
            parts.body = body;
            PageResult::from_parts(parts)
        };
        let blank = || came(Body::Markdown(String::new()));
        let page = || came(Body::Markdown("# A page".into()));
        // That address can show a page about the file, and it says something.
        let shown = came(Body::Html("<h1>A page</h1>".into()));
        assert!(!Pages(vec![shown]).is_without_text(&zip));
        assert!(Pages(vec![blank()]).is_without_text(&zip));
        assert!(Pages(vec![blank(), blank()]).is_without_text(&zip));
        assert!(!Pages(vec![blank(), page()]).is_without_text(&zip));
        assert!(!Pages::default().is_without_text(&zip));
    }

    /// The limits are on what the page says, and where each one ends.
    #[test]
    fn a_file_is_told_from_a_text_by_what_stands_for_nothing_in_it() {
        let picture = "\u{2030}PNG\r\n\u{1a}\n\0\0\0\rIHDR\0\0\0 \0\0\0 \u{8}\u{6}\0\0\0szz\u{f4}";
        for file in [picture, "PK\u{3}\u{4}\u{14}\0", "\0", "\u{fffd}\u{fffd}PNG"] {
            assert!(is_bytes(file), "{file:?}");
        }
        let odd = |odd: usize, of: usize| "\u{1}".repeat(odd) + &"a".repeat(of - odd);
        for text in [
            "",
            "# A page\r\n\tand its text\u{c}",
            "\u{1b}[31mred\u{1b}[0m",
            "1\u{c}2\u{c}",
            "Ein Text aus alter Zeit, in dem ein Zeichen f\u{fffd}r nichts steht.",
            odd(1, 20).as_str(),
            (odd(0, BEGINNING) + &odd(BEGINNING, BEGINNING)).as_str(),
        ] {
            assert!(!is_bytes(text), "{text:?}");
        }
        assert!(is_bytes(&odd(2, 39)));
        assert!(is_bytes(&(odd(201, BEGINNING) + &odd(0, BEGINNING))));
    }

    #[test]
    fn a_page_says_too_much_to_be_undrawn_from_one_letter_on() {
        let under = |letters: usize| format!("Swagger UI\n\n{}", "a ".repeat(letters));
        assert!(undrawn(&under(UNDER_TITLE)));
        assert!(!undrawn(&under(UNDER_TITLE + 1)));
        assert!(undrawn(&"a".repeat(TITLE)));
        assert!(!undrawn(&"a".repeat(TITLE + 1)));
        let asks = |letters: usize| format!("{}\nJavaScript", "a".repeat(letters - 10));
        assert!(undrawn(&asks(ASKING)));
        assert!(!undrawn(&asks(ASKING + 1)));
        let long = |bytes: usize| format!("JavaScript{}", " ".repeat(bytes - 10));
        assert!(undrawn(&long(ASKING_BYTES)));
        assert!(!undrawn(&long(ASKING_BYTES + 1)));
    }

    #[test]
    fn effective_request_filters_both_successes_and_refusals() {
        use crate::params::RequestParams;
        use crate::thrift::{Need, Plan};
        for code in [200, 403] {
            let mut parts = PageParts::for_test("https://example.com", code);
            parts.json_data = Some(serde_json::json!({"name": "Example"}));
            parts.request_map = Some(serde_json::json!({}));
            parts.response_map = Some(serde_json::json!({}));
            parts.trace = Some(serde_json::json!([]));
            parts.metadata = Some(Metadata {
                embedding: Some(vec![0.1]),
                ..Metadata::default()
            });
            parts.headers = Some(BTreeMap::new());
            parts.cookies = Some(BTreeMap::new());
            parts.links = Some(Vec::new());
            parts.body = Body::WithFields {
                content: Box::new(Body::Markdown("# refused".into())),
                fields: BTreeMap::from([("title".into(), serde_json::json!("refused"))]),
            };
            let mut pages = Pages(vec![PageResult::from_parts(parts)]);
            let mut params = RequestParams::default();
            Plan::for_need(&Need::Markdown).apply_over(&mut params, &RequestParams::default());
            pages.retain_requested(&params);
            macro_rules! check {
                ($p:expr) => {{
                    let p = $p;
                    assert_eq!(p.text(), Some("# refused"));
                    assert!(p.body.fields().is_none());
                    assert_eq!(p.duration, Some(Duration::from_millis(80)));
                    assert_eq!(p.call_elapsed, Duration::from_millis(120));
                    assert!(
                        p.metadata.is_none()
                            && p.headers.is_none()
                            && p.cookies.is_none()
                            && p.links.is_none()
                    );
                    assert!(
                        p.json_data.is_none()
                            && p.request_map.is_none()
                            && p.response_map.is_none()
                            && p.trace.is_none()
                    );
                }};
            }
            match &pages.0[0] {
                PageResult::Ok(p) => check!(p),
                PageResult::Failed(p) => check!(p),
            }
        }
    }

    #[test]
    fn a_non_2xx_status_cannot_produce_a_page() {
        for code in [400u16, 401, 403, 404, 429, 500, 502, 503, 526, 301, 999] {
            let parts = PageParts::for_test("https://example.com/a", code);
            let built = Page::try_from_parts(parts.clone());
            assert!(built.is_err(), "code {code} produced a page");

            let result = PageResult::from_parts(parts);
            assert!(!result.is_ok(), "code {code} produced a page");
            assert!(result.ok().is_none());
            assert!(result.into_ok().is_none());
        }
    }

    #[test]
    fn a_2xx_status_produces_a_page() {
        for code in [200u16, 201, 204, 299] {
            let result = PageResult::from_parts(PageParts::for_test("https://example.com/a", code));
            let page = result.ok().expect("a page");
            assert_eq!(page.status.code(), code);
            assert!(page.status.is_ok());
        }
    }

    #[test]
    fn a_failure_keeps_the_cost_it_burned() {
        let result = PageResult::from_parts(PageParts::for_test("https://example.com/a", 403));
        let failed = result.failed().expect("a failure");
        assert_eq!(failed.cost(), Credits(4.0));
        assert!(failed.was_billed());

        let result = PageResult::from_parts(PageParts::for_test("https://example.com/a", 503));
        assert!(!result.failed().expect("a failure").was_billed());
    }

    #[test]
    fn hints_follow_the_class() {
        let cases = [
            (403u16, Hint::TryResidentialProxy),
            (401, Hint::NeedsSession),
            (404, Hint::Permanent),
            (400, Hint::Permanent),
            (
                429,
                Hint::SlowDown {
                    after: DEFAULT_SLOW_DOWN,
                },
            ),
            (500, Hint::TryBrowser),
            (526, Hint::TryBrowser),
        ];
        for (code, hint) in cases {
            let result = PageResult::from_parts(PageParts::for_test("https://example.com/a", code));
            assert_eq!(result.hint(), Some(hint), "code {code}");
        }
        assert!(!Hint::Permanent.is_actionable());
        assert!(Hint::TryResidentialProxy.is_actionable());
        assert_eq!(Hint::for_class(PageClass::Ok), Hint::TryBrowser);
    }

    #[test]
    fn a_set_reports_what_worked_and_what_it_all_cost() {
        let pages = Pages(vec![
            PageResult::from_parts(PageParts::for_test("https://example.com/a", 200)),
            PageResult::from_parts(PageParts::for_test("https://example.com/b", 403)),
            PageResult::from_parts(PageParts::for_test("https://example.com/c", 200)),
        ]);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages.ok().count(), 2);
        assert_eq!(pages.failed().count(), 1);
        assert_eq!(
            pages.first_ok().expect("a page").url.as_str(),
            "https://example.com/a"
        );
        assert_eq!(pages.total_cost(), Credits(12.0));
        assert_eq!(pages.into_ok().len(), 2);
    }

    #[test]
    fn a_page_carries_what_the_request_asked_for() {
        let mut parts = PageParts::for_test("https://example.com/a", 200);
        parts.links = Some(vec![Url::parse("https://example.com/b").expect("a url")]);
        parts.metadata = Some(Metadata {
            title: Some("Example".into()),
            ..Metadata::default()
        });
        parts.headers = Some(BTreeMap::from([(
            "content-type".to_string(),
            "text/html".to_string(),
        )]));
        parts.cookies = Some(BTreeMap::from([("a".into(), "1".into())]));
        let page = PageResult::from_parts(parts).into_ok().expect("a page");
        assert_eq!(page.links.as_ref().expect("links").len(), 1);
        assert_eq!(page.headers.as_ref().expect("headers").len(), 1);
        assert_eq!(
            page.cookies
                .as_ref()
                .and_then(|cookies| cookies.get("a"))
                .map(String::as_str),
            Some("1")
        );
        assert_eq!(page.text(), Some("hello"));
        assert!(!page.is_blank());
        assert_eq!(page.cost(), Credits(4.0));
    }

    #[test]
    fn a_2xx_with_nothing_in_it_is_still_a_page_but_reads_as_blank() {
        let mut parts = PageParts::for_test("https://example.com/a", 200);
        parts.body = Body::Empty;
        let page = PageResult::from_parts(parts).into_ok().expect("a page");
        assert!(page.is_blank());
    }
}
