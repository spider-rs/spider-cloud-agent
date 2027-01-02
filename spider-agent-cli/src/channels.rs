//! The channels `reach` knows, read from `channels.json`.
//!
//! A channel is data: which links belong to it, how to build one from a name
//! or a query, where the content is read from, what to ask for, and whether it
//! loads from Spider's addresses at all. Nothing here fetches, and nothing
//! asks a model.

use std::borrow::Cow;
use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;
use url::Url;

use spider_cloud_agent::Attempt;

use crate::readers::{self, DriveFile, Reader, Record};

/// The table, compiled in so the binary and its documentation agree.
const TABLE: &str = include_str!("channels.json");

/// Pages that say no while answering 200.
///
/// Checked on short bodies, on a page that has one of them for its title, and
/// on a page that held none of what its reader looks for. An article that
/// quotes one of these lines is longer than most of the walls that carry it.
const WALLS: [&str; 21] = [
    "Prove your humanity",
    "blocked by network security",
    "JavaScript is not available",
    "Before you continue to Google",
    "Before you continue to Google Search",
    "Before you continue to YouTube",
    "Verify you are human",
    "Checking your browser before accessing",
    "Enable JavaScript and cookies to continue",
    "The request was rejected because of the bilibili",
    "Sign in to confirm you",
    "Login \u{2022} Instagram",
    "Welcome back to Instagram. Sign in",
    // The same page in any other language.
    "rel=\"canonical\" href=\"https://www.instagram.com/accounts/login/\"",
    "Sign Up | LinkedIn",
    "LinkedIn Login, Sign in | LinkedIn",
    // LinkedIn's check, which goes on to its front page whatever was asked for.
    "http-equiv=\"refresh\" content=\"1;url=https://www.linkedin.com\"",
    "Sign in to search code on GitHub",
    // Facebook's sign-in page, in any language.
    ".facebook.com/login\" />",
    "Log in | TikTok",
    // TikTok's page that asks for a moment.
    "_wafchallengeid",
];

/// The same for pages whose words people write about, as in an issue on one of
/// them. Each is a wall only where such a page has it, which is its title.
const TITLED: [&str; 2] = ["Making sure you're not a bot!", GITLAB_SIGN_IN];

/// What Debian's own begins with, below its title.
const DEBIAN: &str = "This site checks that its visitors are people";

/// Where Anubis, which stands before many sites of free software, has its
/// pictures. Its page has them in any language.
const ANUBIS: &str = "/.within.website/x/cmd/anubis/";

/// The sites that are read on the host they are named for and no other. What is
/// below it is another index, or none.
const EXACT: [&str; 6] = [
    "crates.io",
    "developer.apple.com",
    "github.com",
    "npmjs.com",
    "npmjs.org",
    "pypi.org",
];

/// What the pages are called that Google Drive has in place of a file.
const DRIVE_SAYS: [&str; 5] = [
    "Can't download file",
    "Can't scan file for viruses",
    "Infected file",
    "Quota exceeded",
    "Virus scan warning",
];

/// What the name of a file ends with that is never a page of markup.
const NO_PAGE: [&str; 42] = [
    "bash", "c", "cc", "cfg", "cpp", "cs", "css", "csv", "dart", "ex", "go", "h", "hpp", "ini",
    "ipynb", "java", "js", "json", "jsonl", "jsx", "kt", "lock", "lua", "markdown", "md", "mjs",
    "ndjson", "pl", "ps1", "py", "r", "rb", "rs", "scala", "sh", "sql", "swift", "toml", "ts",
    "tsv", "yaml", "yml",
];

/// What the name of a file ends with that has no text in it.
const NO_TEXT: [&str; 29] = [
    "7z", "avi", "bin", "bz2", "dll", "dmg", "doc", "docx", "exe", "gif", "gz", "ico", "jar",
    "jpeg", "jpg", "mov", "mp3", "mp4", "png", "ppt", "pptx", "rar", "tar", "wav", "webm", "webp",
    "xls", "xlsx", "zip",
];

/// All that some of these pages say once their markup is gone. An ordinary page
/// can have the same words in it, so only a page with no others counts.
const BARE_WALLS: [&str; 3] = ["Log into Facebook", "Log in to Facebook", "Please wait..."];

/// The title of the page that GitLab asks for a sign-in on.
const GITLAB_SIGN_IN: &str = "Sign in \u{b7} GitLab";

/// What is said of a document in Google Docs that is not open to everyone.
pub const GOOGLE_CLOSED: &str = "Google asks for a sign-in there, so it is not open to everyone. Its owner can share it with anyone who has the link";

/// What Google's page that asks for a sign-in has in its first lines.
const GOOGLE_SIGN_IN: &str = "<base href=\"https://accounts.google.com/";

/// What to say about what GitLab shows that page for.
pub const GITLAB_CLOSED: &str = "GitLab asks for a sign-in there, because the project is not open to everyone or does not exist";

/// What to say about each of them.
pub const WALLED: &str = "the site answered with a sign-in page or a check instead of the page";

/// What asks YouTube for a video's transcript.
const YOUTUBE_TRANSCRIPT: &str = include_str!("youtube_transcript.js");

/// Where a site sends a visitor that it asks for something first: to sign in,
/// to join, to state an age or to pass a check. Each is what the address of
/// such a page begins with on that site, and it can be any page on another.
const DOORS: [(&str, &[&str]); 19] = [
    // For a document that is not open to everyone, which is on another host.
    (
        "accounts.google.com",
        &[
            "AccountChooser",
            "InteractiveLogin",
            "ServiceLogin",
            "signin",
            "v3/signin",
        ],
    ),
    ("bilibili.com", &["login"]),
    (
        "facebook.com",
        &[
            "checkpoint",
            "cookie/consent",
            "login",
            "login.php",
            "privacy/consent",
            "reg",
        ],
    ),
    ("github.com", &["login"]),
    ("gitlab.com", &["users/sign_in"]),
    ("gitlab.freedesktop.org", &["users/sign_in"]),
    ("gitlab.gnome.org", &["users/sign_in"]),
    ("instagram.com", &["accounts", "challenge", "consent"]),
    ("invent.kde.org", &["users/sign_in"]),
    (
        "linkedin.com",
        &["authwall", "checkpoint", "login", "reg", "signup", "uas"],
    ),
    ("news.ycombinator.com", &["login"]),
    (
        "reddit.com",
        &["account", "login", "over18", "quarantine", "register"],
    ),
    ("rednote.com", &["login", "website-login"]),
    ("tiktok.com", &["login", "signup"]),
    ("twitter.com", &["account", "i/flow", "login"]),
    ("v2ex.com", &["signin", "signup"]),
    ("x.com", &["account", "i/flow", "login"]),
    ("xiaohongshu.com", &["login", "website-login"]),
    ("youtube.com", &["signin"]),
];

/// The same for a page that stands in for a shared link's, on the site that
/// the link is for. Nothing at all is the front page.
const STAND_INS: [&str; 3] = ["", "404", "error"];

/// What sites call the page that they go on to after one of these.
const AFTER: [&str; 11] = [
    "next",
    "continue",
    "dest",
    "goto",
    "gourl",
    "return_to",
    "sessionRedirect",
    "session_redirect",
    "redirect_url",
    "redirectPath",
    "redirect_after_login",
];

/// Where sites send their visitors out through, and the part of such an address
/// that says where it goes. A page on no path is any page of its host.
const WAYS_OUT: [(&str, &str, &[&str]); 11] = [
    ("duckduckgo.com", "l", &["uddg"]),
    ("facebook.com", "l.php", &["u"]),
    ("google.com", "url", &["q", "url"]),
    ("l.instagram.com", "", &["u"]),
    ("l.threads.com", "", &["u"]),
    ("l.threads.net", "", &["u"]),
    ("linkedin.com", "redir/redirect", &["url"]),
    ("linkedin.com", "safety/go", &["url"]),
    ("out.reddit.com", "", &["url"]),
    ("tiktok.com", "link/v2", &["target"]),
    ("youtube.com", "redirect", &["q"]),
];

/// The longest body a wall is looked for in, in bytes.
const WALL_BYTES: usize = 3_000;

/// One thing a channel can do.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    /// The channel's name, as typed.
    pub channel: String,
    /// The action's name, as typed.
    pub action: String,
    /// The shapes of the links it reads, such as `x.com/*/status/*`. A star
    /// stands for one segment, for a part of one, or for the value of a query's
    /// field, and two of them for all that is left of the path.
    #[serde(default)]
    pub links: Vec<String>,
    /// What a link has in it that this row does not read, though it has the shape
    /// of one that it does: a part of its path, a field of its query with its
    /// value, or the start of what is after its `#`.
    #[serde(default)]
    pub passes: Vec<String>,
    /// The shapes of the links that its site's app makes when a person shares
    /// such a page. They do not say which page it is, so one is opened first
    /// to see where it leads.
    #[serde(default)]
    pub shared: Vec<String>,
    /// How the page's address is built from what the caller typed. `{}` is a
    /// name, `{q}` is a query, and `{place}` is what follows the first comma of
    /// one, as in "nurse, Austin, TX".
    #[serde(default)]
    pub url: Option<String>,
    /// How a person writes a version after a name, as in `react@18.2.0`, and
    /// what stands between the two in the page's address.
    #[serde(default)]
    pub version: Option<(String, String)>,
    /// Where Spider reads the page's content, when that is another address of
    /// the same site. `{id}` is what the last star of the link stands for,
    /// `{1}` and `{2}` what its first and its second do, `{path}` is the path up
    /// to the end of the last one, `{host}` is the link's host, and `{rest}` is
    /// all of the link after that, escaped. `{name}` and `{version}` are the two
    /// sides of a `/v/` in the last star, with `latest` where it has none, and
    /// `{&gid}` is that field of the link, for a query, when the link has it, and
    /// `{&from=page*20}` is one made of the number in another. `{gist}` is the
    /// gist that the link is for, with its version.
    #[serde(default)]
    pub from: Option<String>,
    /// The same for a link that says which sheet it is for by its name.
    #[serde(default)]
    pub named: Option<String>,
    /// The page that a shared link is opened at, when that is another one. It
    /// is written the way `from` is.
    #[serde(default)]
    pub opens: Option<String>,
    /// How a web query is built, for an action a search answers.
    #[serde(default)]
    pub search: Option<String>,
    /// `metadata` when the answer is there and not in the page body.
    #[serde(default)]
    pub goal: Option<String>,
    /// The metadata field without which there is no answer.
    #[serde(default)]
    pub needs: Option<String>,
    /// `http` when a browser adds nothing but its cost, and `browser` when the
    /// page is empty without one.
    #[serde(default)]
    pub mode: Option<Mode>,
    /// What a browser waits for before it reads the page, as a CSS selector, on
    /// a page that shows the rest of itself first.
    #[serde(default)]
    pub waits_for: Option<String>,
    /// What runs in the page before it is read, which takes a browser.
    #[serde(default)]
    pub script: Option<Script>,
    /// A cookie the page is asked for with, such as the one that says no to
    /// the optional cookies YouTube asks about before it shows anything.
    #[serde(default)]
    pub cookies: Option<String>,
    /// What takes the facts out of the page.
    #[serde(default)]
    pub reader: Option<Reader>,
    /// A piece of every real answer, such as the link to a video in a list of
    /// videos. It holds in any language, which a line of text does not.
    #[serde(default)]
    pub proof: Option<String>,
    /// The line the answer begins below, on a page that puts menus above it.
    #[serde(default)]
    pub begins: Option<String>,
    /// What marks the line an entry begins at, in a list read as markdown: a
    /// piece of every entry's link, or the mark of a heading.
    #[serde(default)]
    pub entry: Option<String>,
    /// Where the records are in a JSON answer. A dot reaches into a nested
    /// object.
    #[serde(default)]
    pub list: Option<String>,
    /// What a JSON answer with nothing in its list says. Without it, such an
    /// answer is a page that did not load.
    #[serde(default)]
    pub empty: Option<String>,
    /// The facts of each record in a JSON answer, as `name=field`, as
    /// `name=text with {field} in it`, or as a field that keeps its name.
    #[serde(default)]
    pub rows: Vec<String>,
    /// What a page leaves out: `images` for the address of each picture of a
    /// list, `titles` for all of an entry but its title and its link, and `data`
    /// for the pictures that a document has in it as text.
    #[serde(default)]
    pub lean: Option<String>,
    /// What the answer is written in, when it is a file that is handed over as
    /// it came. Anything can be in one, so none of it is taken for a wall.
    #[serde(default)]
    pub raw: Option<Raw>,
    /// Where the long text of the record is, such as a package's readme, with
    /// the record's own facts in the address. The first that is there is taken,
    /// and the facts are an answer without one.
    #[serde(default)]
    pub readme: Vec<String>,
    /// What a request says it is from, for a site that asks for that.
    #[serde(default)]
    pub agent: Option<String>,
    /// Whether the site paints the words of its page, so that a browser session
    /// has none of them to read.
    #[serde(default)]
    pub painted: bool,
    /// Where a person signs in, for a site that shows its pages to members.
    #[serde(default)]
    pub sign_in: Option<String>,
    /// Whether it takes something to look up.
    #[serde(default = "yes")]
    pub argument: bool,
    /// Whether it loads when the browser leaves from Spider's addresses.
    pub spider_ip: bool,
    /// Whether the pages of its site that no row describes load too, where that
    /// is not the same as for this one. A link to a page that does not is not
    /// sent out to be paid for and refused.
    #[serde(default)]
    pub others: Option<bool>,
    /// What it does, for a person.
    pub about: String,
    /// What the answer leaves out, when a reader would not expect it.
    #[serde(default)]
    pub note: Option<String>,
    /// Something to try.
    pub example: String,
}

fn yes() -> bool {
    true
}

/// How a page is fetched, when the table fixes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Http,
    Browser,
}

/// What a file that is handed over as it came is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Raw {
    Csv,
    Markdown,
    Text,
}

impl Raw {
    /// Its name in a record.
    pub fn name(self) -> &'static str {
        match self {
            Raw::Csv => "csv",
            Raw::Markdown => "markdown",
            Raw::Text => "text",
        }
    }

    /// The end of the name of a file that holds it.
    pub fn extension(self) -> &'static str {
        match self {
            Raw::Csv => "csv",
            Raw::Markdown => "md",
            Raw::Text => "txt",
        }
    }
}

/// The scripts a page can be read with. Each leaves what it found on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Script {
    YoutubeTranscript,
}

impl Script {
    pub fn source(self) -> &'static str {
        match self {
            Script::YoutubeTranscript => YOUTUBE_TRANSCRIPT,
        }
    }
}

/// The parts of a link that a source is built from.
struct Fit {
    /// What each star in the path stands for, in order.
    stars: Vec<String>,
    id: String,
    path: String,
}

/// One markdown link or picture.
struct Link<'a> {
    label: &'a str,
    target: &'a str,
    /// The first byte after it.
    end: usize,
}

