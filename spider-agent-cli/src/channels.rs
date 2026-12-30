//! The channels `reach` knows, read from `channels.json`.
//!
//! A channel is data: which addresses belong to it, how to build one from a
//! name or a query, what to ask for, and whether it loads from Spider's
//! addresses at all. Nothing here fetches, and nothing asks a model.

use serde::Deserialize;
use url::Url;

/// The table, compiled in so the binary and its documentation agree.
const TABLE: &str = include_str!("channels.json");

/// Pages that say no while answering 200.
///
/// Checked on short bodies only. An article that quotes one of these lines is
/// longer than any of the walls that carry it.
const WALLS: [&str; 10] = [
    "Prove your humanity",
    "blocked by network security",
    "JavaScript is not available",
    "Before you continue to Google",
    "Before you continue to YouTube",
    "Verify you are human",
    "Checking your browser before accessing",
    "Enable JavaScript and cookies to continue",
    "The request was rejected because of the bilibili",
    "Sign in to confirm you",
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
    /// Hosts whose addresses this action reads.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Path shapes it reads. A star stands for one segment, or its rest.
    #[serde(default)]
    pub paths: Vec<String>,
    /// How an address is built from what the caller typed.
    #[serde(default)]
    pub url: Option<String>,
    /// How a web query is built, for an action a search answers.
    #[serde(default)]
    pub search: Option<String>,
    /// `metadata` when the answer is there and not in the page body.
    #[serde(default)]
    pub goal: Option<String>,
    /// The metadata field without which there is no answer.
    #[serde(default)]
    pub needs: Option<String>,
    /// `browser` when plain HTTP returns an empty shell.
    #[serde(default)]
    pub mode: Option<String>,
    /// Lines that mean this site did not answer, beside the shared ones.
    #[serde(default)]
    pub walls: Vec<String>,
    /// A piece of every real answer, such as the link to a video in a list of
    /// videos. It holds in any language, which a line of text does not.
    #[serde(default)]
    pub proof: Option<String>,
    /// The fields to print for each record, when the site answers with a JSON
    /// list. A dot reaches into a nested object.
    #[serde(default)]
    pub rows: Vec<String>,
    /// What a list page leaves out: `images` for the address of each picture,
    /// `titles` for all of an entry but its title and its link.
    #[serde(default)]
    pub lean: Option<String>,
    /// Where a person signs in, for a site that shows its pages to members.
    #[serde(default)]
    pub sign_in: Option<String>,
    /// Whether it takes something to look up.
    #[serde(default = "yes")]
    pub argument: bool,
    /// Whether it loads when the browser leaves from Spider's addresses.
    pub spider_ip: bool,
    /// What it does, for a person.
    pub about: String,
    /// Something to try.
    pub example: String,
}

fn yes() -> bool {
    true
}

/// One markdown link or picture.
struct Link<'a> {
    label: &'a str,
    target: &'a str,
    /// The first byte after it.
    end: usize,
}