impl<'a> Link<'a> {
    /// The link a line is made of, when there is nothing else on it.
    fn alone(line: &'a str) -> Option<Link<'a>> {
        let line = line.trim();
        Link::at(line, 0).filter(|link| link.end == line.len())
    }

    /// The link whose opening bracket is at `open`.
    fn at(text: &'a str, open: usize) -> Option<Link<'a>> {
        let close = pair(text, open, b'[', b']')?;
        let end = pair(text, close + 1, b'(', b')')?;
        Some(Link {
            label: text.get(open + 1..close)?,
            target: text.get(close + 2..end)?,
            end: end + 1,
        })
    }
}

/// A piece of the text, or nothing when the ends do not fall on characters.
fn cut(text: &str, range: std::ops::Range<usize>) -> &str {
    text.get(range).unwrap_or_default()
}

/// The furthest a link is followed for its closing mark, so markup that never
/// closes costs a bounded read.
const LINK_REACH: usize = 64 * 1024;

/// Where the mark opened at `from` closes. A backslash escapes the next byte.
fn pair(text: &str, from: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(from) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    let mut at = from;
    while let Some(&byte) = bytes.get(at) {
        if at - from > LINK_REACH {
            break;
        }
        match byte {
            b'\\' => at += 1,
            _ if byte == open => depth += 1,
            _ if byte == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Every action, in the order the table lists them.
///
/// The table is part of the binary, so one that does not parse is a build
/// that never passed its tests. It reads as empty rather than as a panic.
pub fn all() -> Vec<Action> {
    serde_json::from_str(TABLE).unwrap_or_default()
}

/// A channel's name as the table has it, for one typed the way its site is
/// written, such as "Hacker News", or by another name that it goes by.
pub fn channel_name(typed: &str) -> String {
    let letters = typed.chars().filter(|one| !one.is_whitespace());
    let name = letters.collect::<String>().to_ascii_lowercase();
    let known = match name.as_str() {
        "crates.io" => "crates",
        "googledrive" | "googlesheets" | "googleslides" => "googledocs",
        "stackexchange" => "stackoverflow",
        "twitter" => "x",
        _ => return name,
    };
    known.to_string()
}

/// Whether a link is on one of a channel's sites, whatever page it is.
pub fn on_channel(channel: &str, url: &Url) -> bool {
    own(&all(), channel, url)
}

/// The same, with the caller's table.
fn own(table: &[Action], channel: &str, url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let mut rows = table.iter().filter(|one| one.channel == channel);
    rows.any(|one| one.has(host))
}

/// The action a channel and a name stand for.
pub fn named(channel: &str, action: &str) -> Option<Action> {
    all()
        .into_iter()
        .find(|one| one.channel == channel && one.action == action)
}

/// The action that reads a link: the first with a shape for it, and the plain
/// web read when there is none. The table is the caller's, so a long list of
/// links parses it once.
pub fn for_url(table: &[Action], url: &Url) -> Option<Action> {
    table
        .iter()
        .find(|one| one.reads(url) || one.shares(url))
        .cloned()
        .or_else(|| site(table, url.host_str().unwrap_or_default()))
        .or_else(|| web(table, url))
}

/// The page a shared link leads to and the action that reads it, from what
/// came back when the link was opened.
///
/// A page of the link's own site can send its visitor on by itself. Otherwise
/// the site has done so, and where nothing says that, the page can still name
/// the address. A site that does not show the page leads to its front page or
/// to a place that asks for something first, and neither is where the link
/// leads. The address of such a place can say which page comes after it.
pub fn lead(
    table: &[Action],
    shared: &Action,
    asked: &Url,
    answered: &Url,
    page: &str,
) -> Option<(Action, Url)> {
    if let Some(file) = drive_file(answered, page) {
        let at = file.text_at()?;
        return Some((for_url(table, &at)?, at));
    }
    let detour = |url: &Url| stands_in(table, shared, url) || asks_first(table, url);
    let absolute = |link: String| answered.join(&link).ok();
    // The site can answer at another form of the link, such as the one for a
    // computer, and then the page says more than its address.
    let at_link = same(answered, asked) || shared.shares(answered);
    // Another site has its own reasons to send a visitor on, and so has a check.
    let sent = if own(table, &shared.channel, answered) && !walled(page) {
        readers::sent_on(page, at_link).and_then(absolute)
    } else {
        None
    };
    let named = if at_link {
        readers::addresses(page)
    } else {
        Vec::new()
    };
    let page = sent
        .into_iter()
        .filter(|url| !same(url, answered))
        .chain(named.into_iter().filter_map(absolute))
        .chain([answered.clone()])
        .filter_map(|url| {
            if detour(&url) {
                after(table, &url)
            } else {
                Some(url)
            }
        })
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .find(|url| !same(url, asked) && !detour(url))?;
    Some((for_url(table, &page)?, page))
}

/// The file that a page shows, when it is a page of Google Drive.
pub fn drive_file(url: &Url, page: &str) -> Option<DriveFile> {
    let drive = url.host_str() == Some("drive.google.com");
    drive.then(|| DriveFile::shown(page)).flatten()
}

/// Whether two addresses are one page, which can be written with or without
/// its `www` and a slash at the end.
pub fn same(one: &Url, other: &Url) -> bool {
    let bare = |url: &Url| {
        let host = url.host_str().unwrap_or_default();
        let host = host.strip_prefix("www.").unwrap_or(host).to_string();
        (host, url.path().trim_end_matches('/').to_string())
    };
    bare(one) == bare(other)
}

/// Where a link goes that a site sends its visitors out through.
///
/// Its address says so, and what opens there is a page that asks whether to go
/// on. One can lead through another: a post on Facebook to a video's links.
pub fn way_out(link: &Url) -> Option<Url> {
    let next = |link: &Url| {
        let host = link.host_str()?;
        let (.., names) = WAYS_OUT.iter().find(|(site, path, _)| {
            on_host(host, site) && (path.is_empty() || begins_with(link, &[path]))
        })?;
        let mut query = link.query_pairs();
        let (_, to) = query.find(|(name, _)| names.contains(&name.as_ref()))?;
        let to = Url::parse(&to).ok()?;
        matches!(to.scheme(), "http" | "https").then_some(to)
    };
    std::iter::successors(next(link), next).take(3).last()
}

/// Whether the path of an address is one of these, or a page below it.
fn begins_with(url: &Url, paths: &[&str]) -> bool {
    let path = url.path().trim_start_matches('/');
    paths.iter().any(|one| {
        let below = path.strip_prefix(one);
        below.is_some_and(|below| below.is_empty() || below.starts_with('/'))
    })
}

/// Whether an address is one that a site shows in place of the page a shared
/// link was for.
pub fn stands_in(table: &[Action], shared: &Action, url: &Url) -> bool {
    begins_with(url, &STAND_INS) && own(table, &shared.channel, url)
}

/// Whether an address is on one of the sites that run GitLab.
///
/// It asks for a sign-in on whatever is not open to everyone, each time and by
/// all ways. Other sites ask that of a visitor whom they show the page later.
pub fn on_gitlab(table: &[Action], url: &Url) -> bool {
    own(table, "gitlab", url)
}

/// Whether a page is the one that GitLab asks for a sign-in on. A browser
/// brings it back with the address that was asked for.
pub fn gitlab_asks(page: &str) -> bool {
    page.trim_start().lines().next().unwrap_or_default().trim() == GITLAB_SIGN_IN
}

/// What to say about a page that came from here, where its site asks for
/// something first, in place of the one that an action is for.
pub fn shut(table: &[Action], action: &Action, at: &Url) -> &'static str {
    let google = at.host_str() == Some("accounts.google.com");
    if action.channel == "googledocs" && google {
        GOOGLE_CLOSED
    } else if on_gitlab(table, at) && asks_first(table, at) {
        GITLAB_CLOSED
    } else {
        WALLED
    }
}

/// Whether an address is where one of the sites asks its visitor for something
/// before it shows a page. Some ask about cookies on a host of its own.
pub fn asks_first(table: &[Action], url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let mut doors = DOORS.iter().filter(|(site, _)| on_host(host, site));
    doors.any(|(_, paths)| begins_with(url, paths))
        || (host.starts_with("consent.") && table.iter().any(|one| one.has(host)))
}

/// The page of the same site that comes after this one, when its address says
/// so.
fn after(table: &[Action], url: &Url) -> Option<Url> {
    let mut query = url.query_pairs();
    let (_, to) = query.find(|(name, _)| AFTER.contains(&name.as_ref()))?;
    let to = url.join(&to).ok()?;
    let (here, there) = (url.host_str()?, to.host_str()?);
    let one_site = |one: &Action| one.has(here) && one.has(there);
    table.iter().any(one_site).then_some(to)
}

/// Any page as it is, asked for the way its site takes it.
pub fn web(table: &[Action], url: &Url) -> Option<Action> {
    // A site that asks about its cookies does so on every page.
    let host = url.host_str().unwrap_or_default();
    let on_site = |one: &&Action| {
        one.cookies.is_some() && one.links.iter().any(|shape| on_host(host, host_of(shape)))
    };
    Some(Action {
        cookies: table
            .iter()
            .find(on_site)
            .and_then(|one| one.cookies.clone()),
        ..named("web", "read")?
    })
}

/// A page of a known site that no action describes.
///
/// It keeps the site's reachability, so an odd address on a site that refuses
/// Spider's addresses is not sent out to be paid for and refused.
fn site(table: &[Action], host: &str) -> Option<Action> {
    let known = table.iter().find(|one| {
        let closed = !one.others.unwrap_or(one.spider_ip);
        closed && one.has(host)
    })?;
    Some(Action {
        action: "read".to_string(),
        url: Some("{}".to_string()),
        from: None,
        reader: None,
        mode: None,
        note: None,
        spider_ip: false,
        ..known.clone()
    })
}

/// Whether a host is the named one or sits under it.
pub fn on_host(host: &str, known: &str) -> bool {
    host == known
        || host
            .strip_suffix(known)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// Whether a host is one that a row with this host in its shapes reads.
fn on_site(host: &str, known: &str) -> bool {
    if EXACT.contains(&known) {
        host.strip_prefix("www.").unwrap_or(host) == known
    } else {
        on_host(host, known)
    }
}

/// A link to one of Google's documents without the parts that say who opened
/// it, such as `/u/1`. The same document is at the same place without them.
fn tidy(url: &Url) -> Cow<'_, Url> {
    if url.host_str() != Some("docs.google.com") {
        return Cow::Borrowed(url);
    }
    let parts: Vec<&str> = url.path().trim_start_matches('/').split('/').collect();
    let parts = match parts.as_slice() {
        ["a", _, rest @ ..] => rest,
        all => all,
    };
    let (kind, rest) = match parts {
        [kind, "u", _, rest @ ..] => (*kind, rest),
        [kind, rest @ ..] => (*kind, rest),
        [] => return Cow::Borrowed(url),
    };
    let mut clean = url.clone();
    clean.set_path(&[&[kind], rest].concat().join("/"));
    Cow::Owned(clean)
}

/// The gist a link is for, as its owner, its id and its version, as far as the
/// link says them. An id has numbers and the first letters, so a page such as a
/// person's list of stars is none.
fn gist(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    let mut parts: Vec<&str> = url.path_segments()?.filter(|one| !one.is_empty()).collect();
    let own = on_host(host, "gist.github.com");
    if !own {
        parts = parts.split_first()?.1.to_vec();
    }
    let coded = |one: &str| !one.is_empty() && one.chars().all(|one| one.is_ascii_hexdigit());
    let bare = |one: &str| {
        let ends = [".js", ".git", ".json", ".pibb"];
        let bare = ends.iter().find_map(|end| one.strip_suffix(end));
        bare.unwrap_or(one).to_string()
    };
    // A name can look like an id too, and only a long one is surely none.
    let alone =
        |one: &str| coded(one) && (one.len() >= 20 || one.chars().all(|one| one.is_ascii_digit()));
    match parts.as_slice() {
        [id] => Some(bare(id)).filter(|id| alone(id)),
        [id, version] if alone(id) && alone(version) => Some(format!("{id}/{version}")),
        [name, id, rest @ ..] => {
            let id = bare(id);
            let version = rest.first().filter(|one| coded(one));
            // Any other page below it is about the gist and not the gist.
            let other = own && !rest.is_empty() && version.is_none();
            (coded(&id) && !other).then(|| match version {
                Some(version) => format!("{name}/{id}/{version}"),
                None => format!("{name}/{id}"),
            })
        }
        [] => None,
    }
}

/// The host a link's shape begins with.
fn host_of(shape: &str) -> &str {
    shape.split(['/', '?']).next().unwrap_or(shape)
}

/// The parts of a link that has a shape, or nothing when it has another.
fn fit(shape: &str, url: &Url) -> Option<Fit> {
    let url = tidy(url);
    let host = host_of(shape);
    if !on_site(url.host_str()?, host) {
        return None;
    }
    let shape = shape.get(host.len()..)?;
    let (shape, field) = match shape.split_once('?') {
        Some((shape, query)) => (shape, query.strip_suffix("=*")),
        None => (shape, None),
    };
    let path = url.path().trim_end_matches('/');
    let stars = matches(shape, path)?;
    let end = stars.last().map_or(path.len(), |star| star.end);
    // A path may hold two marks that mean something else in a query.
    let part = |star: std::ops::Range<usize>| {
        Some(path.get(star)?.replace('&', "%26").replace('+', "%2B"))
    };
    let stars: Vec<String> = stars.into_iter().map(part).collect::<Option<_>>()?;
    let id = match field {
        Some(field) => {
            let (_, value) = url.query_pairs().find(|(name, _)| name == field)?;
            escaped(&value)
        }
        None => stars.last().cloned().unwrap_or_default(),
    };
    Some(Fit {
        stars,
        id,
        path: path.get(..end)?.to_string(),
    })
}

/// A field of a link, which some sites write after its `#`.
fn field(url: &Url, name: &str) -> Option<String> {
    let after = url.fragment().unwrap_or_default().as_bytes();
    let mut fields = url
        .query_pairs()
        .chain(url::form_urlencoded::parse(after))
        .filter(|(field, _)| field == name);
    fields.next().map(|(_, value)| value.into_owned())
}

/// How far into a list a link is, from a field with the number of a page and
/// how many entries one has, as in `page*20`.
fn part(url: &Url, of: &str) -> Option<u64> {
    let (name, size) = of.split_once('*')?;
    let page: u64 = field(url, name)?.parse().ok()?;
    let at = page.checked_mul(size.parse().ok()?)?;
    (at > 0).then_some(at)
}

/// An address without an ending that its link has already. What a site gives for
/// `.patch` is not the same as for `.diff`.
fn ended(mut address: String, link: &str) -> String {
    for end in [".diff", ".md"] {
        let Some(before) = address.strip_suffix(end) else {
            continue;
        };
        if link.ends_with(".patch") && end == ".diff" {
            let before = before.strip_suffix(".patch").unwrap_or(before);
            return format!("{before}.patch");
        }
        if before.ends_with(end) {
            address.truncate(before.len());
            return address;
        }
    }
    address
}

/// Text for one part of an address, in its path or its query.
fn escaped(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// What each star of a shape stands for in a path, when the path has that
/// shape. Segments past the end of the shape are allowed only when the shape
/// ends in a star, and not when that has a slash after it. Two stars stand for
/// all that is left, or for all before the part that comes next in the shape.
fn matches(shape: &str, path: &str) -> Option<Vec<std::ops::Range<usize>>> {
    let mut at = 0;
    let mut have = path
        .split('/')
        .map(|part| {
            let from = at;
            at += part.len() + 1;
            (from, part)
        })
        .skip(1)
        .filter(|(_, part)| !part.is_empty())
        .peekable();
    let whole = shape.ends_with('/');
    let want = shape.trim_end_matches('/').split('/').skip(1);
    let mut want = want.peekable();
    let mut stars = Vec::new();
    let mut open = false;
    while let Some(part) = want.next() {
        let (from, got) = have.next()?;
        if part == "**" {
            let Some(next) = want.peek() else {
                stars.push(from..path.len());
                return Some(stars);
            };
            let mut end = from + got.len();
            while let Some((from, got)) = have.next_if(|(_, got)| got != next) {
                end = from + got.len();
            }
            stars.push(from..end);
            continue;
        }
        match part.split_once('*') {
            Some((start, end)) => {
                let star = got.strip_prefix(start)?.strip_suffix(end)?;
                if star.is_empty() {
                    return None;
                }
                let from = from + start.len();
                stars.push(from..from + star.len());
            }
            None if got == part => {}
            _ => return None,
        }
        let last = want.peek().is_none() && !whole;
        open = last && part == "*" && shape.matches('/').count() > 2;
    }
    (open || have.next().is_none()).then_some(stars)
}

impl Action {
    /// Whether a host is one of its site, or one of a short name for it.
    fn has(&self, host: &str) -> bool {
        let mut shapes = self.links.iter().chain(&self.shared);
        shapes.any(|shape| on_site(host, host_of(shape)))
    }

    /// Whether it is the action for a link to a page.
    pub fn reads(&self, url: &Url) -> bool {
        self.links
            .iter()
            .any(|shape| self.fit(shape, url).is_some())
    }

    /// The parts of a link that has a shape of this row and is one for it.
    fn fit(&self, shape: &str, url: &Url) -> Option<Fit> {
        let passed = |mark: &String| match (mark.strip_prefix('#'), mark.strip_prefix('?')) {
            (Some(mark), _) => url.fragment().is_some_and(|at| at.starts_with(mark)),
            (_, Some(mark)) => url
                .query()
                .is_some_and(|at| at.split('&').any(|one| one == mark)),
            _ => url.path().contains(mark.as_str()),
        };
        if self.passes.iter().any(passed) {
            return None;
        }
        let fit = fit(shape, url)?;
        // What comes after the name of a package is its version, and any other
        // page below it is not the package.
        let package = |(_, between): &(String, String)| {
            let (name, version) = fit
                .id
                .split_once(between.as_str())
                .unwrap_or((&fit.id, "1"));
            let scoped = name.starts_with('@') || name.starts_with("%40");
            let parts = name.matches('/').count();
            parts == usize::from(scoped) && !version.is_empty() && !version.contains('/')
        };
        let whole = self.version.as_ref().is_none_or(package);
        let known = self.reader != Some(Reader::Gist) || gist(url).is_some();
        (whole && known).then_some(fit)
    }

    /// Whether a link is one that the site's app makes to share such a page.
    ///
    /// A short host is for links alone, and another under it need not be:
    /// Reddit keeps pictures on i.redd.it.
    pub fn shares(&self, url: &Url) -> bool {
        let here =
            |shape: &str| shape.matches('/').count() > 1 || url.host_str() == Some(host_of(shape));
        let mut shapes = self.shared.iter().filter(|shape| here(shape));
        shapes.any(|shape| fit(shape, url).is_some())
    }

    /// The page this action is about, for what the caller typed.
    ///
    /// A whole address is taken as it is, as long as it is one this action
    /// reads. A name fills the template, with everything but its slashes
    /// escaped, so nothing typed can move the request to another host.
    pub fn address(&self, typed: &str) -> Result<Url, String> {
        let typed = typed.trim();
        let table = all();
        let ours = |host: &str| {
            let mut rows = table.iter().filter(|one| one.channel == self.channel);
            rows.any(|one| one.has(host))
        };
        // A person leaves the scheme off, and a name has no host in front. An
        // account on Bluesky has the name of a host, and its own is bsky.app.
        let host = typed.split(['/', '?']).next().unwrap_or_default();
        let account = self.channel == "bluesky" && host == typed;
        // Another index on a host below the one that is read is a link as well.
        let host = host.to_ascii_lowercase();
        let near = |one: &&str| on_host(&host, one) && ours(one);
        let link = if (ours(&host) || EXACT.iter().any(near)) && !account {
            Url::parse(&format!("https://{typed}"))
        } else if self.channel == "web" {
            crate::setup::address(typed)
        } else {
            Url::parse(typed)
        };
        if let Ok(url) = link {
            if matches!(url.scheme(), "http" | "https") {
                return if self.channel == "web" {
                    Ok(url)
                } else if !ours(url.host_str().unwrap_or_default()) {
                    Err(format!("{url} is not on {}", self.channel))
                } else if self.reads(&url) || self.shares(&url) {
                    Ok(url)
                } else {
                    Err(self.other(&url))
                };
            }
        }
        if !self.argument && !typed.is_empty() {
            return Err(format!(
                "{} {} takes nothing to look up",
                self.channel, self.action
            ));
        }
        let template = self
            .url
            .as_deref()
            .ok_or_else(|| format!("{} {} takes a query", self.channel, self.action))?;
        if template == "{}" {
            return Err(format!(
                "{} {} takes a full address, such as {}",
                self.channel, self.action, self.example
            ));
        }
        // Some packages have that mark in their name, as in "@types/node".
        let scoped = self.version.as_ref().is_some_and(|(mark, _)| mark == "@");
        let name =
            typed.trim_start_matches(|one| matches!(one, '/' | '#') || (one == '@' && !scoped));
        // "r/rust" names the same thing as "rust", because the r is already in
        // the address.
        let before = template.split("{}").next().unwrap_or_default();
        let before = before.trim_end_matches('/').rsplit('/').next();
        let name = before
            .and_then(|part| name.strip_prefix(part)?.strip_prefix('/'))
            .unwrap_or(name);
        let versioned = self.version.as_ref().and_then(|(mark, between)| {
            let at = name.rfind(mark.as_str()).filter(|at| *at > 0)?;
            let (name, version) = (name.get(..at)?, name.get(at + mark.len()..)?);
            Some(format!("{name}{between}{version}"))
        });
        let name = versioned.as_deref().unwrap_or(name);
        // A site that asks for a place fills in the reader's own when it gets
        // none, which here is wherever the remote browser is.
        let (query, place) = match typed.split_once(',') {
            Some((query, place)) if template.contains("{place}") => (query, place.trim()),
            _ => (typed, ""),
        };
        let place = if place.is_empty() { "Worldwide" } else { place };
        let query: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
        let path: String = name
            .split('/')
            .filter(|part| !matches!(*part, "" | "." | ".."))
            .map(escaped)
            .collect::<Vec<_>>()
            .join("/");
        if self.argument && path.is_empty() {
            return Err(format!(
                "{} {} needs something to look up, such as {}",
                self.channel, self.action, self.example
            ));
        }
        let address = template
            .replace("{place}", &escaped(place))
            .replace("{q}", &query)
            .replace("{}", &path);
        Url::parse(&address).map_err(|error| format!("{address} is not an address: {error}"))
    }

    /// What to say about a link on this channel that another action reads.
    fn other(&self, url: &Url) -> String {
        let shape = self
            .links
            .first()
            .map(|shape| format!(", which reads links like {shape}"))
            .unwrap_or_default();
        format!(
            "{url} is not a link for {} {}{shape}. spider-agent reach read takes any link and picks the action",
            self.channel, self.action
        )
    }

    /// Where Spider reads a page's content, which is the page itself unless
    /// the table names another place.
    ///
    /// Only the parts of the link that its shape describes cross over, and the
    /// host is the table's, so a link cannot send the request anywhere else.
    pub fn source(&self, page: &Url) -> Result<Url, String> {
        let (from, shapes) = if self.shares(page) {
            (self.opens.as_ref(), &self.shared)
        } else {
            let sheet = self
                .named
                .as_ref()
                .filter(|_| field(page, "sheet").is_some());
            (sheet.or(self.from.as_ref()), &self.links)
        };
        let Some(from) = from else {
            return Ok(tidy(page).into_owned());
        };
        let mut address = from.clone();
        if from.contains('{') {
            let fit = shapes.iter().find_map(|shape| self.fit(shape, page));
            let fit = fit.ok_or_else(|| self.other(page))?;
            let rest = match page.query() {
                Some(query) => format!("{}?{query}", page.path()),
                None => page.path().to_string(),
            };
            let star = |at: usize| fit.stars.get(at).map_or("", String::as_str);
            let host = page.host_str().unwrap_or_default();
            let (name, version) = fit.id.split_once("/v/").unwrap_or((&fit.id, "latest"));
            address = from
                .replace("{name}", name)
                .replace("{version}", version)
                .replace("{id}", &fit.id)
                .replace("{1}", star(0))
                .replace("{2}", star(1))
                .replace("{path}", &fit.path)
                .replace("{host}", host.strip_prefix("www.").unwrap_or(host))
                .replace("{gist}", &gist(page).unwrap_or_default())
                .replace("{rest}", &escaped(&rest));
            let holes = from.split("{&").skip(1);
            for hole in holes.filter_map(|rest| Some(rest.split_once('}')?.0)) {
                let value = match hole.split_once('=') {
                    Some((name, of)) => part(page, of).map(|value| format!("&{name}={value}")),
                    // Google writes the first tab of a document into every link
                    // to it, and the document without one is all of its tabs.
                    None => field(page, hole)
                        .filter(|one| !matches!(one.as_str(), "" | "t.0"))
                        .map(|value| format!("&{hole}={}", escaped(&value))),
                };
                address = address.replace(&format!("{{&{hole}}}"), &value.unwrap_or_default());
            }
            address = address.replace("?&", "?");
            address.truncate(address.trim_end_matches('?').len());
            address = ended(address, page.path());
        }
        Url::parse(&address).map_err(|error| format!("{address} is not an address: {error}"))
    }

    /// The page from where its answer begins, under the page's own title. All
    /// of it, when it has no such line.
    pub fn begun<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let below = self.begins.as_deref().and_then(|mark| {
            let (_, below) = text.split_once(&format!("\n{mark}\n"))?;
            Some(format!("{}\n{below}", text.lines().next()?))
        });
        below.map_or(Cow::Borrowed(text), Cow::Owned)
    }

    /// A list page without what an agent would pay to read and not use.
    ///
    /// A picture keeps its caption, and an entry that is linked by its picture
    /// and again by its title is kept once. Markup that does not close is left
    /// as it came.
    pub fn leaned(&self, text: &str) -> Option<String> {
        let lean = self.lean.as_deref()?;
        if lean == "data" {
            // They are at its end, each after the name it has in the text.
            let held = |line: &&str| !(line.starts_with('[') && line.contains("]: <data:"));
            return Some(text.split_inclusive('\n').filter(held).collect());
        }
        let titles = lean == "titles";
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while let Some(found) = cut(text, at..text.len()).find("![") {
            let bang = at + found;
            let Some(picture) = Link::at(text, bang + 1) else {
                out.push_str(cut(text, at..bang + 2));
                at = bang + 2;
                continue;
            };
            let entry =
                (titles && !picture.label.trim().is_empty() && cut(text, at..bang).ends_with('['))
                    .then(|| Link::at(text, bang - 1))
                    .flatten();
            out.push_str(cut(text, at..bang));
            out.push_str(picture.label);
            at = picture.end;
            if let Some(entry) = entry {
                out.push_str("](");
                out.push_str(entry.target);
                out.push(')');
                at = entry.end;
            }
        }
        out.push_str(cut(text, at..text.len()));
        let mut lines = String::with_capacity(out.len());
        let mut before: Option<Link<'_>> = None;
        for line in out.split_inclusive('\n') {
            let link = Link::alone(line);
            let pair = link.as_ref().zip(before.as_ref());
            let twice = pair.is_some_and(|(link, before)| {
                let title = link.label.trim_start_matches(['#', ' ']);
                link.target == before.target && before.label.contains(title)
            });
            // A menu leaves bullets with nothing after them.
            if twice || line.trim() == "*" {
                continue;
            }
            before = link;
            lines.push_str(line);
        }
        Some(lines)
    }

    /// As much of a list page as holds its first entries. All of it, when the
    /// table does not say what an entry begins with.
    ///
    /// A site can link one entry twice, so entries are told apart by where
    /// they lead.
    pub fn listed<'a>(&self, text: &'a str, most: usize) -> &'a str {
        let Some(mark) = self.entry.as_deref().filter(|_| most < usize::MAX) else {
            return text;
        };
        let mut entries = HashSet::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let link = line.split_once("](").filter(|_| line.contains(mark));
            if let Some((_, link)) = link {
                let new = entries.insert(link.split([')', ' ']).next().unwrap_or(link));
                if new && entries.len() > most {
                    return cut(text, 0..at).trim_end();
                }
            }
            at += line.len();
        }
        text
    }

    /// Whether it takes more than the words on the page itself, such as a script
    /// run in it or a file that it names. A browser session reads those alone.
    pub fn in_parts(&self) -> bool {
        self.painted || self.script.is_some() || self.reader.is_some_and(Reader::names_a_file)
    }

    /// What stands at a link where a file was asked for and there is none.
    pub fn no_file(&self, came: &str) -> Option<&'static str> {
        // As in "Google Drive - Virus scan warning", which the page is called. A
        // document can begin with the name of the program too.
        let asks = "Google Drive - ";
        let first = came.trim_start().lines().next().unwrap_or_default();
        let first = first.trim_start_matches(['#', ' ']).strip_prefix(asks);
        let says = first.is_some_and(|says| DRIVE_SAYS.contains(&says.trim()));
        let titled = is_markup(came) && came.contains(&format!("<title>{asks}"));
        if self.channel == "googledocs" && (says || titled) {
            return Some("Google Drive has a page there and not the file. It asks a person first when a file is very large, and it stops for a while when many people open one");
        }
        // A file can be a page too, and only a site's own say this of themselves.
        // GitLab's is the one to sign in on, whatever language it is in.
        let own = match self.channel.as_str() {
            "github" => "<meta name=\"route-pattern\"",
            "gitlab" => "data-page=\"sessions:new\"",
            _ => return None,
        };
        let page = came.trim_start().starts_with("<!DOCTYPE html>") && came.contains(own);
        page.then_some(if self.channel == "gitlab" {
            GITLAB_CLOSED
        } else if matches!(self.action.as_str(), "file" | "notebook") {
            "GitHub has a page at this link and no file. A link to a folder has tree in it, where one to a file has blob"
        } else {
            "GitHub has a page at this link and no list of changes. It gives none when there are too many at once"
        })
    }