impl<'a> Link<'a> {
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

/// The action a channel and a name stand for.
pub fn named(channel: &str, action: &str) -> Option<Action> {
    all()
        .into_iter()
        .find(|one| one.channel == channel && one.action == action)
}

/// The action that reads an address: the first whose host and path match, and
/// the plain web read when none does.
pub fn for_url(url: &Url) -> Option<Action> {
    let host = url.host_str().unwrap_or_default();
    let path = url.path().trim_end_matches('/');
    all()
        .into_iter()
        .find(|one| {
            one.hosts.iter().any(|known| on_host(host, known))
                && one.paths.iter().any(|shape| matches(shape, path))
        })
        .or_else(|| site(host))
        .or_else(|| named("web", "read"))
}

/// A page of a known site that no action describes.
///
/// It keeps the site's reachability, so an odd address on a site that refuses
/// Spider's addresses is not sent out to be paid for and refused.
fn site(host: &str) -> Option<Action> {
    let known = all()
        .into_iter()
        .find(|one| !one.spider_ip && one.hosts.iter().any(|known| on_host(host, known)))?;
    Some(Action {
        action: "read".to_string(),
        url: Some("{}".to_string()),
        goal: None,
        needs: None,
        ..known
    })
}

/// Whether a host is the named one or sits under it.
pub fn on_host(host: &str, known: &str) -> bool {
    host == known
        || host
            .strip_suffix(known)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// Whether a path has a shape. Segments past the end of the shape are allowed
/// only when the shape ends in a star.
fn matches(shape: &str, path: &str) -> bool {
    let mut want = shape.split('/').skip(1).peekable();
    let mut have = path.split('/').skip(1).filter(|part| !part.is_empty());
    let mut open = false;
    while let Some(part) = want.next() {
        let Some(got) = have.next() else { return false };
        let fits = match part.strip_suffix('*') {
            Some(start) => got.starts_with(start),
            None => got == part,
        };
        if !fits {
            return false;
        }
        open = want.peek().is_none() && part == "*" && shape.matches('/').count() > 2;
    }
    open || have.next().is_none()
}

impl Action {
    /// The address this action reads for what the caller typed.
    ///
    /// A whole address is taken as it is, as long as it is on this channel. A
    /// name fills the template, with everything but its slashes escaped, so
    /// nothing typed can move the request to another host.
    pub fn address(&self, typed: &str) -> Result<Url, String> {
        let typed = typed.trim();
        if let Ok(url) = Url::parse(typed) {
            if matches!(url.scheme(), "http" | "https") {
                let ours = self.channel == "web"
                    || hosts(&self.channel)
                        .iter()
                        .any(|known| on_host(url.host_str().unwrap_or_default(), known));
                return if ours && !self.rows.is_empty() {
                    self.record(&url)
                } else if ours {
                    Ok(url)
                } else {
                    Err(format!("{url} is not on {}", self.channel))
                };
            }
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
        let name = typed.trim_start_matches('@');
        let query: String = url::form_urlencoded::byte_serialize(typed.as_bytes()).collect();
        let path: String = name
            .split('/')
            .filter(|part| !matches!(*part, "" | "." | ".."))
            .map(|part| {
                url::form_urlencoded::byte_serialize(part.as_bytes())
                    .collect::<String>()
                    .replace('+', "%20")
            })
            .collect::<Vec<_>>()
            .join("/");
        if self.argument && path.is_empty() {
            return Err(format!(
                "{} {} needs something to look up, such as {}",
                self.channel, self.action, self.example
            ));
        }
        let address = template.replace("{q}", &query).replace("{}", &path);
        Url::parse(&address).map_err(|error| format!("{address} is not an address: {error}"))
    }

    /// The data address behind a page's link, for a site that publishes one.
    ///
    /// Only a number crosses over, so a link cannot shape the request.
    fn record(&self, link: &Url) -> Result<Url, String> {
        let id = link
            .path_segments()
            .into_iter()
            .flatten()
            .find(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .ok_or_else(|| format!("{link} has no number to look up"))?;
        self.address(id)
    }

    /// A list page without what an agent would pay to read and not use.
    ///
    /// A picture keeps its caption. Markup that does not close is left as it
    /// came.
    pub fn leaned(&self, text: &str) -> Option<String> {
        let titles = self.lean.as_deref()? == "titles";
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
        Some(out)
    }

    /// The records of a JSON list as text, one block each.
    pub fn listed(&self, body: &str) -> Result<String, &'static str> {
        let records: Vec<serde_json::Value> =
            serde_json::from_str(body).map_err(|_| "the site did not answer with its list")?;
        let blocks: Vec<String> = records
            .iter()
            .map(|one| {
                self.rows
                    .iter()
                    .filter_map(|name| {
                        let found = name.split('.').try_fold(one, |at, key| at.get(key))?;
                        let text = match found {
                            serde_json::Value::String(text) => text.trim().replace('\r', ""),
                            serde_json::Value::Null => String::new(),
                            other => other.to_string(),
                        };
                        (!text.is_empty()).then_some(text)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|block| !block.is_empty())
            .collect();
        Ok(blocks.join("\n\n"))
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
        if text.len() > WALL_BYTES {
            return None;
        }
        let walled = WALLS.iter().any(|line| text.contains(line))
            || self.walls.iter().any(|line| text.contains(line.as_str()));
        walled.then_some("the site answered with a check instead of the page")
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

/// Every host a channel reads.
pub fn hosts(channel: &str) -> Vec<String> {
    let mut found: Vec<String> = all()
        .into_iter()
        .filter(|one| one.channel == channel)
        .flat_map(|one| one.hosts)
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
        let one = for_url(&Url::parse(address).unwrap()).unwrap();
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
        for one in &table {
            assert!(one.url.is_some() != one.search.is_some(), "{one:?}");
        }
    }

    #[test]
    fn a_link_picks_its_channel() {
        for (address, want) in [
            ("https://github.com/tokio-rs/tokio", "github repo"),
            ("https://github.com/tokio-rs/tokio/issues", "github issues"),
            (
                "https://github.com/tokio-rs/tokio/issues/8083",
                "github issue",
            ),
            ("https://github.com/rust-lang/rust/pull/1", "github pr"),
            ("https://www.youtube.com/watch?v=abc", "youtube video"),
            ("https://youtu.be/abc", "youtube video"),
            ("https://www.youtube.com/@name/videos", "youtube channel"),
            (
                "https://www.youtube.com/results?search_query=x",
                "youtube search",
            ),
            (
                "https://old.reddit.com/r/rust/comments/a1/b/",
                "reddit thread",
            ),
            ("https://www.reddit.com/r/rust/", "reddit subreddit"),
            ("https://www.reddit.com/user/someone", "reddit read"),
            ("https://x.com/jack/status/20", "x post"),
            ("https://x.com/NASA", "x profile"),
            ("https://news.ycombinator.com/item?id=1", "hackernews item"),
            ("https://news.ycombinator.com/", "hackernews front"),
            ("https://example.com/a/b", "web read"),
            ("https://notx.com/NASA", "web read"),
            ("https://github.com.example.com/a/b", "web read"),
        ] {
            assert_eq!(pick(address), want, "{address}");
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
    }

    #[test]
    fn a_wall_is_told_from_a_page() {
        let thread = named("reddit", "thread").unwrap();
        assert!(thread
            .wall("Prove your humanity\n\nComplete the challenge")
            .is_some());
        assert!(thread.wall("  ").is_some());
        assert!(thread.wall("A post about tokio").is_none());
        let article = format!("Prove your humanity {}", "word ".repeat(1_000));
        assert!(thread.wall(&article).is_none());
    }

    #[test]
    fn a_sign_in_or_cookie_page_is_a_wall() {
        let login = "Login • Instagram\n\nWelcome back to Instagram. Sign in to check out what your friends";
        let profile = named("instagram", "profile").unwrap();
        assert!(profile.wall(login).is_some());
        assert!(profile
            .wall("NASA (@nasa) • Instagram photos and videos\n\n104M Followers")
            .is_none());
        let consent = "Before you continue to YouTube\nWe use cookies and data";
        for action in ["channel", "search", "video"] {
            assert!(named("youtube", action).unwrap().wall(consent).is_some());
        }
    }

    #[test]
    fn a_list_of_videos_needs_a_video() {
        for action in ["channel", "search"] {
            let list = named("youtube", action).unwrap();
            assert!(list
                .unproven("[Terms](https://www.youtube.com/t/terms)")
                .is_some());
            assert!(list
                .unproven("[A video](https://www.youtube.com/watch?v=abc)")
                .is_none());
        }
        assert!(named("web", "read").unwrap().unproven("text").is_none());
    }

    #[test]
    fn a_topic_link_becomes_its_record() {
        assert_eq!(
            pick("https://www.v2ex.com/t/1000000?p=2#reply3"),
            "v2ex topic"
        );
        let topic = named("v2ex", "topic").unwrap();
        let want = "https://www.v2ex.com/api/topics/show.json?id=1000000";
        for typed in ["1000000", "https://www.v2ex.com/t/1000000?p=2#reply3"] {
            assert_eq!(topic.address(typed).unwrap().as_str(), want);
        }
        assert!(topic.address("https://www.v2ex.com/t/abc").is_err());
        assert!(topic.address("https://example.org/t/1").is_err());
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
    fn a_list_of_records_is_written_as_text() {
        let replies = named("v2ex", "replies").unwrap();
        let body = r#"[{"id":1,"content":"first\r\nline","member":{"username":"ann"}},{"content":"second","member":null}]"#;
        assert_eq!(replies.listed(body).unwrap(), "ann\nfirst\nline\n\nsecond");
        assert!(replies.listed("<html>").is_err());
        let empty = replies.listed("[]").unwrap();
        assert!(replies.wall(&empty).is_some());
    }

    #[test]
    fn a_link_to_the_newer_sites_picks_its_channel() {
        for (address, want) in [
            (
                "https://www.bilibili.com/video/BV1NSUCzzEVg/",
                "bilibili video",
            ),
            (
                "https://search.bilibili.com/all?keyword=rust",
                "bilibili search",
            ),
            ("https://xueqiu.com/S/SH600519", "xueqiu quote"),
            (
                "https://www.xiaoyuzhoufm.com/podcast/a1",
                "xiaoyuzhou podcast",
            ),
            (
                "https://www.xiaoyuzhoufm.com/episode/a1",
                "xiaoyuzhou episode",
            ),
        ] {
            assert_eq!(pick(address), want, "{address}");
        }
    }
}