    /// Why a page of markup that came back for a file with this name is not the
    /// file. A site can answer with one that asks to wait, or with a check of
    /// who asks, and say that all is well.
    pub fn no_page(&self, name: &str, came: &str) -> Option<&'static str> {
        if !is_markup(came) {
            return None;
        }
        // It can come back under the address that was asked for.
        if self.channel == "googledocs" && came.contains(GOOGLE_SIGN_IN) {
            return Some(GOOGLE_CLOSED);
        }
        // GitHub has neither of them, and keeps the code of both.
        if self.channel != "github" && stands(came) {
            return Some(WALLED);
        }
        let end = ending(name);
        let other = matches!(self.raw, Some(Raw::Csv | Raw::Markdown))
            || matches!(self.action.as_str(), "commit" | "diff");
        let can = if self.channel == "googledocs" {
            matches!(end.as_str(), "htm" | "html" | "xhtml")
        } else {
            !other && !end.is_empty() && !NO_PAGE.contains(&end.as_str())
        };
        (!can).then_some(
            "the site answered with a page of its own and not with the file. Ask again in a moment",
        )
    }

    /// What a site says with a status that is its own, for the last page that
    /// came back.
    pub fn unopened(&self, made: &[Attempt]) -> Option<&'static str> {
        let last = made.iter().rev().find_map(|attempt| attempt.page)?;
        let large = self.channel == "googledocs" && last.code() == 432;
        large.then_some("Google says that this file is too large for it to open")
    }

    /// The places a record's long text can be, the likeliest first, and what the
    /// record says without it.
    pub fn readmes(&self, page: &str) -> Vec<(Url, Record)> {
        if self.readme.is_empty() {
            return Vec::new();
        }
        let Some(about) = self.records(page, 1).into_iter().next() else {
            return Vec::new();
        };
        let fact = |name: &str| about.text(name).unwrap_or_default().to_string();
        let (name, version) = (fact("name"), fact("version"));
        let at = |place: &String| {
            let at = place
                .replace("{name}", &name)
                .replace("{version}", &version);
            Some((Url::parse(&at).ok()?, about.clone()))
        };
        self.readme.iter().filter_map(at).collect()
    }

    /// Whether the page is read for its facts, and not handed over as it came.
    pub fn has_records(&self) -> bool {
        self.reader.is_some() || !self.rows.is_empty()
    }

    /// Whether what it reads is a file or the facts of a page. Those are what
    /// there is, however little of it, and a page can be short because it did
    /// not load.
    pub fn is_whole(&self) -> bool {
        self.has_records() || self.wants_metadata() || self.raw.is_some()
    }

    /// The facts a page states, for an action that reads them. `most` caps the
    /// entries of a list.
    pub fn records(&self, page: &str, most: usize) -> Vec<Record> {
        if let Some(reader) = self.reader {
            return reader.read(page, most);
        }
        let body = readers::answer(page).unwrap_or_default();
        let Some(found) = self.list_in(&body) else {
            return Vec::new();
        };
        // One record can come back on its own, or in a list of one.
        let list = found
            .as_array()
            .map_or(std::slice::from_ref(found), Vec::as_slice);
        // What a topic or a video says is on its own page. A reply has none.
        let linked = list.len() > 1 && self.rows.iter().any(|row| row.starts_with("url"));
        list.iter()
            .take(most)
            .map(|one| self.row(one))
            .filter(|one| !one.is_empty())
            .map(|one| if linked { one.linked() } else { one })
            .collect()
    }

    /// Why a page has something else on it than what was asked for.
    ///
    /// YouTube answers for a list that a channel does not have with the
    /// channel's home page, which shows videos too. Facebook can answer for a
    /// post with the group it is in, and Bluesky says what went wrong.
    pub fn elsewhere(&self, page: &str, asked: &Url) -> Option<String> {
        if self.reader == Some(Reader::Bluesky) {
            let said = readers::answer(page)?;
            return Some(format!("Bluesky says: {}", said.get("message")?.as_str()?));
        }
        if self.reader == Some(Reader::FacebookGroup) {
            // A link to one post names it after the group.
            let post = asked.path().trim_end_matches('/').split('/').count() > 4;
            let said = "Facebook answered with the group and not with this post. It may be removed or mistyped";
            return (post && readers::facebook_is_group(page)).then(|| said.to_string());
        }
        let youtube = self.reader == Some(Reader::YoutubeVideos);
        if !youtube || asked.path().starts_with("/hashtag/") {
            return None;
        }
        let wanted = asked.path().trim_end_matches('/').rsplit('/').next()?;
        let tabs = readers::youtube_tabs(page);
        let (open, _) = tabs.iter().find(|(_, open)| *open)?;
        if open == wanted {
            return None;
        }
        if tabs.iter().any(|(name, _)| name == wanted) {
            let said = "YouTube answered with another list of this channel than its";
            return Some(format!("{said} {wanted}. Ask again in a moment"));
        }
        let table = all();
        let read = |name: &&str| {
            let end = format!("/{name}");
            let listed = |one: &Action| {
                one.reader == self.reader && one.links.iter().any(|shape| shape.ends_with(&end))
            };
            !matches!(*name, "featured" | "search") && table.iter().any(listed)
        };
        let names = tabs.iter().map(|(name, _)| name.as_str());
        let has: Vec<&str> = names.filter(read).collect();
        let has = if has.is_empty() {
            String::new()
        } else {
            format!(". It has {}", has.join(", "))
        };
        Some(format!("this channel has no {wanted}{has}"))
    }

    /// The part of a JSON answer the records are in.
    fn list_in<'a>(&self, body: &'a Value) -> Option<&'a Value> {
        self.list
            .as_deref()
            .map_or(Some(body), |name| dig(body, name))
    }

    /// What to say when the site answered with a list that has nothing in it,
    /// for an action where that is an answer.
    pub fn nothing(&self, page: &str) -> Option<&str> {
        let said = self.empty.as_deref()?;
        let body = readers::answer(page)?;
        let Some(list) = self.list_in(&body) else {
            // A list inside something else is left out when nothing is in it.
            let (around, _) = self.list.as_deref()?.rsplit_once('.')?;
            return dig(&body, around).map(|_| said);
        };
        list.as_array()?.is_empty().then_some(said)
    }

    fn row(&self, one: &Value) -> Record {
        self.rows.iter().fold(Record::default(), |record, row| {
            let (name, field) = row.split_once('=').unwrap_or((row, row));
            // A fact can be in one of two places, and the first is the better.
            if record.has(name) {
                return record;
            }
            let value = match field.split_once('{').zip(field.split_once('}')) {
                Some(((before, _), (inside, after))) => inside
                    .get(before.len() + 1..)
                    .and_then(|field| dig(one, field)?.as_str())
                    .map(|part| Value::from(format!("{before}{part}{after}"))),
                None => dig(one, field).and_then(|value| readers::fact(name, value)),
            };
            record.with(name, value)
        })
    }

    /// Whether the answer comes back in the metadata.
    pub fn wants_metadata(&self) -> bool {
        self.goal.as_deref() == Some("metadata")
    }

    /// Why a page that arrived is not an answer, when it is not one.
    pub fn wall(&self, text: &str) -> Option<&'static str> {
        let text = text.trim();
        if text.is_empty() {
            return Some("the page came back empty");
        }
        if BARE_WALLS.contains(&text) {
            return Some(WALLED);
        }
        let title = text.lines().next().unwrap_or_default().trim();
        if text.len() > WALL_BYTES && !walls_off(title) {
            return None;
        }
        walled(text).then_some(WALLED)
    }

    /// Whether the site turned this one request away, or the page was handed
    /// over before it showed anything. Both come with a 200, and both can go
    /// another way a moment later. A post that is gone says so every time.
    ///
    /// YouTube has something to list for almost any address, so a page of its
    /// lists with nothing in it is asked for again as well.
    pub fn turned_away(&self, page: &str) -> bool {
        // A file can say anything.
        if self.raw.is_some() {
            return page.is_empty();
        }
        if let Some(answered) = self.reader.and_then(|reader| reader.answered(page)) {
            return !answered;
        }
        if self.has_records() {
            let youtube = self.reader == Some(Reader::YoutubeVideos);
            let suspect = youtube || walled(page) || readers::blank(page);
            return suspect && self.records(page, 1).is_empty();
        }
        !self.wants_metadata() && self.wall(page).or_else(|| self.unproven(page)).is_some()
    }

    /// Why a page that stated nothing is not an answer. All of it is looked
    /// at, because a page of markup is long whatever it says.
    pub fn missing(&self, page: &str) -> &'static str {
        // TikTok's page for a video that it does not show has no words in it
        // and a number that says so.
        let refused = page.contains("\"statusCode\":102");
        let tiktok = matches!(
            self.reader,
            Some(Reader::TiktokVideo | Reader::TiktokTranscript)
        );
        let answered = self.reader.and_then(|reader| reader.answered(page));
        if tiktok && refused {
            "TikTok shows no video at this link. It may be private, removed or not open to the country it was read from"
        } else if self.reader == Some(Reader::Bluesky) && page.contains(readers::MEMBERS_ONLY) {
            "the person asked Bluesky to show their posts only to people who are signed in"
        } else if walled(page) {
            WALLED
        } else if answered == Some(true) {
            // This comes before the check for a blank page, because TikTok
            // draws a video with scripts and the body has no words in it.
            if tiktok {
                "TikTok has no captions for this video, so there is nothing to read of what is said in it"
            } else {
                "YouTube shows no transcript for this video. It may have no captions, or be private or removed"
            }
        } else if page.trim().is_empty() || readers::blank(page) {
            "the page came back empty"
        } else if answered == Some(false) {
            "the page came back without its transcript. Ask again in a moment"
        } else {
            "the page came back without its content. It may be private, removed or mistyped"
        }
    }

    /// Why a page with its links kept is not an answer, when it is not one.
    ///
    /// A page read as plain text has no links, so it goes through
    /// [`Action::wall`] alone.
    pub fn unproven(&self, linked: &str) -> Option<&'static str> {
        self.proof
            .as_deref()
            .is_some_and(|proof| !linked.contains(proof))
            .then_some("the page came back without its results")
    }
}

/// Whether a page with this title is a wall.
pub fn walls_off(title: &str) -> bool {
    let title = title.trim();
    WALLS.contains(&title) || TITLED.contains(&title)
}

/// Whether a page carries a line that only a wall has.
fn walled(page: &str) -> bool {
    WALLS.iter().any(|line| page.contains(line)) || stands(page)
}

/// Whether a page is a check or a place to sign in, by where it has the words
/// of one. A page about such a check has them in the middle of its own.
fn stands(page: &str) -> bool {
    let mut lines = page.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    if TITLED.contains(&first.trim_start_matches(['#', ' '])) || first.starts_with(DEBIAN) {
        return true;
    }
    if lines.take(4).any(|line| line.starts_with(DEBIAN)) {
        return true;
    }
    let head = |title: &&str| {
        let written = title.replace('\'', "&#39;");
        let named = |title: &str| page.contains(&format!("<title>{title}</title>"));
        named(title) || named(&written)
    };
    // A picture of its own has that address for its place, with its host or
    // without.
    let shown = page.match_indices(ANUBIS).take(8).any(|(at, _)| {
        let before = page.get(..at).unwrap_or_default();
        let from = before.rfind(['(', '"', '\'', ' ', '\n']);
        let mark = from
            .and_then(|from| before.get(..=from))
            .unwrap_or_default();
        mark.ends_with("](") || mark.ends_with("=\"") || mark.ends_with("='")
    });
    TITLED.iter().any(head) || shown || (is_markup(page) && page.contains(&format!(">{DEBIAN}")))
}

/// Whether a text is a whole page of markup, as far as its beginning says.
fn is_markup(text: &str) -> bool {
    let begun: String = text.trim_start().chars().take(14).collect();
    let begun = begun.to_ascii_lowercase();
    begun == "<!doctype html" || begun.starts_with("<html")
}

/// What the name of a file ends with, in small letters, or nothing.
fn ending(name: &str) -> String {
    let named = name.rsplit_once('.').filter(|(name, _)| !name.is_empty());
    named.map_or(String::new(), |(_, end)| end.to_ascii_lowercase())
}

/// Whether the name of a file is that of one with no text in it.
pub fn has_no_text(name: &str) -> bool {
    NO_TEXT.contains(&ending(name).as_str())
}

/// The value a dotted name reaches in nested objects, and in lists by number.
fn dig<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    name.split('.').try_fold(value, |at, key| match at {
        Value::Array(list) => list.get(key.parse::<usize>().ok()?),
        _ => at.get(key),
    })
}

/// Every host a channel reads pages of.
pub fn hosts(channel: &str) -> Vec<String> {
    let mut found: Vec<String> = all()
        .into_iter()
        .filter(|one| one.channel == channel)
        .flat_map(|one| one.links)
        .map(|shape| host_of(&shape).to_string())
        .collect();
    found.sort();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn pick(address: &str) -> String {
        let one = for_url(&all(), &Url::parse(address).unwrap()).unwrap();
        format!("{} {}", one.channel, one.action)
    }

    #[test]
    fn the_table_parses_and_every_name_is_used_once() {
        let table: Vec<Action> = serde_json::from_str(TABLE).expect("channels.json parses");
        assert!(!table.is_empty());
        let mut names: Vec<_> = table
            .iter()
            .map(|one| (one.channel.clone(), one.action.clone()))
            .collect();
        names.sort();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count);
        // `reach channels` and the README list the rows as they come, so the
        // rows of one site stand together.
        let mut blocks: Vec<&str> = table.iter().map(|one| one.channel.as_str()).collect();
        blocks.dedup();
        let count = blocks.len();
        blocks.sort_unstable();
        blocks.dedup();
        assert_eq!(blocks.len(), count, "{blocks:?}");
        for one in &table {
            assert!(one.url.is_some() != one.search.is_some(), "{one:?}");
            assert!(one.reader.is_none() || one.rows.is_empty(), "{one:?}");
            // A script takes a browser, and a reader for what it leaves.
            let runs = one.mode.is_none() && one.reader.is_some();
            assert!(one.script.is_none() || runs, "{one:?}");
            // A source with a hole in it is filled from a link's shape.
            let holed = one.from.as_deref().is_some_and(|from| from.contains('{'));
            assert!(!holed || !one.links.is_empty(), "{one:?}");
            // A search result is kept by its host.
            let hosted = one.channel == "web" || !hosts(&one.channel).is_empty();
            assert!(one.search.is_none() || hosted, "{one:?}");
        }
    }

    /// The example is what a person copies, and each one of them has to lead
    /// to an address.
    #[test]
    fn every_example_in_the_table_reads() {
        for one in all().iter().filter(|one| one.url.is_some()) {
            let page = one.address(&one.example).unwrap();
            one.source(&page).unwrap();
        }
    }

    #[test]
    fn a_link_picks_its_channel() {
        for (want, links) in [
            ("github repo", "github.com/tokio-rs/tokio"),
            ("github issues", "github.com/tokio-rs/tokio/issues"),
            ("github issue", "github.com/tokio-rs/tokio/issues/8083"),
            ("github pr", "github.com/rust-lang/rust/pull/1 github.com/rust-lang/rust/pull/1/commits github.com/rust-lang/rust/pull/1/checks"),
            ("github diff", "github.com/rust-lang/rust/pull/1/files github.com/a/b/pull/1/changes github.com/a/b/pull/1.diff github.com/a/b/compare/main...ann:feat/x?expand=1"),
            ("github commit", "github.com/a/b/commit/ab12 github.com/a/b/commit/ab12.patch github.com/a/b/commit/ab12.diff github.com/a/b/pull/1/commits/ab12"),
            ("github file", "github.com/a/b/blob/main/c.rs github.com/a/b/blob/main/c/d/e.rs?plain=1#L1-L2 github.com/a/b/raw/main/c.rs raw.githubusercontent.com/a/b/main/c.rs raw.githubusercontent.com/a/b/refs/heads/main/c/d.rs gist.github.com/ann/12/raw/ab/c.rs gist.githubusercontent.com/ann/12/raw/ab/c.rs"),
            ("github notebook", "colab.research.google.com/github/a/b/blob/main/c/d.ipynb nbviewer.org/github/a/b/blob/main/d.ipynb nbviewer.jupyter.org/github/a/b/blob/main/d.ipynb"),
            ("github gist", "gist.github.com/ann/12 gist.github.com/ann/12#file-a-md nbviewer.org/gist/ann/12 nbviewer.org/gist/ann/12/a.ipynb nbviewer.jupyter.org/gist/ann/12 nbviewer.jupyter.org/gist/ann/12/ab/a.ipynb colab.research.google.com/gist/ann/12 colab.research.google.com/gist/ann/12/a.ipynb#scrollTo=b"),
            ("github search", "github.com/search?q=rust&type=repositories"),
            ("gitlab file", "gitlab.com/a/b/-/blob/main/c.rs gitlab.com/a/b/c/d/-/blob/main/e/f.rs?ref_type=heads#L1-2 gitlab.com/a/b/-/raw/main/c.rs gitlab.gnome.org/a/b/-/blob/main/c.c gitlab.freedesktop.org/a/b/-/blob/main/c.c invent.kde.org/a/b/-/blob/master/c.cpp"),
            ("youtube video", "www.youtube.com/watch?v=abc youtu.be/abc?t=1 www.youtube.com/shorts/abc m.youtube.com/live/abc"),
            ("youtube channel", "www.youtube.com/@name www.youtube.com/@name/videos www.youtube.com/channel/UC1 www.youtube.com/c/name www.youtube.com/user/name/videos"),
            ("youtube tag", "www.youtube.com/hashtag/rust www.youtube.com/hashtag/rust/shorts"),
            ("youtube list", "www.youtube.com/@name/streams www.youtube.com/@name/search?query=a www.youtube.com/channel/UC1/playlists www.youtube.com/c/name/shows www.youtube.com/user/name/shorts www.youtube.com/@name/courses m.youtube.com/@name/releases/"),
            ("youtube playlist", "www.youtube.com/playlist?list=PL1"),
            ("youtube video", "www.youtube.com/watch?v=abc&list=PL1"),
            ("youtube search", "www.youtube.com/results?search_query=x"),
            ("reddit comment", "www.reddit.com/r/rust/comments/a1/b/c1/ www.reddit.com/r/rust/comments/a1/comment/c1/?context=3"),
            ("reddit post", "old.reddit.com/r/rust/comments/a1/b/ www.reddit.com/r/rust/comments/a1"),
            ("reddit subreddit", "www.reddit.com/r/rust/ www.reddit.com/r/rust/new/ old.reddit.com/r/rust/hot www.reddit.com/r/rust/top/?t=week"),
            ("reddit thread", "redd.it/a1 v.redd.it/a1 www.reddit.com/r/rust/s/a1 www.reddit.com/u/ann/s/a1/ www.reddit.com/comments/a1/"),
            ("reddit read", "www.reddit.com/user/someone www.reddit.com/r/rust/new/a1 www.reddit.com/r/rust/wiki i.redd.it/a1.jpg"),
            ("x post", "x.com/jack/status/20 twitter.com/jack/status/20/photo/1 x.com/i/web/status/20 t.co/a1"),
            ("x profile", "x.com/NASA"),
            ("x read", "x.com/NASA/likes"),
            ("linkedin job", "www.linkedin.com/jobs/view/1 uk.linkedin.com/jobs/view/a-at-b-1"),
            ("linkedin jobs", "www.linkedin.com/jobs/search?keywords=a www.linkedin.com/jobs/rust-jobs"),
            ("linkedin company", "www.linkedin.com/company/github/ www.linkedin.com/company/github/posts/?x=1"),
            ("linkedin school", "www.linkedin.com/school/mit/ www.linkedin.com/school/mit/people/"),
            ("linkedin profile", "www.linkedin.com/in/ann/"),
            ("linkedin post", "www.linkedin.com/posts/ann_a www.linkedin.com/feed/update/urn:li:activity:1/ lnkd.in/a1"),
            ("instagram post", "www.instagram.com/p/Ab1/ www.instagram.com/reel/Ab1/ www.instagram.com/nasa/p/Ab1/ www.instagram.com/share/reel/a1 www.instagram.com/share/a1/"),
            ("instagram profile", "www.instagram.com/nasa/"),
            ("instagram tag", "www.instagram.com/explore/tags/a/ www.instagram.com/popular/a-b/?utm_source=x"),
            ("instagram read", "www.instagram.com/stories/nasa/1/"),
            ("tiktok profile", "www.tiktok.com/@nasa"),
            ("tiktok tag", "www.tiktok.com/tag/space"),
            ("tiktok video", "www.tiktok.com/@nasa/video/1 m.tiktok.com/@nasa/video/1?lang=en www.tiktok.com/@nasa/photo/1 www.tiktok.com/@/video/1 vm.tiktok.com/a1/ vt.tiktok.com/a1 www.tiktok.com/t/a1/"),
            ("tiktok read", "www.tiktok.com/music/a-1 www.tiktok.com/discover/a"),
            ("bluesky profile", "bsky.app/profile/ann.example bsky.app/profile/did:plc:a/"),
            ("bluesky post", "bsky.app/profile/ann.example/post/a1 bsky.app/profile/did:plc:a/post/a1/liked-by"),
            ("bluesky search", "bsky.app/search?q=a"),
            ("bluesky tag", "bsky.app/hashtag/a"),
            ("stackoverflow question", "stackoverflow.com/questions/1 stackoverflow.com/questions/1/a-b?x=1 stackoverflow.com/q/1/2 unix.stackexchange.com/questions/1/a askubuntu.com/questions/1/a/2#2 mathoverflow.net/q/1"),
            ("stackoverflow answer", "stackoverflow.com/a/1/2 serverfault.com/a/1 superuser.com/a/1"),
            ("stackoverflow tag", "stackoverflow.com/questions/tagged/rust math.stackexchange.com/questions/tagged/a"),
            ("stackoverflow search", "stackoverflow.com/search?q=a"),
            ("appstore app", "apps.apple.com/us/app/a-b/id1 apps.apple.com/de/app/id1?mt=8"),
            ("appstore search", "apps.apple.com/us/iphone/search?term=a"),
            ("npm package", "www.npmjs.com/package/react npmjs.com/package/@types/node?activeTab=readme www.npmjs.com/package/react/v/18.2.0"),
            ("npm search", "www.npmjs.com/search?q=a"),
            ("pypi package", "pypi.org/project/requests/ pypi.org/project/requests/2.31.0/#description"),
            ("crates crate", "crates.io/crates/serde"),
            ("crates search", "crates.io/search?q=a"),
            ("apple docs", "developer.apple.com/documentation/SwiftUI/View developer.apple.com/documentation/swiftui/ developer.apple.com/design/human-interface-guidelines/buttons"),
            ("googledocs doc", "docs.google.com/document/d/A1/edit?tab=t.0 docs.google.com/document/d/A1 docs.google.com/document/u/1/d/A1/edit docs.google.com/a/example.org/document/d/A1/view drive.google.com/open?id=A1"),
            ("googledocs sheet", "docs.google.com/spreadsheets/d/A1/edit#gid=0 docs.google.com/spreadsheets/u/0/d/A1/edit"),
            ("googledocs notebook", "colab.research.google.com/drive/A1?usp=sharing#scrollTo=b"),
            ("googledocs slides", "docs.google.com/presentation/d/A1/edit#slide=id.p"),
            ("googledocs file", "drive.google.com/file/d/A1/view?usp=sharing drive.google.com/file/d/A1 drive.google.com/file/u/1/d/A1/edit drive.google.com/uc?export=download&id=A1 drive.usercontent.google.com/download?id=A1&export=download drive.usercontent.google.com/uc?id=A1&export=download#a.pdf"),
            ("googledocs folder", "drive.google.com/drive/folders/A1?usp=sharing drive.google.com/drive/u/0/folders/A1"),
            ("googledocs published", "docs.google.com/document/d/e/2PACX-1/pub docs.google.com/document/d/A1/pub docs.google.com/presentation/d/e/2PACX-1/pub?start=false"),
            ("googledocs published-sheet", "docs.google.com/spreadsheets/d/e/2PACX-1/pubhtml?gid=5&single=true docs.google.com/spreadsheets/d/A1/pubhtml"),
            ("facebook page", "www.facebook.com/NASA www.facebook.com/profile.php?id=1"),
            ("facebook post", "www.facebook.com/NASA/posts/1 www.facebook.com/NASA/videos/a/1/ www.facebook.com/watch/?v=1 www.facebook.com/reel/1 m.facebook.com/story.php?story_fbid=1&id=2 www.facebook.com/share/a1/ www.facebook.com/share/p/a1/?mibextid=b fb.watch/a1/ fb.me/NASA"),
            ("facebook group", "www.facebook.com/groups/a www.facebook.com/groups/a/posts/1/ www.facebook.com/groups/a/permalink/1/?x=2"),
            ("facebook read", "www.facebook.com/events/1/2"),
            ("hackernews item", "news.ycombinator.com/item?id=1"),
            ("hackernews front", "news.ycombinator.com/ news.ycombinator.com/?p=2 news.ycombinator.com/newest news.ycombinator.com/from?site=e.org"),
            ("hackernews search", "hn.algolia.com/?q=rust"),
            ("bilibili video", "www.bilibili.com/video/BV1NSUCzzEVg/ b23.tv/a1"),
            ("bilibili hot", "www.bilibili.com/v/popular/all"),
            ("bilibili search", "search.bilibili.com/all?keyword=rust"),
            ("v2ex topic", "www.v2ex.com/t/1000000?p=2#reply3"),
            ("v2ex node", "www.v2ex.com/go/python"),
            ("v2ex profile", "www.v2ex.com/member/Livid"),
            ("xueqiu quote", "xueqiu.com/S/SH600519"),
            ("xueqiu hot", "xueqiu.com/ xueqiu.com/?a=b"),
            ("xiaoyuzhou podcast", "www.xiaoyuzhoufm.com/podcast/a1"),
            ("xiaoyuzhou episode", "www.xiaoyuzhoufm.com/episode/a1"),
            ("xiaohongshu note", "www.xiaohongshu.com/explore/a1?xsec_token=b www.xiaohongshu.com/discovery/item/a1 www.rednote.com/explore/a1 xhslink.com/a/a1"),
            ("xiaohongshu profile", "www.xiaohongshu.com/user/profile/a1"),
            ("boss jobs", "www.zhipin.com/job_detail/a1.html"),
            ("web read", "www.npmjs.com/package/a?activeTab=versions www.npmjs.com/package/@a/b?x=1&activeTab=dependents www.npmjs.com/package/a?activeTab=dependencies www.npmjs.com/package/a?activeTab=code news.ycombinator.com/user?id=a example.com/a/b notx.com/NASA github.com.example.com/a/b www.linkedin.com/pulse/a www.youtube.com/ www.youtube.com/@ www.youtube.com/@name/posts stackoverflow.com/users/1 bsky.app/ bsky.app/profile/ann.example/feed/a apps.apple.com/us/charts/iphone xueqiu.com/hq github.com/a/b/tree/main/c github.com/a/b/wiki/c github.com/ann gist.github.com/ann gist.github.com/ann/12/revisions gist.github.com/ann/12/raw www.npmjs.com/~ann crates.io/crates/serde/1.0.0 pypi.org/search/?q=a developer.apple.com/documentation docs.google.com/forms/d/e/A1/viewform docs.google.com/document/u/0/ drive.google.com/drive/my-drive drive.google.com/uc colab.research.google.com/ colab.research.google.com/gist/ann nbviewer.org/gist/ann nbviewer.org/github/a/b/tree/main/ gitlab.com/a/b gitlab.com/a/b/-/tree/main/c gitlab.com/a/b/-/issues/1 gitlab.com/a/b/-/blob/ gitlab.com/-/blob/main/c.rs gitlab.com/a/b/blob/main/c.rs"),
        ] {
            for link in links.split(' ') {
                assert_eq!(pick(&format!("https://{link}")), want, "{link}");
            }
        }
    }

    /// What a shared link's page says about where it leads: the link, the
    /// address it was opened to, a piece of that page, and what reads it.
    #[test]
    fn a_shared_link_leads_to_the_page_it_stands_for() {
        let check = "<title>Prove your humanity</title>";
        let refresh = r#"<META http-equiv="refresh" content="0;URL=https://twitter.com/ann/status/20/photo/1">"#;
        let button = r#"<link rel="canonical" href="https://www.linkedin.com"><a data-tracking-control-name="external_url_click" href="https://github.com/ann/b">Go</a>"#;
        let own = |path: &str| {
            format!(r#"<link rel="canonical" href="https://www.facebook.com{path}" />"#)
        };
        let post = own("/ann/posts/a/1/");
        let reload = r#"<meta http-equiv="refresh" content="0; URL=/reel/1/?_fb_noscript=1">"#;
        let video = r#"<meta http-equiv="refresh" content="0;url=https://www.facebook.com/ann/videos/1/?a=b&amp;c=d" />"#;
        let moved = r#"<meta http-equiv="refresh" content="0;url=https://example.org/b">"#;
        let consent =
            r#"<noscript><meta http-equiv="refresh" content="0;url=/consent/a/"></noscript>"#;
        let front = r#"<meta http-equiv="refresh" content="1;url=https://www.linkedin.com">"#;
        let both = format!(r#"{consent}<link rel="canonical" href="https://example.org/b">"#);
        let drive = r#"itemJson: [null,"a.pdf","application/pdf","https://drive.usercontent.google.com/uc?id\u003dA1\u0026export\u003ddownload"]"#.to_string();
        for (asked, answered, page, want) in [
            (
                "vm.tiktok.com/a1",
                "www.tiktok.com/@/video/1?_r=1",
                "",
                "tiktok video https://www.tiktok.com/@/video/1?_r=1",
            ),
            (
                "www.reddit.com/r/rust/s/a1",
                "www.reddit.com/r/rust/comments/b1/t/?share_id=c",
                check,
                "reddit post https://www.reddit.com/r/rust/comments/b1/t/?share_id=c",
            ),
            (
                "www.reddit.com/r/rust/s/a1",
                "www.reddit.com/r/rust/comments/b1/comment/c1/",
                check,
                "reddit comment https://www.reddit.com/r/rust/comments/b1/comment/c1/",
            ),
            (
                "redd.it/a1",
                "www.reddit.com/comments/a1",
                "",
                "reddit thread https://www.reddit.com/comments/a1",
            ),
            (
                "t.co/a1",
                "t.co/a1",
                refresh,
                "x post https://twitter.com/ann/status/20/photo/1",
            ),
            (
                "t.co/a1",
                "example.org/",
                "",
                "web read https://example.org/",
            ),
            (
                "t.co/a1",
                "t.co/a1",
                r#"<link rel="canonical" href="https://example.org/b">"#,
                "web read https://example.org/b",
            ),
            ("t.co/a1", "x.com/NASA", "", "x profile https://x.com/NASA"),
            (
                "lnkd.in/a1",
                "lnkd.in/a1",
                button,
                "github repo https://github.com/ann/b",
            ),
            (
                "lnkd.in/a1",
                "www.linkedin.com/company/a/",
                "",
                "linkedin company https://www.linkedin.com/company/a/",
            ),
            (
                "www.facebook.com/share/a1/",
                "www.facebook.com/share/a1",
                &post,
                "facebook post https://www.facebook.com/ann/posts/a/1/",
            ),
            (
                "www.facebook.com/share/p/a1",
                "www.facebook.com/groups/a/permalink/1/",
                "",
                "facebook group https://www.facebook.com/groups/a/permalink/1/",
            ),
            // Another form of the same link, whose page can say more.
            (
                "m.facebook.com/share/a1",
                "www.facebook.com/share/a1/",
                &post,
                "facebook post https://www.facebook.com/ann/posts/a/1/",
            ),
            (
                "vm.tiktok.com/a1",
                "www.tiktok.com/t/a1/",
                "",
                "tiktok video https://www.tiktok.com/t/a1/",
            ),
            (
                "facebook.com/share/a1",
                "www.facebook.com/share/a1/",
                "",
                "",
            ),
            (
                "www.facebook.com/share/v/a1",
                "www.facebook.com/reel/1/",
                reload,
                "facebook post https://www.facebook.com/reel/1/",
            ),
            (
                "fb.watch/a1",
                "www.facebook.com/watch/?v=1",
                video,
                "facebook post https://www.facebook.com/ann/videos/1/?a=b&c=d",
            ),
            (
                "www.instagram.com/share/reel/a1",
                "www.instagram.com/reel/b1/?igsh=c",
                "",
                "instagram post https://www.instagram.com/reel/b1/?igsh=c",
            ),
            // The page of a file in Google Drive says what kind of file it is,
            // and anyone can write such a thing on a page of their own.
            (
                "drive.google.com/open?id=A1",
                "drive.google.com/file/d/A1/view",
                &drive,
                "googledocs file https://drive.usercontent.google.com/uc?id=A1&export=download#a.pdf",
            ),
            (
                "drive.google.com/file/d/A1/view",
                "drive.google.com/file/d/A1/view",
                &drive.replace("application/pdf", "application/msword"),
                "googledocs doc https://docs.google.com/document/d/A1/edit",
            ),
            (
                "drive.google.com/file/d/A1/view",
                "drive.google.com/file/d/A1/view",
                &drive.replace("a.pdf", "a.zip").replace("/pdf", "/zip"),
                "",
            ),
            (
                "drive.google.com/open?id=A1",
                "drive.google.com/drive/folders/A1",
                "",
                "googledocs folder https://drive.google.com/drive/folders/A1",
            ),
            (
                "t.co/a1",
                "example.com/a",
                &drive,
                "web read https://example.com/a",
            ),
            (
                "b23.tv/a1",
                "www.bilibili.com/video/BV1?p=1",
                "",
                "bilibili video https://www.bilibili.com/video/BV1?p=1",
            ),
            (
                "fb.me/NASA",
                "www.facebook.com/NASA",
                "",
                "facebook page https://www.facebook.com/NASA",
            ),
            (
                "lnkd.in/a1",
                "www.linkedin.com/posts/ann_a",
                button,
                "linkedin post https://www.linkedin.com/posts/ann_a",
            ),
            (
                "lnkd.in/p/a1",
                "www.linkedin.com/posts/ann_a",
                "",
                "linkedin post https://www.linkedin.com/posts/ann_a",
            ),
            (
                "www.reddit.com/r/rust/s/a1",
                "www.reddit.com/r/rust/",
                "",
                "reddit subreddit https://www.reddit.com/r/rust/",
            ),
            // Where another page would send its visitor is that page's affair,
            // and a browser with scripts passes over what is there for others.
            (
                "t.co/a1",
                "example.com/a",
                moved,
                "web read https://example.com/a",
            ),
            (
                "www.facebook.com/share/p/a1",
                "www.facebook.com/ann/posts/b1",
                consent,
                "facebook post https://www.facebook.com/ann/posts/b1",
            ),
            (
                "t.co/a1",
                "t.co/a1",
                &both,
                "web read https://example.org/b",
            ),
            // A place to sign in can say which page comes after it.
            (
                "t.co/a1",
                "www.instagram.com/accounts/login/?next=%2Freel%2Fb1%2F",
                "",
                "instagram post https://www.instagram.com/reel/b1/",
            ),
            (
                "t.co/a1",
                "x.com/i/flow/login?redirect_after_login=%2Fann%2Fstatus%2F20",
                "",
                "x post https://x.com/ann/status/20",
            ),
            (
                "lnkd.in/a1",
                "www.linkedin.com/authwall?a=b&sessionRedirect=https%3A%2F%2Fwww.linkedin.com%2Fposts%2Fann_a",
                "",
                "linkedin post https://www.linkedin.com/posts/ann_a",
            ),
            (
                "t.co/a1",
                "consent.youtube.com/ml?continue=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3Db1&gl=DE",
                "",
                "youtube video https://www.youtube.com/watch?v=b1",
            ),
            (
                "t.co/a1",
                "example.org/login",
                "",
                "web read https://example.org/login",
            ),
            (
                "t.co/a1",
                "www.instagram.com/accounts/login/?next=https%3A%2F%2Fexample.org%2F",
                "",
                "",
            ),
            (
                "t.co/a1",
                "www.instagram.com/accounts/login/?next=%2Faccounts%2Flogin%2F",
                "",
                "",
            ),
            ("t.co/a1", "www.tiktok.com/login", "", ""),
            (
                "www.instagram.com/share/a1",
                "www.instagram.com/challenge/?next=/reel/b1/",
                "",
                "instagram post https://www.instagram.com/reel/b1/",
            ),
            (
                "b23.tv/a1",
                "passport.bilibili.com/login?gourl=https%3A%2F%2Fwww.bilibili.com%2Fvideo%2FBV1",
                "",
                "bilibili video https://www.bilibili.com/video/BV1",
            ),
            (
                "t.co/a1",
                "news.ycombinator.com/login?goto=item%3Fid%3D1",
                "",
                "hackernews item https://news.ycombinator.com/item?id=1",
            ),
            (
                "t.co/a1",
                "github.com/login?return_to=%2Fann%2Fb",
                "",
                "github repo https://github.com/ann/b",
            ),
            ("t.co/a1", "www.linkedin.com/reg/join", "", ""),
            (
                "fb.watch/a1/",
                "www.facebook.com/privacy/consent/?flow=x&next=%2Freel%2F5",
                "",
                "facebook post https://www.facebook.com/reel/5",
            ),
            (
                "fb.watch/a1/",
                "www.facebook.com/cookie/consent/?next=https%3A%2F%2Fwww.facebook.com%2Freel%2F5",
                "",
                "facebook post https://www.facebook.com/reel/5",
            ),
            (
                "t.co/a1",
                "www.reddit.com/quarantine?dest=https%3A%2F%2Fwww.reddit.com%2Fr%2Frust%2F",
                "",
                "reddit subreddit https://www.reddit.com/r/rust/",
            ),
            (
                "t.co/a1",
                "consent.example.org/a",
                "",
                "web read https://consent.example.org/a",
            ),
            // The same word is a name on another site.
            (
                "t.co/a1",
                "github.com/accounts/b",
                "",
                "github repo https://github.com/accounts/b",
            ),
            // A check says where it goes next, whatever was asked for.
            ("t.co/a1", "t.co/a1", front, ""),
            // What a site shows instead is not where a link leads.
            (
                "vm.tiktok.com/a1",
                "www.tiktok.com/?_r=1",
                r#"<link rel="canonical" href="https://www.tiktok.com/explore">"#,
                "",
            ),
            (
                "www.facebook.com/share/a1",
                "www.facebook.com/login/?next=a",
                "",
                "",
            ),
            (
                "www.instagram.com/share/a1",
                "www.instagram.com/accounts/login/",
                "",
                "",
            ),
            (
                "www.facebook.com/share/a1",
                "www.facebook.com/share/a1/",
                &own("/share/a1/"),
                "",
            ),
            (
                "lnkd.in/a1",
                "lnkd.in/a1",
                r#"<link rel="canonical" href="https://www.linkedin.com">"#,
                "",
            ),
            (
                "t.co/a1",
                "t.co/a1",
                r#"<meta http-equiv="refresh" content="0;URL=javascript:go()">"#,
                "",
            ),
        ] {
            let (table, link) = (all(), |link: &str| {
                Url::parse(&format!("https://{link}")).unwrap()
            });
            let (asked, answered) = (link(asked), link(answered));
            let shared = for_url(&table, &asked).unwrap();
            assert!(shared.shares(&asked), "{asked}");
            let opened = shared.source(&asked).unwrap();
            assert!(same(&opened, &asked), "{opened}");
            assert_eq!(shared.address(asked.as_str()).unwrap(), asked);
            let found = lead(&table, &shared, &asked, &answered, page);
            let found = found.map(|(one, to)| format!("{} {} {to}", one.channel, one.action));
            assert_eq!(found.unwrap_or_default(), want, "{asked}");
        }
    }

    /// A record with a name and a version says where its long text is.
    #[test]
    fn a_package_says_where_its_readme_is() {
        let places = |name: &str, body: &str| -> Vec<String> {
            let (channel, action) = name.split_once(' ').unwrap();
            let readmes = named(channel, action).unwrap().readmes(body);
            readmes.iter().map(|(at, _)| at.to_string()).collect()
        };
        let npm = r#"{"name":"@a/b","version":"1.0.0-rc.1","description":"D","deprecated":false}"#;
        assert_eq!(
            places("npm package", npm),
            [
                "https://cdn.jsdelivr.net/npm/@a/b@1.0.0-rc.1/README.md",
                "https://cdn.jsdelivr.net/npm/@a/b@1.0.0-rc.1/readme.md",
                "https://cdn.jsdelivr.net/npm/@a/b@1.0.0-rc.1/Readme.md"
            ]
        );
        let crates = r#"{"crate":{"name":"a_b"},"versions":[{"num":"0.3.0","features":{"x":[],"default":["x"]}}]}"#;
        assert_eq!(
            places("crates crate", crates),
            ["https://static.crates.io/readmes/a_b/a_b-0.3.0.html"]
        );
        let about = named("crates", "crate").unwrap().records(crates, 1);
        assert_eq!(
            readers::written(&about),
            "name: a_b\nversion: 0.3.0\nfeatures: default, x\nurl: https://crates.io/crates/a_b"
        );
        // An answer without them has no readme, and a page of PyPI has its own.
        assert!(places("npm package", r#""Not Found""#).is_empty());
        assert!(places("pypi package", r#"{"info":{"name":"a","version":"1"}}"#).is_empty());
    }

    /// A file can have anything in it, and only the words of a wall on a page
    /// of the site's own say that there is none.
    #[test]
    fn a_file_is_not_taken_for_a_wall() {
        let file = named("github", "file").unwrap();
        let quoted = format!("{}\n", WALLS.first().unwrap());
        assert!(!file.turned_away(&quoted));
        assert!(named("web", "read").unwrap().wall(&quoted).is_some());
        assert!(file.turned_away(""));
        let page = "\n\n<!DOCTYPE html>\n<html><head><meta name=\"route-pattern\" content=\"/:user_id\"></head></html>";
        assert!(file.no_file(page).unwrap().contains("tree"));
        let diff = named("github", "diff").unwrap();
        assert!(diff.no_file(page).unwrap().contains("too many"));
        let book = named("github", "notebook").unwrap();
        assert!(book.no_file(page).unwrap().contains("no file"));
        assert!(file.no_file("<!DOCTYPE html><html></html>").is_none());
        assert!(file.no_file(&format!("// {page}")).is_none());
        assert!(named("apple", "docs").unwrap().no_file(page).is_none());
        // GitLab's own is its sign-in page, which a browser brings back with
        // the address of the file.
        let gitlab = named("gitlab", "file").unwrap();
        let login =
            "<!DOCTYPE html><html lang=\"de\"><body data-page=\"sessions:new\"></body></html>";
        assert!(gitlab.no_file(login).unwrap().contains("sign-in"));
        assert!(gitlab.no_file(page).is_none());
        assert!(file.no_file(login).is_none());
        assert!(gitlab.no_file(&format!("// {login}")).is_none());
        // Google asks a person first, on a page that is read either way.
        let drive = named("googledocs", "file").unwrap();
        let asks = "Google Drive - Virus scan warning";
        for page in [
            format!("<!DOCTYPE html><html><head><title>{asks}</title>"),
            format!("{asks}\nGoogle Drive can't scan this file for viruses."),
        ] {
            assert!(drive.no_file(&page).unwrap().contains("very large"));
            assert!(file.no_file(&page).is_none());
        }
        assert!(drive.no_file(&format!("About {asks}")).is_none());
        // The pictures of a document come after its words.
        let text =
            "# A\n![][image1]\n[b]: https://b.example\n[image1]: <data:image/png;base64,AAAA>\n";
        let doc = named("googledocs", "doc").unwrap();
        assert_eq!(
            doc.leaned(text).unwrap(),
            "# A\n![][image1]\n[b]: https://b.example\n"
        );
        assert!(file.leaned(text).is_none());
        // What a browser shows of it is painted.
        for action in [
            "doc",
            "sheet",
            "notebook",
            "slides",
            "published-sheet",
            "file",
        ] {
            assert!(named("googledocs", action).unwrap().in_parts(), "{action}");
        }
        assert!(book.in_parts());
        assert!(!named("googledocs", "published").unwrap().in_parts());
        assert!(!named("googledocs", "folder").unwrap().in_parts());
        assert!(!file.in_parts());
    }

    /// A door on a site that is not in the table would never be looked at, and
    /// one that a row reads would close that row.
    #[test]
    fn a_place_to_sign_in_is_on_a_site_of_the_table_and_is_no_page_of_it() {
        let table = all();
        for (site, paths) in DOORS {
            // Google's is for the documents it keeps on another host.
            let known = site == "accounts.google.com" || table.iter().any(|one| one.has(site));
            assert!(known, "{site}");
            for path in paths {
                let door = Url::parse(&format!("https://{site}/{path}?a=b")).unwrap();
                assert!(asks_first(&table, &door), "{door}");
                let read = table.iter().find(|one| one.reads(&door));
                assert!(read.is_none_or(|one| one.action == "profile" || one.action == "page"));
            }
        }
        for row in &table {
            let Ok(page) = row.address(&row.example) else {
                continue;
            };
            assert!(!asks_first(&table, &page), "{page}");
        }
    }

    /// Who is told that a page is not open to everyone does not ask again, so
    /// that is said only of a page to sign in on.
    #[test]
    fn what_is_said_of_a_closed_page_is_said_at_a_place_to_sign_in() {
        let table = all();
        let said = |channel: &str, action: &str, at: &str| {
            let at = Url::parse(at).unwrap();
            shut(&table, &named(channel, action).unwrap(), &at)
        };
        let doc = said(
            "googledocs",
            "doc",
            "https://accounts.google.com/v3/signin/identifier",
        );
        assert!(doc.starts_with("Google asks for a sign-in"), "{doc}");
        assert_eq!(
            said(
                "googledocs",
                "doc",
                "https://consent.google.com/m?continue=a"
            ),
            WALLED
        );
        assert_eq!(
            said("web", "read", "https://accounts.google.com/ServiceLogin"),
            WALLED
        );
        for host in ["gitlab.com", "gitlab.gnome.org", "invent.kde.org"] {
            let door = format!("https://{host}/users/sign_in");
            assert_eq!(said("gitlab", "file", &door), GITLAB_CLOSED);
            assert_eq!(said("web", "read", &door), GITLAB_CLOSED);
            assert_eq!(said("web", "read", &format!("https://{host}/g/p")), WALLED);
        }
        assert_eq!(
            said("web", "read", "https://example.com/users/sign_in"),
            WALLED
        );
        assert!(gitlab_asks(
            "\n Sign in \u{b7} GitLab \n# Sign in to GitLab"
        ));
        assert!(!gitlab_asks("How to sign in\nSign in \u{b7} GitLab"));
    }

    /// Sites send their visitors out through an address of their own, and
    /// people copy that one.
    #[test]
    fn a_way_out_of_a_site_says_where_it_goes() {
        let out = |link: &str| way_out(&Url::parse(link).unwrap()).map(String::from);
        let to = "https%3A%2F%2Fexample.org%2Fa%3Fb%3Dc";
        for way in [
            "l.facebook.com/l.php?h=AT0&u=",
            "lm.facebook.com/l.php?u=",
            "www.facebook.com/l.php?u=",
            "l.instagram.com/?e=AT0&u=",
            "l.threads.com/?u=",
            "www.youtube.com/redirect?event=video_description&q=",
            "www.google.com/url?sa=t&url=",
            "www.google.com/url?q=",
            "duckduckgo.com/l/?uddg=",
            "www.linkedin.com/redir/redirect?url=",
            "www.linkedin.com/safety/go?url=",
            "out.reddit.com/t3_a1?url=",
            "www.tiktok.com/link/v2?aid=1&target=",
            // One leads through another.
            "l.facebook.com/l.php?u=https%3A%2F%2Fwww.google.com%2Furl%3Fq%3Dhttps%253A%252F%252Fexample.org%252Fa%253Fb%253Dc&h=",
        ] {
            let found = out(&format!("https://{way}{to}"));
            assert_eq!(found.as_deref(), Some("https://example.org/a?b=c"), "{way}");
        }
        for link in [
            "https://www.google.com/search?q=https://example.org/",
            "https://www.youtube.com/results?q=https://example.org/",
            "https://www.youtube.com/redirect?q=javascript:alert(1)",
            "https://www.google.com/url?q=rust",
            "https://www.google.com/url",
            "https://example.org/url?q=https://example.com/",
            "https://www.facebook.com/NASA?u=https://example.org/",
        ] {
            assert_eq!(out(link), None, "{link}");
        }
    }

    /// What is typed, the page it stands for, and where that page is read.
    #[test]
    fn a_page_is_read_where_its_site_publishes_it() {
        for (name, typed, page, from) in [
            ("x post", "twitter.com/jack/status/20/photo/1?s=20", "https://twitter.com/jack/status/20/photo/1?s=20", "https://publish.x.com/oembed?omit_script=1&url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20"),
            ("x post", "20", "https://x.com/i/status/20", "https://publish.x.com/oembed?omit_script=1&url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20"),
            ("youtube video", "a_-1", "https://www.youtube.com/watch?v=a_-1", "https://www.youtube.com/watch?v=a_-1"),
            ("youtube transcript", "https://youtu.be/a1?si=2", "https://youtu.be/a1?si=2", "https://m.youtube.com/supported_browsers?v=a1"),
            ("youtube channel", "@ann", "https://www.youtube.com/@ann/videos", "https://www.youtube.com/@ann/videos"),
            ("youtube channel", "youtube.com/channel/UC1", "https://youtube.com/channel/UC1", "https://www.youtube.com/channel/UC1/videos"),
            ("youtube channel", "youtube.com/c/ann", "https://youtube.com/c/ann", "https://www.youtube.com/c/ann/videos"),
            ("youtube tag", "rust", "https://www.youtube.com/hashtag/rust", "https://www.youtube.com/hashtag/rust"),
            ("tiktok video", "www.tiktok.com/@ann/photo/12?lang=en", "https://www.tiktok.com/@ann/photo/12?lang=en", "https://www.tiktok.com/@_/video/12"),
            ("tiktok video", "12", "https://www.tiktok.com/@_/video/12", "https://www.tiktok.com/@_/video/12"),
            ("tiktok transcript", "m.tiktok.com/@ann/video/12?a=b", "https://m.tiktok.com/@ann/video/12?a=b", "https://www.tiktok.com/@_/video/12"),
            ("bluesky profile", "@ann.example", "https://bsky.app/profile/ann.example", "https://public.api.bsky.app/xrpc/app.bsky.actor.getProfile?actor=ann.example"),
            ("bluesky profile", "bsky.app", "https://bsky.app/profile/bsky.app", "https://public.api.bsky.app/xrpc/app.bsky.actor.getProfile?actor=bsky.app"),
            ("bluesky posts", "bsky.app/profile/did:plc:a1", "https://bsky.app/profile/did:plc:a1", "https://public.api.bsky.app/xrpc/app.bsky.feed.getAuthorFeed?actor=did:plc:a1&filter=posts_and_author_threads&limit=25"),
            ("bluesky post", "bsky.app/profile/ann.example/post/3a?x=1", "https://bsky.app/profile/ann.example/post/3a?x=1", "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri=at://ann.example/app.bsky.feed.post/3a&depth=1&parentHeight=0"),
            ("bluesky post", "bsky.app/profile/a&b/post/3a", "https://bsky.app/profile/a&b/post/3a", "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri=at://a%26b/app.bsky.feed.post/3a&depth=1&parentHeight=0"),
            ("bluesky search", "rust & go", "https://bsky.app/search?q=rust+%26+go", "https://api.bsky.app/xrpc/app.bsky.feed.searchPosts?sort=top&limit=25&q=rust%20%26%20go"),
            ("bluesky tag", "#rust", "https://bsky.app/hashtag/rust", "https://api.bsky.app/xrpc/app.bsky.feed.searchPosts?sort=top&limit=25&q=%23rust"),
            ("stackoverflow question", "11", "https://stackoverflow.com/questions/11", "https://api.stackexchange.com/2.3/questions/11?site=stackoverflow.com&filter=!aZcavd4sKOq0j)e)(gN-8nqiONJyPE8fp2HIuRKT1M"),
            ("stackoverflow question", "unix.stackexchange.com/questions/1/why-a/2?b=3#2", "https://unix.stackexchange.com/questions/1/why-a/2?b=3#2", "https://api.stackexchange.com/2.3/questions/1?site=unix.stackexchange.com&filter=!aZcavd4sKOq0j)e)(gN-8nqiONJyPE8fp2HIuRKT1M"),
            ("stackoverflow answer", "www.superuser.com/a/12/34", "https://www.superuser.com/a/12/34", "https://api.stackexchange.com/2.3/answers/12?site=superuser.com&filter=!X*gGTMJH.fh6yeZ8efQtf"),
            ("stackoverflow tag", "c++", "https://stackoverflow.com/questions/tagged/c%2B%2B", "https://api.stackexchange.com/2.3/questions?site=stackoverflow.com&tagged=c%2B%2B&sort=activity&order=desc&pagesize=20"),
            ("stackoverflow search", "borrow & move", "https://stackoverflow.com/search?q=borrow+%26+move", "https://api.stackexchange.com/2.3/similar?site=stackoverflow.com&title=borrow%20%26%20move&sort=relevance&order=desc&pagesize=20"),
            ("appstore app", "64", "https://apps.apple.com/us/app/id64", "https://itunes.apple.com/lookup?country=us&id=64"),
            ("appstore reviews", "apps.apple.com/de/app/a-b/id7?see-all=reviews", "https://apps.apple.com/de/app/a-b/id7?see-all=reviews", "https://itunes.apple.com/de/rss/customerreviews/page=1/id=7/sortby=mostrecent/json"),
            ("appstore search", "news & radio", "https://apps.apple.com/us/iphone/search?term=news+%26+radio", "https://itunes.apple.com/search?media=software&limit=20&country=us&term=news%20%26%20radio"),
            ("xueqiu hot", "", "https://xueqiu.com/", "https://xueqiu.com/"),
            ("github file", "github.com/a/b/blob/main/c%20d/e.rs?plain=1#L3-L9", "https://github.com/a/b/blob/main/c%20d/e.rs?plain=1#L3-L9", "https://github.com/a/b/blob/main/c%20d/e.rs?raw=true"),
            ("github file", "https://raw.githubusercontent.com/a/b/main/c&d.md?token=A1&x=2", "https://raw.githubusercontent.com/a/b/main/c&d.md?token=A1&x=2", "https://raw.githubusercontent.com/a/b/main/c&d.md?raw=true&token=A1"),
            ("github file", "gist.github.com/ann/12/raw/ab/c.rs", "https://gist.github.com/ann/12/raw/ab/c.rs", "https://gist.github.com/ann/12/raw/ab/c.rs?raw=true"),
            ("github notebook", "https://colab.research.google.com/github/a/b/blob/main/c%20d/e&f.ipynb?hl=de#scrollTo=x", "https://colab.research.google.com/github/a/b/blob/main/c%20d/e&f.ipynb?hl=de#scrollTo=x", "https://github.com/a/b/blob/main/c%20d/e%26f.ipynb?raw=true"),
            ("googledocs notebook", "A1", "https://colab.research.google.com/drive/A1", "https://drive.google.com/uc?export=download&id=A1"),
            ("googledocs notebook", "https://colab.research.google.com/drive/A1?usp=sharing", "https://colab.research.google.com/drive/A1?usp=sharing", "https://drive.google.com/uc?export=download&id=A1"),
            ("github diff", "github.com/a/b/pull/12/files?w=1#diff-a1R2", "https://github.com/a/b/pull/12/files?w=1#diff-a1R2", "https://github.com/a/b/pull/12.diff"),
            ("github diff", "github.com/a/b/pull/12.diff", "https://github.com/a/b/pull/12.diff", "https://github.com/a/b/pull/12.diff"),
            ("github diff", "github.com/a/b/compare/v1.0...ann:feat/x?expand=1", "https://github.com/a/b/compare/v1.0...ann:feat/x?expand=1", "https://github.com/a/b/compare/v1.0...ann:feat/x.diff"),
            ("github commit", "github.com/a/b/commit/ab12#diff-a1", "https://github.com/a/b/commit/ab12#diff-a1", "https://github.com/a/b/commit/ab12.patch"),
            ("github commit", "github.com/a/b/commit/ab12.diff", "https://github.com/a/b/commit/ab12.diff", "https://github.com/a/b/commit/ab12.patch"),
            ("github commit", "github.com/a/b/pull/12/commits/ab12", "https://github.com/a/b/pull/12/commits/ab12", "https://github.com/a/b/commit/ab12.patch"),
            ("github gist", "gist.github.com/ann/12#file-a-md", "https://gist.github.com/ann/12#file-a-md", "https://gist.github.com/ann/12.json"),
            ("github gist", "nbviewer.org/gist/ann/12/ab/a.ipynb", "https://nbviewer.org/gist/ann/12/ab/a.ipynb", "https://gist.github.com/ann/12/ab.json"),
            ("github gist", "colab.research.google.com/gist/ann/12/a.ipynb", "https://colab.research.google.com/gist/ann/12/a.ipynb", "https://gist.github.com/ann/12.json"),
            ("npm package", "react", "https://www.npmjs.com/package/react", "https://registry.npmjs.org/react/latest"),
            ("npm package", "socket.io", "https://www.npmjs.com/package/socket.io", "https://registry.npmjs.org/socket.io/latest"),
            ("web read", "example.com/a", "https://example.com/a", "https://example.com/a"),
            ("npm package", "react@18.2.0", "https://www.npmjs.com/package/react/v/18.2.0", "https://registry.npmjs.org/react/18.2.0"),
            ("npm package", "@types/node", "https://www.npmjs.com/package/%40types/node", "https://registry.npmjs.org/%40types/node/latest"),
            ("npm package", "@types/node@20.1.0", "https://www.npmjs.com/package/%40types/node/v/20.1.0", "https://registry.npmjs.org/%40types/node/20.1.0"),
            ("npm package", "npmjs.com/package/@types/node/v/20.1.0?a=b", "https://npmjs.com/package/@types/node/v/20.1.0?a=b", "https://registry.npmjs.org/@types/node/20.1.0"),
            ("npm search", "a & b", "https://www.npmjs.com/search?q=a+%26+b", "https://registry.npmjs.org/-/v1/search?size=20&text=a%20%26%20b"),
            ("pypi package", "requests", "https://pypi.org/project/requests/", "https://pypi.org/pypi/requests/json"),
            ("pypi package", "requests==2.31.0", "https://pypi.org/project/requests/2.31.0/", "https://pypi.org/pypi/requests/2.31.0/json"),
            ("crates crate", "serde", "https://crates.io/crates/serde", "https://crates.io/api/v1/crates/serde?include=default_version"),
            ("crates search", "a b", "https://crates.io/search?q=a+b", "https://crates.io/api/v1/crates?per_page=20&q=a%20b"),
            ("apple docs", "swiftui/view", "https://developer.apple.com/documentation/swiftui/view", "https://developer.apple.com/documentation/swiftui/view.md"),
            ("apple docs", "developer.apple.com/design/human-interface-guidelines/c/?d=e#f", "https://developer.apple.com/design/human-interface-guidelines/c/?d=e#f", "https://developer.apple.com/design/human-interface-guidelines/c.md"),
            // The first tab is in every link, and the whole document has all of
            // them.
            ("googledocs doc", "A1", "https://docs.google.com/document/d/A1/edit", "https://docs.google.com/document/d/A1/export?format=md"),
            ("googledocs doc", "docs.google.com/document/d/A1/edit?tab=t.0#heading=h.1", "https://docs.google.com/document/d/A1/edit?tab=t.0#heading=h.1", "https://docs.google.com/document/d/A1/export?format=md"),
            ("googledocs doc", "docs.google.com/document/u/1/d/A1/edit?usp=sharing&tab=t.b2", "https://docs.google.com/document/u/1/d/A1/edit?usp=sharing&tab=t.b2", "https://docs.google.com/document/d/A1/export?format=md&tab=t.b2"),
            ("googledocs sheet", "docs.google.com/spreadsheets/d/A1/edit?usp=sharing", "https://docs.google.com/spreadsheets/d/A1/edit?usp=sharing", "https://docs.google.com/spreadsheets/d/A1/export?format=csv"),
            ("googledocs sheet", "docs.google.com/spreadsheets/d/A1/edit#gid=12", "https://docs.google.com/spreadsheets/d/A1/edit#gid=12", "https://docs.google.com/spreadsheets/d/A1/export?format=csv&gid=12"),
            ("googledocs sheet", "docs.google.com/spreadsheets/d/A1/edit?gid=7#gid=12", "https://docs.google.com/spreadsheets/d/A1/edit?gid=7#gid=12", "https://docs.google.com/spreadsheets/d/A1/export?format=csv&gid=7"),
            ("googledocs sheet", "docs.google.com/spreadsheets/d/A1/edit#gid=", "https://docs.google.com/spreadsheets/d/A1/edit#gid=", "https://docs.google.com/spreadsheets/d/A1/export?format=csv"),
            ("googledocs sheet", "docs.google.com/spreadsheets/d/A1/edit?gid=1%26format%3Dpdf", "https://docs.google.com/spreadsheets/d/A1/edit?gid=1%26format%3Dpdf", "https://docs.google.com/spreadsheets/d/A1/export?format=csv&gid=1%26format%3Dpdf"),
            ("googledocs file", "A1", "https://drive.google.com/file/d/A1/view", "https://drive.google.com/file/d/A1/view?usp=sharing"),
            ("googledocs file", "drive.google.com/uc?export=download&id=A1", "https://drive.google.com/uc?export=download&id=A1", "https://drive.google.com/file/d/A1/view?usp=sharing"),
            ("googledocs file", "drive.google.com/file/d/A1/edit?a=b&resourcekey=0-c", "https://drive.google.com/file/d/A1/edit?a=b&resourcekey=0-c", "https://drive.google.com/file/d/A1/view?usp=sharing&resourcekey=0-c"),
            ("googledocs file", "https://drive.usercontent.google.com/uc?id=A1&export=download#a.pdf", "https://drive.usercontent.google.com/uc?id=A1&export=download#a.pdf", "https://drive.usercontent.google.com/uc?id=A1&export=download#a.pdf"),
            ("googledocs folder", "A1", "https://drive.google.com/drive/folders/A1", "https://drive.google.com/embeddedfolderview?hl=en&id=A1"),
            ("googledocs folder", "drive.google.com/drive/u/0/folders/A1?resourcekey=0-b", "https://drive.google.com/drive/u/0/folders/A1?resourcekey=0-b", "https://drive.google.com/embeddedfolderview?hl=en&id=A1&resourcekey=0-b"),
            ("googledocs slides", "docs.google.com/presentation/d/A1/edit", "https://docs.google.com/presentation/d/A1/edit", "https://docs.google.com/presentation/d/A1/export/txt"),
            ("googledocs published", "docs.google.com/document/d/e/2PACX-1/pub", "https://docs.google.com/document/d/e/2PACX-1/pub", "https://docs.google.com/document/d/e/2PACX-1/pub"),
            ("googledocs published-sheet", "docs.google.com/spreadsheets/d/e/2PACX-1/pubhtml?gid=5&single=true", "https://docs.google.com/spreadsheets/d/e/2PACX-1/pubhtml?gid=5&single=true", "https://docs.google.com/spreadsheets/d/e/2PACX-1/pub?output=csv&gid=5"),
            ("instagram tag", "#rust", "https://www.instagram.com/explore/tags/rust/", "https://www.instagram.com/explore/tags/rust/"),
            ("facebook group", "ann.b", "https://www.facebook.com/groups/ann.b", "https://www.facebook.com/groups/ann.b"),
            ("youtube tag", "#rust", "https://www.youtube.com/hashtag/rust", "https://www.youtube.com/hashtag/rust"),
            ("youtube list", "https://www.youtube.com/@ann/streams", "https://www.youtube.com/@ann/streams", "https://www.youtube.com/@ann/streams"),
            ("reddit post", "https://old.reddit.com/r/rust/comments/a1/t/?utm=1#c", "https://old.reddit.com/r/rust/comments/a1/t/?utm=1#c", "https://embed.reddit.com/r/rust/comments/a1/"),
            ("reddit comment", "https://www.reddit.com/r/rust/comments/a1/t/c1/?context=3", "https://www.reddit.com/r/rust/comments/a1/t/c1/?context=3", "https://embed.reddit.com/r/rust/comments/a1/t/c1/"),
            ("reddit subreddit", "rust", "https://www.reddit.com/r/rust/", "https://embed.reddit.com/r/rust/"),
            ("reddit subreddit", "r/rust", "https://www.reddit.com/r/rust/", "https://embed.reddit.com/r/rust/"),
            ("reddit subreddit", "/r/rust", "https://www.reddit.com/r/rust/", "https://embed.reddit.com/r/rust/"),
            ("reddit subreddit", "rust/new", "https://www.reddit.com/r/rust/new/", "https://embed.reddit.com/r/rust/"),
            ("reddit subreddit", "www.reddit.com/r/rust/top/?t=week", "https://www.reddit.com/r/rust/top/?t=week", "https://embed.reddit.com/r/rust/"),
            ("instagram post", "https://www.instagram.com/nasa/reel/Ab1/?x=1", "https://www.instagram.com/nasa/reel/Ab1/?x=1", "https://www.instagram.com/p/Ab1/embed/captioned/"),
            ("instagram profile", "nasa", "https://www.instagram.com/nasa/", "https://www.instagram.com/nasa/embed/"),
            ("tiktok profile", "@nasa", "https://www.tiktok.com/@nasa", "https://www.tiktok.com/embed/@nasa"),
            ("tiktok tag", "space", "https://www.tiktok.com/tag/space", "https://www.tiktok.com/embed/tag/space"),
            ("facebook page", "https://www.facebook.com/profile.php?id=1&b=2", "https://www.facebook.com/profile.php?id=1&b=2", "https://www.facebook.com/plugins/page.php?tabs=timeline&width=500&height=800&href=https%3A%2F%2Fwww.facebook.com%2Fprofile.php%3Fid%3D1%26b%3D2"),
            ("facebook post", "https://m.facebook.com/watch/?v=1", "https://m.facebook.com/watch/?v=1", "https://www.facebook.com/plugins/post.php?show_text=true&width=500&href=https%3A%2F%2Fwww.facebook.com%2Fwatch%2F%3Fv%3D1"),
            ("v2ex topic", "https://www.v2ex.com/t/1000000?p=2#reply3", "https://www.v2ex.com/t/1000000?p=2#reply3", "https://www.v2ex.com/api/topics/show.json?id=1000000"),
            ("v2ex node", "a&b+c", "https://www.v2ex.com/go/a%26b%2Bc", "https://www.v2ex.com/api/topics/show.json?node_name=a%26b%2Bc"),
            ("hackernews search", "rust & go", "https://hn.algolia.com/?q=rust+%26+go", "https://hn.algolia.com/api/v1/search?tags=story&query=rust%20%26%20go"),
            ("bilibili hot", "", "https://www.bilibili.com/v/popular/all", "https://api.bilibili.com/x/web-interface/popular?ps=20&pn=1"),
            ("linkedin company", "company/github", "https://www.linkedin.com/company/github/", "https://www.linkedin.com/company/github/"),
            ("linkedin company", "https://de.linkedin.com/company/github/posts/?x=1", "https://de.linkedin.com/company/github/posts/?x=1", "https://www.linkedin.com/company/github/"),
            ("linkedin jobs", "rust & go engineer", "https://www.linkedin.com/jobs/search?keywords=rust+%26+go+engineer&location=Worldwide", "https://www.linkedin.com/jobs/search?keywords=rust+%26+go+engineer&location=Worldwide"),
            ("linkedin jobs", "nurse, Austin, TX", "https://www.linkedin.com/jobs/search?keywords=nurse&location=Austin%2C%20TX", "https://www.linkedin.com/jobs/search?keywords=nurse&location=Austin%2C%20TX"),
            ("youtube playlist", "PL1", "https://www.youtube.com/playlist?list=PL1", "https://www.youtube.com/playlist?list=PL1"),
            ("youtube playlist", "https://www.youtube.com/watch?v=a1&list=PL1&index=2", "https://www.youtube.com/watch?v=a1&list=PL1&index=2", "https://www.youtube.com/playlist?list=PL1"),
            ("hackernews search", "HN.Algolia.com?q=rust", "https://hn.algolia.com/?q=rust", "https://hn.algolia.com/api/v1/search?tags=story&query=rust"),
        ] {
            let (channel, action) = name.split_once(' ').unwrap();
            let action = named(channel, action).unwrap();
            let read = action.address(typed).unwrap();
            assert_eq!(read.as_str(), page, "{name} {typed}");
            assert_eq!(action.source(&read).unwrap().as_str(), from, "{name} {typed}");
        }
    }

    /// The page behind a link of another kind holds something else, so it is
    /// refused before it costs anything, with the shape of the ones that fit.
    #[test]
    fn a_link_of_another_kind_is_refused_before_it_is_read() {
        for (name, link, says) in [
            (
                "facebook post",
                "https://www.facebook.com/NASA",
                "facebook.com/*/posts/*",
            ),
            ("x post", "https://x.com/NASA", "x.com/*/status/*"),
            (
                "reddit post",
                "https://www.reddit.com/r/rust/",
                "reddit.com/r/*/comments/*",
            ),
            (
                "youtube video",
                "https://www.youtube.com/@name",
                "youtube.com/watch?v=*",
            ),
            (
                "youtube playlist",
                "https://www.youtube.com/watch?v=a1",
                "youtube.com/playlist?list=*",
            ),
            (
                "v2ex topic",
                "https://www.v2ex.com/go/python",
                "v2ex.com/t/*",
            ),
            (
                "github repo",
                "https://github.com/a/b/issues/1",
                "github.com/*/*",
            ),
            (
                "linkedin profile",
                "https://www.linkedin.com/company/github/",
                "linkedin.com/in/*",
            ),
            (
                "v2ex hot",
                "https://www.v2ex.com/t/1000000",
                "reach read takes any link",
            ),
            ("hackernews front", "rust", "takes nothing to look up"),
        ] {
            let (channel, action) = name.split_once(' ').unwrap();
            let refused = named(channel, action).unwrap().address(link).unwrap_err();
            assert!(refused.contains(says), "{name}: {refused}");
        }
        let front = named("hackernews", "front").unwrap();
        assert!(front.address("news.ycombinator.com/newest").is_ok());
        // Nothing a link holds changes the host it is read on.
        let post = named("x", "post").unwrap();
        for id in [
            "20&url=https://evil.example",
            "20%26url%3Devil",
            "..%2f..%2fevil",
            "a@evil.example",
        ] {
            let page = post
                .address(&format!("https://x.com/a/status/{id}"))
                .unwrap();
            let from = post.source(&page).unwrap();
            assert_eq!(from.host_str(), Some("publish.x.com"), "{id}");
            assert_eq!(
                from.query_pairs().filter(|(name, _)| name == "url").count(),
                1,
                "{id}"
            );
        }
    }

    /// A link that has the shape of a row can still be for something that the
    /// row does not read, and then its page is what there is.
    #[test]
    fn a_link_for_something_else_on_the_page_is_read_as_that_page() {
        for link in [
            "https://gist.github.com/ann/12#gistcomment-5",
            "https://gist.github.com/ann/starred",
            "https://gist.github.com/ann/12/revisions",
            "https://gist.github.com/discover",
            "https://gist.github.com/ann",
            "https://github.com/a/b/pull/12/files#r1",
            "https://github.com/a/b/pull/12/files#discussion_r1",
            "https://github.com/a/b/commit/ab12#commitcomment-1",
            "https://github.com/a/b/commit/ab12/checks",
            "https://pypi.org/project/requests/#history",
            "https://pypi.org/project/requests/#files",
            "https://test.pypi.org/project/requests/",
            "https://www.npmjs.com/package/react/a/b",
            "https://developer.apple.com/design/awards/",
            "https://docs.google.com/spreadsheets/d/e/2PACX-1/pubchart?oid=1",
            "https://docs.github.com/en/rest",
        ] {
            let picked = pick(link);
            // What people say about a change is on the page of the change.
            let page = picked.ends_with(" read") || picked == "github pr";
            assert!(page, "{link}: {picked}");
        }
        // Without a scheme too, and the host is not the package's name.
        assert!(named("pypi", "package")
            .unwrap()
            .address("test.pypi.org/project/a")
            .is_err());
        assert!(named("npm", "package")
            .unwrap()
            .address("registry.npmjs.org/a")
            .is_err());
    }

    #[test]
    fn what_a_link_says_goes_into_the_address_that_is_read() {
        let sheet = "https://docs.google.com/spreadsheets/d/A1";
        let gist = "https://gist.github.com";
        let id = "0123456789abcdef0123";
        for (link, from) in [
            (
                format!("{sheet}/edit?resourcekey=0-b#gid=3&range=A1:B2"),
                format!("{sheet}/export?format=csv&gid=3&range=A1%3AB2&resourcekey=0-b"),
            ),
            (
                format!("{sheet}/edit?sheet=My%20tab&range=A1"),
                format!("{sheet}/gviz/tq?tqx=out:csv&sheet=My%20tab&range=A1"),
            ),
            (
                "https://docs.google.com/a/b.example/document/u/2/d/A1/edit?resourcekey=0-b".into(),
                "https://docs.google.com/document/d/A1/export?format=md&resourcekey=0-b".into(),
            ),
            (
                "https://docs.google.com/presentation/u/0/d/A1/edit?resourcekey=0-b".into(),
                "https://docs.google.com/presentation/d/A1/export/txt?resourcekey=0-b".into(),
            ),
            (
                "https://colab.research.google.com/drive/A1?resourcekey=0-b".into(),
                "https://drive.google.com/uc?export=download&id=A1&resourcekey=0-b".into(),
            ),
            (
                "https://www.npmjs.com/search?q=a&page=2".into(),
                "https://registry.npmjs.org/-/v1/search?size=20&text=a&from=40".into(),
            ),
            (
                "https://www.npmjs.com/search?q=a&page=0".into(),
                "https://registry.npmjs.org/-/v1/search?size=20&text=a".into(),
            ),
            (
                "https://crates.io/search?q=a&page=2&sort=downloads".into(),
                "https://crates.io/api/v1/crates?per_page=20&q=a&page=2&sort=downloads".into(),
            ),
            (
                "https://npmjs.org/package/react".into(),
                "https://registry.npmjs.org/react/latest".into(),
            ),
            (
                "https://github.com/a/b/pull/12.patch".into(),
                "https://github.com/a/b/pull/12.patch".into(),
            ),
            (
                "https://github.com/a/b/compare/v1...v2.diff".into(),
                "https://github.com/a/b/compare/v1...v2.diff".into(),
            ),
            (
                "https://github.com/a/b/compare/v1...v2.patch".into(),
                "https://github.com/a/b/compare/v1...v2.patch".into(),
            ),
            (
                "https://developer.apple.com/documentation/swiftui/view.md".into(),
                "https://developer.apple.com/documentation/swiftui/view.md".into(),
            ),
            (format!("{gist}/{id}"), format!("{gist}/{id}.json")),
            (
                format!("{gist}/ann/{id}.git"),
                format!("{gist}/ann/{id}.json"),
            ),
            (
                format!("{gist}/ann/{id}.js"),
                format!("{gist}/ann/{id}.json"),
            ),
            (
                format!("{gist}/ann/{id}/{id}"),
                format!("{gist}/ann/{id}/{id}.json"),
            ),
        ] {
            let page = Url::parse(&link).unwrap();
            let action = for_url(&all(), &page).unwrap();
            assert_eq!(action.source(&page).unwrap().as_str(), from, "{link}");
        }
    }

    /// People write about the pages that stand before a site, and what they
    /// write is not one.
    #[test]
    fn a_page_about_a_check_is_not_the_check() {
        let filler = "Words of a page that somebody wrote. ".repeat(4);
        for page in [
            format!("# Ticket 9\n\n{filler}\n\nIt says: Making sure you're not a bot!"),
            format!("# How it works\n\n{filler}\n\n/.within.website/x/cmd/anubis/static/a.js is its script"),
            format!("# Ticket 9\n\n{filler}\n\na\n\nb\n\nc\n\nThis site checks that its visitors are people"),
        ] {
            assert!(!walled(&page), "{page}");
        }
        for page in [
            "Making sure you're not a bot!\n\nLoading...",
            "# Making sure you're not a bot!",
            "<!doctype html><html><head><title>Making sure you&#39;re not a bot!</title>",
            "Un momento\n\n![](https://a.example/.within.website/x/cmd/anubis/static/img/pensive.webp)",
            "<html><body><img src=\"/.within.website/x/cmd/anubis/static/img/pensive.webp\">",
            "Checking\n\nDebian\n\nThis site checks that its visitors are people, and not",
        ] {
            assert!(walled(page), "{page}");
        }
    }

    /// A site can answer for a file with a page of its own and say that all is
    /// well.
    #[test]
    fn a_page_is_not_taken_for_a_file() {
        let page = "\n<!DOCTYPE html><html><body>Too many requests</body></html>";
        let of = |name: &str| {
            let (channel, action) = name.split_once(' ').unwrap();
            named(channel, action).unwrap()
        };
        for (row, name, other) in [
            ("github file", "a.rs", true),
            ("github file", "data.json", true),
            ("github file", "LICENSE", true),
            ("github file", "index.html", false),
            ("github file", "App.vue", false),
            ("github notebook", "a.ipynb", true),
            ("github diff", "12.diff", true),
            ("github commit", "ab.patch", true),
            ("googledocs doc", "export", true),
            ("googledocs sheet", "export", true),
            ("googledocs file", "a.txt", true),
            ("googledocs file", "a.html", false),
        ] {
            assert_eq!(of(row).no_page(name, page).is_some(), other, "{row} {name}");
            assert_eq!(of(row).no_page(name, "a <html> b"), None, "{row} {name}");
        }
        // Google's page for a closed document says what to do about it, also
        // for a file that is a page itself.
        let page = "<!doctype html><html lang=\"en-US\"><head><base href=\"https://accounts.google.com/v3/signin/\">";
        for row in ["googledocs doc", "googledocs sheet", "googledocs file"] {
            assert_eq!(of(row).no_page("a.html", page), Some(GOOGLE_CLOSED));
        }
        assert_eq!(of("github file").no_page("a.html", page), None);
    }

    #[test]
    fn a_site_goes_by_more_than_one_name() {
        for (typed, name) in [
            ("Crates.io", "crates"),
            ("Google Sheets", "googledocs"),
            ("twitter", "x"),
            ("Stack Exchange", "stackoverflow"),
            ("Hacker News", "hackernews"),
        ] {
            assert_eq!(channel_name(typed), name);
        }
    }

    #[test]
    fn a_name_fills_the_template_and_cannot_leave_the_host() {
        let sub = named("reddit", "subreddit").unwrap();
        assert_eq!(
            sub.address("rust").unwrap().as_str(),
            "https://www.reddit.com/r/rust/"
        );
        let repo = named("github", "repo").unwrap();
        assert_eq!(
            repo.address("tokio-rs/tokio").unwrap().as_str(),
            "https://github.com/tokio-rs/tokio"
        );
        for typed in ["../../evil", "a@evil.com", "a?b#c", "//evil.com/x"] {
            let url = repo.address(typed).unwrap();
            assert_eq!(url.host_str(), Some("github.com"), "{typed}");
            assert!(url.query().is_none(), "{typed}");
        }
        let search = named("youtube", "search").unwrap();
        assert_eq!(
            search.address("a&b c").unwrap().query(),
            Some("search_query=a%26b+c")
        );
    }

    #[test]
    fn an_address_on_another_site_is_refused() {
        let thread = named("reddit", "thread").unwrap();
        assert!(thread
            .address("https://example.com/r/rust/comments/1")
            .is_err());
        assert!(thread.address("not an address").is_err());
        assert!(named("github", "repo").unwrap().address("  ").is_err());
        // The name of the site itself is a link to its front page. Only on
        // Bluesky is it an account as well.
        for (channel, action, typed) in [
            ("github", "repo", "github.com"),
            ("instagram", "profile", "www.instagram.com"),
            ("bluesky", "profile", "bsky.app/"),
        ] {
            let row = named(channel, action).unwrap();
            assert!(row.address(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn a_wall_is_told_from_a_page() {
        let thread = named("reddit", "thread").unwrap();
        assert!(thread
            .wall("Prove your humanity\n\nComplete the challenge")
            .is_some());
        assert!(thread.wall("  ").is_some());
        assert!(thread.wall("A post about tokio").is_none());
        for check in [
            "Making sure you're not a bot!\n# Making sure you're not a bot!\nLoading...",
            "Ich stelle sicher, dass du kein Bot bist!\n![](https://example.org/.within.website/x/cmd/anubis/static/img/pensive.webp)",
            "One moment, please\n# One moment, please\nThis site checks that its visitors are people, so that automated traffic does not overwhelm it.",
            "Sign in \u{b7} GitLab\n# Sign in to GitLab\nUsername or primary email",
        ] {
            assert_eq!(thread.wall(check), Some(WALLED), "{check}");
        }
        // These words are a wall when a page has no others.
        assert_eq!(thread.wall("Log into Facebook\n"), Some(WALLED));
        assert_eq!(thread.wall("Please wait..."), Some(WALLED));
        assert!(thread
            .wall("How to log in\n\nLog into Facebook first")
            .is_none());
        let article = format!("Prove your humanity {}", "word ".repeat(1_000));
        assert!(thread.wall(&article).is_none());
    }

    #[test]
    fn a_page_without_its_facts_says_why() {
        let profile = named("instagram", "profile").unwrap();
        let login = format!(
            "<title>Login \u{2022} Instagram</title>{}",
            " ".repeat(WALL_BYTES)
        );
        assert_eq!(profile.missing(&login), WALLED);
        let elsewhere = "<title>Iniciar sesi\u{f3}n \u{2022} Instagram</title>\
            <link rel=\"canonical\" href=\"https://www.instagram.com/accounts/login/\" />";
        assert_eq!(profile.missing(elsewhere), WALLED);
        // A site can draw its sign-in page with a script.
        assert_eq!(
            profile.missing(&format!("{elsewhere}<body><script>b</script></body>")),
            WALLED
        );
        let blank = "<html><head><title>a</title><script>b</script></head><body>\n<script>c</script></body></html>";
        for page in [" \n", blank] {
            assert_eq!(profile.missing(page), "the page came back empty");
        }
        for (name, page, turned_away) in [
            ("bilibili search", "T\nNothing drawn yet", true),
            (
                "bilibili search",
                "T\n[One](https://www.bilibili.com/video/BV1/)",
                false,
            ),
            ("instagram profile", blank, true),
            ("instagram profile", login.as_str(), true),
            (
                "instagram profile",
                "<body>This page is not available</body>",
                false,
            ),
            // It says one of the lines and still has what was asked for.
            (
                "x post",
                r#"{"url":"https://x.com/a/status/1","html":"<p>Prove your humanity</p>"}"#,
                false,
            ),
            ("web read", "Verify you are human", true),
            (
                "web read",
                "LinkedIn Login, Sign in | LinkedIn\nEmail",
                true,
            ),
            ("web read", "A page about cats", false),
            ("youtube transcript", "<body>Up to date</body>", true),
            ("youtube channel", "<body>Home</body>", true),
            (
                "youtube channel",
                r#"ytInitialData = {"contents":{"videoRenderer":{"videoId":"a","title":{"simpleText":"A"}}}};"#,
                false,
            ),
            ("youtube video", "<body>Video unavailable</body>", false),
        ] {
            let (channel, action) = name.split_once(' ').unwrap();
            let action = named(channel, action).unwrap();
            assert_eq!(action.turned_away(page), turned_away, "{name}: {page}");
        }
        assert!(profile
            .missing("<p>Sorry, this page is not here.</p>")
            .contains("private"));
        let gone =
            format!(r#"<script>{{"webapp.video-detail":{{"statusCode":10204}}}}</script>{blank}"#);
        for action in ["video", "transcript"] {
            let action = named("tiktok", action).unwrap();
            assert!(action.turned_away(&gone) && action.missing(&gone).contains("no video"));
            assert_eq!(action.missing(blank), "the page came back empty");
        }
        // A video without captions says so each time, and so does a file with
        // nothing in it. The page's body has scripts in it and no words.
        let silent = r#"<html><head></head><body><script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{"__DEFAULT_SCOPE__":{"webapp.video-detail":{"itemInfo":{"itemStruct":{"id":"1"}}}}}</script><div id="app"></div></body></html>"#;
        assert!(readers::blank(silent));
        let transcript = named("tiktok", "transcript").unwrap();
        for page in [silent, "WEBVTT\n"] {
            assert!(!transcript.turned_away(page), "{page}");
            let said = transcript.missing(page);
            assert!(said.starts_with("TikTok has no captions"), "{page}");
        }
        // Bluesky says what was wrong with the link, and so is not asked again.
        let person = named("bluesky", "profile").unwrap();
        let asked = person.address("ann.example").unwrap();
        let wrong = r#"{"error":"InvalidRequest","message":"Profile not found"}"#;
        assert_eq!(
            person.elsewhere(wrong, &asked).as_deref(),
            Some("Bluesky says: Profile not found")
        );
        assert!(person.elsewhere(r#"{"handle":"a"}"#, &asked).is_none());
        let shy = r#"{"handle":"a","labels":[{"val":"!no-unauthenticated"}]}"#;
        assert!(person.missing(shy).contains("signed in"));
        let consent = "Before you continue to YouTube\nWe use cookies and data";
        for action in ["channel", "search", "video", "playlist"] {
            let action = named("youtube", action).unwrap();
            assert!(action.records(consent, usize::MAX).is_empty());
            assert_eq!(action.missing(consent), WALLED);
        }
        assert!(named("web", "read").unwrap().unproven("text").is_none());
        let search = named("bilibili", "search").unwrap();
        assert!(search
            .unproven("[Terms](https://www.bilibili.com/terms)")
            .is_some());
    }

    #[test]
    fn a_list_page_keeps_captions_and_drops_picture_addresses() {
        let search = named("bilibili", "search").unwrap();
        let page = "![](https://i.example/load.gif)\n[![\u{7f8e}\u{98df} \\] a](https://i.example/a_(1).jpg) 04:09](https://v.example/video/BV1)\nend";
        assert_eq!(
            search.leaned(page).unwrap(),
            "\n[\u{7f8e}\u{98df} \\] a 04:09](https://v.example/video/BV1)\nend"
        );
        // Nothing closes, so nothing is dropped.
        for broken in ["![", "![a", "![a](", "![a] (b)", "x ![a](b", "![\u{7f8e}"] {
            assert_eq!(search.leaned(broken).unwrap(), broken);
        }
        assert!(named("web", "read").unwrap().leaned(page).is_none());
        let menu = "## Filter by\n*\n* ![](a.png)\n* ### Languages\n*\n2 * 3";
        assert_eq!(
            search.leaned(menu).unwrap(),
            "## Filter by\n* ### Languages\n2 * 3"
        );
    }

    #[test]
    fn an_entry_linked_twice_is_listed_once() {
        let search = named("bilibili", "search").unwrap();
        let page = "[One 2.3 04:09](https://v.example/BV1/)\n[### One](https://v.example/BV1/)\n[ann](https://v.example/ann)\n[### Two](https://v.example/BV2/)\n[More on Two](https://v.example/BV2/)";
        assert_eq!(
            search.leaned(page).unwrap(),
            page.replace("[### One](https://v.example/BV1/)\n", "")
        );
    }

    #[test]
    fn a_repository_begins_at_its_readme() {
        let repo = named("github", "repo").unwrap();
        let page = "GitHub - a/b: What it is\n## About\nWhat it is\n## Repository files navigation\n# b\nHow to use it";
        assert_eq!(
            repo.begun(page),
            "GitHub - a/b: What it is\n# b\nHow to use it"
        );
        let without = "GitHub - a/b: What it is\n## About\nWhat it is";
        assert_eq!(repo.begun(without), without);
        assert_eq!(named("web", "read").unwrap().begun(page), page);
    }

    #[test]
    fn a_long_page_is_a_wall_only_by_its_title() {
        let web = named("web", "read").unwrap();
        let long = "word ".repeat(1_000);
        let wall = "Before you continue to YouTube";
        assert!(web.wall(&format!("{wall}\n{long}")).is_some());
        assert!(web
            .wall(&format!("How walls work\n{wall}\n{long}"))
            .is_none());
        assert!(web.wall(&format!("{wall} again\n{long}")).is_none());
    }

    /// YouTube asks about its optional cookies on every page, and not only on
    /// the ones the table can read.
    #[test]
    fn a_link_no_row_reads_is_asked_for_with_the_cookies_of_its_site() {
        let read = |link: &str| for_url(&all(), &Url::parse(link).unwrap()).unwrap();
        let video = read("https://www.youtube.com/watch?v=v");
        assert!(video.cookies.is_some());
        let about = read("https://www.youtube.com/@ann/about");
        assert_eq!(
            (about.channel.as_str(), about.action.as_str()),
            ("web", "read")
        );
        assert_eq!(about.cookies, video.cookies);
        // The page as it is, named by hand.
        let link = Url::parse("https://www.youtube.com/watch?v=v").unwrap();
        let page = web(&all(), &link).unwrap();
        assert_eq!((page.channel.as_str(), page.reader), ("web", None));
        assert_eq!(page.cookies, video.cookies);
        assert!(read("https://example.com/youtube.com").cookies.is_none());
    }

    /// YouTube answers for a list that a channel does not have with its home
    /// page, and the videos there are not the ones that were asked for.
    #[test]
    fn another_list_than_the_one_asked_for_is_no_answer() {
        let page = |open: &str, names: &[&str]| {
            let tab = |name: &&str| {
                let at = format!("/@ann/{name}");
                let at = serde_json::json!({ "webCommandMetadata": { "url": at } });
                let tab = serde_json::json!({ "endpoint": { "commandMetadata": at }, "selected": *name == open });
                let kind = if *name == "search" {
                    "expandableTabRenderer"
                } else {
                    "tabRenderer"
                };
                serde_json::json!({ kind: tab })
            };
            let tabs: Vec<Value> = names.iter().map(tab).collect();
            format!(
                "ytInitialData = {};",
                serde_json::json!({ "contents": tabs })
            )
        };
        let list = named("youtube", "list").unwrap();
        let said = |page: &str, asked: &str| {
            let asked = format!("https://www.youtube.com/{asked}");
            list.elsewhere(page, &Url::parse(&asked).unwrap())
        };
        let names = ["featured", "videos", "streams", "posts", "search"];
        let home = page("featured", &names);
        for asked in ["@ann/shorts", "c/ann/shorts/"] {
            assert_eq!(
                said(&home, asked).unwrap(),
                "this channel has no shorts. It has videos, streams"
            );
        }
        assert_eq!(
            said(&home, "@ann/streams").unwrap(),
            "YouTube answered with another list of this channel than its streams. Ask again in a moment"
        );
        let bare = page("featured", &["featured", "posts"]);
        assert_eq!(
            said(&bare, "@ann/videos").unwrap(),
            "this channel has no videos"
        );
        for (page, asked) in [
            (page("streams", &names), "@ann/streams"),
            (page("streams", &names), "c/ann/streams/"),
            (page("search", &names), "@ann/search?query=a"),
            // Neither of them says which list it is.
            (page("", &names), "@ann/shorts"),
            ("<body>Home</body>".to_string(), "@ann/shorts"),
            // The tabs of a hashtag have the tag in their address.
            (home.clone(), "hashtag/ann"),
        ] {
            assert_eq!(said(&page, asked), None, "{asked}: {page}");
        }
        let video = Url::parse("https://www.youtube.com/watch?v=a").unwrap();
        let read = named("youtube", "video").unwrap();
        assert_eq!(read.elsewhere(&home, &video), None);
    }

    /// A group can stand in for a post in it that does not open.
    #[test]
    fn a_group_is_not_the_post_that_was_asked_for() {
        let group = named("facebook", "group").unwrap();
        let whole = r#"{"profile_header_renderer":{"group":{"name":"Ann"}}}"#;
        let said = |page: &str, asked: &str| {
            let asked = format!("https://www.facebook.com/groups/{asked}");
            group.elsewhere(page, &Url::parse(&asked).unwrap())
        };
        for asked in ["a/posts/1/", "a/permalink/1"] {
            assert!(said(whole, asked).unwrap().contains("not with this post"));
            assert_eq!(said(r#"{"creation_time":1}"#, asked), None);
        }
        assert_eq!(said(whole, "a"), None);
        assert_eq!(said(whole, "a/"), None);
    }

    /// The reader gives a coming video an exact start only on a page in UTC.
    #[test]
    fn the_lists_of_youtube_are_asked_for_in_utc() {
        let mut lists = 0;
        for one in all() {
            if one.reader == Some(Reader::YoutubeVideos) {
                let cookies = one.cookies.unwrap_or_default();
                assert!(cookies.ends_with("; PREF=tz=UTC"), "{}", one.action);
                lists += 1;
            }
        }
        assert_eq!(lists, 5);
    }

    #[test]
    fn a_podcast_lists_titles_without_the_notes() {
        let podcast = named("xiaoyuzhou", "podcast").unwrap();
        let page = "# Show\n* [![One](i.png)One long\nnotes [1]](https://p.example/episode/1)\n12 min\n* [![](i.png)Two](https://p.example/episode/2)";
        assert_eq!(
            podcast.leaned(page).unwrap(),
            "# Show\n* [One](https://p.example/episode/1)\n12 min\n* [Two](https://p.example/episode/2)"
        );
    }

    #[test]
    fn a_limit_ends_a_list_page_after_whole_entries() {
        for (name, page, two) in [
            (
                "github issues",
                "# Issues\n* [[Pinned] a](https://github.com/o/r/issues/1)\n#1\n## Issues\n* ### [b](https://github.com/o/r/issues/2)\n\\#2 [ann](https://github.com/ann)\n* ### [c](https://github.com/o/r/issues/3)\n#3\n**ProTip!** [x](https://github.com/o/r/issues?q=x)",
                "* ### [b](https://github.com/o/r/issues/2)\n\\#2 [ann](https://github.com/ann)",
            ),
            (
                "github search",
                "* ### Languages\n## 3 results\n###  [o/*r*](https://github.com/o/r)\nOne\n###  [o/s](https://github.com/o/s)\nTwo\n###  [o/t](https://github.com/o/t)\nThree\nProTip!",
                "###  [o/s](https://github.com/o/s)\nTwo",
            ),
            (
                // A video is linked by its picture and by its title.
                "bilibili search",
                "[a 01:00](https://www.bilibili.com/video/BV1/)\n[a](https://www.bilibili.com/video/BV1/)\n2h\n[b](https://www.bilibili.com/video/BV2/)\n3h\n[c](https://www.bilibili.com/video/BV3/)",
                "[b](https://www.bilibili.com/video/BV2/)\n3h",
            ),
        ] {
            let (channel, action) = name.split_once(' ').unwrap();
            let action = named(channel, action).unwrap();
            let cut = action.listed(page, 2);
            assert!(page.starts_with(cut) && cut.ends_with(two), "{name}: {cut}");
            assert_eq!(action.listed(page, 3), page, "{name}");
            assert_eq!(action.listed(page, usize::MAX), page, "{name}");
        }
        // Without a mark for its entries, nothing is taken from a page.
        assert_eq!(named("web", "read").unwrap().listed("a\nb", 1), "a\nb");
    }

    /// A search that matches nothing was answered. A page that did not load
    /// was not.
    #[test]
    fn an_empty_list_is_an_answer_where_the_table_says_so() {
        let search = named("hackernews", "search").unwrap();
        let replies = named("v2ex", "replies").unwrap();
        assert!(search
            .nothing(r#"{"hits":[]}"#)
            .unwrap()
            .contains("No story"));
        assert!(replies.nothing("[]").unwrap().contains("no replies"));
        for broken in ["", "<html>", "{}", r#"{"hits":null}"#, r#"{"hits":[{}]}"#] {
            assert_eq!(search.nothing(broken), None, "{broken}");
            assert_eq!(replies.nothing(broken), None, "{broken}");
        }
        // A store leaves the list out of the page when there is nothing for it.
        let reviews = named("appstore", "reviews").unwrap();
        for (page, answered) in [
            (r#"{"feed":{"title":{"label":"T"}}}"#, true),
            (r#"{"feed":{"entry":[]}}"#, true),
            (r#"{"feed":{"entry":[{}]}}"#, false),
            ("{}", false),
            ("<html>", false),
        ] {
            assert_eq!(reviews.nothing(page).is_some(), answered, "{page}");
        }
        // V2EX answers a topic that is not there the same way.
        assert_eq!(named("v2ex", "topic").unwrap().nothing("[]"), None);
    }

    #[test]
    fn a_sites_own_json_becomes_records() {
        let read = |name: &str, body: &str, most: usize| {
            let (channel, action) = name.split_once(' ').unwrap();
            named(channel, action).unwrap().records(body, most)
        };
        let replies = r#"[{"id":1,"created":1798671600,"content":"first\r\nline","member":{"username":"ann"}},{"content":"second","member":null},{"id":3}]"#;
        let found = read("v2ex replies", replies, usize::MAX);
        assert_eq!(
            readers::written(&found),
            "author: ann\nposted: 2026-12-30T23:00:00Z\ntext: first\nline\n\ntext: second"
        );
        assert_eq!(read("v2ex replies", replies, 1).len(), 1);

        // The list can sit inside the answer, and a link can be built from a
        // number in it.
        let hits = r#"{"hits":[{"title":"T","author":"ann","points":7,"num_comments":2,"created_at_i":1798671600,"objectID":"42","url":null}]}"#;
        assert_eq!(
            readers::written(&read("hackernews search", hits, 5)),
            "title: T\nauthor: ann\nposted: 2026-12-30T23:00:00Z\npoints: 7\ncomments: 2\nurl: https://news.ycombinator.com/item?id=42"
        );
        let hot = r#"{"code":0,"data":{"list":[{"title":"T","bvid":"BV1","duration":249,"owner":{"name":"ann"},"stat":{"view":5}}]}}"#;
        assert_eq!(
            readers::written(&read("bilibili hot", hot, 5)),
            "title: T\nauthor: ann\nlength: 4:09\nviews: 5\nurl: https://www.bilibili.com/video/BV1/"
        );
        let app = r#"{"results":[{"trackName":"T","sellerName":"Ann","formattedPrice":"Free","averageUserRating":4.5,"userRatingCount":9,"currentVersionReleaseDate":"2026-12-29T12:11:27Z","trackViewUrl":"u","description":"D"}]}"#;
        assert_eq!(
            readers::written(&read("appstore app", app, 5)),
            "name: T\nseller: Ann\nprice: Free\nrating: 4.5\nratings: 9\nupdated: 2026-12-29T12:11:27Z\nurl: u\ntext: D"
        );
        // One review comes back on its own, and more of them in a list.
        let review = r#"{"author":{"name":{"label":"ann"}},"im:rating":{"label":"1"},"title":{"label":"T"},"updated":{"label":"2026-12-31T06:24:54-07:00"},"content":{"label":"C"}}"#;
        for list in [review.to_string(), format!("[{review}]")] {
            let feed = format!(r#"{{"feed":{{"entry":{list}}}}}"#);
            assert_eq!(
                readers::written(&read("appstore reviews", &feed, 5)),
                "title: T\nauthor: ann\nrating: 1\nposted: 2026-12-31T13:24:54Z\ntext: C"
            );
        }
        // A person comes back on their own, and not in a list.
        let member = r#"{"username":"ann","created":1798671600,"bio":""}"#;
        assert_eq!(
            readers::written(&read("v2ex profile", member, 5)),
            "name: ann\njoined: 2026-12-30T23:00:00Z"
        );
        // What a package says of itself comes from lists too, and from the
        // better of two places.
        let package = r#"{"info":{"name":"a","version":"2","summary":"S","license":"LONG","license_expression":"MIT","requires_python":">=3.9","requires_dist":["b<3,>=1","c; extra == 'x'"],"project_urls":{"Source":"https://a.example/s"},"package_url":"u","description":"D"},"urls":[{"upload_time_iso_8601":"2026-12-29T12:11:27.5Z"}]}"#;
        let said = "name: a\nversion: 2\nposted: 2026-12-29T12:11:27Z\nabout: S\nlicense: MIT\npython: >=3.9\nrequires: b<3,>=1\nlinks: Source https://a.example/s\nurl: u\ntext: D";
        let found = read("pypi package", package, 5);
        assert_eq!(readers::written(&found), said);
        let plain = package.replace(r#""MIT""#, "null").replace("LONG", "BSD");
        let found = read("pypi package", &plain, 5);
        assert_eq!(readers::written(&found), said.replace("MIT", "BSD"));
        // Some packages have all the words of their license there.
        let whole = package
            .replace(r#""MIT""#, "null")
            .replace("LONG", &"w ".repeat(60));
        let found = read("pypi package", &whole, 5);
        assert_eq!(readers::written(&found), said.replace("license: MIT\n", ""));
        // A browser that opens JSON shows it in a page of its own.
        let shown = r#"<html><head></head><body><pre>[{"title":"a &lt;b&gt; &amp;amp; c","url":"u"}]</pre><div></div></body></html>"#;
        assert_eq!(
            readers::written(&read("v2ex topic", shown, 5)),
            "title: a <b> &amp; c\nurl: u"
        );
        for broken in [
            "<html>",
            "<pre>",
            "<pre>x</pre>",
            "[]",
            "{}",
            "",
            r#"{"hits":null}"#,
        ] {
            assert!(read("v2ex replies", broken, 5).is_empty(), "{broken}");
            assert!(read("hackernews search", broken, 5).is_empty(), "{broken}");
        }
    }

    #[test]
    fn only_an_entry_with_its_own_page_is_shortened() {
        let long = "word ".repeat(400);
        let topic =
            format!(r#"{{"title":"T","url":"https://www.v2ex.com/t/1","content":"{long}"}}"#);
        let size = |name: &str, body: &str| {
            let (channel, action) = name.split_once(' ').unwrap();
            let mut found = named(channel, action).unwrap().records(body, usize::MAX);
            readers::shorten(&mut found);
            readers::written(&found).len()
        };
        assert!(size("v2ex topic", &format!("[{topic}]")) > long.len() - 10);
        assert!(size("v2ex node", &format!("[{topic},{topic}]")) < long.len());
        assert!(size("v2ex replies", &format!("[{topic},{topic}]")) > long.len());
    }
}
