//! Taking the facts out of a page that is data with markup around it.
//!
//! Some sites publish a small page for other sites to show, with one post or
//! one profile in it. Others keep a list in a script and draw it later. Read
//! as markdown, both lose the parts that matter, such as who wrote a post and
//! when. `channels.json` names the reader for such a page, and the reader
//! answers with records.
//!
//! Nothing here fetches, and nothing here trusts the page. A part that is not
//! where it was is left out, and a page with none of them has no records. Every
//! walk is bounded, because the page can be written by anyone.

use std::borrow::Cow;
use std::cmp::Reverse;

use serde::Deserialize;
use serde_json::{Map, Value};
use spider_cloud_agent::thrift::{max_tokens, trim::truncate_to_tokens};
use url::Url;

use crate::emit::harmless;

/// How many places a mark is tried in before a page is taken not to hold it.
const TRIES: usize = 8;

/// The most of a long text a list keeps for a reader, in characters. The
/// entry's own link reads the rest.
const BRIEF: usize = 400;

/// The longest name of a license, in characters. What is longer is its text.
const NAMED: usize = 100;

/// The most features of a package that are named.
const LISTED: usize = 60;

/// The most of one thing that the code in a notebook printed, in characters.
/// What is longer is a log, and its two ends say the most.
const PRINTED: usize = 5_000;

/// How much of a video goes by before a transcript gives the time again, in
/// seconds. It waits up to as long again for the end of a sentence.
const STRETCH: u64 = 30;

/// The facts about one thing, in the order they are printed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    facts: Vec<(String, Value)>,
    /// Whether its own link has all of it, so a list can hold less.
    linked: bool,
    /// Whether its text is a file the way its site draws it.
    redrawn: bool,
}

impl Record {
    /// Add a fact. One the page did not state is left out, and so is a plain
    /// no, because a line that says something is not so helps nobody.
    pub fn with(mut self, name: &str, value: Option<impl Into<Value>>) -> Record {
        let value = match value.map(Into::into) {
            Some(Value::String(text)) => {
                Value::String(harmless(text.trim()).replace('\u{a0}', " "))
            }
            Some(value) => value,
            None => Value::Null,
        };
        let silent = matches!(value, Value::Null | Value::Bool(false)) || value == "";
        if !silent {
            self.facts.push((name.to_string(), value));
        }
        self
    }

    /// Put a file's text in it, as the file has it. A space at its start can
    /// stand for a column, and a screen is given none of the codes in it.
    fn holding(mut self, text: &str) -> Record {
        let text = text.trim_end_matches(['\n', '\r']);
        self.facts.retain(|(name, _)| name != "text");
        if !text.is_empty() {
            self.facts.push(("text".to_string(), Value::from(text)));
        }
        self.redrawn = false;
        self
    }

    /// Add what another page says about the same thing.
    pub fn and(mut self, more: Record) -> Record {
        self.facts.extend(more.facts);
        self
    }

    /// Say that the link in it leads to all of it.
    pub fn linked(mut self) -> Record {
        self.linked = true;
        self
    }

    /// The address it states for the thing it is about.
    pub fn url(&self) -> Option<Url> {
        let (_, url) = self.facts.iter().find(|(name, _)| name == "url")?;
        url.as_str()?.parse().ok()
    }

    /// Whether the page stated nothing.
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    /// Whether it states a fact already.
    pub fn has(&self, name: &str) -> bool {
        self.facts.iter().any(|(fact, _)| fact == name)
    }

    /// The words of a fact.
    pub fn text(&self, name: &str) -> Option<&str> {
        let (_, value) = self.facts.iter().find(|(fact, _)| fact == name)?;
        value.as_str()
    }

    /// The record as an object, for a program.
    pub fn json(&self) -> Value {
        Value::Object(self.facts.iter().cloned().collect::<Map<String, Value>>())
    }

    /// Cut it to a ceiling from its end, where the long text is. The first
    /// fact stays, because it says what this is, and the names of the ones that
    /// went are there, because a fact that is missing reads as one that is not
    /// so.
    fn cut(&mut self, ceiling: usize) {
        let mut gone: Vec<String> = Vec::new();
        let said = |gone: &[String]| match gone {
            [] => String::new(),
            gone => format!("\nleft_out: {}", gone.join(", ")),
        };
        while self.facts.len() > 1 && max_tokens(&(self.lines() + &said(&gone))) > ceiling {
            let Some((name, value)) = self.facts.pop() else {
                break;
            };
            let before = max_tokens(&format!("{}\n{name}: {}", self.lines(), said(&gone)));
            let room = ceiling.saturating_sub(before);
            let less = match value {
                Value::String(text) => Some(truncate_to_tokens(&text, room).0)
                    .filter(|text| !text.is_empty())
                    .map(Value::String),
                Value::Array(list) => some_of(&list, room),
                _ => None,
            };
            if let Some(less) = less {
                self.facts.push((name, less));
                break;
            }
            gone.insert(0, name);
        }
        if !gone.is_empty() {
            let gone = Value::from(gone.join(", "));
            self.facts.push(("left_out".to_string(), gone));
        }
    }

    fn lines(&self) -> String {
        let facts: Vec<String> = self
            .facts
            .iter()
            .map(|(name, value)| match value {
                Value::String(text) if LONG.contains(&name.as_str()) => format!("{name}: {text}"),
                Value::String(text) => format!("{name}: {}", one_line(text)),
                Value::Array(list) if list.iter().all(Value::is_string) => {
                    let said = list.iter().filter_map(Value::as_str);
                    let said: Vec<String> = said.map(one_line).collect();
                    // What one package needs can have that mark in it.
                    if said.iter().any(|one| one.contains(';')) {
                        format!("{name}:\n- {}", said.join("\n- "))
                    } else {
                        format!("{name}: {}", said.join("; "))
                    }
                }
                other => format!("{name}: {other}"),
            })
            .collect();
        facts.join("\n")
    }
}

/// The facts that are a text of more than one line.
const LONG: [&str; 3] = ["text", "shared_text", "changes"];

/// A fact on a line of its own. One that somebody wrote with a line break in it
/// could otherwise state the facts below it.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// The first lines of a list that fit under a ceiling, and how many more there
/// are. Nothing, when not one fits.
fn some_of(list: &[Value], ceiling: usize) -> Option<Value> {
    let lines: Vec<&str> = list.iter().map(Value::as_str).collect::<Option<_>>()?;
    let mut kept: Vec<String> = Vec::new();
    let mut used = max_tokens(&format!("and {} more", lines.len()));
    for line in &lines {
        used += max_tokens(&format!("\n- {line}"));
        if used > ceiling {
            break;
        }
        kept.push((*line).to_string());
    }
    let more = lines.len() - kept.len();
    if kept.is_empty() {
        return None;
    }
    if more > 0 {
        kept.push(format!("and {more} more"));
    }
    Some(Value::from(kept))
}

/// Cut the long texts of the entries whose own link has the rest. What was
/// asked for stays whole, and so does a comment, which has no link. A title or
/// a link stays whole too, because half of one is of no use.
pub fn shorten(records: &mut [Record]) {
    let entries = records.iter_mut().filter(|one| one.linked);
    let facts = entries.flat_map(|one| one.facts.iter_mut());
    for (_, value) in facts.filter(|(name, _)| matches!(name.as_str(), "text" | "shared_text")) {
        if let Value::String(text) = value {
            if let Some((end, _)) = text.char_indices().nth(BRIEF) {
                text.truncate(end);
                text.truncate(text.trim_end().len());
                text.push_str("...");
            }
        }
    }
}

/// Keep the records that fit under a ceiling, and say how many went.
///
/// They go whole and from the end, because half of a record reads as all of
/// it. The first one is what the page is about, so its text is cut instead, and
/// so is that of a file, where the cut is marked. The cost is counted the way a
/// page's is.
pub fn fit(records: &mut Vec<Record>, ceiling: usize) -> usize {
    let before = records.len();
    let mut room = ceiling;
    let kept = records
        .iter()
        .take_while(|one| match room.checked_sub(max_tokens(&one.lines())) {
            Some(left) => {
                room = left;
                true
            }
            None => false,
        })
        .count();
    let next = records.get(kept).filter(|one| kept > 0 && one.has("file"));
    let some = next.cloned().and_then(|mut file| {
        file.cut(room);
        let fits = max_tokens(&file.lines()) <= room;
        (fits && file.has("text")).then_some(file)
    });
    records.truncate(kept.max(1));
    if let (0, Some(first)) = (kept, records.first_mut()) {
        first.cut(ceiling);
    }
    records.extend(some);
    before - records.len()
}

/// The records as text, one block each.
pub fn written(records: &[Record]) -> String {
    let blocks: Vec<String> = records.iter().map(Record::lines).collect();
    blocks.join("\n\n")
}

/// A fact from a site's own JSON, where a time can be a number and so can a
/// length.
pub fn fact(name: &str, value: &Value) -> Option<Value> {
    match name {
        "posted" | "joined" | "updated" => {
            let dated = |text: &&str| text.starts_with(|one: char| one.is_ascii_digit());
            let written = || value.as_str().filter(dated).map(stamp);
            seconds(Some(value)).or_else(written).map(Value::from)
        }
        "length" => clock(value).map(Value::from),
        // Some packages have all the words of it there, or a list of what they
        // are filed under. An old one on npm can have several.
        "license" => {
            let named = |one: &Value| {
                let name = one.as_str().or_else(|| one.get("type")?.as_str())?;
                let name = match name.strip_prefix("License :: ") {
                    Some(filed) => filed.rsplit(" :: ").next()?,
                    None if name.contains(" :: ") => return None,
                    None => name,
                };
                let short = name.chars().count() <= NAMED && name != "OSI Approved";
                (short && !name.trim().is_empty()).then(|| name.to_string())
            };
            let names: Vec<String> = several(value).iter().filter_map(named).collect();
            let name = if value.is_array() { None } else { named(value) };
            name.or_else(|| (!names.is_empty()).then(|| names.join(", ")))
                .map(Value::from)
        }
        // An npm package can name it the way git does, or without its host when
        // that is GitHub.
        "repository" => value.as_str().map(|at| {
            let at = at.strip_prefix("git+").unwrap_or(at);
            let at = at.strip_suffix(".git").unwrap_or(at);
            let short = at.strip_prefix("github:").unwrap_or(at);
            let of_git = ["git://", "ssh://git@"];
            Value::from(match of_git.iter().find_map(|git| at.strip_prefix(git)) {
                Some(rest) => format!("https://{rest}"),
                None if !short.contains(':') && short.matches('/').count() == 1 => {
                    format!("https://github.com/{short}")
                }
                None => at.to_string(),
            })
        }),
        // Names with a version or an address each, or a list of such lines. What
        // only an extra of a package needs is left out.
        "optional_peers" => {
            let marked =
                |(_, of): &(&String, &Value)| of.get("optional") == Some(&Value::Bool(true));
            let names = value.as_object()?.iter().filter(marked);
            let names: Vec<String> = names.map(|(name, _)| name.clone()).collect();
            (!names.is_empty()).then(|| Value::from(names))
        }
        "requires" | "optional" | "peers" | "engines" | "links" => {
            let line = |(name, of): (&String, &Value)| Some(format!("{name} {}", of.as_str()?));
            let lines: Vec<String> = match value {
                Value::Object(named) => named.iter().filter_map(line).collect(),
                list => several(list)
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|one| !one.contains("extra =="))
                    .map(str::to_string)
                    .collect(),
            };
            (!lines.is_empty()).then(|| Value::from(lines))
        }
        "features" => {
            let names: Vec<&str> = value.as_object()?.keys().map(String::as_str).collect();
            let more = names.len().saturating_sub(LISTED);
            let named = names.get(..LISTED).unwrap_or(&names).join(", ");
            Some(Value::from(if more > 0 {
                format!("{named} and {more} more")
            } else {
                named
            }))
        }
        _ => Some(value.clone()),
    }
}

/// The pages this module can read, by the name the table uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reader {
    Bluesky,
    DriveFolder,
    FacebookGroup,
    FacebookPage,
    FacebookPost,
    Gist,
    Hackernews,
    InstagramPost,
    InstagramProfile,
    InstagramTag,
    LinkedinCompany,
    LinkedinJob,
    LinkedinJobs,
    LinkedinPost,
    LinkedinProfile,
    RedditComment,
    RedditPost,
    RedditPosts,
    RedditThread,
    StackExchange,
    Tiktok,
    TiktokTranscript,
    TiktokVideo,
    XPost,
    XiaohongshuNote,
    XiaohongshuProfile,
    YoutubeTranscript,
    YoutubeVideo,
    YoutubeVideos,
}

impl Reader {
    /// What the page says. `most` caps the entries of a list, and not the
    /// record that says whose list it is.
    pub fn read(self, page: &str, most: usize) -> Vec<Record> {
        let found = match self {
            Reader::Bluesky => bluesky(page, most),
            Reader::DriveFolder => drive_folder(page, most),
            Reader::FacebookGroup => Some(facebook_group(page, most)),
            Reader::FacebookPage => facebook_page(page, most),
            Reader::FacebookPost => facebook_post(page).map(|one| vec![one]),
            Reader::Gist => gist(page, most),
            Reader::Hackernews => Some(hackernews(page, most)),
            Reader::InstagramPost => instagram_post(page).map(|one| vec![one]),
            Reader::InstagramProfile => instagram_profile(page, most),
            Reader::InstagramTag => instagram_tag(page, most),
            Reader::LinkedinCompany => linkedin_owner(page, "Organization", most),
            Reader::LinkedinJob => linkedin_job(page).map(|one| vec![one]),
            Reader::LinkedinJobs => linkedin_jobs(page, most),
            Reader::LinkedinPost => linkedin_post(page, most),
            Reader::LinkedinProfile => linkedin_owner(page, "Person", most),
            Reader::RedditComment => reddit_comment(page).map(|one| vec![one]),
            Reader::RedditPost => reddit_post(page).map(|one| vec![one]),
            Reader::RedditPosts => Some(reddit_posts(page, most)),
            Reader::RedditThread => reddit_thread(page, most),
            Reader::StackExchange => stack_exchange(page, most),
            Reader::Tiktok => tiktok(page, most),
            Reader::TiktokTranscript => captions(page).map(|one| vec![one]),
            Reader::TiktokVideo => tiktok_video(page).map(|one| vec![one]),
            Reader::XPost => x_post(page).map(|one| vec![one]),
            Reader::XiaohongshuNote => xiaohongshu_note(page).map(|one| vec![one]),
            Reader::XiaohongshuProfile => xiaohongshu_profile(page, most),
            Reader::YoutubeTranscript => youtube_transcript(page).map(|one| vec![one]),
            Reader::YoutubeVideo => youtube_video(page).map(|one| vec![one]),
            Reader::YoutubeVideos => youtube_videos(page, most),
        };
        let mut found = found.unwrap_or_default();
        found.retain(|one| !one.is_empty());
        found
    }

    /// Whether the site answered, for a reader whose page says so. One without
    /// facts is then the answer, or a page to ask for again.
    pub fn answered(self, page: &str) -> Option<bool> {
        match self {
            Reader::YoutubeTranscript => {
                let status = || transcript(page)?.get("status")?.as_u64();
                Some(status() == Some(200))
            }
            // A video that is there and names no captions has none.
            Reader::TiktokTranscript => {
                let there = vtt(page).is_some() || tiktok_item(page).is_some();
                there.then_some(true)
            }
            _ => None,
        }
    }

    /// Whether what was asked for is in a file that the page names.
    pub fn names_a_file(self) -> bool {
        self == Reader::TiktokTranscript
    }

    /// Whether its page can leave out a file that it has.
    pub fn leaves_out(self) -> bool {
        self == Reader::Gist
    }

    /// The files that its page leaves out or draws, and that are worth asking
    /// for. The one that the link is for comes first, and then those that the
    /// page has no text of.
    pub fn left_out(self, page: &str, most: usize, link: &Url) -> Vec<Url> {
        if !self.leaves_out() {
            return Vec::new();
        }
        let said = answer(page);
        let shown = said.as_ref().and_then(|said| said.get("div")?.as_str());
        let files = GistFile::all(shown.unwrap_or_default()).take(most);
        let apart = files.filter(|file| file.is_apart() || file.is_drawn());
        let mut apart: Vec<GistFile<'_>> = apart.collect();
        let wanted = in_gist(link).map(|(file, _)| file);
        apart.sort_by_key(|file| {
            let name = file.name.as_deref().map(anchor);
            (wanted.is_none() || name != wanted, file.is_drawn())
        });
        let apart = apart.into_iter().filter_map(|file| file.url?.parse().ok());
        apart.take(PARTS).collect()
    }

    /// That file, and what the page itself says about the thing.
    pub fn file(self, page: &str) -> Option<(Url, Record)> {
        if self.names_a_file() {
            tiktok_captions(page)
        } else {
            None
        }
    }
}

/// Where a page's head sends a browser on to.
///
/// A browser that runs scripts passes over what is there for one that does
/// not, and so does this, unless `scriptless` and it is a whole address. A
/// part of one is the same page in another form.
pub fn sent_on(page: &str, scriptless: bool) -> Option<String> {
    let mark = "http-equiv=\"refresh\"";
    let (above, _) = page.split_once(mark)?;
    let aside = above.rfind("<noscript") > above.rfind("</noscript");
    if above.contains("<body") || (aside && !scriptless) {
        return None;
    }
    // As in "0;URL=https://example.org/". A page that waits for longer is one
    // that loads itself again every few minutes.
    let refresh = stated(page, mark, "content")?;
    let (wait, to) = refresh.split_once([';', ','])?;
    let wait = wait.split('.').next().unwrap_or_default();
    let soon = wait.trim().parse().is_ok_and(|seconds: u32| seconds < 10);
    // The address can also stand there without its name.
    let to = to.trim();
    let named = to.split_once('=').filter(|(name, _)| {
        let name = name.trim();
        name.eq_ignore_ascii_case("url")
    });
    let to = named.map_or(to, |(_, to)| to);
    let to = to.trim_matches(['\'', '"', ' ']);
    (soon && (!aside || to.contains("://"))).then(|| to.to_string())
}

/// The addresses a page names for what it shows: the one behind LinkedIn's
/// button to leave, and its own.
pub fn addresses(page: &str) -> Vec<String> {
    let button = "data-tracking-control-name=\"external_url_click\"";
    let beyond = stated(page, button, "href");
    let own = stated(page, "rel=\"canonical\"", "href");
    beyond.into_iter().chain(own).collect()
}

/// An attribute of the tag that has a mark in it, when it comes after the mark.
fn stated(page: &str, mark: &str, name: &str) -> Option<String> {
    let (_, tag) = page.split_once(mark)?;
    attr(tag.split('>').next()?, name)
}

/// The JSON a site answered with. A browser that opens an address with JSON in
/// it makes a page to show it, and writes the marks that markup uses by name.
pub fn answer(page: &str) -> Option<Value> {
    let bare = value(page).filter(|value| value.is_object() || value.is_array());
    bare.or_else(|| value(&decoded(inner(page, "<pre")?)))
}

/// A file as its site keeps it. A browser that opens one makes a page to show
/// it, and then the file is what that page shows.
pub fn file(page: &str) -> Cow<'_, str> {
    let shown = || {
        let made = "<html><head><meta name=\"color-scheme\" content=\"light dark\">";
        let (_, shown) = page.strip_prefix(made)?.split_once("<pre")?;
        let (_, shown) = shown.split_once('>')?;
        shown.rsplit_once("</pre>").map(|(shown, _)| decoded(shown))
    };
    // A mark that some programs put at the start says only how it is written.
    let bare = |text: &str| text.strip_prefix('\u{feff}').map(str::to_string);
    match shown() {
        Some(text) => Cow::Owned(bare(&text).unwrap_or(text)),
        None => Cow::Borrowed(page.strip_prefix('\u{feff}').unwrap_or(page)),
    }
}

/// Whether a file holds text, as far as its beginning says. Text in an old
/// encoding can have a few marks in it that stand for nothing.
pub fn is_text(file: &str) -> bool {
    let (mut seen, mut odd) = (0, 0);
    for one in file.chars().take(4_000) {
        let plain = matches!(one, '\n' | '\r' | '\t' | '\u{c}' | '\u{1b}');
        seen += 1;
        if one == '\0' {
            return false;
        }
        if one == char::REPLACEMENT_CHARACTER || (one.is_control() && !plain) {
            odd += 1;
        }
    }
    odd * 20 <= seen
}

/// The lines that a link to a file points to, as in `L10-L20`, `L10C1-L20C5` or
/// GitLab's `L10-20`.
pub fn lines(mark: &str) -> Option<(usize, usize)> {
    let line = |part: &str| {
        let number = part.split('C').next()?;
        number.parse::<usize>().ok().filter(|line| *line > 0)
    };
    let mark = mark.strip_prefix('L')?;
    let (from, to) = mark.split_once('-').unwrap_or((mark, mark));
    let (from, to) = (line(from)?, line(to.strip_prefix('L').unwrap_or(to))?);
    Some((from.min(to), from.max(to)))
}

/// A notebook as Markdown, and how many pictures were in it: its words, its
/// code, and what the code printed. Another file is not one.
///
/// The file itself is JSON that holds each picture as text, and it can be ten
/// times as long as what a person reads there.
pub fn notebook(file: &str) -> Option<(String, usize)> {
    if !is_notebook(file) {
        return None;
    }
    // Python writes a number that is none in a way that JSON does not know.
    let book = value(file)?;
    // The cells of an old one are on sheets.
    let sheets = || {
        let sheets = book.get("worksheets")?.as_array()?;
        (!sheets.is_empty()).then_some(sheets)
    };
    let cells: Vec<&Value> = match book.get("cells").and_then(Value::as_array) {
        Some(cells) => cells.iter().collect(),
        None => sheets()?
            .iter()
            .filter_map(|sheet| sheet.get("cells")?.as_array())
            .flatten()
            .collect(),
    };
    let named = |place: &str| book.pointer(place).and_then(Value::as_str);
    let language = named("/metadata/language_info/name")
        .or_else(|| named("/metadata/kernelspec/language"))
        .or_else(|| named("/metadata/kernelspec/name"))
        .map(|name| name.trim_end_matches(char::is_numeric))
        .filter(|name| name.chars().all(|one| one.is_alphanumeric() || one == '+'))
        .unwrap_or_default();
    let (mut parts, mut pictures) = (Vec::new(), 0);
    for cell in cells {
        let source = joined(cell.get("source").or_else(|| cell.get("input")));
        let source = source.trim_matches('\n');
        match cell.get("cell_type").and_then(Value::as_str) {
            Some("code") => {}
            // It can have any of Markdown's marks in it, and means none of them.
            Some("raw") if !source.trim().is_empty() => {
                parts.push(fenced("", source));
                continue;
            }
            kind => {
                let level = cell.get("level").and_then(Value::as_u64);
                let level = level.filter(|_| kind == Some("heading"));
                let mark = level.map_or(String::new(), |level| {
                    "#".repeat(level.clamp(1, 6) as usize) + " "
                });
                let (words, held) = pictureless(source);
                let beside = cell.get("attachments").and_then(Value::as_object);
                pictures += held + beside.map_or(0, Map::len);
                parts.push(mark + &words);
                continue;
            }
        }
        if !source.trim().is_empty() {
            let own = cell.get("language").and_then(Value::as_str);
            let own = own.filter(|name| name.chars().all(char::is_alphanumeric));
            parts.push(fenced(own.unwrap_or(language), source));
        }
        let outputs = cell.get("outputs").and_then(Value::as_array);
        for output in outputs.into_iter().flatten() {
            let (said, held) = printed(output);
            pictures += held;
            if !said.is_empty() {
                parts.push(fenced("output", &said));
            }
        }
    }
    parts.retain(|part| !part.trim().is_empty());
    Some((parts.join("\n\n"), pictures))
}

/// Whether a file says of itself that it is a notebook. One can be long, so it
/// is not read for that.
pub fn is_notebook(file: &str) -> bool {
    file.trim_start().starts_with('{') && file.contains("\"nbformat\"")
}

/// A text that a notebook keeps whole or as a list of its lines.
fn joined(text: Option<&Value>) -> String {
    match text {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// What is in the type of an answer that is a picture or a chart. An old
/// notebook has only the end of it.
const DRAWN: [&str; 9] = [
    "image/",
    "bokeh",
    "geo+json",
    "holoviews",
    "jpeg",
    "plotly",
    "png",
    "svg",
    "vega",
];

/// What a piece of markup has in it that shows a picture or a page.
const SHOWS: [&str; 4] = ["<canvas", "<iframe", "<img", "<svg"];

/// What a map says where its notebook is not trusted to run scripts.
const UNTRUSTED: &str = "Make this Notebook Trusted to load map: File -> Trust Notebook";

/// What the code in a notebook answered, as far as it is words, and how many
/// pictures and charts it has besides them.
fn printed(output: &Value) -> (String, usize) {
    // An old notebook has each kind in the answer itself, and the words of it
    // where what was printed is now.
    let kinds = output.get("data").unwrap_or(output).as_object();
    let data = |kind: &str| {
        let old = kind.rsplit('/').next().unwrap_or_default();
        joined(kinds.and_then(|kinds| kinds.get(kind).or_else(|| kinds.get(old))))
    };
    let kind = output.get("output_type").and_then(Value::as_str);
    let old = matches!(kind, Some("display_data" | "pyout")) && output.get("data").is_none();
    let text = joined(output.get("text"));
    let (text, bare) = if old {
        (String::new(), text)
    } else {
        (text, data("text/plain"))
    };
    let (marked, mut held) = pictureless(&data("text/markdown"));
    let mut said = vec![text, marked, failed(output)];
    // Some answers have only a name in words, such as `<IPython.core.display.HTML
    // object>`, and what they show is there in another kind.
    let named = bare.starts_with('<') && bare.ends_with('>');
    let html = data("text/html");
    let mut shows = false;
    if bare.is_empty() || named {
        said.push(plain(&html, false).replace(UNTRUSTED, ""));
        said.push(data("text/latex"));
        shows = SHOWS.iter().any(|mark| html.contains(mark));
    }
    if !named || html.trim().is_empty() {
        said.push(bare);
    }
    let said = said.into_iter().find(|one| !one.trim().is_empty());
    let said = said.unwrap_or_default();
    let has = |names: &dyn Fn(&str) -> bool| {
        kinds.is_some_and(|kinds| kinds.keys().any(|kind| names(kind)))
    };
    // What only a script or a program of its own draws has no words at all.
    let other = |kind: &str| {
        let old = matches!(kind, "html" | "javascript" | "json");
        old || (kind.contains('/') && kind != "text/plain")
    };
    let drawn = has(&|kind| DRAWN.iter().any(|mark| kind.contains(mark)));
    if drawn || shows || (said.is_empty() && held == 0 && has(&other)) {
        held += 1;
    }
    (ends(settled(&said).trim_matches('\n')), held)
}

/// What the code in a notebook ended on, with the line where it did.
fn failed(output: &Value) -> String {
    let text = |name: &str| joined(output.get(name));
    let trace = output.get("traceback").and_then(Value::as_array);
    let trace = trace.into_iter().flatten().filter_map(Value::as_str);
    let trace = trace.collect::<Vec<_>>().join("\n");
    let (name, value) = (text("ename"), text("evalue"));
    let error = match (name.is_empty(), value.is_empty()) {
        (false, false) => format!("{name}: {value}"),
        _ => name + &value,
    };
    if trace.trim().is_empty() {
        error
    } else if settled(&trace).contains(&error) {
        trace
    } else {
        format!("{trace}\n{error}")
    }
}

/// What a terminal shows of a text that goes back over its own line, as a
/// progress bar does, and without its colors.
fn settled(text: &str) -> String {
    if !text.contains(['\r', '\u{8}', '\u{1b}']) {
        return text.to_string();
    }
    let line = |line: &str| {
        let mut shown: Vec<char> = Vec::new();
        let mut at = 0_usize;
        let mut rest = line.chars();
        while let Some(one) = rest.next() {
            match one {
                '\r' => at = 0,
                '\u{8}' => at = at.saturating_sub(1),
                '\u{1b}' => {
                    // A color goes on to the first letter after this, and so
                    // does what clears the line or a part of it.
                    if rest.as_str().starts_with('[') {
                        let code = rest.as_str();
                        let clears = rest.find(char::is_ascii_alphabetic) == Some('K');
                        match code.get(1..2).filter(|_| clears) {
                            Some("K" | "0") => shown.truncate(at),
                            Some("1") => shown.iter_mut().take(at + 1).for_each(|one| *one = ' '),
                            Some("2") => shown.clear(),
                            _ => {}
                        }
                    } else if let Some(name) = rest.as_str().strip_prefix(']') {
                        // The address of a link, or the title of the window.
                        let end = name.find(['\u{7}', '\u{1b}']);
                        let after = end.and_then(|end| name.get(end..)).unwrap_or_default();
                        let after = after
                            .strip_prefix("\u{1b}\\")
                            .unwrap_or_else(|| after.strip_prefix('\u{7}').unwrap_or(after));
                        rest = after.chars();
                    }
                }
                _ => {
                    while shown.len() < at {
                        shown.push(' ');
                    }
                    match shown.get_mut(at) {
                        Some(place) => *place = one,
                        None => shown.push(one),
                    }
                    at += 1;
                }
            }
        }
        shown.into_iter().collect::<String>()
    };
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// A text, or the two ends of a long one.
fn ends(text: &str) -> String {
    let count = text.chars().count();
    if count <= PRINTED {
        return text.to_string();
    }
    let place = |letter: usize| text.char_indices().nth(letter).map_or(0, |(at, _)| at);
    let head = text.get(..place(PRINTED * 3 / 5)).unwrap_or_default();
    let tail = text
        .get(place(count - PRINTED * 3 / 10)..)
        .unwrap_or_default();
    // Each end keeps whole lines, when it has more than one.
    let head = head.rsplit_once('\n').map_or(head, |(head, _)| head);
    let tail = tail.split_once('\n').map_or(tail, |(_, tail)| tail);
    let left = count - head.chars().count() - tail.chars().count();
    format!("{head}\n[{left} characters left out]\n{tail}")
}

/// Code, or what it printed, between marks that are longer than any in it.
fn fenced(kind: &str, text: &str) -> String {
    let longest = text.split(|one| one != '`').map(str::len).max();
    let mark = "`".repeat(longest.unwrap_or_default().max(2) + 1);
    format!("{mark}{kind}\n{text}\n{mark}")
}

/// A text without the pictures that are in it as text, and how many those are.
fn pictureless(text: &str) -> (String, usize) {
    const MARK: &str = "data:image/";
    let mut pieces = text.split(MARK);
    let mut out = pieces.next().unwrap_or_default().to_string();
    let mut count = 0;
    for piece in pieces {
        // What is shorter than any picture is only a word about them.
        let end = picture(piece);
        if end > 100 {
            count += 1;
            out.push_str(piece.get(end..).unwrap_or_default());
        } else {
            out.push_str(MARK);
            out.push_str(piece);
        }
    }
    (out, count)
}

/// How much of a text is the rest of the picture that it begins with, in bytes.
fn picture(text: &str) -> usize {
    let kind = |one: char| one.is_ascii_alphanumeric() || ".+;=-".contains(one);
    let Some(comma) = text.find(|one| !kind(one)) else {
        return 0;
    };
    let (head, rest) = text.split_at_checked(comma).unwrap_or_default();
    let Some(body) = rest.strip_prefix(',') else {
        return 0;
    };
    if !head.ends_with(";base64") {
        // One that is written out ends with the link or the tag that it is in.
        let ends = |one: char| !one.is_ascii() || one.is_whitespace() || "()<>[]\"'`".contains(one);
        return comma + 1 + body.find(ends).unwrap_or(body.len());
    }
    let letter = |one: char| one.is_ascii_alphanumeric() || "+/=%".contains(one);
    let run = |text: &str| text.find(|one| !letter(one)).unwrap_or(text.len());
    let mut end = run(body);
    let mut line = end;
    // Some programs write it in lines of one length, with a shorter last one.
    while (60..=120).contains(&line) {
        let after = body.get(end..).unwrap_or_default();
        let Some(next) = after.strip_prefix("\r\n").or(after.strip_prefix('\n')) else {
            break;
        };
        let more = run(next);
        let on = next.get(more..).unwrap_or_default();
        let whole = more == line || on.is_empty() || on.starts_with([')', '"', '\'', '>', '`']);
        if more == 0
            || more > line
            || !(whole || next.get(..more).unwrap_or_default().ends_with('='))
        {
            break;
        }
        end = body.len() - on.len();
        line = more;
    }
    comma + 1 + end
}

/// What to put after a file that its site shows the first megabyte of.
const CUT: &str = "...[the rest is left out here, and the url has all of it]";

/// A gist, as its site gives it to other pages to show: what it is about, and
/// then each of its files. One that is shown as a table, as a picture, by
/// another site or not at all has no text in it.
fn gist(page: &str, most: usize) -> Option<Vec<Record>> {
    let said = answer(page)?;
    let shown = said.get("div")?.as_str()?;
    // Every gist has a file, so a page with none is not one of it.
    GistFile::all(shown).next()?;
    let about = Record::default()
        .with("about", said.get("description").cloned())
        .with("author", said.get("owner").cloned())
        .with(
            "posted",
            said.get("created_at").and_then(|at| fact("posted", at)),
        );
    let files = GistFile::all(shown).map(|file| {
        // Code has an element for each line, and a document is drawn.
        let code: Vec<&str> = file
            .shown
            .split(LINE)
            .skip(1)
            .filter_map(|line| line.split_once('>')?.1.split_once("</td>"))
            .map(|(line, _)| line.trim_end_matches('\n'))
            .collect();
        let redrawn = code.is_empty();
        let mut text = if redrawn {
            inner(file.shown, "<article").map(marked)
        } else {
            let code: Vec<String> = code.into_iter().map(untagged).collect();
            Some(code.join("\n"))
        };
        // The words of a file have no such mark as it is, so this is the page's.
        if file.shown.contains("<div class=\"render-notice") {
            text = text.map(|text| format!("{text}\n{CUT}"));
        }
        let one = Record::default()
            .with("file", file.name)
            .with("url", file.url);
        match text {
            Some(text) => Record {
                redrawn,
                ..one.holding(&text)
            },
            None => one,
        }
    });
    Some(std::iter::once(about).chain(files.take(most)).collect())
}

/// A line of code without the markup that colors it.
fn untagged(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some((words, tag)) = opening(rest).and_then(|at| rest.split_at_checked(at)) {
        out.push_str(&decoded(words));
        let after = tag_end(tag).and_then(|end| tag.get(end + 1..));
        rest = after.unwrap_or_default();
    }
    out + &decoded(rest)
}

/// What a line of code starts with on the page of a gist, up to the end of its
/// tag.
const LINE: &str = "blob-code-inner js-file-line\"";

/// A file on the page of a gist.
struct GistFile<'a> {
    name: Option<String>,
    url: Option<String>,
    /// What the page has of it.
    shown: &'a str,
}

impl GistFile<'_> {
    fn all(page: &str) -> impl Iterator<Item = GistFile<'_>> {
        page.split("<div class=\"gist-file\"").skip(1).map(|shown| {
            // The address of the file itself comes before the one of its place
            // in the gist, which has its name for its words.
            let of = |mark: &str| {
                let mut links = shown.rsplit("<a href=\"");
                links.find(|link| link.split('"').next().is_some_and(|at| at.contains(mark)))
            };
            let name = of("#file-").and_then(|link| link.split_once('>')?.1.split_once('<'));
            let address = of("/raw/").and_then(|link| link.split('"').next());
            GistFile {
                name: name.map(|(name, _)| decoded(name.trim())),
                url: address.map(decoded),
                shown,
            }
        })
    }

    /// Whether it is a table or a notebook, whose text is not on the page. A
    /// map or a picture has none to read, and a file that the page calls too
    /// big can be of any size.
    fn is_apart(&self) -> bool {
        let named = self.name.as_ref();
        let book = named.is_some_and(|name| name.to_ascii_lowercase().ends_with(".ipynb"));
        let table = self.shown.contains("class=\"js-csv-data");
        (book || table) && !self.shown.contains(LINE)
    }

    /// Whether the page has it drawn as a document, which loses what a document
    /// has no place for, such as the numbers of its steps.
    fn is_drawn(&self) -> bool {
        !self.is_apart() && !self.shown.contains(LINE) && self.shown.contains("<article")
    }
}

/// The name of a file the way the address of its place in a gist has it.
pub fn anchor(name: &str) -> String {
    let letter = |one: char| {
        if one.is_alphanumeric() {
            one.to_ascii_lowercase()
        } else {
            '-'
        }
    };
    name.chars().map(letter).collect()
}

/// The file of a gist that a link is for, and the lines of it. Some sites name
/// it in the path of their link.
pub fn in_gist(link: &Url) -> Option<(String, Option<String>)> {
    if let Some(place) = link.fragment().and_then(|at| at.strip_prefix("file-")) {
        let marks = place.match_indices("-L").map(|(at, _)| at);
        let parts = marks.filter_map(|at| Some((place.get(..at)?, place.get(at + 1..)?)));
        let pointed = parts.into_iter().find(|(_, mark)| lines(mark).is_some());
        return Some(match pointed {
            Some((file, mark)) => (anchor(file), Some(mark.to_string())),
            None => (anchor(place), None),
        });
    }
    let last = link.path_segments()?.next_back()?;
    let elsewhere = link.host_str() != Some("gist.github.com");
    (elsewhere && last.contains('.')).then(|| (anchor(&percent_decoded(last)), None))
}

/// A part of an address without its escapes.
fn percent_decoded(part: &str) -> String {
    let form = part.replace('+', "%2B");
    let mut pairs = url::form_urlencoded::parse(form.as_bytes());
    pairs
        .next()
        .map_or(String::new(), |(text, _)| text.into_owned())
}

/// Keep of a gist what it is about and the file that a link is for, with only
/// the lines of it that the link points to, and give what there is to say about
/// them. All of the gist stays when `lines` has nothing, or the file no text.
pub fn only(
    records: &mut Vec<Record>,
    file: &str,
    lines: impl FnOnce(&str) -> Option<(String, Option<String>)>,
) -> Option<String> {
    let named = |one: &Record| one.text("file").map(anchor).as_deref() == Some(file);
    let one = records.iter().find(|one| named(one))?;
    let (text, said) = lines(one.text("text")?)?;
    records.retain(|one| !one.has("file") || named(one));
    let last = records.last_mut()?;
    *last = std::mem::take(last).holding(&text);
    said
}

/// How many such files of a gist are asked for. Each one takes a call.
const PARTS: usize = 4;

/// Put what is in the files that a page leaves out in the records it has of
/// them, and say what is not there as it is in the file.
pub fn completed(records: &mut [Record], parts: &[(Url, String)]) -> Option<String> {
    let (mut books, mut pictures, mut bare, mut drawn) = (0, 0, 0, 0);
    for one in records.iter_mut().filter(|one| one.has("file")) {
        if one.has("text") && !one.redrawn {
            continue;
        }
        let at = one.url();
        let Some((_, text)) = parts.iter().find(|(part, _)| Some(part) == at.as_ref()) else {
            *(if one.redrawn { &mut drawn } else { &mut bare }) += 1;
            continue;
        };
        let text = file(text);
        let text = match notebook(&text) {
            Some((text, without)) => {
                (books, pictures) = (books + 1, pictures + without);
                text
            }
            None => text.into_owned(),
        };
        *one = std::mem::take(one).holding(&text);
    }
    let without = match pictures {
        0 => String::new(),
        1 => ", without its picture".to_string(),
        many => format!(", without its {many} pictures"),
    };
    let book = (books > 0).then(|| format!("What is in a notebook is given as Markdown{without}."));
    let bare = match bare {
        0 => None,
        1 => Some("One of the files has no text here.".to_string()),
        many => Some(format!("{many} of the files have no text here.")),
    };
    let drawn = match drawn {
        0 => None,
        1 => Some(
            "One of the files is given the way GitHub shows it, without some of its marks."
                .to_string(),
        ),
        many => Some(format!(
            "{many} of the files are given the way GitHub shows them, without some of their marks."
        )),
    };
    let said: Vec<String> = book.into_iter().chain(bare).chain(drawn).collect();
    (!said.is_empty()).then(|| format!("{} The url of a file has the file itself.", said.join(" ")))
}

/// A file in Google Drive, as the page that shows it describes it.
pub struct DriveFile {
    name: String,
    /// Its type, such as `application/pdf`.
    kind: String,
    /// Where Google hands it over.
    at: Url,
}

/// The editor that Google has for a file made in an Office program, by what its
/// type has in it.
const OFFICE: [(&str, &str); 6] = [
    ("msword", "document"),
    ("wordprocessingml", "document"),
    ("ms-excel", "spreadsheets"),
    ("spreadsheetml", "spreadsheets"),
    ("ms-powerpoint", "presentation"),
    ("presentationml", "presentation"),
];

/// What is in the type of a file with text in it, or at the end of its name.
const TEXTS: [&str; 24] = [
    "csv",
    "htm",
    "html",
    "ipynb",
    "javascript",
    "js",
    "json",
    "jsonl",
    "log",
    "md",
    "pdf",
    "py",
    "sh",
    "sql",
    "srt",
    "subrip",
    "tex",
    "toml",
    "ts",
    "tsv",
    "txt",
    "vtt",
    "xml",
    "yaml",
];

impl DriveFile {
    /// The file that a page of Google Drive shows.
    ///
    /// The page has a list with what Google knows of it and no names for that,
    /// so each thing is told by how it is written.
    pub fn shown(page: &str) -> Option<DriveFile> {
        let (_, about) = page.split_once("itemJson: ")?;
        let about = value(about)?;
        let mut said = about.as_array()?.iter().filter_map(Value::as_str);
        let name = said.next()?;
        let typed = |one: &str| {
            let fits = |one: char| one.is_ascii_alphanumeric() || matches!(one, '.' | '+' | '-');
            let parts = one.split_once('/');
            parts.is_some_and(|(group, form)| !group.is_empty() && form.chars().all(fits))
        };
        let (mut kind, mut at) = (None, None);
        for one in said {
            if one.contains("export=download") {
                // Nothing that a page says sends a request anywhere else.
                at = at.or_else(|| Url::parse(one).ok().filter(of_google));
            } else if kind.is_none() && typed(one) {
                kind = Some(one);
            }
        }
        Some(DriveFile {
            name: name.to_string(),
            kind: kind?.to_string(),
            at: at?,
        })
    }

    /// The address that its text is read from: the one in Google's own editor,
    /// or that of the file with its name after the `#`.
    pub fn text_at(&self) -> Option<Url> {
        let mut office = OFFICE.iter().filter(|(kind, _)| self.kind.contains(kind));
        if let Some((_, editor)) = office.next() {
            let (_, id) = self.at.query_pairs().find(|(name, _)| name == "id")?;
            return Url::parse(&format!("https://docs.google.com/{editor}/d/{id}/edit")).ok();
        }
        let (group, form) = self.kind.split_once('/')?;
        let end = self.name.rsplit('.').next().unwrap_or_default();
        let end = end.to_ascii_lowercase();
        let mut parts = form.split(['+', '-', '.']).chain([end.as_str()]);
        let drawn = matches!(group, "image" | "audio" | "video");
        let text = group == "text" || (!drawn && parts.any(|part| TEXTS.contains(&part)));
        // Not every one is named for what it is.
        let pdf = form == "pdf" && end != "pdf";
        let name = format!("{}{}", self.name, if pdf { ".pdf" } else { "" });
        text.then(|| {
            let mut at = self.at.clone();
            at.set_fragment(Some(&name));
            at
        })
    }

    /// What to say about one without text.
    pub fn no_text(&self) -> String {
        format!(
            "there is no text to read in {}, which is {}",
            self.name, self.kind
        )
    }
}

/// Whether an address is one where Google hands over files.
fn of_google(at: &Url) -> bool {
    let host = at.host_str().unwrap_or_default();
    let known = [".google.com", ".googleusercontent.com"];
    at.scheme() == "https" && known.iter().any(|end| host.ends_with(end))
}

/// Google's own list of what is in a folder of Google Drive.
fn drive_folder(page: &str, most: usize) -> Option<Vec<Record>> {
    let (head, list) = page.split_once("class=\"flip-entries\"")?;
    let shown = |html: &str, mark: &str| inner(html, mark).map(|name| plain(name, false));
    let entries = list.split("class=\"flip-entry\"").skip(1);
    let folder = Record::default()
        .with("name", shown(head, "<title"))
        .with("files", Some(entries.clone().count()));
    let files = entries.take(most).map(|one| {
        let day = shown(one, "class=\"flip-entry-last-modified\"");
        let link = attr(one, "href").map(|link| {
            let bare = link.strip_suffix("?usp=drive_web").unwrap_or(&link);
            bare.to_string()
        });
        Record::default()
            .with("title", shown(one, "class=\"flip-entry-title\""))
            .with(
                "updated",
                day.and_then(|day| short_day(&day).or_else(|| today(day))),
            )
            .with("url", link)
    });
    Some(std::iter::once(folder).chain(files).collect())
}

/// What Google writes for a file that changed today, which is only a time.
fn today(day: String) -> Option<String> {
    let timed = day.contains(':') && day.starts_with(|one: char| one.is_ascii_digit());
    timed.then_some(day)
}

/// A day as Google writes it in English, such as 6/26/19 for the 26th of June.
fn short_day(text: &str) -> Option<String> {
    let parts: Vec<u32> = text
        .split('/')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    match parts.as_slice() {
        [month @ 1..=12, day @ 1..=31, year @ 0..=99] => {
            Some(format!("20{year:02}-{month:02}-{day:02}"))
        }
        _ => None,
    }
}

/// What Bluesky's own service says: a profile, or the posts in a feed, in a
/// search or in a thread.
///
/// A person can ask there that only people with an account see what they post.
/// Bluesky's site keeps to that, and so does this.
fn bluesky(page: &str, most: usize) -> Option<Vec<Record>> {
    let said = answer(page)?;
    let list = |name: &str| said.get(name).and_then(Value::as_array);
    if let Some(thread) = said.get("thread") {
        let asked = bluesky_post(thread.get("post")?)?;
        let replies = thread.get("replies").map_or(&[][..], several);
        let mut replies: Vec<&Value> = replies.iter().filter_map(|one| one.get("post")).collect();
        replies.sort_by_key(|one| Reverse(one.get("likeCount").and_then(Value::as_u64)));
        let replies = replies.into_iter().filter_map(bluesky_post).take(most);
        return Some(std::iter::once(asked).chain(replies).collect());
    }
    if let Some(feed) = list("feed") {
        let posts = feed.iter().filter_map(|one| {
            let post = bluesky_post(one.get("post")?)?;
            // What one person posted stands in another's feed when they shared it.
            let by = one.pointer("/reason/by/handle").cloned();
            Some(post.with("reposted_by", by).linked())
        });
        return Some(posts.take(most).collect());
    }
    if let Some(found) = list("posts") {
        let posts = found.iter().filter_map(bluesky_post).map(Record::linked);
        return Some(posts.take(most).collect());
    }
    if bluesky_members_only(&said) {
        return None;
    }
    let of = |name: &str| said.get(name).cloned();
    let handle = said.get("handle")?.as_str()?;
    let verified = said.pointer("/verification/verifiedStatus");
    let verified = verified.and_then(Value::as_str) == Some("valid");
    Some(vec![Record::default()
        .with("name", of("displayName"))
        .with("handle", Some(handle))
        .with("verified", Some(verified))
        .with(
            "joined",
            said.get("createdAt").and_then(|at| fact("joined", at)),
        )
        .with("followers", of("followersCount"))
        .with("following", of("followsCount"))
        .with("posts", of("postsCount"))
        .with("url", Some(format!("https://bsky.app/profile/{handle}")))
        .with("text", of("description"))])
}

/// The mark on a person who asked that only people with an account see what
/// they post on Bluesky.
pub const MEMBERS_ONLY: &str = "!no-unauthenticated";

fn bluesky_members_only(person: &Value) -> bool {
    let labels = person.get("labels").map_or(&[][..], several);
    let mut labels = labels.iter().filter_map(|one| one.get("val")?.as_str());
    labels.any(|label| label == MEMBERS_ONLY)
}

/// One post on Bluesky.
fn bluesky_post(post: &Value) -> Option<Record> {
    let text = |path: &str| post.pointer(path).and_then(Value::as_str);
    let count = |name: &str| number(post.get(name)).filter(|count| *count != 0);
    let handle = text("/author/handle")?;
    if post.get("author").is_some_and(bluesky_members_only) {
        return None;
    }
    let id = text("/uri").and_then(last_part)?;
    let words = bluesky_text(post.get("record")?);
    // What is shown below a post can have a quoted post beside it.
    let shown = post.get("embed").unwrap_or(&Value::Null);
    let media = shown.get("media").unwrap_or(shown);
    let quoted = shown.pointer("/record/record").or(shown.get("record"));
    let quoted = quoted.filter(|one| !one.get("author").is_some_and(bluesky_members_only));
    let card = media.pointer("/external/uri").and_then(Value::as_str);
    let pictures = media.get("images").and_then(Value::as_array);
    let described: Vec<&str> = pictures
        .into_iter()
        .flatten()
        .chain([media])
        .filter_map(|one| one.get("alt")?.as_str())
        .filter(|alt| !alt.trim().is_empty())
        .collect();
    Some(
        Record::default()
            .with("author", Some(handle))
            .with("name", text("/author/displayName"))
            .with("posted", text("/record/createdAt").map(stamp))
            .with("likes", count("likeCount"))
            .with("reposts", count("repostCount"))
            .with("quotes", count("quoteCount"))
            .with("replies", count("replyCount"))
            .with("pictures", pictures.map(Vec::len))
            .with("video", Some(media.get("playlist").is_some()))
            .with("shows", Some(described.join("; ")))
            .with("link", card.filter(|card| !words.contains(*card)))
            .with(
                "url",
                Some(format!("https://bsky.app/profile/{handle}/post/{id}")),
            )
            .with("text", Some(words))
            .with(
                "shared_from",
                quoted
                    .and_then(|one| one.pointer("/author/handle"))
                    .cloned(),
            )
            .with(
                "shared_text",
                quoted.and_then(|one| one.get("value")).map(bluesky_text),
            ),
    )
}

/// The words of a post, with each link whole. Bluesky's app writes the start
/// of an address where the rest would not fit, and keeps all of it apart.
fn bluesky_text(post: &Value) -> String {
    let mut text = post
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let parts = post.get("facets").map_or(&[][..], several);
    let mut links: Vec<(usize, usize, &str)> = parts
        .iter()
        .filter_map(|part| {
            let at = |name: &str| usize::try_from(part.pointer(name)?.as_u64()?).ok();
            let features = part.get("features").map_or(&[][..], several);
            let link = features.iter().find_map(|one| one.get("uri")?.as_str())?;
            Some((at("/index/byteStart")?, at("/index/byteEnd")?, link))
        })
        .collect();
    // From the end, so that the places of the ones before it stay right.
    links.sort_by_key(|(from, ..)| Reverse(*from));
    for (from, to, link) in links {
        if from < to && text.get(from..to).is_some() {
            text.replace_range(from..to, link);
        }
    }
    text
}

/// What Stack Exchange's own service says: one question with its answers, or a
/// list of questions.
fn stack_exchange(page: &str, most: usize) -> Option<Vec<Record>> {
    let said = answer(page)?;
    let items = said.get("items")?.as_array()?;
    if let [asked] = items.as_slice() {
        // The answer that helped is first, and then what readers voted for.
        let mut answers: Vec<&Value> = several(asked.get("answers").unwrap_or(&Value::Null))
            .iter()
            .filter(|one| one.is_object())
            .collect();
        answers.sort_by_key(|one| {
            let accepted = one.get("is_accepted").and_then(Value::as_bool);
            Reverse((accepted, one.get("score").and_then(Value::as_i64)))
        });
        let site = asked.get("link").and_then(Value::as_str);
        let site = site.and_then(|link| Url::parse(link).ok()?.host_str().map(str::to_string));
        let answers = answers.into_iter().take(most).map(|one| {
            let link = one.get("answer_id").zip(site.as_ref());
            stack_exchange_post(one)
                .with(
                    "url",
                    link.map(|(id, site)| format!("https://{site}/a/{id}")),
                )
                .with("text", said_in_markdown(one))
        });
        let asked = stack_exchange_post(asked)
            .with("url", asked.get("link").cloned())
            .with("text", said_in_markdown(asked));
        return Some(std::iter::once(asked).chain(answers).collect());
    }
    let listed = items.iter().take(most).map(|one| {
        stack_exchange_post(one)
            .with("url", one.get("link").cloned())
            .with("text", said_in_markdown(one))
            .linked()
    });
    Some(listed.collect())
}

/// What a question and an answer on Stack Exchange both state, and what only
/// one of them does.
fn stack_exchange_post(post: &Value) -> Record {
    let words = |path: &str| post.pointer(path).and_then(Value::as_str).map(decoded);
    let tags = post.get("tags").and_then(Value::as_array).map(|tags| {
        let tags: Vec<&str> = tags.iter().filter_map(Value::as_str).collect();
        tags.join(", ")
    });
    Record::default()
        .with("title", words("/title"))
        .with("author", words("/owner/display_name"))
        .with("posted", seconds(post.get("creation_date")))
        // Readers can vote one below zero.
        .with("votes", post.get("score").and_then(Value::as_i64))
        .with("accepted", post.get("is_accepted").cloned())
        .with("answers", number(post.get("answer_count")))
        .with("solved", Some(post.get("accepted_answer_id").is_some()))
        .with("views", number(post.get("view_count")))
        .with("closed", words("/closed_reason"))
        .with("tags", tags)
}

/// The words of a post on Stack Exchange, in the markdown they were written in.
fn said_in_markdown(post: &Value) -> Option<String> {
    Some(decoded(post.get("body_markdown")?.as_str()?))
}

/// X's answer for a site that shows one of its posts.
fn x_post(page: &str) -> Option<Record> {
    let post = answer(page)?;
    let of = |name: &str| post.get(name).and_then(Value::as_str);
    let html = of("html")?;
    let url = of("url")?;
    let handle = of("author_url").and_then(last_part);
    // The number of a post holds the time it was made, in milliseconds since
    // a day in 2010, above 22 bits of other things. Older posts were numbered
    // one by one, and for those there is the date in the markup.
    let made = last_part(url)
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|id| *id > 1 << 40)
        .and_then(|id| moment((id >> 22) + 1_288_834_974_657));
    let stated = html
        .rsplit_once("<a ")
        .and_then(|(_, link)| link.split_once('>'))
        .map(|(_, date)| day(&plain(date, false)));
    Some(
        Record::default()
            .with("author", of("author_name"))
            .with("handle", handle)
            .with("posted", made.or(stated))
            .with("url", Some(url))
            .with("text", inner(html, "<p").map(|text| plain(text, false))),
    )
}

/// One post in Reddit's embed page.
fn reddit_post(page: &str) -> Option<Record> {
    let (above, shown) = page.split_once("id=\"embed-title\"")?;
    let title = inner(page, "id=\"embed-title\"").map(|text| plain(text, false))?;
    let part = |name: &str| inner(page, &format!("data-testid=\"{name}\""));
    let words = |name: &str| part(name).map(|text| plain(text, false));
    let url = attr(shown, "href").map(|link| bare(&link));
    // Where a post leads is not in what the page shows.
    let about = reddit_notes(page, "post").unwrap_or_default();
    let link = about
        .get("url")
        .and_then(Value::as_str)
        .filter(|link| url.as_deref() != Some(&bare(link)));
    let text = reddit_text(page);
    Some(
        Record::default()
            .with("title", Some(title))
            .with("subreddit", words("subreddit-name"))
            .with("author", reddit_author(above))
            .with("posted", attr(page, "ts").map(|at| stamp(&at)))
            .with(
                "kind",
                reddit_kind(about.get("type").and_then(Value::as_str), text.is_some()),
            )
            .with("upvotes", part("upvote").and_then(reddit_number))
            .with("comments", words("cta").and_then(|text| digits(&text)))
            .with("link", link)
            .with("url", url.as_deref())
            .with("text", text),
    )
}

/// One comment in the embed page Reddit makes for it.
fn reddit_comment(page: &str) -> Option<Record> {
    let (_, link) = page.split_once("<embed-event-handler")?;
    let part = |name: &str| inner(page, &format!("data-testid=\"{name}\""));
    let post = page
        .split_once("data-testid=\"post-link\"")
        .and_then(|(_, link)| attr(link, "href"));
    let about = reddit_notes(page, "comment").unwrap_or_default();
    Some(
        Record::default()
            .with("author", part("user-name").map(|text| plain(text, false)))
            .with("posted", seconds(about.get("created_timestamp")))
            // Unlike a post, a comment can have fewer than none.
            .with("upvotes", about.get("score").cloned())
            .with("replies", part("replies").and_then(reddit_number))
            .with("url", attr(link, "link").map(|link| bare(&link)))
            .with("post", post.map(|link| bare(&link)))
            .with("text", reddit_text(page)),
    )
}

/// What an embed page notes about its post or its comment, for each thing a
/// visitor can click.
fn reddit_notes(page: &str, of: &str) -> Option<Value> {
    let (_, notes) = page.split_once(&format!("&quot;{of}&quot;:"))?;
    value(&decoded(notes.split('"').next()?))
}

/// The posts in the embed page of a subreddit, without the ads.
fn reddit_posts(page: &str, most: usize) -> Vec<Record> {
    page.split("data-postdata=\"")
        .skip(1)
        .filter_map(|card| {
            let (about, card) = card.split_once('"')?;
            let about: Value = serde_json::from_str(&decoded(about)).ok()?;
            if about.get("promoted").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            let part = |name: &str| inner(card, &format!("data-testid=\"{name}\""));
            let text = reddit_text(card);
            Some(
                Record::default()
                    .with("title", part("post-title").map(|text| plain(text, false)))
                    .with("author", part("user-name").map(|text| plain(text, false)))
                    .with(
                        "posted",
                        about
                            .get("created_timestamp")
                            .and_then(Value::as_i64)
                            .and_then(moment),
                    )
                    .with(
                        "kind",
                        reddit_kind(about.get("type").and_then(Value::as_str), text.is_some()),
                    )
                    .with("upvotes", part("upvote").and_then(reddit_number))
                    .with("url", about.get("url").cloned())
                    .with("text", text)
                    .linked(),
            )
        })
        .take(most)
        .collect()
}

/// A thread on its own page: the post, and the comments Reddit shows first.
fn reddit_thread(page: &str, most: usize) -> Option<Vec<Record>> {
    let page = page.get(page.find("<shreddit-post ")?..)?;
    let tag = page.get(..tag_end(page)?)?;
    let of = |name: &str| attr(tag, name);
    // A list of posts has the same tag for each of them, and the first is not
    // the one that was asked for.
    of("view-context").filter(|page| page == "CommentsPage")?;
    let url = of("permalink").map(|path| format!("https://www.reddit.com{path}"));
    let text = reddit_words(page, of("id"));
    let subreddit = of("subreddit-prefixed-name");
    let post = Record::default()
        .with("title", of("post-title"))
        .with(
            "subreddit",
            subreddit
                .as_deref()
                .map(|name| name.trim_start_matches("r/")),
        )
        .with("author", of("author"))
        .with("posted", of("created-timestamp").map(|at| stamp(&at)))
        .with(
            "kind",
            reddit_kind(of("post-type").as_deref(), text.is_some()),
        )
        .with(
            "upvotes",
            of("score").and_then(|score| score.parse::<i64>().ok()),
        )
        .with(
            "comments",
            of("comment-count").and_then(|count| digits(&count)),
        )
        .with(
            "link",
            of("content-href").filter(|link| url.as_ref() != Some(link)),
        )
        .with("url", url.as_deref())
        .with("text", text);
    let mut above = Above::default();
    let comments = pieces(page, "<shreddit-comment ").filter_map(|piece| {
        let tag = piece.get(..tag_end(piece)?)?;
        let of = |name: &str| attr(tag, name);
        let author = of("author").unwrap_or_default();
        let depth = of("depth").and_then(|depth| depth.parse().ok());
        let to = above.next(depth.unwrap_or(0), &author);
        // One that was removed has answers and no words.
        let text = reddit_words(piece, of("thingid"))?;
        Some(
            Record::default()
                .with("author", Some(author))
                .with("reply_to", to)
                .with("posted", of("created").map(|at| stamp(&at)))
                .with(
                    "upvotes",
                    of("score").and_then(|score| score.parse::<i64>().ok()),
                )
                .with("text", Some(text)),
        )
    });
    Some(std::iter::once(post).chain(comments.take(most)).collect())
}

/// The words of one post or comment in a thread. Other posts stand below the
/// last comment with words of their own, so the ID has to match.
fn reddit_words(page: &str, id: Option<String>) -> Option<String> {
    let words = inner(page, &format!("\"{}-post-rtjson-content\"", id?))?;
    Some(plain(words, true))
}

/// The pieces of a page that begin with a tag, each up to the next such tag.
fn pieces<'a>(page: &'a str, tag: &'a str) -> impl Iterator<Item = &'a str> {
    let mut rest = page.find(tag).and_then(|at| page.get(at..));
    std::iter::from_fn(move || {
        let here = rest?;
        let next = here.get(tag.len()..)?.find(tag).map(|at| at + tag.len());
        rest = next.and_then(|at| here.get(at..));
        here.get(..next.unwrap_or(here.len()))
    })
}

/// The comments the next one in a thread can answer, each with how deep it is.
#[derive(Default)]
struct Above(Vec<(usize, String)>);

impl Above {
    /// Whose comment one answers. The author is for the ones below it.
    fn next(&mut self, depth: usize, author: &str) -> Option<String> {
        self.0.retain(|(at, _)| *at < depth);
        let to = match self.0.last() {
            Some((at, author)) if at + 1 == depth => Some(author.clone()),
            // A page can begin in the middle of a thread.
            _ => (depth > 0).then(|| "a comment that is not on this page".to_string()),
        };
        self.0.push((depth, author.to_string()));
        to
    }
}

fn reddit_text(page: &str) -> Option<String> {
    inner(page, "-post-rtjson-content\"").map(|text| plain(text, true))
}

/// What a post is when it is more than words, so that one without any does not
/// read as a page that failed.
fn reddit_kind(kind: Option<&str>, has_text: bool) -> Option<&str> {
    match kind? {
        "text" => None,
        // Reddit also calls a text with one picture in it this.
        "multi_media" => (!has_text).then_some("media"),
        kind => Some(kind),
    }
}

/// The first person a part of the page links to.
fn reddit_author(page: &str) -> Option<String> {
    inner(page, " href=\"https://www.reddit.com/user/").map(|text| plain(text, false))
}

fn reddit_number(part: &str) -> Option<Value> {
    attr(part, "number").and_then(|number| digits(&number))
}

/// TikTok's embed page for a profile or a hashtag.
fn tiktok(page: &str, most: usize) -> Option<Vec<Record>> {
    let state = data(
        page,
        "\"__FRONTITY_CONNECT_STATE__\" type=\"application/json\">",
    )?;
    let shown = state
        .pointer("/source/data")?
        .as_object()?
        .values()
        .find(|one| one.get("videoList").is_some())?;
    let of = |path: &str| shown.pointer(path).cloned();
    let count = |path: &str| number(shown.pointer(path));
    let profile = shown.pointer("/userInfo/uniqueId").and_then(Value::as_str);
    let head = match profile {
        Some(handle) => Record::default()
            .with("name", of("/userInfo/nickname"))
            .with("handle", Some(handle))
            .with("verified", of("/userInfo/verified"))
            .with("followers", count("/userInfo/followerCount"))
            .with("following", count("/userInfo/followingCount"))
            .with("likes", count("/userInfo/heartCount"))
            .with("url", Some(format!("https://www.tiktok.com/@{handle}")))
            .with("text", of("/userInfo/signature")),
        None => Record::default()
            .with("hashtag", of("/playlistEndpoint"))
            .with("videos", count("/embedInfo/videoCount"))
            .with("views", count("/embedInfo/viewCount")),
    };
    let videos = shown.get("videoList")?.as_array()?;
    let videos = videos.iter().take(most).map(|video| {
        let id = video.get("id").and_then(Value::as_str);
        let by = video.get("authorUniqueId").and_then(Value::as_str);
        // The top half of a video's number is the second it was made.
        let made = id
            .and_then(|id| id.parse::<i64>().ok())
            .and_then(|id| moment(id >> 32));
        let link = id
            .zip(by)
            .map(|(id, by)| format!("https://www.tiktok.com/@{by}/video/{id}"));
        Record::default()
            .with("author", by.filter(|_| profile.is_none()))
            .with("posted", made)
            .with("plays", number(video.get("playCount")))
            .with("url", link)
            .with("text", video.get("desc").cloned())
    });
    Some(std::iter::once(head).chain(videos).collect())
}

/// What TikTok's page for a video, or for a post of pictures, says about it.
fn tiktok_item(page: &str) -> Option<Value> {
    let state = data(
        page,
        "\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">",
    )?;
    let scope = state.get("__DEFAULT_SCOPE__")?;
    // A phone gets another page, with the same facts under another name.
    ["webapp.video-detail", "webapp.reflow.video.detail"]
        .iter()
        .find_map(|name| scope.get(*name)?.pointer("/itemInfo/itemStruct"))
        .cloned()
}

/// The address of a video or of a post of pictures on TikTok.
fn tiktok_link(post: &Value) -> Option<String> {
    let text = |path: &str| post.pointer(path).and_then(Value::as_str);
    let pictures = post.pointer("/imagePost/images").is_some();
    let form = if pictures { "photo" } else { "video" };
    text("/id")
        .zip(text("/author/uniqueId"))
        .map(|(id, by)| format!("https://www.tiktok.com/@{by}/{form}/{id}"))
}

/// The file with the captions of a video, as TikTok's page for it names it,
/// and what the page says about the video.
///
/// What was said comes before what a program made of it in another language.
fn tiktok_captions(page: &str) -> Option<(Url, Record)> {
    let video = tiktok_item(page)?;
    let files = video.pointer("/video/subtitleInfos")?.as_array()?;
    let text = |one: &Value, name: &str| one.get(name)?.as_str().map(str::to_string);
    let ours = |one: &&Value| text(one, "Format").as_deref() == Some("webvtt");
    let said = |one: &&Value| text(one, "Source").as_deref() != Some("MT");
    let files: Vec<&Value> = files.iter().filter(ours).collect();
    let file = files
        .iter()
        .copied()
        .find(said)
        .or(files.first().copied())?;
    // It is on a host for files, such as v16-webapp.tiktokcdn-eu.com.
    let url = Url::parse(&text(file, "Url")?).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let about = Record::default()
        .with("author", video.pointer("/author/uniqueId").cloned())
        .with("length", video.pointer("/video/duration").and_then(clock))
        .with("language", text(file, "LanguageCodeName"))
        .with("url", tiktok_link(&video));
    Some((url, about))
}

/// What comes after the mark that a file of captions begins with.
fn vtt(file: &str) -> Option<&str> {
    file.trim_start_matches('\u{feff}').strip_prefix("WEBVTT")
}

/// What is said in a video, from its file of captions.
///
/// A caption is a line with its times and then its words, and an empty line
/// ends it. What has no times, such as a note, is not said in the video.
fn captions(file: &str) -> Option<Record> {
    let mut said: Vec<(u64, String)> = Vec::new();
    let mut open = false;
    for line in vtt(file)?.lines() {
        if let Some((from, _)) = line.split_once("-->") {
            let from = from.trim().split(['.', ',']).next().unwrap_or_default();
            said.push((since(from), String::new()));
            open = true;
        } else if line.trim().is_empty() {
            open = false;
        } else if let Some((_, words)) = said.last_mut().filter(|_| open) {
            words.push(' ');
            words.push_str(&plain(line, false));
        }
    }
    let text = spoken(said.iter().map(|(at, words)| (*at, words.as_str())))?;
    Some(Record::default().with("text", Some(text)))
}

/// TikTok's page for one video, or for one post of pictures.
fn tiktok_video(page: &str) -> Option<Record> {
    let video = tiktok_item(page)?;
    let of = |path: &str| video.pointer(path).cloned();
    let text = |path: &str| video.pointer(path).and_then(Value::as_str);
    let count = |name: &str| {
        let under = |part: &str| number(video.get(part)?.get(name));
        under("statsV2").or_else(|| under("stats"))
    };
    // A sound is often called no more than "original sound".
    let sound = text("/music/title").map(|title| match text("/music/authorName") {
        Some(by) if !title.contains(by) => format!("{title} by {by}"),
        _ => title.to_string(),
    });
    let pictures = video.pointer("/imagePost/images").and_then(Value::as_array);
    Some(
        Record::default()
            .with("title", of("/imagePost/title"))
            .with("author", text("/author/uniqueId"))
            .with("name", of("/author/nickname"))
            .with("verified", of("/author/verified"))
            .with("posted", seconds(number(video.get("createTime")).as_ref()))
            .with("pictures", pictures.map(Vec::len))
            .with("length", video.pointer("/video/duration").and_then(clock))
            .with("sound", sound)
            .with("plays", count("playCount"))
            .with("likes", count("diggCount"))
            .with("comments", count("commentCount"))
            .with("shares", count("shareCount"))
            .with("saves", count("collectCount"))
            .with("url", tiktok_link(&video))
            .with("text", of("/desc")),
    )
}

/// What Instagram shows for a hashtag to a visitor without an account.
fn instagram_tag(page: &str, most: usize) -> Option<Vec<Record>> {
    let shown = data(page, "\"xig_logged_out_popular_search_media_info\":")?;
    let reels = shown.get("edges")?.as_array()?.iter();
    Some(
        reels
            .filter_map(|edge| edge.get("node"))
            .take(most)
            .map(|reel| {
                let code = reel.get("code").and_then(Value::as_str);
                Record::default()
                    .with("author", reel.pointer("/user/username").cloned())
                    .with("plays", number(reel.get("play_count")))
                    .with(
                        "url",
                        code.map(|code| format!("https://www.instagram.com/reel/{code}/")),
                    )
                    .with("text", reel.pointer("/caption/text").cloned())
                    .linked()
            })
            .collect(),
    )
}

/// Instagram's embed page for a profile.
fn instagram_profile(page: &str, most: usize) -> Option<Vec<Record>> {
    let state = data(page, "\"contextJSON\":")?;
    let of = |path: &str| state.pointer(path).cloned();
    let handle = state.pointer("/context/username")?.as_str()?;
    let head = Record::default()
        .with("name", of("/context/full_name"))
        .with("handle", Some(handle))
        .with("verified", of("/context/is_verified"))
        .with(
            "followers",
            number(state.pointer("/context/followers_count")),
        )
        .with("posts", number(state.pointer("/context/posts_count")))
        .with("url", Some(format!("https://www.instagram.com/{handle}/")));
    let posts = state
        .pointer("/context/graphql_media")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|post| post.get("shortcode_media"))
        .take(most)
        .map(|post| {
            let code = post.get("shortcode").and_then(Value::as_str);
            let video = post.get("is_video").and_then(Value::as_bool) == Some(true);
            Record::default()
                .with("posted", seconds(post.get("taken_at_timestamp")))
                .with("kind", video.then_some("video"))
                .with("likes", number(post.pointer("/edge_liked_by/count")))
                .with(
                    "comments",
                    number(post.pointer("/edge_media_to_comment/count")),
                )
                .with(
                    "url",
                    code.map(|code| format!("https://www.instagram.com/p/{code}/")),
                )
                .with(
                    "text",
                    post.pointer("/edge_media_to_caption/edges/0/node/text")
                        .cloned(),
                )
                .linked()
        });
    Some(std::iter::once(head).chain(posts).collect())
}

/// Instagram's embed page for one post, a reel among them.
fn instagram_post(page: &str) -> Option<Record> {
    let words = |part: &str| plain(part, false);
    let proof = inner(page, "class=\"SocialProof\"");
    let caption = inner(page, "class=\"Caption\"");
    // Not every post has a caption. Its author is above the picture as well.
    let author = match caption {
        Some(caption) => inner(caption, "class=\"CaptionUsername\""),
        None => proof.and_then(|_| inner(page, "class=\"UsernameText\"")),
    };
    // The author's name opens the caption, and the way to the comments ends it.
    let said = caption.map(|caption| {
        let said = caption
            .split_once("<div class=\"CaptionComments\"")
            .map_or(caption, |(said, _)| said);
        said.split_once("</a>").map_or(said, |(_, said)| said)
    });
    let comments = caption.and_then(|caption| inner(caption, "class=\"CaptionCommentsExpand\""));
    // Some posts say who liked them there, and not how many did.
    let likes = proof
        .map(words)
        .filter(|likes| likes.starts_with(|letter: char| letter.is_ascii_digit()));
    (caption.is_some() || proof.is_some()).then(|| {
        Record::default()
            .with("author", author.map(words))
            .with("likes", likes.and_then(|text| digits(&text)))
            .with("comments", comments.and_then(|text| digits(&words(text))))
            .with(
                "url",
                proof
                    .and_then(|text| attr(text, "href"))
                    .map(|link| bare(&link)),
            )
            .with("text", said.map(words))
    })
}

/// What LinkedIn states about a page for search engines.
///
/// LinkedIn can answer a link with another page, such as the company's when a
/// job has closed. So each reader takes the one kind of thing it was asked
/// for, and a page without it holds no answer.
fn linkedin(page: &str) -> Vec<Value> {
    every(page, "<script type=\"application/ld+json\">")
        .flat_map(|mut one| match one.get_mut("@graph").map(Value::take) {
            Some(Value::Array(parts)) => parts,
            _ => vec![one],
        })
        .collect()
}

fn linkedin_first<'a>(stated: &'a [Value], kind: &str) -> Option<&'a Value> {
    stated
        .iter()
        .find(|one| one.get("@type").and_then(Value::as_str) == Some(kind))
}

/// A person or a company, and what they posted last.
fn linkedin_owner(page: &str, kind: &str, most: usize) -> Option<Vec<Record>> {
    let stated = linkedin(page);
    let who = linkedin_first(&stated, kind)?;
    let mut posts: Vec<(String, &Value)> = stated
        .iter()
        .filter_map(|one| Some((stamp(one.get("datePublished")?.as_str()?), one)))
        .collect();
    // The page states them by kind, articles first, however old those are.
    posts.sort_by(|(a, _), (b, _)| b.cmp(a));
    let owner = who.get("name");
    let posts = posts
        .into_iter()
        .take(most)
        .map(|(_, post)| linkedin_words(post, owner).linked());
    Some(
        std::iter::once(linkedin_about(page, who))
            .chain(posts)
            .collect(),
    )
}

/// A post or an article, and its first comments. The page of a person or a
/// company states posts as well, and none of those is the one asked for.
fn linkedin_post(page: &str, most: usize) -> Option<Vec<Record>> {
    let stated = linkedin(page);
    let owned = ["Person", "Organization"]
        .iter()
        .any(|kind| linkedin_first(&stated, kind).is_some());
    let mut posts = stated
        .iter()
        .filter(|one| !owned && one.get("datePublished").is_some());
    let post = posts.next()?;
    let comments = post.get("comment").and_then(Value::as_array);
    let comments = comments.into_iter().flatten().take(most);
    Some(
        std::iter::once(post)
            .chain(comments)
            .map(|one| linkedin_words(one, None))
            .collect(),
    )
}

fn linkedin_jobs(page: &str, most: usize) -> Option<Vec<Record>> {
    let stated = linkedin(page);
    let jobs = linkedin_first(&stated, "ItemList")?.get("itemListElement")?;
    let jobs = jobs.as_array()?.iter().take(most);
    Some(jobs.map(|job| linkedin_listed(page, job)).collect())
}

fn linkedin_job(page: &str) -> Option<Record> {
    let stated = linkedin(page);
    let job = linkedin_first(&stated, "JobPosting")?;
    // One job can be open in several places.
    let places: Vec<String> = job
        .get("jobLocation")
        .map_or(&[][..], several)
        .iter()
        .map(linkedin_place)
        .filter(|place| !place.is_empty())
        .collect();
    let kind = named(job.get("employmentType"));
    Some(
        Record::default()
            .with("title", said(job.get("title")))
            .with("company", said(job.pointer("/hiringOrganization/name")))
            .with("place", Some(places.join("; ")))
            .with(
                "kind",
                kind.map(|kind| kind.to_lowercase().replace('_', " ")),
            )
            .with("industry", said(job.get("industry")))
            .with("posted", said(job.get("datePosted")).map(|at| stamp(&at)))
            .with("closes", said(job.get("validThrough")).map(|at| stamp(&at)))
            .with(
                "text",
                said(job.get("description")).map(|text| plain(&text, false)),
            ),
    )
}

/// Where a job, a person or a company is, from its town to its country.
fn linkedin_place(at: &Value) -> String {
    let parts = ["addressLocality", "addressRegion", "addressCountry"];
    let parts: Vec<String> = parts
        .iter()
        .filter_map(|part| said(at.get("address")?.get(*part)))
        .collect();
    parts.join(", ")
}

/// One job of a search. The statement leaves out when it was posted, which is
/// on its card in the page.
fn linkedin_listed(page: &str, job: &Value) -> Record {
    let url = said(job.get("url"));
    let posted = url
        .as_deref()
        .and_then(|url| url.rsplit('-').next())
        .and_then(|id| page.split_once(&format!("jobPosting:{id}\"")))
        .and_then(|(_, card)| card.split("jobPosting:").next())
        .and_then(|card| attr(card, "datetime"));
    Record::default()
        .with("title", said(job.get("name")))
        .with("company", said(job.get("disambiguatingDescription")))
        .with("place", said(job.get("description")))
        .with("posted", posted)
        .with("url", url)
}

fn linkedin_about(page: &str, who: &Value) -> Record {
    // A company's followers are only in the line for search results.
    let followers = || {
        let (before, _) = page.split_once(" followers on LinkedIn")?;
        digits(before.rsplit(' ').next()?)
    };
    let text = said(who.get("description")).map(|text| text.replace("<br>", "\n"));
    let place = ["addressLocality", "addressRegion"];
    let place: Vec<String> = place
        .iter()
        .filter_map(|part| said(who.get("address")?.get(*part)))
        .collect();
    Record::default()
        .with("name", said(who.get("name")))
        .with("titles", named(who.get("jobTitle")))
        .with("works_at", named(who.get("worksFor")))
        .with("past", named(who.get("alumniOf")))
        .with("slogan", said(who.get("slogan")))
        .with("place", Some(place.join(", ")))
        .with("staff", number(who.pointer("/numberOfEmployees/value")))
        .with("followers", counted(who, "FollowAction").or_else(followers))
        .with(
            "website",
            said(who.get("sameAs")).filter(|link| !link.contains("linkedin.com")),
        )
        .with("url", said(who.get("url")))
        .with("text", text)
}

/// A post, an article or a comment. The owner of the page it was found on is
/// not repeated on each one.
fn linkedin_words(post: &Value, owner: Option<&Value>) -> Record {
    let of = |names: &[&str]| names.iter().find_map(|name| said(post.get(*name)));
    let author = post.get("author").or_else(|| post.get("creator"));
    let author = author.and_then(|one| one.get("name"));
    // One of these is the words of the post, and another can be its first line
    // or the name of the video in it.
    let text = ["articleBody", "text", "description"]
        .iter()
        .filter_map(|name| said(post.get(*name)))
        .max_by_key(String::len);
    let video = post.get("@type").and_then(Value::as_str) == Some("VideoObject");
    let title = of(&["headline"]).filter(|title| {
        text.as_deref()
            .is_none_or(|text| !text.starts_with(title.trim_end_matches('.')))
    });
    let comments = number(post.get("commentCount"));
    Record::default()
        .with("title", title)
        .with("author", said(author.filter(|_| author != owner)))
        .with("posted", of(&["datePublished"]).map(|at| stamp(&at)))
        .with("kind", video.then_some("video"))
        .with("likes", counted(post, "LikeAction"))
        .with("comments", comments)
        .with("url", of(&["url", "@id"]))
        .with("text", text)
}

/// A string a page states, with the marks HTML writes put back.
fn said(value: Option<&Value>) -> Option<String> {
    let text = decoded(value?.as_str()?);
    let text = text.trim();
    // LinkedIn stars out what it shows to members only.
    let hidden = text.chars().all(|letter| matches!(letter, '*' | ' '));
    (!hidden).then(|| text.to_string())
}

/// The names in a list of things, or the one there is.
fn named(value: Option<&Value>) -> Option<String> {
    let names: Vec<String> = several(value?)
        .iter()
        .filter_map(|one| said(one.get("name").or(Some(one))))
        .collect();
    Some(names.join(", "))
}

/// What is in a list, or the one thing there is.
fn several(value: &Value) -> &[Value] {
    match value {
        Value::Array(list) => list,
        single => std::slice::from_ref(single),
    }
}

/// How often people did this to a thing, such as `LikeAction`.
fn counted(of: &Value, action: &str) -> Option<Value> {
    several(of.get("interactionStatistic")?)
        .iter()
        .find(|count| {
            let kind = count.get("interactionType").and_then(Value::as_str);
            kind.is_some_and(|kind| kind.ends_with(action))
        })
        .and_then(|count| number(count.get("userInteractionCount")))
}

/// Facebook's plugin for a page.
fn facebook_page(page: &str, most: usize) -> Option<Vec<Record>> {
    let shown = data(page, "\"props\":")?;
    let of = |name: &str| shown.get(name).cloned();
    shown.get("pageName")?;
    let url = shown.get("pageURL").and_then(Value::as_str).map(|url| {
        url.trim_end_matches("ref=embed_page")
            .trim_end_matches(['?', '&'])
    });
    let head = Record::default()
        .with("name", of("pageName"))
        .with("category", of("pageCategory"))
        .with("verified", of("isVerified"))
        .with("followers", of("followerCountFormatted"))
        .with("url", url)
        .with("text", of("pageDescription"));
    let posts = shown
        .get("timelinePosts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(most)
        .map(|post| {
            let kind = post
                .get("attachmentType")
                .and_then(Value::as_str)
                .filter(|kind| *kind != "none");
            Record::default()
                .with("posted", seconds(post.get("createdTime")))
                .with("kind", kind)
                .with("reactions", number(post.get("reactionCount")))
                .with("comments", number(post.get("commentCount")))
                .with("shares", number(post.get("shareCount")))
                .with("link_title", post.get("linkTitle").cloned())
                .with("text", post.get("message").cloned())
                .with(
                    "shared_from",
                    post.pointer("/attachedStory/actorName").cloned(),
                )
                .with(
                    "shared_text",
                    post.pointer("/attachedStory/message").cloned(),
                )
        });
    Some(std::iter::once(head).chain(posts).collect())
}

/// Facebook's plugin for one post.
fn facebook_post(page: &str) -> Option<Record> {
    let message = inner(page, "data-testid=\"post_message\"");
    // The picture beside the post is described by its author's name.
    let author = page
        .split_once("\" role=\"img\"")
        .and_then(|(before, _)| before.rsplit_once(" aria-label=\""))
        .map(|(_, name)| decoded(name));
    let posted = attr(page, "data-utime")
        .and_then(|at| at.parse().ok())
        .and_then(moment);
    // A picture can be posted without a word, and still has its time.
    let post = message.is_some() || posted.is_some();
    let text = message.map(|text| plain(&without(text, "class=\"text_exposed_hide\""), true));
    post.then(|| {
        Record::default()
            .with("author", author)
            .with("posted", posted)
            .with("text", text)
    })
}

/// Whether a page of Facebook's is a group's, and not that of one post in it.
pub fn facebook_is_group(page: &str) -> bool {
    let header = data(page, "\"profile_header_renderer\":");
    header.is_some_and(|header| header.get("group").is_some())
}

/// Facebook's page for a public group, or for one post in a group.
///
/// The group's page states the group, its newest post and the posts it
/// features. The page of a post states that post with its first comments, and
/// not the group.
fn facebook_group(page: &str, most: usize) -> Vec<Record> {
    // The page comes in pieces, each in a script of its own.
    let pieces: Vec<Value> = page
        .split("<script type=\"application/json\"")
        .filter(|piece| piece.contains("\"creation_time\":"))
        .take(TRIES)
        .filter_map(|piece| value(piece.split_once('>')?.1))
        .collect();
    let mut drawn = Vec::new();
    for piece in &pieces {
        under(piece, &["comet_sections"], &mut drawn);
    }
    // One post can be in two of the pieces.
    let mut stories: Vec<Story> = Vec::new();
    for one in drawn.iter().filter_map(|(_, parts)| facebook_story(parts)) {
        if stories.iter().all(|known| known.url != one.url) {
            stories.push(one);
        }
    }
    stories.sort_by_key(|one| std::cmp::Reverse(one.made));
    let header = data(page, "\"profile_header_renderer\":");
    let Some(group) = header.as_ref().and_then(|header| header.get("group")) else {
        let comments = stories.first().into_iter().flat_map(|one| one.comments());
        return stories
            .iter()
            .take(1)
            .map(Story::record)
            .chain(comments.take(most))
            .collect();
    };
    let about = every(page, "\"description_with_entities\":")
        .find_map(|one| Some(one.get("text")?.as_str()?.to_string()));
    let head = Record::default()
        .with("name", group.get("name").cloned())
        .with("kind", group.pointer("/privacy_info/title/text").cloned())
        .with(
            "members",
            group
                .pointer("/group_member_profiles/formatted_count_text")
                .and_then(Value::as_str)
                .and_then(digits),
        )
        .with("url", group.get("url").cloned())
        .with("text", about);
    let posts = stories.iter().take(most).map(|one| one.record().linked());
    std::iter::once(head).chain(posts).collect()
}

/// A post as Facebook draws it, from the pieces it is put together from.
struct Story<'a> {
    parts: &'a Value,
    url: &'a str,
    made: i64,
}

/// The post a piece of a page draws, when it is one in a group.
fn facebook_story(parts: &Value) -> Option<Story<'_>> {
    parts.pointer("/content/story")?;
    // The line under the author's name, whose first part can be another one.
    let line = parts.pointer("/context_layout/story/comet_sections/metadata")?;
    let about = line
        .as_array()?
        .iter()
        .filter_map(|part| part.get("story"))
        .find(|part| part.get("creation_time").is_some())?;
    Some(Story {
        parts,
        url: about
            .get("url")?
            .as_str()
            .filter(|url| url.contains("/groups/"))?,
        made: about.get("creation_time")?.as_i64()?,
    })
}

impl Story<'_> {
    /// Where the page keeps the reactions and the comments.
    fn answers(&self, part: &str) -> Option<&Value> {
        self.parts
            .pointer("/feedback/story/story_ufi_container/story")?
            .pointer("/feedback_context/feedback_target_with_context")?
            .get(part)?
            .get("feedback")
    }

    fn record(&self) -> Record {
        let said = |path: &str| self.parts.pointer(&format!("/content/story{path}"));
        let text = [
            "/message/text",
            "/comet_sections/message/story/message/text",
        ]
        .iter()
        .find_map(|path| said(path)?.as_str());
        let counts = self.answers("comet_ufi_summary_and_actions_renderer");
        let count = |path: &str| number(counts?.pointer(path));
        // A post that the group features keeps its picture one step further in.
        let media = [
            "/attachments/0/media/__typename",
            "/attachments/0/style_type_renderer/attachment/media/__typename",
        ]
        .iter()
        .find_map(|path| said(path)?.as_str());
        let kind = match media {
            Some("Photo") => Some("photo"),
            Some("Video") => Some("video"),
            _ => None,
        };
        let author = self.parts.pointer("/context_layout/story/actors/0/name");
        Record::default()
            .with("author", author.cloned())
            .with("posted", moment(self.made))
            .with("kind", kind)
            .with("reactions", count("/reaction_count/count"))
            .with(
                "comments",
                count("/comment_rendering_instance/comments/total_count"),
            )
            .with("shares", count("/share_count/count"))
            .with("url", Some(self.url))
            .with("text", text)
    }

    fn comments(&self) -> impl Iterator<Item = Record> + '_ {
        self.answers("comment_list_renderer")
            .and_then(|list| {
                list.pointer("/comment_rendering_instance_for_feed_location/comments/edges")
            })
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|edge| edge.get("node"))
            .map(|one| {
                Record::default()
                    .with("author", one.pointer("/author/name").cloned())
                    .with("posted", seconds(one.get("created_time")))
                    .with("text", one.pointer("/body/text").cloned())
            })
    }
}

/// Hacker News: a page of stories, or one story or comment with the comments
/// under it. Both keep the order the site ranks them in.
fn hackernews(page: &str, most: usize) -> Vec<Record> {
    let (head, tree) = page
        .split_once("class=\"comment-tree\"")
        .unwrap_or((page, ""));
    let Some((_, asked)) = head.split_once("class=\"fatitem\"") else {
        return hackernews_stories(head)
            .filter_map(|part| hackernews_story(part, None))
            .take(most)
            .collect();
    };
    // A long discussion goes on in another page.
    let next = tree
        .split_once("class='morelink'")
        .and_then(|(before, _)| before.rsplit_once("<a href='"))
        .and_then(|(_, link)| link.split('\'').next())
        .map(|link| format!("https://news.ycombinator.com/{}", decoded(link)));
    let first = match hackernews_stories(asked).next() {
        Some(part) => hackernews_story(part, next),
        None => hackernews_comment(asked, None, next),
    };
    let mut above = Above::default();
    let comments = tree
        .split("class=\"athing comtr\"")
        .skip(1)
        .filter_map(|part| {
            let depth = attr(part, "indent")
                .and_then(|depth| depth.parse().ok())
                .unwrap_or(0);
            let author = hackernews_author(part).unwrap_or_else(|| "[deleted]".to_string());
            let to = above.next(depth, &author);
            hackernews_comment(part, to.as_deref(), None)
        })
        .take(most);
    first.into_iter().chain(comments).collect()
}

fn hackernews_stories(page: &str) -> impl Iterator<Item = &str> {
    page.split("class=\"athing submission\" id=\"").skip(1)
}

fn hackernews_story(part: &str, next: Option<String>) -> Option<Record> {
    let line = inner(part, "class=\"titleline\"")?;
    let comments = part
        .split_once("&nbsp;comment")
        .and_then(|(before, _)| digits(before.rsplit('>').next()?));
    Some(
        Record::default()
            .with("title", inner(line, "<a").map(|text| plain(text, false)))
            .with("author", hackernews_author(part))
            .with("posted", hackernews_time(part))
            .with("points", inner(part, "class=\"score\"").and_then(digits))
            .with("comments", comments)
            // A question leads to its own page, and not to another site.
            .with(
                "link",
                attr(line, "href").filter(|link| link.contains("://")),
            )
            .with("url", part.split('"').next().map(hackernews_link))
            .with("next_page", next)
            .with(
                "text",
                inner(part, "class=\"toptext\"").map(|text| plain(text, true)),
            ),
    )
}

/// One comment, and whose comment it answers when it is not the story.
fn hackernews_comment(part: &str, to: Option<&str>, next: Option<String>) -> Option<Record> {
    let text = inner(part, "class=\"commtext")?;
    let story = part
        .split_once("class=\"onstory\"")
        .and_then(|(_, on)| {
            attr(on, "href")?
                .strip_prefix("item?id=")
                .map(hackernews_link)
        })
        .filter(|_| to.is_none());
    Some(
        Record::default()
            .with("author", hackernews_author(part))
            .with("reply_to", to)
            .with("posted", hackernews_time(part))
            .with("story", story)
            .with("next_page", next)
            .with("text", Some(plain(text, true))),
    )
}

fn hackernews_link(id: &str) -> String {
    format!("https://news.ycombinator.com/item?id={id}")
}

fn hackernews_author(part: &str) -> Option<String> {
    inner(part, " href=\"user?id=").map(|name| plain(name, false))
}

/// When something was posted there. The page gives it in UTC and does not say
/// so.
fn hackernews_time(part: &str) -> Option<String> {
    let (_, age) = part.split_once("class=\"age\"")?;
    let at = attr(age, "title")?;
    Some(stamp(&format!("{}Z", at.split(' ').next()?)))
}

/// A note on Xiaohongshu.
fn xiaohongshu_note(page: &str) -> Option<Record> {
    let notes = data(page, "\"noteDetailMap\":")?;
    let note = notes
        .as_object()?
        .values()
        .filter_map(|one| one.get("note"))
        .find(|note| note.get("noteId").is_some())?;
    let count = |name: &str| number(note.pointer(&format!("/interactInfo/{name}")));
    let text = note
        .get("desc")
        .and_then(Value::as_str)
        .map(|text| text.replace("[\u{8bdd}\u{9898}]#", ""));
    Some(
        Record::default()
            .with("title", note.get("title").cloned())
            .with("author", note.pointer("/user/nickname").cloned())
            .with("posted", seconds(note.get("time")))
            .with("place", note.get("ipLocation").cloned())
            .with("likes", count("likedCount"))
            .with("saves", count("collectedCount"))
            .with("shares", count("shareCount"))
            .with("comments", count("commentCount"))
            .with("text", text),
    )
}

/// A person on Xiaohongshu, with the titles of their notes.
fn xiaohongshu_profile(page: &str, most: usize) -> Option<Vec<Record>> {
    let who = data(page, "\"userPageData\":")?;
    let of = |path: &str| who.pointer(path).cloned();
    who.pointer("/basicInfo/nickname")?;
    let count = |kind: &str| {
        who.get("interactions")?
            .as_array()?
            .iter()
            .find(|one| one.get("type").and_then(Value::as_str) == Some(kind))?
            .get("count")
            .cloned()
    };
    let head = Record::default()
        .with("name", of("/basicInfo/nickname"))
        .with("handle", of("/basicInfo/redId"))
        .with("place", of("/basicInfo/ipLocation"))
        .with("followers", count("fans"))
        .with("likes_and_saves", count("interaction"))
        .with("text", of("/basicInfo/desc"));
    let pages = data(page, "\"notes\":").unwrap_or_default();
    let notes = pages
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|one| one.get("noteCard"))
        .take(most)
        .map(|note| {
            Record::default()
                .with("title", note.get("displayTitle").cloned())
                .with("posted", seconds(note.get("time")))
                .with("likes", number(note.pointer("/interactInfo/likedCount")))
        });
    Some(std::iter::once(head).chain(notes).collect())
}

/// What a YouTube video is, from the page that plays it.
fn youtube_video(page: &str) -> Option<Record> {
    let player = data(page, "ytInitialPlayerResponse = ").unwrap_or_default();
    if player.pointer("/videoDetails/title").is_some() {
        let of = |name: &str| player.pointer(&format!("/videoDetails/{name}"));
        let about = |name: &str| {
            let path = format!("/microformat/playerMicroformatRenderer/{name}");
            player.pointer(&path).cloned()
        };
        return Some(
            Record::default()
                .with("title", of("title").cloned())
                .with("channel", of("author").cloned())
                .with(
                    "posted",
                    about("publishDate").and_then(|at| at.as_str().map(stamp)),
                )
                .with("live", about("liveBroadcastDetails/isLiveNow"))
                .with("length", of("lengthSeconds").and_then(clock))
                .with("views", number(of("viewCount")))
                .with("url", of("videoId").and_then(watch))
                .with("text", of("shortDescription").cloned()),
        );
    }
    // YouTube holds the player back from some visitors and still sends the
    // page around it, which says the same things.
    let shown = data(page, "ytInitialData = ")?;
    let mut parts = Vec::new();
    under(
        shown.get("contents")?,
        &["videoPrimaryInfoRenderer", "videoSecondaryInfoRenderer"],
        &mut parts,
    );
    let of = |path: &str| parts.iter().find_map(|(_, part)| part.pointer(path));
    let title = words(of("/title"))?;
    let views = of("/viewCount/videoViewCountRenderer/originalViewCount");
    Some(
        Record::default()
            .with("title", Some(title))
            .with("channel", words(of("/owner/videoOwnerRenderer/title")))
            .with("posted", words(of("/dateText")).map(|date| day(&date)))
            .with("views", number(views))
            .with(
                "url",
                shown
                    .pointer("/currentVideoEndpoint/watchEndpoint/videoId")
                    .and_then(watch),
            )
            .with("text", words(of("/attributedDescription"))),
    )
}

/// What `youtube_transcript.js` left on the page it ran in.
fn transcript(page: &str) -> Option<Value> {
    value(&decoded(inner(page, "id=\"transcript\"")?))
}

/// The seconds that a time such as 1:02:03 stands for.
fn since(written: &str) -> u64 {
    written.split(':').fold(0, |sum: u64, part| {
        sum.saturating_mul(60)
            .saturating_add(part.parse().unwrap_or_default())
    })
}

/// What is said in a video, as text that gives the time now and then.
///
/// A site keeps a line for each few words. A time on every one of them would
/// cost an agent more than the words do.
fn spoken<'a>(lines: impl Iterator<Item = (u64, &'a str)>) -> Option<String> {
    let mut text = String::new();
    let mut from = 0;
    for (now, words) in lines.filter(|(_, words)| !words.trim().is_empty()) {
        let gone = now.saturating_sub(from);
        let whole = text.ends_with(['.', '?', '!', '"']);
        if text.is_empty() || gone >= STRETCH * 2 || (gone >= STRETCH && whole) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&time(now));
            from = now;
        }
        for word in words.split_whitespace() {
            text.push(' ');
            text.push_str(word);
        }
    }
    (!text.is_empty()).then_some(text)
}

/// What is said in a video on YouTube.
fn youtube_transcript(page: &str) -> Option<Record> {
    let said = transcript(page)?;
    let lines = said.get("lines")?.as_array()?.iter().filter_map(|line| {
        let part = |at: usize| line.get(at).and_then(Value::as_str);
        Some((since(part(0)?), part(1)?))
    });
    let text = spoken(lines)?;
    Some(
        Record::default()
            .with("url", said.get("id").and_then(watch))
            .with("text", Some(text)),
    )
}

/// The videos in a YouTube search, channel or playlist.
fn youtube_videos(page: &str, most: usize) -> Option<Vec<Record>> {
    let shown = data(page, "ytInitialData = ")?;
    let shown = shown.get("contents")?;
    // The table asks for these pages in UTC. A page loaded any other way has the
    // zone of its visitor.
    let utc = page.contains(r#""timeZone":"UTC""#);
    // The page a phone gets shows a course or an album as any other playlist.
    // The channel's tab it is under tells which it is.
    let open = tabs_in(shown).into_iter().find(|(_, open)| *open);
    let plain = match open.as_ref().map(|(name, _)| name.as_str()) {
        Some("courses") => "course",
        Some("releases") => "album",
        Some("shows") => "show",
        Some("podcasts") => "podcast",
        _ => "playlist",
    };
    let list = |names: &[&str]| -> Vec<Record> {
        let mut found = Vec::new();
        under(shown, names, &mut found);
        found
            .into_iter()
            .filter_map(|(kind, one)| match kind {
                "lockupViewModel" => youtube_card(one, plain, utc),
                "compactPlaylistRenderer" | "playlistRenderer" => youtube_playlist(one, plain),
                "gridShowRenderer" => youtube_playlist(one, "show"),
                "shortsLockupViewModel" => youtube_short(one),
                _ => youtube_entry(one),
            })
            .take(most)
            .collect()
    };
    let videos = list(&[
        "videoRenderer",
        "videoWithContextRenderer",
        "gridVideoRenderer",
        "playlistVideoRenderer",
        "compactVideoRenderer",
        "compactPlaylistRenderer",
        "playlistRenderer",
        "gridShowRenderer",
        "lockupViewModel",
    ]);
    // Next to videos, shorts are an aside. On a page of their own they are the
    // list.
    Some(if videos.is_empty() {
        list(&["shortsLockupViewModel"])
    } else {
        videos
    })
}

/// The lists a YouTube channel has, by the end of each one's address, and
/// whether it is the one on the page.
pub fn youtube_tabs(page: &str) -> Vec<(String, bool)> {
    let shown = data(page, "ytInitialData = ").unwrap_or_default();
    shown.get("contents").map(tabs_in).unwrap_or_default()
}

fn tabs_in(contents: &Value) -> Vec<(String, bool)> {
    let mut tabs = Vec::new();
    under(
        contents,
        &["tabRenderer", "expandableTabRenderer"],
        &mut tabs,
    );
    tabs.into_iter()
        .filter_map(|(_, tab)| {
            let address = tab.pointer("/endpoint/commandMetadata/webCommandMetadata/url")?;
            let name = address.as_str()?.rsplit('/').next()?;
            Some((name.to_owned(), tab["selected"] == true))
        })
        .collect()
}

/// A playlist as YouTube lists one on a narrow screen, or a course, an album or
/// a show on a wide one.
fn youtube_playlist(one: &Value, kind: &str) -> Option<Record> {
    let id = one
        .get("playlistId")
        .or_else(|| one.pointer("/navigationEndpoint/browseEndpoint/browseId"))?
        .as_str()?;
    let id = id.strip_prefix("VL").unwrap_or(id);
    // The strip over the picture counts what is in it, as in "10 lessons", and
    // its icon tells a course and an album from a playlist.
    let mut strips = Vec::new();
    under(one, &["thumbnailOverlayBottomPanelRenderer"], &mut strips);
    let strip = strips.first().map(|(_, strip)| *strip);
    let kind = match strip.and_then(|strip| strip.pointer("/icon/iconType")?.as_str()) {
        Some("COURSE") => "course",
        Some("MUSIC") => "album",
        _ => kind,
    };
    let count = one.get("videoCount").and_then(Value::as_str);
    let count = count.map(|count| format!("{count} video{}", if count == "1" { "" } else { "s" }));
    let count = words(strip.and_then(|strip| strip.get("text")))
        .or_else(|| words(one.get("videoCountText")))
        .or(count);
    // An album can have more than one name on it. What kind of list it is comes
    // after them, behind a dot.
    let names = one
        .pointer("/shortBylineText/runs")
        .and_then(Value::as_array);
    let names = names.map(|runs| {
        let names = runs.iter().filter_map(|run| run.get("text")?.as_str());
        names
            .take_while(|name| name.trim() != "\u{b7}")
            .collect::<String>()
    });
    Some(
        Record::default()
            .with("title", Some(words(one.get("title"))?))
            .with("channel", names)
            .with("kind", Some(kind))
            .with("length", count)
            .with(
                "url",
                Some(format!("https://www.youtube.com/playlist?list={id}")),
            ),
    )
}

/// One of YouTube's short videos, as a list of them shows it.
fn youtube_short(one: &Value) -> Option<Record> {
    let said = |path: &str| one.pointer(path)?.as_str();
    let views = said("/overlayMetadata/secondRow/metadataParts/0/text/content")
        .or_else(|| said("/overlayMetadata/secondaryText/content"));
    let id = one.pointer("/onTap/innertubeCommand/reelWatchEndpoint/videoId");
    // Under a hashtag the title is only in what a screen reader says, before the
    // views.
    let label = || Some(said("/accessibilityText")?.rsplit_once(", ")?.0);
    let title = said("/overlayMetadata/primaryText/content").or_else(label)?;
    Some(
        Record::default()
            .with("title", Some(title))
            .with("kind", Some("short"))
            .with("views", views.and_then(views_in))
            .with("url", Some(id.and_then(watch)?)),
    )
}

/// A video as YouTube has long listed one, on a wide screen or a narrow one.
fn youtube_entry(one: &Value) -> Option<Record> {
    let pick = |names: &[&str]| names.iter().find_map(|name| words(one.get(*name)));
    let views = pick(&["viewCountText", "shortViewCountText"]);
    let starts = one.pointer("/upcomingEventData/startTime");
    let mut marks = Vec::new();
    under(one, &["thumbnailOverlayTimeStatusRenderer"], &mut marks);
    let live = marks.iter().any(|(_, mark)| mark["style"] == "LIVE");
    Some(
        Record::default()
            .with("title", Some(pick(&["title", "headline"])?))
            .with(
                "channel",
                pick(&["ownerText", "longBylineText", "shortBylineText"]),
            )
            .with("live", Some(live))
            .with("length", pick(&["lengthText"]))
            .with("views", views.and_then(|text| views_in(&text)))
            .with("age", pick(&["publishedTimeText"]))
            .with(
                "starts",
                starts.and_then(|at| moment(at.as_str()?.parse().ok()?)),
            )
            .with("url", Some(one.get("videoId").and_then(watch)?))
            .with(
                "text",
                words(one.pointer("/detailedMetadataSnippets/0/snippetText")),
            ),
    )
}

/// A time as YouTube writes it for a visitor in UTC, such as "1/6/27, 4:00 AM".
fn utc_time(written: &str) -> Option<String> {
    let (date, time) = written.split_once(", ")?;
    let (clock, half) = time.split_once(char::is_whitespace)?;
    let mut numbers = date.split('/').chain(clock.split(':'));
    let mut next = || numbers.next()?.parse::<u8>().ok();
    let (month, day, year, hour, minute) = (next()?, next()?, next()?, next()?, next()?);
    let later = match half {
        "AM" => 0,
        "PM" => 12,
        _ => return None,
    };
    let real = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && (1..=12).contains(&hour)
        && minute < 60;
    let hour = hour % 12 + later;
    real.then(|| format!("20{year:02}-{month:02}-{day:02}T{hour:02}:{minute:02}:00Z"))
}

/// The card YouTube lists videos, playlists and courses with. `plain` is what a
/// playlist is called where this one is listed.
fn youtube_card(one: &Value, plain: &str, utc: bool) -> Option<Record> {
    let about = one.pointer("/metadata/lockupMetadataViewModel")?;
    let mut rows: Vec<Vec<&str>> = about
        .pointer("/metadata/contentMetadataViewModel/metadataRows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("metadataParts")?.as_array())
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.pointer("/text/content")?.as_str())
                .collect()
        })
        .filter(|row: &Vec<&str>| !row.is_empty())
        .collect();
    let kind = one.get("contentType")?.as_str()?.rsplit('_').next()?;
    let title = Record::default().with("title", words(about.get("title")));
    let mut badges = Vec::new();
    under(one, &["thumbnailBadgeViewModel"], &mut badges);
    let badge = |name: &str| {
        badges
            .iter()
            .filter_map(|(_, badge)| badge.get(name)?.as_str())
            .collect::<Vec<_>>()
    };
    if kind != "VIDEO" {
        let id = one.get("contentId")?.as_str()?;
        // The name of a channel leads to it. On the channel's own page there is
        // an episode in its place, or what kind of list this is.
        let first = "/metadata/contentMetadataViewModel/metadataRows/0/metadataParts/0/text";
        let first = about.pointer(first);
        let to = "/commandRuns/0/onTap/innertubeCommand/browseEndpoint/browseId";
        let to = first.and_then(|text| text.pointer(to)?.as_str());
        let channel = first
            .filter(|_| to.is_some_and(|id| id.starts_with("UC")))
            .and_then(|text| text.get("content")?.as_str())
            .filter(|name| !name.eq_ignore_ascii_case(kind));
        let kind = match kind {
            "PLAYLIST" => plain.to_owned(),
            kind => kind.to_ascii_lowercase(),
        };
        return Some(
            title
                .with("channel", channel)
                .with("kind", Some(kind))
                .with("length", badge("text").first().copied())
                .with(
                    "url",
                    Some(format!("https://www.youtube.com/playlist?list={id}")),
                ),
        );
    }
    // The last row ends in the views and the age. One that is live has no age,
    // and one that is still to come has its start there. A list that mixes
    // channels puts the channel's name before them, in a row of its own or in
    // the same one.
    let mut facts = rows.pop().unwrap_or_default();
    let starts = facts.last().and_then(|line| {
        let words = ["Scheduled for ", "Premieres "];
        words.iter().find_map(|word| line.strip_prefix(word))
    });
    let age = if facts.len() > 1 || starts.is_some() {
        facts.pop()
    } else {
        None
    };
    let views = facts.pop();
    let channel = rows.iter().flatten().chain(&facts).next().copied();
    // On a page in another zone it would be read as a time it is not.
    let at = starts.filter(|_| utc);
    let at = at.map(|at| utc_time(at).unwrap_or_else(|| at.to_owned()));
    let live = badge("badgeStyle")
        .iter()
        .any(|style| style.ends_with("_LIVE"));
    // Another badge can say 4K.
    let length = badge("text").into_iter().find(|text| text.contains(':'));
    Some(
        title
            .with("channel", channel)
            .with("live", Some(live))
            .with("length", length)
            .with("views", views.and_then(views_in))
            .with("age", age.filter(|_| starts.is_none()))
            .with("starts", at)
            .with("url", Some(one.get("contentId").and_then(watch)?)),
    )
}

/// How often a video was seen, from a line such as "534,407 views".
fn views_in(text: &str) -> Option<Value> {
    let count = text.trim_end_matches(" views").trim_end_matches(" view");
    let count = if count == "No" { "0" } else { count };
    number(Some(&Value::from(count)))
}

/// The address a video plays at.
fn watch(id: &Value) -> Option<String> {
    Some(format!("https://www.youtube.com/watch?v={}", id.as_str()?))
}

/// YouTube's text, which comes in one piece or as a run of pieces.
fn words(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let whole = ["simpleText", "content"]
        .iter()
        .find_map(|name| value.get(*name)?.as_str());
    if let Some(text) = whole {
        return Some(text.to_string());
    }
    let runs = value.get("runs")?.as_array()?;
    Some(
        runs.iter()
            .filter_map(|run| run.get("text")?.as_str())
            .collect(),
    )
}

/// Every value kept under one of these names, in page order. The depth is
/// bounded by the parser, which refuses data nested past 128 levels.
fn under<'a>(value: &'a Value, names: &[&str], found: &mut Vec<(&'a str, &'a Value)>) {
    match value {
        Value::Object(map) => {
            for (name, inside) in map {
                if names.contains(&name.as_str()) {
                    found.push((name, inside));
                } else {
                    under(inside, names, found);
                }
            }
        }
        Value::Array(list) => {
            for inside in list {
                under(inside, names, found);
            }
        }
        _ => {}
    }
}

/// The data a page keeps after a mark. A mark can also be an ordinary word in
/// a script, so the first place with a list or an object after it is the one.
fn data(page: &str, mark: &str) -> Option<Value> {
    every(page, mark).next()
}

/// The data after each of the first places with this mark.
fn every<'a>(page: &'a str, mark: &'a str) -> impl Iterator<Item = Value> + 'a {
    page.match_indices(mark)
        .take(TRIES)
        .filter_map(move |(at, _)| value(page.get(at + mark.len()..)?))
        .filter(|value| value.is_object() || value.is_array())
}

/// The first value in a piece of a script.
///
/// The value can be inside a string, and that string can be in single quotes
/// with its marks written as numbers.
fn value(script: &str) -> Option<Value> {
    fn strict(text: &str) -> Option<Value> {
        serde_json::Deserializer::from_str(text)
            .into_iter::<Value>()
            .next()?
            .ok()
    }
    let first = |text: &str| strict(text).or_else(|| strict(&as_json(text)));
    let script = script.trim_start();
    let found = match script.strip_prefix('\'') {
        Some(quoted) => first(&unquoted(quoted))?,
        None => first(script)?,
    };
    match found {
        Value::String(inside) => first(&inside),
        value => Some(value),
    }
}

/// What a script's single-quoted string says.
fn unquoted(script: &str) -> String {
    let mut out = String::new();
    let mut rest = script.chars();
    while let Some(next) = rest.next() {
        match next {
            '\'' => break,
            '\\' => match rest.next() {
                Some('x') => {
                    let pair: String = rest.by_ref().take(2).collect();
                    out.extend(u8::from_str_radix(&pair, 16).ok().map(char::from));
                }
                // JSON writes these the same way, so the parser reads them.
                Some('u') => out.push_str("\\u"),
                Some('n' | 'r' | 't') => out.push(' '),
                Some(escaped) => out.push(escaped),
                None => break,
            },
            _ => out.push(next),
        }
    }
    out
}

/// A script's value written the way JSON writes it.
///
/// A browser takes more than JSON allows: the word `undefined`, a control
/// character as it is, an escape that JSON does not know, and half of a
/// character, which a title cut inside an emoji ends in. One of them in one
/// title would otherwise lose the whole page. The same goes for a number that is
/// none or has no end.
fn as_json(script: &str) -> String {
    const WORDS: [&str; 3] = ["undefined", "NaN", "Infinity"];
    let mut out = String::with_capacity(script.len());
    let mut quoted = false;
    let mut rest = script;
    while let Some(at) =
        rest.find(|one: char| matches!(one, '"' | '\\' | 'u' | 'N' | 'I') || one < ' ')
    {
        out.push_str(rest.get(..at).unwrap_or_default());
        let here = rest.get(at..).unwrap_or_default();
        let word = WORDS
            .iter()
            .find(|word| !quoted && here.starts_with(**word));
        let taken = if quoted && here.starts_with('\\') {
            escape(here, &mut out)
        } else if let Some(word) = word {
            out.truncate(out.trim_end_matches('-').len());
            out.push_str("null");
            word.len()
        } else if quoted && here.starts_with(|one| one < ' ') {
            out.push(' ');
            1
        } else {
            quoted ^= here.starts_with('"');
            out.push_str(here.get(..1).unwrap_or_default());
            1
        };
        rest = here.get(taken..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// Write the escape the text opens with the way JSON does. Half of a character
/// is left out. Gives how much of the text that was.
fn escape(text: &str, out: &mut String) -> usize {
    // A character that takes two numbers has the first below 0xDC00.
    let half = |at: usize| {
        let number = text.get(at..)?.strip_prefix("\\u")?.get(..4)?;
        let number = u16::from_str_radix(number, 16).ok()?;
        (0xD800..0xE000)
            .contains(&number)
            .then_some(number < 0xDC00)
    };
    let taken = match (half(0), half(6), text.chars().nth(1)) {
        (Some(true), Some(false), _) => 12,
        (Some(_), ..) => return 6,
        (.., Some('x')) => {
            out.push_str("\\u00");
            out.push_str(text.get(2..4).unwrap_or_default());
            return 4;
        }
        (.., Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u')) => 2,
        // Any other escape is the character itself, and the end of a line is
        // none.
        (.., Some(other)) => {
            out.push(if other < ' ' { ' ' } else { other });
            return 1 + other.len_utf8();
        }
        (.., None) => return 1,
    };
    out.push_str(text.get(..taken).unwrap_or_default());
    taken
}

/// Where the first tag or comment of a text begins. A `<` with anything else
/// after it is one that somebody wrote, as in "p < 0.05".
fn opening(html: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let opens = |at: &usize| {
        let next = bytes.get(at + 1);
        next.is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, b'/' | b'!' | b'?'))
    };
    html.match_indices('<').map(|(at, _)| at).find(opens)
}

/// Whether the words that a tag has above the line are a power, as in `10<sup>6`
/// and not in `1<sup>st`. They are, where they follow what can have one.
fn is_power(before: &str, rest: &str) -> bool {
    let Some((words, end)) = rest.find('<').and_then(|at| rest.split_at_checked(at)) else {
        return false;
    };
    let words = decoded(words);
    let bare = words.strip_prefix(['+', '-', '\u{2212}']).unwrap_or(&words);
    let number = !bare.is_empty() && bare.chars().all(|one| one.is_ascii_digit());
    let letter = words.chars().count() == 1 && words.chars().all(char::is_alphabetic);
    let can = before.ends_with(|one: char| one.is_alphanumeric() || one == ')');
    end.starts_with("</sup") && can && (number || letter)
}

/// Where the tag that opens the text ends. A quoted value may hold a `>`.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    tag.bytes().position(|byte| {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
            None => return byte == b'>',
        }
        false
    })
}

/// The name in a tag, in small letters. Only what opens the tag is passed
/// over, so a run of a million `<` is not walked again from each of them.
fn tag_name(tag: &str) -> String {
    let tag = tag.strip_prefix('<').unwrap_or(tag);
    tag.strip_prefix('/')
        .unwrap_or(tag)
        .chars()
        .take_while(|letter| letter.is_ascii_alphanumeric() || *letter == '-')
        .collect::<String>()
        .to_ascii_lowercase()
}

/// What is inside the first element whose opening tag has this mark in it.
fn inner<'a>(page: &'a str, mark: &str) -> Option<&'a str> {
    let at = page.find(mark)?;
    let open = if mark.starts_with('<') {
        at
    } else {
        page.get(..at)?.rfind('<')?
    };
    let tag = page.get(open..)?;
    let name = tag_name(tag);
    if name.is_empty() {
        return None;
    }
    let body = tag.get(tag_end(tag)? + 1..)?;
    let mut depth = 1usize;
    for (at, _) in body.match_indices('<') {
        // A name is short, so this looks at a few letters of each tag.
        let here = body.get(at..)?;
        if tag_name(here) != name {
            continue;
        }
        if here.starts_with("</") {
            depth -= 1;
            if depth == 0 {
                return body.get(..at);
            }
        } else {
            depth += 1;
        }
    }
    None
}

/// Whether a page of markup has no words in it. One that was handed over before
/// it was drawn has none, and neither has one that only runs a script. Some
/// sites never close the body.
pub fn blank(page: &str) -> bool {
    inner(page, "<body")
        .or_else(|| page.get(page.find("<body")?..))
        .is_some_and(|body| plain(body, false).is_empty())
}

/// The markup without what is inside the elements that have this mark.
fn without(html: &str, mark: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(hidden) = inner(rest, mark) {
        // `inner` is a piece of `rest`, so its place in it is the distance
        // between where the two begin.
        let from = hidden.as_ptr() as usize - rest.as_ptr() as usize;
        out.push_str(rest.get(..from).unwrap_or_default());
        rest = rest.get(from + hidden.len()..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// The first value an attribute has, from here on.
fn attr(page: &str, name: &str) -> Option<String> {
    let (_, rest) = page.split_once(&format!(" {name}=\""))?;
    let (value, _) = rest.split_once('"')?;
    Some(decoded(value))
}

/// A piece of a page as text, with Markdown's marks for its headings and its
/// code. Some sites keep a readme that way.
pub fn marked(html: &str) -> String {
    let mut pieces = html.split('<');
    let mut page = pieces.next().unwrap_or_default().to_string();
    for piece in pieces {
        let Some((head, words)) = piece.split_once('>') else {
            page.push('<');
            page.push_str(piece);
            continue;
        };
        let name = tag_name(head);
        let level = name.strip_prefix('h').and_then(|level| level.parse().ok());
        let (mut before, mut after) = ("", String::new());
        match (name.as_str(), head.starts_with('/')) {
            ("pre", false) => after.push_str("```\n"),
            ("pre", true) if page.ends_with("\n</code>") => before = "```",
            ("pre", true) => before = "\n```",
            (_, false) => after.extend(level.map(|level: usize| "#".repeat(level) + " ")),
            _ => {}
        }
        page.push_str(&format!("{before}<{head}>{after}{words}"));
    }
    plain(&page, true)
}

/// Markup as text, with a line where the markup makes one.
///
/// With `links`, a link whose words do not give its address has it after them,
/// and one whose words are the start of its address has all of it.
fn plain(html: &str, links: bool) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut kept = false;
    let mut link: Option<(usize, String)> = None;
    while let Some((words, tag)) = opening(rest).and_then(|at| rest.split_at_checked(at)) {
        say(&mut out, &decoded(words), kept);
        if let Some(comment) = tag.strip_prefix("<!--") {
            rest = comment.split_once("-->").map_or("", |(_, after)| after);
            continue;
        }
        // A tag that never ends takes the rest of the page with it.
        let Some((head, after)) = tag_end(tag).and_then(|end| tag.split_at_checked(end + 1)) else {
            return out.trim().to_string();
        };
        rest = after;
        let closing = head.starts_with("</");
        match tag_name(head).as_str() {
            name @ ("script" | "style" | "svg") if !closing => {
                rest = rest
                    .split_once(&format!("</{name}"))
                    .map_or("", |(_, after)| after);
                rest = rest.split_once('>').map_or("", |(_, after)| after);
            }
            "sup" if !closing && is_power(&out, rest) => out.push('^'),
            "br" if !out.ends_with("\n\n") => out.push('\n'),
            "li" if closing => {
                // A paragraph in an entry does not set it apart from the next
                // one, and an entry with no words is not one.
                out.truncate(out.trim_end().len());
                if out == "-" || out.ends_with("\n-") {
                    out.pop();
                }
                end_line(&mut out, false);
            }
            "li" => {
                end_line(&mut out, false);
                out.push_str("- ");
            }
            "div" | "tr" => end_line(&mut out, false),
            "td" | "th" if closing => out.push(' '),
            "pre" => {
                kept = !closing;
                end_line(&mut out, true);
            }
            "p" | "ul" | "ol" | "blockquote" | "table" | "hr" | "h1" | "h2" | "h3" | "h4"
            | "h5" | "h6" => end_line(&mut out, true),
            "a" if links && !closing => {
                link = attr(head, "href")
                    .and_then(|href| target(&href))
                    .map(|href| (out.len(), href));
            }
            "a" => {
                if let Some((from, href)) = link.take() {
                    let Some(words) = out.get(from..) else {
                        continue;
                    };
                    let begun = words.strip_suffix("...");
                    if begun.is_some_and(|begun| !begun.is_empty() && href.starts_with(begun)) {
                        out.truncate(from);
                        out.push_str(&href);
                    } else if !words.contains(&href) {
                        out.push_str(&format!(" ({href})"));
                    }
                }
            }
            _ => {}
        }
    }
    say(&mut out, &decoded(rest), kept);
    out.trim().to_string()
}

/// Add words, with their spacing as it was only where the markup keeps it.
fn say(out: &mut String, words: &str, kept: bool) {
    if kept {
        out.push_str(words);
        return;
    }
    for letter in words.chars() {
        if !letter.is_whitespace() {
            out.push(letter);
        } else if !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
    }
}

/// End the line, and leave an empty one after it when asked. The mark that
/// opens a list entry stays with what follows it.
fn end_line(out: &mut String, empty: bool) {
    if out.is_empty() || out.ends_with("\n- ") || out == "- " {
        return;
    }
    out.truncate(out.trim_end_matches([' ', '\t']).len());
    let want = if empty { 2 } else { 1 };
    let have = out.bytes().rev().take_while(|byte| *byte == b'\n').count();
    for _ in have..want {
        out.push('\n');
    }
}

/// Where a link leads, when it leads somewhere worth saying.
///
/// Facebook sends each link out through a page of its own, and links the
/// names and tags in a text to pages that say no more than the words do.
fn target(href: &str) -> Option<String> {
    let url = Url::parse(href).ok()?;
    match url.host_str()? {
        "l.facebook.com" => url
            .query_pairs()
            .find(|(name, _)| name == "u")
            .map(|(_, value)| value.into_owned()),
        "www.facebook.com" => None,
        _ => matches!(url.scheme(), "http" | "https").then(|| href.to_string()),
    }
}

/// Text with the marks HTML writes by name or by number put back.
fn decoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let end = after.char_indices().take(10).find(|(_, at)| *at == ';');
        let named = end.and_then(|(end, _)| Some((entity(after.get(..end)?)?, end)));
        rest = match named {
            Some((letter, end)) => {
                out.push(letter);
                after.get(end + 1..).unwrap_or_default()
            }
            None => {
                out.push('&');
                after
            }
        };
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "hellip" => '\u{2026}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bull" => '\u{2022}',
        "middot" => '\u{b7}',
        _ => return None,
    })
}

/// The last part of an address's path.
fn last_part(address: &str) -> Option<&str> {
    address.trim_end_matches('/').rsplit('/').next()
}

/// An address without what follows its path.
fn bare(address: &str) -> String {
    address
        .split(['?', '#'])
        .next()
        .unwrap_or(address)
        .to_string()
}

/// The number in a line such as "View all 1,234 comments".
///
/// The site picks the language, and with it what goes between the thousands.
fn digits(text: &str) -> Option<Value> {
    let run = |text: &str| {
        text.find(|letter: char| !letter.is_ascii_digit())
            .unwrap_or(text.len())
    };
    let text = text.get(text.find(|letter: char| letter.is_ascii_digit())?..)?;
    let (first, mut rest) = text.split_at_checked(run(text))?;
    let mut whole = first.to_string();
    while let Some(group) = rest.strip_prefix([',', '.', ' ', '\u{a0}', '\u{202f}']) {
        if first.len() > 3 || run(group) != 3 {
            break;
        }
        let (three, after) = group.split_at_checked(3)?;
        whole.push_str(three);
        rest = after;
    }
    // "2.3M" and "12k" are not the numbers they start with.
    let part = rest
        .strip_prefix(['.', ','])
        .is_some_and(|rest| run(rest) > 0);
    if part || rest.starts_with(['K', 'k', 'M', 'm', 'B', 'b']) {
        return Some(Value::from(text.split(' ').next()?));
    }
    whole.parse::<u64>().ok().map(Value::from)
}

/// A count, whether the site wrote it as a number or as text. One below zero
/// is a site's way to hide it, or a number too large for the site itself.
fn number(value: Option<&Value>) -> Option<Value> {
    match value? {
        Value::Number(count) => count.as_u64().map(Value::from),
        Value::String(text) => match text.replace(',', "").parse::<u64>() {
            Ok(count) => Some(Value::from(count)),
            Err(_) => Some(Value::from(text.as_str())),
        },
        _ => None,
    }
}

/// The time a number stands for, when there is one.
fn seconds(value: Option<&Value>) -> Option<String> {
    moment(value?.as_i64()?)
}

/// A moment in UTC, from the seconds or the milliseconds since 1970.
fn moment(at: i64) -> Option<String> {
    // The largest number of seconds with a year of four digits.
    const LAST: i64 = 253_402_300_799;
    let at = if at > LAST { at / 1_000 } else { at };
    if !(1..=LAST).contains(&at) {
        return None;
    }
    let (days, left) = (at / 86_400, at % 86_400);
    // Days are counted from the first of March, so that a leap day ends its
    // year, in the 400-year cycles the calendar repeats in.
    let from = days + 719_468;
    let (cycle, day) = (from / 146_097, from % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let shifted = (5 * day + 2) / 153;
    let date = day - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + cycle * 400 + i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z",
        left / 3_600,
        left / 60 % 60,
        left % 60
    ))
}

/// A time as sites write one, such as 2012-08-29T20:01:36.428000+0000 or
/// 2026-12-30T07:31:20-08:00, in UTC and without the parts of a second. A date
/// alone, or a time that does not say its zone, stays as it was written.
fn stamp(text: &str) -> String {
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let read = || {
        let zone = text
            .get(19..)?
            .trim_start_matches(|letter: char| letter == '.' || letter.is_ascii_digit());
        let ahead = match zone.split_at_checked(1)? {
            ("Z", "") => 0,
            (sign @ ("+" | "-"), hours) => {
                // As in +05:30, +0530 or +05. No place is further off than 14.
                let hours: i64 = format!("{:0<4}", hours.replace(':', "")).parse().ok()?;
                if !(0..=1_400).contains(&hours) {
                    return None;
                }
                let ahead = hours / 100 * 3_600 + hours % 100 * 60;
                if sign == "-" {
                    -ahead
                } else {
                    ahead
                }
            }
            _ => return None,
        };
        // A year starts in March here, as it does in `moment`.
        let (year, month) = match (part(0, 4)?, part(5, 7)?) {
            (year, month @ 3..) => (year, month - 3),
            (year, month) => (year - 1, month + 9),
        };
        let days =
            365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + part(8, 10)?
                - 719_469;
        moment(days * 86_400 + part(11, 13)? * 3_600 + part(14, 16)? * 60 + part(17, 19)? - ahead)
    };
    read().unwrap_or_else(|| text.to_string())
}

/// "Apr 6, 2016" as 2016-04-06. Anything else stays as it was written.
fn day(text: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let read = || {
        let mut parts = text.rsplit([' ', ',']).filter(|part| !part.is_empty());
        let year: u16 = parts.next()?.parse().ok()?;
        let date: u8 = parts.next()?.parse().ok()?;
        let name = parts.next()?;
        let month = MONTHS.iter().position(|month| name.starts_with(month))? + 1;
        Some(format!("{year:04}-{month:02}-{date:02}"))
    };
    read().unwrap_or_else(|| text.to_string())
}

/// A number of seconds as a clock shows it. None at all is a site's way to say
/// that a thing has no length.
fn clock(value: &Value) -> Option<String> {
    let total = match value {
        Value::String(text) => text.parse().ok()?,
        other => other.as_u64()?,
    };
    (total > 0).then(|| time(total))
}

/// A number of seconds as a player shows it.
fn time(total: u64) -> String {
    let (hours, minutes, seconds) = (total / 3_600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;
    use serde_json::json;

    fn read(reader: Reader, page: &str) -> Vec<Value> {
        reader
            .read(page, usize::MAX)
            .iter()
            .map(Record::json)
            .collect()
    }

    #[test]
    fn a_post_on_x_has_its_author_time_and_text() {
        let page = json!({
            "url": "https://x.com/ann/status/1585841080431321088",
            "author_name": "Ann",
            "author_url": "https://x.com/ann",
            "html": "<blockquote class=\"twitter-tweet\"><p lang=\"en\" dir=\"ltr\">one &amp; two<br><br>three <a href=\"https://t.co/a\">https://t.co/a</a></p>&mdash; Ann (@ann) <a href=\"https://x.com/ann/status/1\">October 28, 2022</a></blockquote>\n",
        });
        assert_eq!(
            read(Reader::XPost, &page.to_string()),
            [json!({
                "author": "Ann",
                "handle": "ann",
                "posted": "2022-10-28T03:49:11Z",
                "url": "https://x.com/ann/status/1585841080431321088",
                "text": "one & two\n\nthree https://t.co/a",
            })]
        );
        // A post from before the numbers held a time keeps the date it shows.
        let old = page.to_string().replace("1585841080431321088", "20");
        assert_eq!(read(Reader::XPost, &old)[0]["posted"], "2022-10-28");
        assert!(read(Reader::XPost, "<html>Nothing to see here</html>").is_empty());
    }

    const REDDIT_POST: &str = r#"
        <a href="https://www.reddit.com/r/rust/?utm=1" data-testid="subreddit-name"><b class="x"> rust </b></a>
        <span>Posted by</span> <a class="y" href="https://www.reddit.com/user/ann/?utm=1">ann</a>
        <faceplate-timeago ts="2012-08-29T20:01:36.428000+0000" short></faceplate-timeago>
        <a id="embed-title" href="https://www.reddit.com/r/rust/comments/a1/a_title/?utm=1&amp;b=2"><h1>A title &amp; more</h1></a>
        <div id="t3_a1-post-rtjson-content" dir="auto"><p>First <code>x &lt; y</code>.</p><ul><li><p>one</p></li><li><p>two</p></li></ul>
        <pre>fn main() {
    go();
}</pre><div>See <a href="https://example.org/a">the docs</a> or <a href="https://example.org/b">https://example.org/b</a></div></div>
        <a data-testid="upvote" href="z"><svg><path d="M1"/></svg><faceplate-number number="1234" pretty></faceplate-number> upvotes</a>
        <a data-testid="cta" href="z"><span>View 22,709 comments</span></a>
        <b data-notes="{&quot;post&quot;:{&quot;url&quot;:&quot;https://www.reddit.com/r/rust/comments/a1/a_title/&quot;,&quot;type&quot;:&quot;multi_media&quot;},&quot;n&quot;:1}"></b>"#;

    #[test]
    fn a_reddit_post_keeps_its_facts_and_its_shape() {
        assert_eq!(
            read(Reader::RedditPost, REDDIT_POST),
            [json!({
                "title": "A title & more",
                "subreddit": "rust",
                "author": "ann",
                "posted": "2012-08-29T20:01:36Z",
                "upvotes": 1234,
                "comments": 22709,
                "url": "https://www.reddit.com/r/rust/comments/a1/a_title/",
                "text": "First x < y.\n\n- one\n- two\n\nfn main() {\n    go();\n}\n\nSee the docs (https://example.org/a) or https://example.org/b",
            })]
        );
        assert!(read(Reader::RedditPost, "<p>Not supported post</p>").is_empty());
        let (above, below) = REDDIT_POST.split_once("id=\"embed-title\"").unwrap();
        let unsigned = format!(
            "{}id=\"embed-title\"{}",
            above.replace("https://www.reddit.com/user/", "https://www.reddit.com/u/"),
            below.replace("https://example.org/a", "https://www.reddit.com/user/bob/")
        );
        let unsigned = &read(Reader::RedditPost, &unsigned)[0];
        assert!(unsigned.get("author").is_none(), "{unsigned}");

        // A link has no words of its own, so what it is and where it leads are
        // what there is to say.
        let link = REDDIT_POST
            .replace("a1-post-rtjson-content", "gone")
            .replace(
                "url&quot;:&quot;https://www.reddit.com/r/rust/comments/a1/a_title/",
                "url&quot;:&quot;https://example.org/a?b=1&amp;c=2",
            )
            .replace("multi_media", "link");
        let link = &read(Reader::RedditPost, &link)[0];
        assert_eq!(link["kind"], "link");
        assert_eq!(link["link"], "https://example.org/a?b=1&c=2");
        assert!(link.get("text").is_none());
        assert_eq!(
            link["url"],
            "https://www.reddit.com/r/rust/comments/a1/a_title/"
        );
    }

    #[test]
    fn a_reddit_comment_keeps_its_votes_below_zero() {
        let page = r#"
        <p data-notes="{&quot;embed&quot;:{&quot;type&quot;:&quot;comment&quot;,&quot;n&quot;:1},&quot;comment&quot;:{&quot;id&quot;:&quot;t1_c1&quot;,&quot;score&quot;:-12,&quot;created_timestamp&quot;:1510513883914},&quot;n&quot;:1}"></p>
        <a href="https://www.reddit.com/user/ann/?utm=1" data-testid="user-icon"><img src="a.png"></a>
        <a href="https://www.reddit.com/user/ann/?utm=1" data-testid="user-name"> ann </a> commented on
        <a data-testid="post-link" href="https://www.reddit.com/r/rust/comments/a1/a_title/?utm=1&amp;b=2">post</a>
        <embed-event-handler link="https://www.reddit.com/r/rust/comments/a1/a_title/c1/" id="t1_c1"></embed-event-handler>
        <div id="t1_c1-post-rtjson-content" dir="auto"><p>First.</p><p>Second &amp; last.</p></div>
        <a data-testid="upvote" href="z"><faceplate-number number="-12"></faceplate-number> upvotes</a>
        <a data-testid="replies" href="z"><faceplate-number number="2275"></faceplate-number> replies</a>
        <a data-testid="cta" href="z"><span>View 2275 comments</span></a>"#;
        assert_eq!(
            read(Reader::RedditComment, page),
            [json!({
                "author": "ann",
                "posted": "2017-11-12T19:11:23Z",
                "upvotes": -12,
                "replies": 2275,
                "url": "https://www.reddit.com/r/rust/comments/a1/a_title/c1/",
                "post": "https://www.reddit.com/r/rust/comments/a1/a_title/",
                "text": "First.\n\nSecond & last.",
            })]
        );
        for other in ["<p>Not supported comment</p>", REDDIT_POST] {
            assert!(read(Reader::RedditComment, other).is_empty());
        }
    }

    /// Each comment sits inside the one it answers, and a removed one is only
    /// its tag.
    #[test]
    fn a_reddit_thread_keeps_who_answers_whom() {
        let comment = |id: &str, depth: usize, author: &str, text: &str| {
            let words = format!("<b id=\"{id}-post-rtjson-content\"><p>{text}</p></b>");
            let words = if text.is_empty() { text } else { &words };
            format!(
                r#"<shreddit-comment created="2026-12-23T22:38:07.488000+0000" author="{author}" thingid="{id}" depth="{depth}" score="-{depth}"><a href="/user/{author}/">{author}</a><shreddit-comment-badges score="9"></shreddit-comment-badges>{words}</shreddit-comment>"#
            )
        };
        let page = |kind: &str, link: &str, words: &str| {
            format!(
                r#"<body><div><shreddit-post class="a" view-context="CommentsPage" permalink="/r/rust/comments/a1/a_title/" content-href="{link}" comment-count="1,037" created-timestamp="2026-12-23T04:01:39.693000+0000" id="t3_a1" post-title="A &amp; b" post-type="{kind}" score="215" subreddit-prefixed-name="r/rust" author="ann"><h1>A &amp; b</h1>{words}</shreddit-post>
                <shreddit-comment-tree total-comments="1037">{}{}{}{}{}</shreddit-comment-tree>
                <p id="t3_z9-post-rtjson-content">Another post.</p></div></body>"#,
                comment("t1_a", 0, "bob", "One &amp; two."),
                comment("t1_b", 1, "[deleted]", ""),
                comment("t1_c", 2, "cy", "Three."),
                comment("t1_d", 0, "dee", "Four."),
                comment("t1_e", 1, "[deleted]", ""),
            )
        };
        let own = "https://www.reddit.com/r/rust/comments/a1/a_title/";
        let words = "<b id=\"t3_a1-post-rtjson-content\"><p>Words.</p></b>";
        let thread = read(Reader::RedditThread, &page("text", own, words));
        let posted = "2026-12-23T22:38:07Z";
        assert_eq!(
            thread,
            [
                json!({ "title": "A & b", "subreddit": "rust", "author": "ann", "posted": "2026-12-23T04:01:39Z", "upvotes": 215, "comments": 1037, "url": own, "text": "Words." }),
                json!({ "author": "bob", "posted": posted, "upvotes": 0, "text": "One & two." }),
                json!({ "author": "cy", "reply_to": "[deleted]", "posted": posted, "upvotes": -2, "text": "Three." }),
                json!({ "author": "dee", "posted": posted, "upvotes": 0, "text": "Four." }),
            ]
        );
        // No other words stand in for those of a post without any.
        let link = read(
            Reader::RedditThread,
            &page("link", "https://example.org/a", ""),
        );
        assert_eq!(
            (&link[0]["kind"], &link[0]["link"]),
            (&json!("link"), &json!("https://example.org/a"))
        );
        assert!(link[0].get("text").is_none());
        let page = page("text", own, words);
        assert_eq!(Reader::RedditThread.read(&page, 1).len(), 2);
        assert!(read(Reader::RedditThread, REDDIT_POST).is_empty());
        assert!(read(Reader::RedditPost, &page).is_empty());
        // A list of posts is made of the same tags.
        let list = page.replace("CommentsPage", "SubredditFeed");
        assert!(read(Reader::RedditThread, &list).is_empty());
    }

    #[test]
    fn a_page_that_stands_for_another_names_it() {
        for (page, want) in [
            (
                r#"<head><META http-equiv="refresh" content="0;URL=https://example.org/a?b=1&amp;c=2"></head>"#,
                "https://example.org/a?b=1&c=2",
            ),
            (
                r#"<a class="b" data-tracking-control-name="external_url_click" data-x href="https://example.org/c">Go</a>"#,
                "https://example.org/c",
            ),
            (r#"<meta http-equiv="refresh"><meta content="0;url=b">"#, ""),
            (
                r#"<meta http-equiv="refresh" content="3; url='/d'" />"#,
                "/d",
            ),
            // A news page that loads itself again.
            (r#"<meta http-equiv="refresh" content="300;url=/">"#, ""),
            (r#"<meta http-equiv="refresh" content="300">"#, ""),
            // The address can stand there without its name.
            (
                r#"<meta http-equiv="refresh" content="0.5, https://example.org/?a=b">"#,
                "https://example.org/?a=b",
            ),
            (
                r#"<body><p>As in</p><meta http-equiv="refresh" content="0;url=/d">"#,
                "",
            ),
            (
                r#"<link data-a="b" rel="canonical" href="https://example.org/a">"#,
                "https://example.org/a",
            ),
            // An address that belongs to another tag is not this one's.
            (
                r#"<link href="/a" rel="canonical"><link rel="icon" href="/b.png">"#,
                "",
            ),
            ("<p>refresh</p>", ""),
        ] {
            let sent = sent_on(page, false).into_iter();
            let found: Vec<String> = sent.chain(addresses(page)).collect();
            assert_eq!(found.join(" "), want, "{page}");
        }
        let aside = r#"<noscript><meta http-equiv="refresh" content="0;url=/d"></noscript>"#;
        let whole = aside.replace("/d", "https://example.org/d");
        for (page, scriptless, want) in [
            (aside, false, None),
            (aside, true, None),
            (&whole, false, None),
            (&whole, true, Some("https://example.org/d")),
        ] {
            assert_eq!(sent_on(page, scriptless).as_deref(), want, "{page}");
        }
        let after = format!(
            "<noscript><p>Hi</p></noscript>{}",
            aside.replace("noscript", "b")
        );
        assert_eq!(sent_on(&after, false).as_deref(), Some("/d"));
    }

    fn card(id: &str, promoted: bool) -> String {
        let about = json!({ "url": format!("https://www.reddit.com/r/rust/comments/{id}/t/"), "created_timestamp": 1_798_675_902_137i64, "type": "gallery", "promoted": promoted });
        let about = about.to_string().replace('"', "&quot;");
        format!(
            r#"<div data-postdata="{about}"><a data-testid="user-name"><!-- a note > here --> ann </a>
            <a data-testid="post-title">Title {id}</a><div id="{id}-post-rtjson-content"><p>{}</p></div>
            <a data-testid="upvote"><i number="7"></i></a></div>"#,
            "word ".repeat(200)
        )
    }

    #[test]
    fn a_subreddit_lists_its_posts_without_the_ads() {
        let page = format!(
            "{}{}{}",
            card("a", false),
            card("ad", true),
            card("b", false)
        );
        let posts = Reader::RedditPosts.read(&page, usize::MAX);
        let titles: Vec<Value> = posts
            .iter()
            .map(|one| one.json()["title"].clone())
            .collect();
        assert_eq!(titles, ["Title a", "Title b"]);
        assert_eq!(posts[0].json()["posted"], "2026-12-31T00:11:42Z");
        assert_eq!(posts[0].json()["upvotes"], 7);
        assert_eq!(posts[0].json()["kind"], "gallery");
        assert_eq!(Reader::RedditPosts.read(&page, 1).len(), 1);
    }

    /// A file of code has an element for each line, and a document is drawn.
    #[test]
    fn a_gist_gives_each_of_its_files() {
        let link = |place: &str, name: &str| {
            format!(
                "<div class=\"gist-meta\"><a href=\"https://gist.github.com/ann/12/raw/ab/{name}\" style=\"float:right\">view raw</a><a href=\"https://gist.github.com/ann/12#file-{place}\">{name}</a> hosted by <a href=\"https://github.com\">GitHub</a></div>"
            )
        };
        let line = |at: u32, words: &str| {
            format!(
                "<tr><td id=\"file-a-rs-L{at}\" class=\"blob-num js-line-number\" data-line-number=\"{at}\"></td>\n<td id=\"file-a-rs-LC{at}\" class=\"blob-code blob-code-inner js-file-line\">{words}</td></tr>\n"
            )
        };
        let code = format!(
            "<div class=\"gist-file\"><table>{}{}{}{}</table>{}</div>",
            line(1, "fn <span class=\"pl-en\">a</span>(b: &amp;str) {"),
            line(2, "    b"),
            line(3, "\n"),
            line(4, "}"),
            link("a-rs", "a.rs")
        );
        let drawn = format!(
            "<div class=\"gist-file\"><article class=\"markdown-body\" itemprop=\"text\"><h1>T</h1><ul><li>One</li></ul></article>{}</div>",
            link("read-me", "Read me.md")
        );
        let said = json!({
            "description": "D", "owner": "ann", "created_at": "2014-02-23T00:02:44.000Z",
            "div": format!("<div class=\"gist\">{code}{drawn}</div>"),
        });
        assert_eq!(
            read(Reader::Gist, &said.to_string()),
            [
                json!({ "about": "D", "author": "ann", "posted": "2014-02-23T00:02:44Z" }),
                json!({
                    "file": "a.rs", "url": "https://gist.github.com/ann/12/raw/ab/a.rs",
                    "text": "fn a(b: &str) {\n    b\n\n}",
                }),
                json!({
                    "file": "Read me.md", "url": "https://gist.github.com/ann/12/raw/ab/Read me.md",
                    "text": "# T\n\n- One",
                }),
            ]
        );
        assert!(read(Reader::Gist, r#"{"error":"Not Found"}"#).is_empty());
    }

    /// What GitHub shows of a file that is not code and not a document, as on
    /// 2027-01-02. What it says in place of a notebook is not in the notebook.
    fn gist_of(files: &[(&str, &str)]) -> String {
        let shown: String = files
            .iter()
            .map(|(name, shown)| {
                format!(
                    "<div class=\"gist-file\" translate=\"no\"><div itemprop=\"text\" class=\"Box-body p-0 blob-wrapper data\">{shown}</div><div class=\"gist-meta\"><a href=\"https://gist.github.com/ann/12/raw/ab/{name}\" style=\"float:right\">view raw</a><a href=\"https://gist.github.com/ann/12#file-a\">{name}</a></div></div>"
                )
            })
            .collect();
        json!({ "description": "D", "owner": "ann", "div": shown }).to_string()
    }

    const VIEWER: &str = "<div class=\"render-wrapper \"><span class=\"sr-only\">Loading</span><div class=\"render-viewer-error\">Sorry, something went wrong. <a href=\"https://gist.github.com/ann/12.json\">Reload?</a></div><div class=\"render-viewer-fatal\">Sorry, we cannot display this file.</div><iframe class=\"render-viewer \">Viewer requires iframe.</iframe></div>";
    const TABLE: &str = "<input aria-label=\"Search this file\"><div class=\"markdown-body\"><table class=\"js-csv-data csv-data\"><tr id=\"file-a-LC1\" class=\"js-file-line\"><td id=\"file-a-L1\" class=\"blob-num\" data-line-number=\"1\"></td><th>x</th><th>y</th></tr></table></div>";
    const BIG: &str = "<div class=\"text-center\"><a href=\"https://gist.github.com/ann/12/raw/ab/a.csv\">View raw</a><p>(Sorry about that, but we can\u{2019}t show files that are this big right now.)</p></div>";
    const PICTURE: &str = "<div class=\"text-center\"><span class=\"border-wrap\"><img src=\"https://gist.github.com/ann/12/raw/ab/c.png\" alt=\"c.png\"></span></div>";
    const LINES: &str = "<table><tr><td class=\"blob-num js-blob-rnum\" data-line-number=\"1\"></td><td class=\"blob-code blob-code-inner js-file-line\">let a = 1;</td></tr></table>";

    #[test]
    fn a_gist_has_no_text_of_what_is_not_shown_in_it() {
        let page = gist_of(&[
            ("a.ipynb", VIEWER),
            ("b.csv", TABLE),
            ("c.png", PICTURE),
            ("d.js", LINES),
        ]);
        let files = read(Reader::Gist, &page);
        let text: Vec<_> = files
            .iter()
            .skip(1)
            .map(|one| one["text"].as_str())
            .collect();
        assert_eq!(text, [None, None, None, Some("let a = 1;")]);

        // Only a table and a notebook are worth a call, and only so many of them.
        let apart = |page: &str, most: usize| -> Vec<String> {
            let link = "https://gist.github.com/ann/12".parse().unwrap();
            let files = Reader::Gist.left_out(page, most, &link);
            files.iter().map(Url::to_string).collect()
        };
        let at = |name: &str| format!("https://gist.github.com/ann/12/raw/ab/{name}");
        assert_eq!(apart(&page, 9), [at("a.ipynb"), at("b.csv")]);
        assert_eq!(apart(&page, 1), [at("a.ipynb")]);
        let names = ["a.IPYNB", "b.tsv", "c.ipynb", "d.csv", "e.ipynb"];
        let many: Vec<_> = names.iter().map(|name| (*name, TABLE)).collect();
        let first: Vec<String> = names.iter().take(4).map(|name| at(name)).collect();
        assert_eq!(apart(&gist_of(&many), 9), first);
        for (name, shown) in [
            ("a.json", VIEWER),
            ("a.py", TABLE.replace("js-csv-data", "a").as_str()),
            ("a.csv", BIG),
            ("a.svg", PICTURE),
            ("a.csv", LINES),
            ("a.ipynb", LINES),
        ] {
            assert!(apart(&gist_of(&[(name, shown)]), 9).is_empty(), "{name}");
        }
        assert_eq!(apart(&gist_of(&[("a.ipynb", BIG)]), 9), [at("a.ipynb")]);
        assert_eq!(apart(&gist_of(&[("a.IPYNB", VIEWER)]), 9), [at("a.IPYNB")]);
        let link = "https://youtu.be/a".parse().unwrap();
        assert!(Reader::YoutubeVideo.left_out(&page, 9, &link).is_empty());
    }

    /// What Google Drive's page for a file has in it, among much else.
    fn on_drive(name: &str, kind: &str) -> String {
        let about = json!([
            null,
            name,
            "https://drive.google.com/drive-viewer/A\u{3d}s1600",
            null,
            "https://drive.google.com/viewer/upload?ds=A",
            null,
            kind,
            6,
            "ann@example.org",
            "https://drive.google.com/file/d/A1/view",
            "https://drive.usercontent.google.com/uc?id=A1&export=download",
            [null, null, "518522"],
            name.rsplit('.').next(),
        ]);
        format!("<title>{name} - Google Drive</title><script>var a = {{configJson: [], itemJson: {about}}};</script>")
    }

    /// The kind of a file says where its text is, and its name says little.
    #[test]
    fn a_file_in_google_drive_says_where_its_text_is() {
        let office = "application/vnd.openxmlformats-officedocument";
        let word = format!("{office}.wordprocessingml.document");
        let excel = format!("{office}.spreadsheetml.sheet");
        let slides = format!("{office}.presentationml.presentation");
        let file = |name: &str| {
            format!("https://drive.usercontent.google.com/uc?id=A1&export=download#{name}")
        };
        let editor = |kind: &str| format!("https://docs.google.com/{kind}/d/A1/edit");
        for (name, kind, want) in [
            ("a b.pdf", "application/pdf", file("a%20b.pdf")),
            ("A.PDF", "application/pdf", file("A.PDF")),
            ("a/b.epub", "application/pdf", file("a/b.epub.pdf")),
            ("a.1/2", "application/pdf", file("a.1/2.pdf")),
            ("a", "application/pdf", file("a.pdf")),
            ("a.csv", "text/csv", file("a.csv")),
            ("a", "text/x-rust", file("a")),
            ("a", "application/ld+json", file("a")),
            ("a", "application/x-ipynb+json", file("a")),
            ("a", "application/x-yaml", file("a")),
            ("a.IPYNB", "application/octet-stream", file("a.IPYNB")),
            ("a.docx", word.as_str(), editor("document")),
            ("a.doc", "application/msword", editor("document")),
            ("a.xlsx", excel.as_str(), editor("spreadsheets")),
            ("a.xls", "application/vnd.ms-excel", editor("spreadsheets")),
            ("a.pptx", slides.as_str(), editor("presentation")),
            (
                "a.ppt",
                "application/vnd.ms-powerpoint",
                editor("presentation"),
            ),
        ] {
            let found = DriveFile::shown(&on_drive(name, kind)).unwrap();
            let at = found.text_at().map(String::from);
            assert_eq!(at, Some(want), "{name} {kind}");
        }
        for (name, kind) in [
            ("a.zip", "application/x-zip-compressed"),
            ("a", "application/octet-stream"),
            ("json", "image/png"),
            ("a.svg", "image/svg+xml"),
            ("a.ts", "video/mp2t"),
            ("a.txt", "audio/mpeg"),
        ] {
            let found = DriveFile::shown(&on_drive(name, kind)).unwrap();
            assert!(found.text_at().is_none(), "{name} {kind}");
            let said = format!("there is no text to read in {name}, which is {kind}");
            assert_eq!(found.no_text(), said);
        }
        // Without its type or its address there is nothing to go by.
        let page = on_drive("a.pdf", "application/pdf");
        for gone in ["application/pdf", "export=download", "itemJson"] {
            assert!(
                DriveFile::shown(&page.replace(gone, "b")).is_none(),
                "{gone}"
            );
        }
    }

    #[test]
    fn a_folder_in_google_drive_lists_what_is_in_it() {
        let entry = |name: &str, link: &str, day: &str| {
            format!("<div class=\"flip-entry\" id=\"entry-A1\" tabindex=\"0\" role=\"link\"><div class=\"flip-entry-info\"><a href=\"{link}\" target=\"_blank\"><div class=\"flip-entry-visual\"><img src=\"https://lh3.example/a\" alt=\"PDF\"/></div><div class=\"flip-entry-title\">{name}</div></a></div><div class=\"flip-entry-last-modified\"><div>{day}</div></div></div>")
        };
        let of = |entries: &[String]| {
            let entries = entries.concat();
            format!("<html><head><title>A &amp; B</title></head><body><div class=\"flip-list-last-modified-header\">LAST MODIFIED</div><div class=\"flip-entries\">{entries}</div></body></html>")
        };
        let file = "https://drive.google.com/file/d/A1/view?usp=drive_web";
        let page = of(&[
            entry("a &amp; b.pdf", file, "6/3/19"),
            entry("c", &format!("{file}&amp;resourcekey=0-d"), "12/31/26"),
            entry("d", "https://drive.google.com/drive/folders/A2", "3:14 PM"),
            entry(
                "e",
                "https://docs.google.com/document/d/A3/edit?usp=drive_web",
                "31.12.26",
            ),
        ]);
        let bare = "https://drive.google.com/file/d/A1/view";
        assert_eq!(
            read(Reader::DriveFolder, &page),
            [
                json!({ "name": "A & B", "files": 4 }),
                json!({ "title": "a & b.pdf", "updated": "2019-06-03", "url": bare }),
                json!({ "title": "c", "updated": "2026-12-31", "url": format!("{bare}?usp=drive_web&resourcekey=0-d") }),
                json!({ "title": "d", "updated": "3:14 PM", "url": "https://drive.google.com/drive/folders/A2" }),
                json!({ "title": "e", "url": "https://docs.google.com/document/d/A3/edit" }),
            ]
        );
        // The cap is on what is listed, and the folder says how much there is.
        let some = Reader::DriveFolder.read(&page, 1);
        assert_eq!(some.len(), 2);
        assert_eq!(some.first().unwrap().json()["files"], 4);
        assert_eq!(
            read(Reader::DriveFolder, &of(&[])),
            [json!({ "name": "A & B", "files": 0 })]
        );
        assert!(read(Reader::DriveFolder, "<title>Error 500</title>").is_empty());
        for day in [
            "13/1/26", "1/32/26", "1/1/2026", "1/1", "1/1/26/1", "a/1/26", "",
        ] {
            assert_eq!(short_day(day), None, "{day}");
        }
    }

    /// GitHub shows the first megabyte of a file there and says so above it.
    #[test]
    fn a_gist_says_when_a_file_goes_on() {
        let cut = format!("{LINES}<div class=\"render-notice\">This file has been truncated, but you can <a href=\"https://gist.github.com/ann/12/raw/ab/a.txt\">view the full file</a>.</div>");
        let files = read(Reader::Gist, &gist_of(&[("a.txt", &cut)]));
        assert_eq!(
            files[1]["text"],
            "let a = 1;\n...[the rest is left out here, and the url has all of it]"
        );
    }

    #[test]
    fn a_file_that_a_page_leaves_out_is_put_in_its_place() {
        let book = |pictures: usize| {
            let output = json!({ "output_type": "display_data", "data": { "image/png": "aWk=" } });
            json!({
                "nbformat": 4, "metadata": { "language_info": { "name": "python" } },
                "cells": [{ "cell_type": "code", "source": "a()", "outputs": vec![output; pictures] }],
            })
            .to_string()
        };
        let part = |name: &str, text: String| {
            let at = format!("https://gist.github.com/ann/12/raw/ab/{name}");
            (at.parse::<Url>().unwrap(), text)
        };
        let filled = |files: &[(&str, &str)], parts: &[(Url, String)]| {
            let mut found = Reader::Gist.read(&gist_of(files), 9);
            let said = completed(&mut found, parts);
            let text = found
                .iter()
                .skip(1)
                .map(|one| one.text("text").map(str::to_string));
            (text.collect::<Vec<_>>(), said)
        };
        let code = Some("```python\na()\n```".to_string());
        let own = " The url of a file has the file itself.";
        let (b, d) = (("b.csv", TABLE), ("d.js", LINES));
        // Each goes where it belongs, whatever came first.
        let (text, said) = filled(
            &[("a.ipynb", VIEWER), b, d],
            &[
                part("b.csv", "\u{feff}x,y\n1,2\n".into()),
                part("a.ipynb", book(0)),
            ],
        );
        let line = Some("let a = 1;".to_string());
        assert_eq!(text, [code.clone(), Some("x,y\n1,2".into()), line.clone()]);
        let given = "What is in a notebook is given as Markdown";
        assert_eq!(said, Some(format!("{given}.{own}")));

        for (pictures, without) in [
            (1, ", without its picture"),
            (3, ", without its 3 pictures"),
        ] {
            let (text, said) = filled(&[("a.ipynb", VIEWER)], &[part("a.ipynb", book(pictures))]);
            assert_eq!(text, std::slice::from_ref(&code));
            assert_eq!(said, Some(format!("{given}{without}.{own}")));
        }
        // One that did not come, and a picture, say so.
        let (text, said) = filled(&[b, d], &[]);
        assert_eq!(text, [None, line.clone()]);
        assert_eq!(
            said,
            Some(format!("One of the files has no text here.{own}"))
        );
        let (_, said) = filled(
            &[b, ("c.png", PICTURE), ("a.ipynb", VIEWER)],
            &[part("a.ipynb", book(0))],
        );
        assert_eq!(
            said,
            Some(format!("{given}. 2 of the files have no text here.{own}"))
        );
        // Nothing is said of a gist whose page has all of it.
        assert_eq!(
            filled(&[d], &[part("d.js", "other".into())]),
            (vec![line], None)
        );
    }

    #[test]
    fn a_readme_kept_as_a_page_has_markdowns_marks() {
        let html = "<h1 id=\"a\">A<a href=\"#a\" aria-label=\"Link\"></a></h1>\n<p>One <a href=\"https://b.example/\">two</a>.</p>\n<h2>C</h2><pre><code class=\"language-rust\">let a = &lt;B&gt;::c();\n    d();\n</code></pre><hr><pre>e</pre><header>f</header>";
        assert_eq!(
            marked(html),
            "# A\n\nOne two (https://b.example/).\n\n## C\n\n```\nlet a = <B>::c();\n    d();\n```\n\n```\ne\n```\n\nf"
        );
        assert_eq!(marked("a < b"), "a < b");
    }

    /// A file comes as it is, and a browser that opens one shows it on a page.
    #[test]
    fn a_file_is_told_from_the_page_that_shows_it() {
        let shown = "<html><head><meta name=\"color-scheme\" content=\"light dark\"></head><body><pre style=\"white-space: pre-wrap;\">a &lt;b&gt; &amp;amp;\n  c</pre></body></html>";
        assert_eq!(file(shown), "a <b> &amp;\n  c");
        for whole in ["a <b>\n  c\n", "<html><body><pre>a</pre></body></html>", ""] {
            assert_eq!(file(whole), whole);
        }
        assert_eq!(file("\u{feff}a"), "a");
        for (held, is) in [
            ("fn a() {}\n\t\u{1b}[0m", true),
            ("", true),
            // One letter of another encoding in a line of words.
            ("Caf\u{fffd} is a word for a place to drink", true),
            ("\u{fffd}PNG\r\n\u{1a}\n\u{fffd}\u{1}", false),
            ("PK\u{3}\u{4}\0\0", false),
        ] {
            assert_eq!(is_text(held), is, "{held:?}");
        }
        assert!(!is_text(&format!("{}\0", "a".repeat(100))));
    }

    #[test]
    fn a_link_to_a_file_can_point_to_some_of_its_lines() {
        for (mark, said) in [
            ("L10-L20", Some((10, 20))),
            ("L20-L10", Some((10, 20))),
            ("L7", Some((7, 7))),
            ("L10C1-L20C5", Some((10, 20))),
            ("L10-20", Some((10, 20))),
            ("L0", None),
            ("L10-", None),
            ("10-20", None),
            ("readme", None),
            ("LICENSE-Lines", None),
            ("", None),
        ] {
            assert_eq!(lines(mark), said, "{mark}");
        }
    }

    /// A notebook is read as what a person sees in it, and its pictures are
    /// counted.
    #[test]
    fn a_notebook_is_read_as_its_words_its_code_and_its_answers() {
        let picture = "A".repeat(200);
        let table = "<table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>";
        let html = "<IPython.core.display.HTML object>";
        let book = json!({
            "nbformat": 4,
            "metadata": { "kernelspec": { "name": "python3" } },
            "cells": [
                {
                    "cell_type": "markdown",
                    "source": ["# T\n", format!("![p](data:image/png;base64,{picture}) or data:image/png")],
                    "attachments": { "a.png": { "image/png": picture } },
                },
                { "cell_type": "code", "source": [], "outputs": [] },
                { "cell_type": "markdown", "source": "" },
                { "cell_type": "code", "source": "\nif a:\n    b()\n", "outputs": [
                    { "output_type": "stream", "text": ["1\n", "2\n"] },
                    { "output_type": "display_data", "data": { "image/png": picture, "text/plain": ["<Figure size 1x1>"] } },
                    { "output_type": "display_data", "data": { "text/html": table, "text/plain": html } },
                    { "output_type": "execute_result", "data": { "text/html": table, "text/plain": "   a  b\n0  1  2" } },
                    { "output_type": "display_data", "data": { "text/markdown": "*m*", "text/plain": html } },
                    { "output_type": "display_data", "data": { "text/latex": "$x$", "text/plain": html } },
                    { "output_type": "display_data", "data": { "text/html": "<b>alone</b>" } },
                    { "output_type": "display_data", "data": { "application/vnd.plotly.v1+json": {} } },
                    { "output_type": "display_data", "data": { "application/vnd.vegalite.v5+json": {} } },
                    { "output_type": "error", "ename": "KeyError", "evalue": "'a'", "traceback": ["long"] },
                ] },
                { "cell_type": "raw", "source": "r" },
            ],
        });
        let (text, pictures) = notebook(&book.to_string()).unwrap();
        let said = |words: &str| format!("```output\n{words}\n```");
        assert_eq!(
            text.split("\n\n").collect::<Vec<_>>(),
            [
                "# T\n![p]() or data:image/png",
                "```python\nif a:\n    b()\n```",
                &said("1\n2"),
                &said("<Figure size 1x1>"),
                &said("a b\n1 2"),
                &said("   a  b\n0  1  2"),
                &said("*m*"),
                &said("$x$"),
                &said("alone"),
                &said("long\nKeyError: 'a'"),
                "```\nr\n```",
            ]
        );
        assert_eq!(pictures, 5);

        for (named, want) in [
            (json!({ "language_info": { "name": "julia" } }), "julia"),
            (
                json!({ "kernelspec": { "language": "R", "name": "ir" } }),
                "R",
            ),
            (json!({ "kernelspec": { "name": "my-env" } }), ""),
            (json!({}), ""),
        ] {
            let book = json!({
                "nbformat": 4, "metadata": named,
                "cells": [{ "cell_type": "code", "source": "a = '```'" }],
            });
            let said = Some((format!("````{want}\na = '```'\n````"), 0));
            assert_eq!(notebook(&book.to_string()), said);
        }
        for other in [
            "",
            "# \"nbformat\"",
            r#"{"cells":[]}"#,
            r#"{"nbformat":3,"worksheets":[]}"#,
            r#"{"nbformat":4,"cells":["#,
            r#"[{"nbformat":4,"cells":[]}]"#,
        ] {
            assert_eq!(notebook(other), None, "{other}");
        }
    }

    /// A progress bar writes each of its states over the last one, and a log
    /// says the most at its two ends.
    #[test]
    fn what_code_printed_is_kept_as_a_person_saw_it() {
        for (sent, shown) in [
            (" 50%|#   |\r100%|####|\nok", "100%|####|\nok"),
            ("1/2\u{8}\u{8}\u{8}2/2", "2/2"),
            ("abc\rX", "Xbc"),
            ("a\r\nb\r\n", "a\nb\n"),
            ("\u{8}a", "a"),
            ("\u{1b}[1;31mred\u{1b}[0m \u{1b}", "red "),
            ("a\tb\n", "a\tb\n"),
        ] {
            assert_eq!(settled(sent), shown, "{sent:?}");
        }
        let whole = "é".repeat(PRINTED);
        assert_eq!(ends(&whole), whole);
        let line = "é".repeat(PRINTED + 1);
        let cut = ends(&line);
        let kept = [PRINTED * 3 / 5, PRINTED * 3 / 10].map(|many| "é".repeat(many));
        assert_eq!(cut, kept.join("\n[501 characters left out]\n"));
        let log: Vec<String> = (0..1_000).map(|at| format!("step {at} of 1000.")).collect();
        let cut = ends(&log.join("\n"));
        let (head, tail) = cut.split_once("\n[").unwrap();
        let (left, tail) = tail.split_once(" characters left out]\n").unwrap();
        assert!(log.join("\n").starts_with(&format!("{head}\nstep ")));
        assert!(log.join("\n").ends_with(&format!("\n{tail}")));
        let left: usize = left.parse().unwrap();
        assert_eq!(head.len() + left + tail.len(), log.join("\n").len());
        assert!(head.len() > 2_900 && tail.len() > 1_400);
        // Both are done to what a notebook holds.
        let said = format!("\u{1b}[31mred\u{1b}[0m\n{}\n", log.join("\n"));
        let book = json!({ "nbformat": 4, "cells": [
            { "cell_type": "code", "source": "a", "outputs": [{ "text": said }] },
        ] });
        let (text, _) = notebook(&book.to_string()).unwrap();
        assert!(text.contains("```output\nred\nstep 0 of 1000.\n"), "{text}");
        assert!(text.contains(" characters left out]\n"), "{text}");
    }

    #[test]
    fn a_package_states_what_it_needs_by_name() {
        let needs = json!({ "a": "^1", "@b/c": ">=2", "d": null });
        let of = |name: &str, value: Value| fact(name, &value);
        assert_eq!(of("requires", needs), Some(json!(["@b/c >=2", "a ^1"])));
        assert_eq!(
            of("requires", json!(["a>1", "b; extra == 'c'"])),
            Some(json!(["a>1"]))
        );
        assert_eq!(of("peers", json!({})), None);
        for named in [
            "git+https://github.com/a/b.git",
            "https://github.com/a/b",
            "git://github.com/a/b.git",
            "git+ssh://git@github.com/a/b.git",
            "github:a/b",
            "a/b",
        ] {
            let said = of("repository", json!(named));
            assert_eq!(said, Some(json!("https://github.com/a/b")), "{named}");
        }
        for other in ["https://gitlab.com/a/b/c", "gitlab:a/b", "a"] {
            assert_eq!(of("repository", json!(other)), Some(json!(other)));
        }
        assert_eq!(of("repository", json!({ "a": 1 })), None);
        assert_eq!(of("license", json!("MIT")), Some(json!("MIT")));
        assert_eq!(of("license", json!("w".repeat(101))), None);
        let many: Map<String, Value> = (0..62).map(|at| (format!("f{at:02}"), json!([]))).collect();
        let said = of("features", Value::Object(many)).unwrap();
        assert!(said.as_str().unwrap().ends_with("f59 and 2 more"), "{said}");
        let record = Record::default()
            .with("requires", Some(json!(["a>1", "b<3,>=1"])))
            .with("n", Some(json!([1, 2])));
        assert_eq!(written(&[record]), "requires: a>1; b<3,>=1\nn: [1,2]");
    }

    #[test]
    fn a_fact_holds_no_code_that_drives_a_terminal() {
        let text = " a\u{1b}]0;b\u{7}\r\n\tc\u{9b}2J\u{a0}d\u{7f} ";
        let one = Record::default().with("text", Some(text));
        assert_eq!(one.json()["text"], "a]0;b\n\tc2J d");
    }

    #[test]
    fn an_entry_is_shortened_only_when_its_link_has_the_rest() {
        let link = format!("https://example.org/{}", "a".repeat(BRIEF));
        let whole = Record::default()
            .with("title", Some("t".repeat(BRIEF + 1)))
            .with("link", Some(link.as_str()))
            .linked();
        let mut list = [whole.clone()];
        shorten(&mut list);
        assert_eq!(list[0], whole);

        let one = Record::default()
            .with("title", Some("T"))
            .with("views", Some(1_000_000))
            .with("text", Some("\u{7f8e} ".repeat(BRIEF)));
        let mut list = vec![one.clone(), one.clone().linked()];
        shorten(&mut list);
        assert_eq!(list[0], one);
        let text = list[1].json()["text"].as_str().unwrap().to_string();
        assert_eq!(text.chars().count(), BRIEF - 1 + 3);
        assert!(text.ends_with("\u{7f8e}..."));
        assert!(written(&list).starts_with("title: T\nviews: 1000000\ntext: \u{7f8e}"));
    }

    #[test]
    fn a_ceiling_drops_whole_records_and_cuts_only_the_first() {
        let one = Record::default()
            .with("title", Some("T"))
            .with("text", Some("Some words. ".repeat(20)));
        let cost = max_tokens(&one.lines());
        let list = vec![one.clone(); 5];
        let mut kept = list.clone();
        assert_eq!(fit(&mut kept, cost * 5), 0);
        assert_eq!(kept, list);
        assert_eq!(fit(&mut kept, cost * 3 + 1), 2);
        assert_eq!(kept, list[..3]);
        // Not one fits, so the first is cut and still says what it is.
        assert_eq!(fit(&mut kept, cost / 2), 2);
        assert_eq!(kept.len(), 1);
        assert!(max_tokens(&written(&kept)) <= cost / 2);
        let text = kept[0].json()["text"].as_str().unwrap().to_string();
        assert!(
            text.starts_with("Some words.") && text.contains("[truncated "),
            "{text}"
        );
        assert_eq!(kept[0].json()["title"], "T");
        // No room for any of the text leaves the rest, and says what went.
        assert_eq!(fit(&mut kept, 1), 0);
        let left = json!({ "title": "T", "left_out": "text" });
        assert_eq!(kept[0].json(), left);
        assert_eq!(fit(&mut Vec::new(), 10), 0);
    }

    #[test]
    fn a_ceiling_shortens_a_list_and_names_what_it_leaves_out() {
        let needs: Vec<String> = (0..40).map(|one| format!("package-{one} 1.0")).collect();
        let mut list = vec![Record::default()
            .with("name", Some("a"))
            .with("requires", Some(needs))
            .with("license", Some("MIT"))];
        fit(&mut list, 60);
        let said = written(&list);
        assert!(max_tokens(&said) <= 60, "{said}");
        assert!(
            said.contains("package-0 1.0; ") && said.contains(" more"),
            "{said}"
        );
        assert!(said.ends_with("left_out: license"), "{said}");
        // A file that does not fit whole is cut, and that is marked.
        let file = |name: &str| {
            Record::default()
                .with("file", Some(name))
                .holding(&"let a = 1;\n".repeat(60))
        };
        let mut list = vec![Record::default().with("title", Some("T")), file("a.rs")];
        assert_eq!(fit(&mut list, 80), 0);
        assert!(written(&list).contains("[truncated "));
    }

    /// Somebody else wrote these, and a line of theirs is not one of ours.
    #[test]
    fn a_fact_stays_on_its_own_line() {
        let one = Record::default()
            .with("title", Some("a\nlicense: MIT"))
            .with("requires", Some(vec!["b; python < 3", "c"]))
            .with("text", Some("d\ne"));
        assert_eq!(
            one.lines(),
            "title: a license: MIT\nrequires:\n- b; python < 3\n- c\ntext: d\ne"
        );
        let code = Record::default().holding("    a\n\tb\n");
        assert_eq!(code.json(), json!({ "text": "    a\n\tb" }));
    }

    #[test]
    fn a_package_says_its_license_and_what_it_may_need() {
        for (value, want) in [
            (
                json!(["Topic :: A", "License :: OSI Approved :: MIT License"]),
                json!("MIT License"),
            ),
            (json!(["License :: OSI Approved"]), Value::Null),
            (
                json!([{ "type": "MIT", "url": "https://a.example" }, { "type": "GPL" }]),
                json!("MIT, GPL"),
            ),
            (json!({ "type": "ISC" }), json!("ISC")),
            (json!("MIT"), json!("MIT")),
        ] {
            assert_eq!(fact("license", &value).unwrap_or_default(), want, "{value}");
        }
        let meta = json!({ "a": { "optional": true }, "b": { "optional": false } });
        assert_eq!(fact("optional_peers", &meta), Some(json!(["a"])));
    }

    #[test]
    fn a_script_can_hold_a_number_that_is_none() {
        let script = "{\"a\":NaN,\"b\":[-Infinity,Infinity,-1],\"c\":\"NaN -Infinity\"}";
        let read: Value = serde_json::from_str(&as_json(script)).unwrap();
        assert_eq!(
            read,
            json!({ "a": null, "b": [null, null, -1], "c": "NaN -Infinity" })
        );
    }

    #[test]
    fn what_was_printed_over_is_gone() {
        for (said, left) in [
            ("10%\r\u{1b}[K20%", "20%"),
            ("long line\r\u{1b}[2Kb", "b"),
            ("long line\rb", "bong line"),
            ("\u{1b}]8;;https://a.example\u{7}a\u{1b}]8;;\u{7} b", "a b"),
            (
                "\u{1b}]8;;https://a.example\u{1b}\\a\u{1b}]8;;\u{1b}\\ b",
                "a b",
            ),
            ("\u{1b}[31mred\u{1b}[0m", "red"),
        ] {
            assert_eq!(settled(said), left, "{said:?}");
        }
    }

    #[test]
    fn a_picture_in_a_text_ends_where_it_ends() {
        let long = "A".repeat(200);
        let rows = [&"B".repeat(76), &"C".repeat(76), "DD=="].join("\n");
        for (said, left) in [
            (format!("![a](data:image/png;base64,{long}) b"), "![a]() b"),
            (format!("![a](data:image/png;base64,{rows}) b"), "![a]() b"),
            (
                format!("![a]\n\n[a]: data:image/png;base64,{long}\nNext line"),
                "![a]\n\n[a]: \nNext line",
            ),
            (
                format!("data:image/png;base64,{long}\u{e9}t\u{e9}"),
                "\u{e9}t\u{e9}",
            ),
        ] {
            assert_eq!(pictureless(&said), (left.to_string(), 1), "{said}");
        }
        let words = "data:image/png, then words of a page ".repeat(5);
        assert_eq!(pictureless(&words), (words.clone(), 0));
    }

    #[test]
    fn a_sign_in_a_text_is_not_a_tag() {
        for (html, said) in [
            ("p < 0.05 and q <b>> 1</b>", "p < 0.05 and q > 1"),
            ("10<sup>6</sup> m<sup>-2</sup>", "10^6 m^-2"),
            ("the 1<sup>st</sup>", "the 1st"),
            ("(a)<sup>n</sup>", "(a)^n"),
        ] {
            assert_eq!(plain(html, false), said, "{html}");
        }
    }

    /// The first notebooks keep their cells on sheets and under other names.
    #[test]
    fn an_old_notebook_is_read_too() {
        let book = json!({
            "nbformat": 3,
            "metadata": {},
            "worksheets": [{ "cells": [
                { "cell_type": "heading", "level": 2, "source": "T" },
                { "cell_type": "code", "language": "python", "input": "a", "outputs": [
                    { "output_type": "stream", "text": "1\n" },
                    { "output_type": "pyout", "text": "2" },
                    { "output_type": "display_data", "png": "AAAA", "text": "<Figure>" },
                    { "output_type": "pyerr", "ename": "E", "evalue": "b", "traceback": ["line 3", "E: b"] },
                ] },
            ] }],
        });
        let (text, pictures) = notebook(&book.to_string()).unwrap();
        assert_eq!(
            text,
            "## T\n\n```python\na\n```\n\n```output\n1\n```\n\n```output\n2\n```\n\n```output\n<Figure>\n```\n\n```output\nline 3\nE: b\n```"
        );
        assert_eq!(pictures, 1);
        // Python writes a number that is none as JSON has no word for.
        let odd = "{\"nbformat\":4,\"metadata\":{\"a\":NaN},\"cells\":[{\"cell_type\":\"markdown\",\"source\":\"b\"}]}";
        assert_eq!(notebook(odd), Some(("b".to_string(), 0)));
    }

    #[test]
    fn a_link_names_a_file_of_a_gist_and_its_lines() {
        for (link, want) in [
            (
                "https://gist.github.com/a/1#file-b-rs-L3-L5",
                Some(("b-rs", Some("L3-L5"))),
            ),
            (
                "https://gist.github.com/a/1#file-my-list-md",
                Some(("my-list-md", None)),
            ),
            (
                "https://gist.github.com/a/1#file-b-l7-txt",
                Some(("b-l7-txt", None)),
            ),
            (
                "https://nbviewer.org/gist/a/1/b%20c.ipynb",
                Some(("b-c-ipynb", None)),
            ),
            ("https://gist.github.com/a/1", None),
        ] {
            let found = in_gist(&link.parse().unwrap());
            let want = want.map(|(file, mark)| (file.to_string(), mark.map(str::to_string)));
            assert_eq!(found, want, "{link}");
        }
        let file = |name: &str| Record::default().with("file", Some(name)).holding("  a\nb");
        let mut list = vec![
            Record::default().with("by", Some("c")),
            file("a.rs"),
            file("b.rs"),
        ];
        let said = only(&mut list, "b-rs", |text| {
            Some((text.chars().take(3).collect(), Some("s".into())))
        });
        assert_eq!(said.as_deref(), Some("s"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].json(), json!({ "file": "b.rs", "text": "  a" }));
    }

    #[test]
    fn nothing_a_drive_page_says_sends_a_request_elsewhere() {
        for (at, ok) in [
            ("https://drive.usercontent.google.com/uc?id=1", true),
            ("http://drive.usercontent.google.com/uc", false),
            ("https://google.com.evil.example/uc", false),
            ("https://evilgoogle.com/uc", false),
        ] {
            assert_eq!(of_google(&at.parse().unwrap()), ok, "{at}");
        }
        let page = on_drive("a.pdf", "application/pdf");
        assert!(DriveFile::shown(&page).is_some());
        let page = page.replace(
            "https://drive.usercontent.google.com/",
            "https://evil.example/",
        );
        assert!(DriveFile::shown(&page).is_none());
    }

    #[test]
    fn a_number_from_a_site_reads_as_a_time_or_a_length() {
        assert_eq!(
            fact("posted", &json!(1_798_671_600)),
            Some(json!("2026-12-30T23:00:00Z"))
        );
        assert_eq!(fact("length", &json!(249)), Some(json!("4:09")));
        assert_eq!(fact("views", &json!(249)), Some(json!(249)));
        assert_eq!(fact("posted", &json!("soon")), None);
        assert_eq!(
            fact("updated", &json!("2026-12-31T06:24:54-07:00")),
            Some(json!("2026-12-31T13:24:54Z"))
        );
    }

    /// TikTok's page for a video with these files of captions.
    fn tiktok_page(files: Value) -> String {
        let video = json!({ "id": "7", "author": { "uniqueId": "ann" }, "video": { "duration": 84, "subtitleInfos": files } });
        let shown = json!({ "itemInfo": { "itemStruct": video } });
        let state = json!({ "__DEFAULT_SCOPE__": { "webapp.video-detail": shown } });
        format!("<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">{state}</script>")
    }

    #[test]
    fn tiktok_names_the_file_with_what_is_said() {
        let file = |form: &str, by: &str, language: &str, url: &str| json!({ "Format": form, "Source": by, "LanguageCodeName": language, "Url": url });
        let at = "https://v16-webapp.tiktokcdn-eu.com/a/?sign=b";
        let translated = file(
            "webvtt",
            "MT",
            "spa-ES",
            "https://v16-webapp.tiktokcdn-eu.com/es",
        );
        let reader = Reader::TiktokTranscript;
        // What was said comes before what a program made of it.
        let page = tiktok_page(json!([
            file(
                "creator_caption",
                "ASR",
                "eng-US",
                "https://example.org/json"
            ),
            translated.clone(),
            file("webvtt", "ASR", "eng-US", at),
        ]));
        let (url, about) = reader.file(&page).unwrap();
        assert_eq!(url.as_str(), at);
        assert_eq!(
            about.json(),
            json!({ "author": "ann", "length": "1:24", "language": "eng-US", "url": "https://www.tiktok.com/@ann/video/7" })
        );
        let (url, about) = reader.file(&tiktok_page(json!([translated]))).unwrap();
        assert_eq!(url.path(), "/es");
        assert_eq!(about.json()["language"], "spa-ES");
        // Neither a video without captions nor one in the clear has a file, and
        // its page has told all it can.
        for files in [
            json!([]),
            json!(null),
            json!([file("webvtt", "ASR", "eng-US", "http://a.tiktokcdn.com/a")]),
            json!([file("webvtt", "ASR", "eng-US", "not an address")]),
        ] {
            let page = tiktok_page(files);
            assert!(reader.file(&page).is_none(), "{page}");
            assert!(reader.read(&page, usize::MAX).is_empty(), "{page}");
            assert_eq!(reader.answered(&page), Some(true), "{page}");
        }
        assert_eq!(reader.answered("<html></html>"), None);
        // No other reader goes on to a file.
        assert!(Reader::TiktokVideo.file(&page).is_none());
    }

    #[test]
    fn a_file_of_captions_is_read_as_what_was_said() {
        let file = "\u{feff}WEBVTT\n\nNOTE made by a program\nand not said\n\n1\n00:00:00.160 --> 00:00:03.040 align:start\nSo this is <b>it</b>\n\n00:03.040 --> 00:31.500\n&amp; goes on\r\nover two lines.\r\n\r\n3\n00:00:31.500 --> 00:01:05.000\nThen more.\n\n01:02:05.000 --> 01:02:06.000\nThe end\n";
        assert_eq!(
            read(Reader::TiktokTranscript, file),
            [
                json!({ "text": "0:00 So this is it & goes on over two lines.\n0:31 Then more.\n1:02:05 The end" })
            ]
        );
        for empty in ["WEBVTT\n", "WEBVTT\n\n00:01.000 --> 00:02.000\n\n", ""] {
            assert!(read(Reader::TiktokTranscript, empty).is_empty(), "{empty}");
        }
    }

    fn bluesky_person(handle: &str, marks: &[&str]) -> Value {
        let marks: Vec<Value> = marks.iter().map(|mark| json!({ "val": mark })).collect();
        json!({ "handle": handle, "displayName": "Ann B", "labels": marks })
    }

    fn bluesky_post(by: &str, id: &str, likes: u32, marks: &[&str]) -> Value {
        json!({
            "uri": format!("at://did:plc:a/app.bsky.feed.post/{id}"), "author": bluesky_person(by, marks),
            "likeCount": likes, "replyCount": 0, "record": { "createdAt": "2026-12-30T23:00:00.123Z", "text": id },
        })
    }

    #[test]
    fn bluesky_reads_a_profile() {
        let mut person = bluesky_person("ann.example", &["other"]);
        for (name, value) in [
            ("createdAt", json!("2023-04-12T04:53:57.057Z")),
            ("verification", json!({ "verifiedStatus": "valid" })),
            ("description", json!("Builds things.\nLikes cats.")),
            ("followersCount", json!(5)),
            ("followsCount", json!(0)),
            ("postsCount", json!(7)),
        ] {
            person[name] = value;
        }
        assert_eq!(
            read(Reader::Bluesky, &person.to_string()),
            [json!({
                "name": "Ann B", "handle": "ann.example", "verified": true, "joined": "2023-04-12T04:53:57Z",
                "followers": 5, "following": 0, "posts": 7, "url": "https://bsky.app/profile/ann.example",
                "text": "Builds things.\nLikes cats.",
            })]
        );
        // Bluesky says of everybody else that they are not.
        person["verification"] = json!({ "verifiedStatus": "none" });
        let found = read(Reader::Bluesky, &person.to_string());
        assert!(found[0].get("verified").is_none(), "{found:?}");
        let person = bluesky_person("ann.example", &[MEMBERS_ONLY]);
        assert!(read(Reader::Bluesky, &person.to_string()).is_empty());
        let wrong = r#"{"error":"InvalidRequest","message":"Profile not found"}"#;
        assert!(read(Reader::Bluesky, wrong).is_empty());
    }

    /// A person can ask Bluesky to show what they post only to people with an
    /// account, and it is left out wherever it turns up.
    #[test]
    fn bluesky_reads_a_thread_and_leaves_out_what_is_for_members() {
        let reply =
            |post: Value| json!({ "$type": "app.bsky.feed.defs#threadViewPost", "post": post });
        let thread = |asked: Value| {
            json!({ "thread": { "post": asked, "replies": [
                reply(bluesky_post("bob.example", "few", 1, &[])),
                reply(bluesky_post("shy.example", "hidden", 90, &[MEMBERS_ONLY])),
                json!({ "$type": "app.bsky.feed.defs#blockedPost", "blocked": true }),
                reply(bluesky_post("cat.example", "many", 8, &[])),
            ] } })
            .to_string()
        };
        let page = thread(bluesky_post("ann.example", "asked", 3, &[]));
        let found = read(Reader::Bluesky, &page);
        assert_eq!(
            found[0],
            json!({
                "author": "ann.example", "name": "Ann B", "posted": "2026-12-30T23:00:00Z", "likes": 3,
                "url": "https://bsky.app/profile/ann.example/post/asked", "text": "asked",
            })
        );
        let texts: Vec<&Value> = found.iter().map(|one| &one["text"]).collect();
        assert_eq!(texts, ["asked", "many", "few"]);
        assert_eq!(Reader::Bluesky.read(&page, 1).len(), 2);
        let hidden = thread(bluesky_post("shy.example", "a", 1, &[MEMBERS_ONLY]));
        assert!(read(Reader::Bluesky, &hidden).is_empty());
        let gone = r#"{"thread":{"$type":"app.bsky.feed.defs#notFoundPost","notFound":true}}"#;
        assert!(read(Reader::Bluesky, gone).is_empty());
    }

    #[test]
    fn bluesky_keeps_what_is_shown_below_a_post() {
        let post = |shown: Value| {
            let mut post = bluesky_post("ann.example", "a", 0, &[]);
            // The app cuts a long address in the text and keeps it here, by
            // the bytes that it takes up.
            post["record"] = json!({ "createdAt": "2026-12-30T23:00:00Z", "text": "H\u{e9}! example.org/a\u{2026} and @bob or example.org/c\u{2026}", "facets": [
                { "index": { "byteStart": 5, "byteEnd": 21 }, "features": [{ "$type": "app.bsky.richtext.facet#link", "uri": "https://example.org/a/long" }] },
                { "index": { "byteStart": 26, "byteEnd": 30 }, "features": [{ "$type": "app.bsky.richtext.facet#mention", "did": "did:plc:b" }] },
                { "index": { "byteStart": 34, "byteEnd": 50 }, "features": [{ "uri": "https://example.org/c/long" }] },
                { "index": { "byteStart": 2, "byteEnd": 900 }, "features": [{ "uri": "https://example.org/out-of-range" }] },
                { "index": { "byteStart": 2, "byteEnd": 3 }, "features": [{ "uri": "https://example.org/inside-a-letter" }] },
            ] });
            post["embed"] = shown;
            let found = read(Reader::Bluesky, &json!({ "posts": [post] }).to_string());
            found[0].clone()
        };
        let plain = post(json!(null));
        assert_eq!(
            plain["text"],
            "H\u{e9}! https://example.org/a/long and @bob or https://example.org/c/long"
        );
        assert!(plain.get("link").is_none() && plain.get("pictures").is_none());
        // A card for a link that the text has already says nothing new.
        for (card, link) in [
            ("https://example.org/a/long", None),
            ("https://example.org/b", Some("https://example.org/b")),
        ] {
            let found = post(json!({ "external": { "uri": card, "title": "T" } }));
            assert_eq!(found.get("link").and_then(Value::as_str), link);
        }
        let pictures =
            json!({ "images": [{ "alt": "A cat" }, { "alt": " " }, { "alt": "Two cats" }] });
        let found = post(pictures.clone());
        assert_eq!(
            (&found["pictures"], &found["shows"]),
            (&json!(3), &json!("A cat; Two cats"))
        );
        let film = post(json!({ "playlist": "https://video.example/a.m3u8", "alt": "A dog runs" }));
        assert_eq!(
            (&film["video"], &film["shows"]),
            (&json!(true), &json!("A dog runs"))
        );
        // A quoted post comes alone or beside pictures.
        let quoted = |marks: &[&str]| json!({ "author": bluesky_person("bob.example", marks), "value": { "text": "theirs" } });
        for (shown, count) in [
            (json!({ "record": quoted(&[]) }), None),
            (
                json!({ "media": pictures, "record": { "record": quoted(&[]) } }),
                Some(3),
            ),
        ] {
            let found = post(shown);
            assert_eq!(found.get("pictures").and_then(Value::as_u64), count);
            assert_eq!(
                (&found["shared_from"], &found["shared_text"]),
                (&json!("bob.example"), &json!("theirs"))
            );
        }
        let hidden = post(json!({ "record": quoted(&[MEMBERS_ONLY]) }));
        assert!(hidden.get("shared_text").is_none(), "{hidden}");
    }

    #[test]
    fn bluesky_says_who_shared_a_post_in_a_feed() {
        let feed = json!({ "feed": [
            { "post": bluesky_post("bob.example", "theirs", 2, &[]), "reason": { "by": { "handle": "ann.example" } } },
            { "post": bluesky_post("shy.example", "hidden", 2, &[MEMBERS_ONLY]), "reason": { "by": { "handle": "ann.example" } } },
            { "post": bluesky_post("ann.example", "own", 2, &[]) },
        ] })
        .to_string();
        let found = read(Reader::Bluesky, &feed);
        let who: Vec<_> = found
            .iter()
            .map(|one| (one["text"].as_str(), one.get("reposted_by")))
            .collect();
        assert_eq!(
            who,
            [
                (Some("theirs"), Some(&json!("ann.example"))),
                (Some("own"), None)
            ]
        );
        assert_eq!(Reader::Bluesky.read(&feed, 1).len(), 1);
    }

    #[test]
    fn stack_exchange_puts_the_accepted_answer_first() {
        let answer = |id: u32, votes: i32, accepted: bool| {
            json!({
                "answer_id": id, "score": votes, "is_accepted": accepted, "creation_date": 1_798_671_600,
                "owner": { "display_name": "B&#246;b" }, "body_markdown": "Use `a &amp;&amp; b`.\r\n\r\n    let x = &lt;y&gt;;\r\n",
            })
        };
        let question = json!({
            "title": "Why &quot;a&quot;?", "link": "https://unix.stackexchange.com/questions/1/why", "tags": ["rust", "c++"],
            "score": -2, "answer_count": 3, "accepted_answer_id": 12, "view_count": 9, "creation_date": 1_798_671_600,
            "owner": { "display_name": "Ann" }, "body_markdown": "It says:\r\n\r\n&gt; no",
            "answers": [answer(11, 40, false), answer(13, -1, false), answer(12, 3, true)],
        });
        let page = json!({ "items": [question], "has_more": false }).to_string();
        let found = read(Reader::StackExchange, &page);
        assert_eq!(
            found[0],
            json!({
                "title": "Why \"a\"?", "author": "Ann", "posted": "2026-12-30T23:00:00Z", "votes": -2, "answers": 3,
                "solved": true, "views": 9, "tags": "rust, c++", "url": "https://unix.stackexchange.com/questions/1/why",
                "text": "It says:\n\n> no",
            })
        );
        assert_eq!(
            found[1],
            json!({
                "author": "B\u{f6}b", "posted": "2026-12-30T23:00:00Z", "votes": 3, "accepted": true,
                "url": "https://unix.stackexchange.com/a/12", "text": "Use `a && b`.\n\n    let x = <y>;",
            })
        );
        let votes: Vec<&Value> = found.iter().skip(1).map(|one| &one["votes"]).collect();
        assert_eq!(votes, [3, 40, -1]);
        assert_eq!(Reader::StackExchange.read(&page, 1).len(), 2);

        // A list has no words in it, and its links lead to them.
        let other = json!({ "title": "T", "link": "https://stackoverflow.com/questions/2/t", "score": 1, "answer_count": 0 });
        let list = json!({ "items": [other.clone(), other] }).to_string();
        let found = read(Reader::StackExchange, &list);
        let want = json!({ "title": "T", "votes": 1, "answers": 0, "url": "https://stackoverflow.com/questions/2/t" });
        assert_eq!(found, [want.clone(), want]);
        assert_eq!(Reader::StackExchange.read(&list, 1).len(), 1);
        // One answer on its own leads to its question.
        let mut one = answer(12, 3, true);
        one["link"] = json!("https://unix.stackexchange.com/questions/1/why/12#12");
        one["title"] = json!("Why &quot;a&quot;?");
        let page = json!({ "items": [one] }).to_string();
        let found = read(Reader::StackExchange, &page);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["title"], "Why \"a\"?");
        assert_eq!(
            found[0]["url"],
            "https://unix.stackexchange.com/questions/1/why/12#12"
        );
        for broken in ["", "{}", r#"{"items":[]}"#, r#"{"items":null}"#] {
            assert!(read(Reader::StackExchange, broken).is_empty(), "{broken}");
        }
    }

    #[test]
    fn tiktok_reads_a_profile_and_a_hashtag() {
        let state = |shown: Value| {
            let state = json!({ "source": { "data": { "/embed/x": shown, "strategy": {} } } });
            format!("<script id=\"__FRONTITY_CONNECT_STATE__\" type=\"application/json\">{state}</script>")
        };
        let video = json!({ "id": "6718335390845095173", "desc": "hi", "playCount": 9, "authorUniqueId": "ann" });
        let profile = state(json!({
            "userInfo": { "uniqueId": "ann", "nickname": "Ann", "verified": false, "followerCount": 5, "heartCount": -1_587_268_115, "signature": "bio" },
            "videoList": [video.clone()],
        }));
        assert_eq!(
            read(Reader::Tiktok, &profile),
            [
                json!({ "name": "Ann", "handle": "ann", "followers": 5, "url": "https://www.tiktok.com/@ann", "text": "bio" }),
                json!({ "posted": "2019-07-27T13:32:33Z", "plays": 9, "url": "https://www.tiktok.com/@ann/video/6718335390845095173", "text": "hi" }),
            ]
        );
        let tag = state(json!({
            "playlistEndpoint": "cats", "embedInfo": { "videoCount": "12", "viewCount": "3400" },
            "videoList": [video],
        }));
        let found = read(Reader::Tiktok, &tag);
        assert_eq!(
            found[0],
            json!({ "hashtag": "cats", "videos": 12, "views": 3400 })
        );
        assert_eq!(found[1]["author"], "ann");
    }

    #[test]
    fn tiktok_reads_a_video_and_a_post_of_pictures() {
        let page = |name: &str, shown: Value| {
            let state = json!({ "__DEFAULT_SCOPE__": { "webapp.app-context": {}, name: shown } });
            format!("<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">{state}</script>")
        };
        let video = json!({
            "id": "7724530628019948814", "desc": "hi #space ", "createTime": "1798671600",
            "author": { "uniqueId": "ann", "nickname": "Ann", "verified": true },
            "video": { "duration": 84 },
            "music": { "title": "original sound", "authorName": "Ann" },
            "stats": { "diggCount": 7, "playCount": 1 },
            "statsV2": { "playCount": "15100", "commentCount": "0", "shareCount": "31", "collectCount": "52" },
        });
        let facts = json!({
            "author": "ann", "name": "Ann", "verified": true, "posted": "2026-12-30T23:00:00Z", "length": "1:24",
            "sound": "original sound by Ann", "plays": 15100, "likes": 7, "comments": 0, "shares": 31, "saves": 52,
            "url": "https://www.tiktok.com/@ann/video/7724530628019948814", "text": "hi #space",
        });
        // A phone gets the same facts under another name.
        for name in ["webapp.video-detail", "webapp.reflow.video.detail"] {
            let shown = json!({ "statusCode": 0, "itemInfo": { "itemStruct": video.clone() } });
            let found = read(Reader::TiktokVideo, &page(name, shown));
            assert_eq!(found.len(), 1, "{name}");
            assert_eq!(found[0], facts, "{name}");
        }
        let pictures = json!({ "itemInfo": { "itemStruct": {
            "id": "1", "author": { "uniqueId": "ann" }, "video": { "duration": 0 },
            "music": { "title": "original sound - Ann B", "authorName": "Ann B" },
            "imagePost": { "title": "Three hats", "images": [{}, {}, {}] },
        }}});
        assert_eq!(
            read(Reader::TiktokVideo, &page("webapp.video-detail", pictures)),
            [json!({
                "title": "Three hats", "author": "ann", "pictures": 3, "sound": "original sound - Ann B",
                "url": "https://www.tiktok.com/@ann/photo/1",
            })]
        );
        let gone = json!({ "statusCode": 10204, "statusMsg": "item doesn't exist" });
        assert!(read(Reader::TiktokVideo, &page("webapp.video-detail", gone)).is_empty());
    }

    #[test]
    fn instagram_lists_the_reels_with_a_hashtag() {
        let reel = |code: &str, by: &str, words: Value| json!({ "node": { "code": code, "user": { "username": by }, "caption": words, "play_count": 91_988 } });
        let shown = json!({ "page_info": {}, "edges": [
            reel("Ab1", "ann", json!({ "text": "Two\nlines" })), reel("Ab2", "bob", Value::Null), {}, { "node": {} },
        ]});
        let page = format!(
            "<script type=\"application/json\" data-sjs>{{\"data\":{{\"xig_logged_out_popular_search_media_info\":{shown}}}}}</script>"
        );
        assert_eq!(
            read(Reader::InstagramTag, &page),
            [
                json!({ "author": "ann", "plays": 91988, "url": "https://www.instagram.com/reel/Ab1/", "text": "Two\nlines" }),
                json!({ "author": "bob", "plays": 91988, "url": "https://www.instagram.com/reel/Ab2/" }),
            ]
        );
        assert_eq!(Reader::InstagramTag.read(&page, 1).len(), 1);
        assert!(read(Reader::InstagramTag, "<title>Instagram</title>").is_empty());
    }

    #[test]
    fn instagram_reads_a_profile_and_a_post() {
        let context = json!({ "context": {
            "username": "ann", "full_name": "Ann", "is_verified": true, "followers_count": 12, "posts_count": 3,
            "graphql_media": [{ "shortcode_media": {
                "shortcode": "Ab1", "is_video": true, "taken_at_timestamp": 1_798_659_000,
                "edge_liked_by": { "count": -1 }, "edge_media_to_comment": { "count": 4 },
                "edge_media_to_caption": { "edges": [{ "node": { "text": "a caption" } }] },
            }}],
        }});
        let page = format!(
            "s.handle({{\"contextJSON\":null}}); x={{\"contextJSON\":{}}}",
            Value::String(context.to_string())
        );
        assert_eq!(
            read(Reader::InstagramProfile, &page),
            [
                json!({ "name": "Ann", "handle": "ann", "verified": true, "followers": 12, "posts": 3, "url": "https://www.instagram.com/ann/" }),
                json!({ "posted": "2026-12-30T19:30:00Z", "kind": "video", "comments": 4, "url": "https://www.instagram.com/p/Ab1/", "text": "a caption" }),
            ]
        );
        let post = r#"<div class="SocialProof"><a href="https://www.instagram.com/p/Ab1/?utm=1">134,370 likes</a></div>
            <div class="Caption"><a class="CaptionUsername" href="u">ann</a><br /><br />Line one<br />line two <a href="/explore/tags/a/">#a</a><div class="CaptionComments"><a class="CaptionCommentsExpand">View all 845 comments</a></div></div>"#;
        assert_eq!(
            read(Reader::InstagramPost, post),
            [
                json!({ "author": "ann", "likes": 134370, "comments": 845, "url": "https://www.instagram.com/p/Ab1/", "text": "Line one\nline two #a" })
            ]
        );
        // No caption, and names in place of a number.
        let bare = r#"<a class="Username" href="u"><span class="UsernameText">ann</span></a>
            <div class="SocialProof"><a href="https://www.instagram.com/p/Ab2/?utm=1">Liked by bob2 and others</a></div>"#;
        assert_eq!(
            read(Reader::InstagramPost, bare),
            [json!({ "author": "ann", "url": "https://www.instagram.com/p/Ab2/" })]
        );
        let gone = r#"<span class="UsernameText">Instagram</span> The link may be broken"#;
        assert!(read(Reader::InstagramPost, gone).is_empty());
    }

    #[test]
    fn linkedin_reads_every_kind_of_page_it_describes() {
        let page =
            |stated: Value| format!("<script type=\"application/ld+json\">{stated}</script>");
        let count = |kind: &str, count: u32| json!({ "interactionType": format!("http://schema.org/{kind}"), "userInteractionCount": count });

        let job = page(json!({
            "@type": "JobPosting", "title": "Engineer", "hiringOrganization": { "name": "A &amp; B" },
            "jobLocation": [
                { "address": { "addressLocality": "Reston", "addressRegion": "VA", "addressCountry": "US" } },
                { "address": {} },
                { "address": { "addressLocality": "Berlin", "addressCountry": "DE" } },
            ],
            "employmentType": "FULL_TIME", "datePosted": "2026-12-16T21:30:15.000Z",
            "description": "&lt;strong&gt;About&lt;/strong&gt;&lt;br&gt;&lt;ul&gt;&lt;li&gt;One&lt;/li&gt;&lt;li&gt;Two&lt;/li&gt;&lt;/ul&gt;",
        }));
        assert_eq!(
            read(Reader::LinkedinJob, &job),
            [
                json!({ "title": "Engineer", "company": "A & B", "place": "Reston, VA, US; Berlin, DE", "kind": "full time", "posted": "2026-12-16T21:30:15Z", "text": "About\n\n- One\n- Two" })
            ]
        );

        let list = page(json!({ "@type": "ItemList", "itemListElement": [
            { "url": "https://www.linkedin.com/jobs/view/a-at-b-11", "name": "A", "disambiguatingDescription": "B", "description": "Midvale, UT" },
            { "url": "https://www.linkedin.com/jobs/view/c-at-d-12", "name": "C", "disambiguatingDescription": "D", "description": "Remote" },
        ]}));
        let cards = "<li data-urn=\"jobPosting:11\"><b>A</b></li><li data-urn=\"jobPosting:12\"><time datetime=\"2026-12-20\"></time></li>";
        let found = read(Reader::LinkedinJobs, &format!("{list}{cards}"));
        assert_eq!(
            found[1],
            json!({ "title": "C", "company": "D", "place": "Remote", "posted": "2026-12-20", "url": "https://www.linkedin.com/jobs/view/c-at-d-12" })
        );
        // The date of the next card is not taken for a card without one.
        assert!(found[0].get("posted").is_none());

        // The newest comes first, wherever the page states it.
        let person = page(json!({ "@graph": [
            { "@type": "Article", "datePublished": "2019-03-01T00:00:00.000+00:00", "headline": "Old", "url": "https://www.linkedin.com/pulse/old" },
            { "@type": "PublicationIssue", "name": "a paper" },
            { "@type": "DiscussionForumPosting", "datePublished": "2026-12-06T15:46:39.934Z", "author": { "name": "Ann" }, "text": "words", "url": "https://www.linkedin.com/posts/a", "interactionStatistic": count("LikeAction", 7) },
            { "@type": "WebPage" },
            { "@type": "Person", "name": "Ann", "jobTitle": ["CEO", "******* ***"], "worksFor": [{ "name": "B " }, { "name": "*** *" }, { "name": "C" }], "interactionStatistic": count("FollowAction", 9), "sameAs": "https://www.linkedin.com/in/ann" },
        ]}));
        assert_eq!(
            read(Reader::LinkedinProfile, &person),
            [
                json!({ "name": "Ann", "titles": "CEO", "works_at": "B, C", "followers": 9 }),
                json!({ "posted": "2026-12-06T15:46:39Z", "likes": 7, "url": "https://www.linkedin.com/posts/a", "text": "words" }),
                json!({ "title": "Old", "posted": "2019-03-01T00:00:00Z", "url": "https://www.linkedin.com/pulse/old" }),
            ]
        );
        let one = Reader::LinkedinProfile.read(&person, 1);
        assert_eq!(one[1].json()["text"], "words");

        let post = page(json!({
            "@type": "VideoObject", "@id": "https://www.linkedin.com/posts/b", "datePublished": "2026-12-18T00:26:45.000+00:00",
            "headline": "All of it", "description": "All of it, and more", "creator": { "name": "B" }, "commentCount": 30,
            "interactionStatistic": [count("LikeAction", 841), count("CommentAction", 30)],
            "comment": [{ "@type": "Comment", "datePublished": "2026-12-25T11:53:52.602Z", "text": "nice", "author": { "name": "Cy" }, "interactionStatistic": count("LikeAction", 0) }],
        }));
        assert_eq!(
            read(Reader::LinkedinPost, &post),
            [
                json!({ "author": "B", "posted": "2026-12-18T00:26:45Z", "kind": "video", "likes": 841, "comments": 30, "url": "https://www.linkedin.com/posts/b", "text": "All of it, and more" }),
                json!({ "author": "Cy", "posted": "2026-12-25T11:53:52Z", "likes": 0, "text": "nice" }),
            ]
        );
        // The name of a video is not what its post says.
        let named = post.replace("\"headline\"", "\"text\":\"A name\",\"headline\"");
        assert_eq!(
            read(Reader::LinkedinPost, &named)[0]["text"],
            "All of it, and more"
        );

        // A company's followers are not in what it states about itself.
        let company = page(json!({ "@graph": [
            { "@type": "Organization", "name": "C", "description": "One <br>two", "url": "https://www.linkedin.com/company/c" },
        ]}));
        let company =
            format!("<meta name=\"description\" content=\"C | 7,034,226 followers on LinkedIn. One\">{company}");
        assert_eq!(
            read(Reader::LinkedinCompany, &company),
            [
                json!({ "name": "C", "followers": 7_034_226, "url": "https://www.linkedin.com/company/c", "text": "One \ntwo" })
            ]
        );

        // LinkedIn answers a link that is gone with another page, and that one
        // is no answer to what was asked.
        let shown = [
            (Reader::LinkedinJob, job),
            (Reader::LinkedinJobs, list),
            (Reader::LinkedinProfile, person),
            (Reader::LinkedinPost, post),
            (Reader::LinkedinCompany, company),
        ];
        for (reader, _) in &shown {
            for (other, page) in &shown {
                let none = read(*reader, page).is_empty();
                assert_eq!(none, reader != other, "{reader:?} {other:?}");
            }
            assert!(read(*reader, "<title>Sign Up | LinkedIn</title>").is_empty());
        }
    }

    #[test]
    fn facebook_reads_a_page_and_a_post() {
        let page = r#"{"props":{"pageName":"A page","isVerified":true,"followerCountFormatted":"51M","pageURL":"https://www.facebook.com/a?ref=embed_page","timelinePosts":[
            {"message":"hello","createdTime":1798671600,"attachmentType":"none","commentCount":2,"linkTitle":"A story","attachedStory":{"actorName":"B","message":"theirs"}}]}}"#;
        assert_eq!(
            read(Reader::FacebookPage, page),
            [
                json!({ "name": "A page", "verified": true, "followers": "51M", "url": "https://www.facebook.com/a" }),
                json!({ "posted": "2026-12-30T23:00:00Z", "comments": 2, "link_title": "A story", "text": "hello", "shared_from": "B", "shared_text": "theirs" }),
            ]
        );
        let post = r#"<div aria-label="Ann &amp; Co" role="img"></div><abbr data-utime="1451861194">long ago</abbr>
            <div data-testid="post_message" class="x"><div><p>To understan<span class="text_exposed_hide">...</span><span class="text_exposed_show">d it, see <a href="https://l.facebook.com/l.php?u=https%3A%2F%2Fexample.org%2F&amp;h=k">this</a> by <a href="https://www.facebook.com/b?ref=x">B</a>.</span></p></div><span class="text_exposed_hide"> <span class="more"><a href="/p">See more</a></span></span></div>"#;
        assert_eq!(
            read(Reader::FacebookPost, post),
            [
                json!({ "author": "Ann & Co", "posted": "2016-01-03T22:46:34Z", "text": "To understand it, see this (https://example.org/) by B." })
            ]
        );
        // A picture can be posted without a word.
        let picture = post.replace("post_message", "gone");
        assert_eq!(
            read(Reader::FacebookPost, &picture),
            [json!({ "author": "Ann & Co", "posted": "2016-01-03T22:46:34Z" })]
        );
        let gone = "<div>This post is no longer available.</div>";
        assert!(read(Reader::FacebookPost, gone).is_empty());
    }

    /// A piece of a Facebook page with one post in it.
    fn facebook_piece(link: &str, made: u32, by: &str, content: Value, answers: Value) -> String {
        let line = json!([{ "story": { "privacy_scope": {} } }, { "story": { "creation_time": made, "url": link } }]);
        let answers = json!({ "feedback_context": { "feedback_target_with_context": answers } });
        let parts = json!({
            "content": { "story": content },
            "context_layout": { "story": { "actors": [{ "name": by }], "comet_sections": { "metadata": line } } },
            "feedback": { "story": { "story_ufi_container": { "story": answers } } },
        });
        format!("<script type=\"application/json\"  data-sjs>{{\"require\":[[{{\"node\":{{\"comet_sections\":{parts}}}}}]]}}</script>")
    }

    #[test]
    fn facebook_reads_a_group_with_its_newest_post() {
        let link = |post: u32| format!("https://www.facebook.com/groups/a/posts/{post}/");
        let header = r#"<script type="application/json" data-sjs>{"group":{"profile_header_renderer":{"group":{
            "name":"A group","url":"https://www.facebook.com/groups/a/","group_member_profiles":{"formatted_count_text":"15.5K members"},
            "privacy_info":{"title":{"text":"Public group"}}}}}}</script>
            <script type="application/json" data-sjs>{"description_with_entities":null}</script>
            <script type="application/json" data-sjs>{"description_with_entities":{"text":"What it is for"}}</script>"#;
        let counts = json!({ "comet_ufi_summary_and_actions_renderer": { "feedback": {
            "reaction_count": { "count": 7 }, "share_count": { "count": 0 },
            "comment_rendering_instance": { "comments": { "total_count": 5 } },
        }}});
        let new = json!({
            "message": { "text": "new ".repeat(200) },
            "attachments": [{ "media": { "__typename": "GenericAttachmentMedia" } }],
        });
        let old = json!({
            "message": null, "comet_sections": { "message": { "story": { "message": { "text": "the rules" } } } },
            "attachments": [{ "style_type_renderer": { "attachment": { "media": { "__typename": "Photo" } } } }],
        });
        let other = json!({ "message": { "text": "from a page" } });
        let page = [
            header.to_string(),
            facebook_piece(&link(1), 1_798_585_200, "Bob", old, json!({})),
            facebook_piece(
                "https://www.facebook.com/b/posts/9",
                1_798_671_700,
                "Cy",
                other,
                json!({}),
            ),
            facebook_piece(&link(2), 1_798_671_600, "Ann", new, counts).repeat(2),
        ]
        .concat();
        let found = read(Reader::FacebookGroup, &page);
        assert_eq!(
            found[0],
            json!({ "name": "A group", "kind": "Public group", "members": "15.5K", "url": "https://www.facebook.com/groups/a/", "text": "What it is for" })
        );
        assert_eq!(
            found[1],
            json!({
                "author": "Ann", "posted": "2026-12-30T23:00:00Z", "reactions": 7, "comments": 5, "shares": 0,
                "url": link(2), "text": "new ".repeat(200).trim(),
            })
        );
        assert_eq!(
            found[2..],
            [
                json!({ "author": "Bob", "posted": "2026-12-29T23:00:00Z", "kind": "photo", "url": link(1), "text": "the rules" })
            ]
        );
        // A list cuts a long text, because the post's own link has all of it.
        let mut one = Reader::FacebookGroup.read(&page, 1);
        assert_eq!(one.len(), 2);
        shorten(&mut one);
        assert!(one[1].json()["text"].as_str().unwrap().ends_with("..."));
    }

    #[test]
    fn facebook_reads_a_post_in_a_group_with_its_comments() {
        let link = "https://www.facebook.com/groups/a/posts/2/";
        let said = |by: &str, text: &str| json!({ "node": { "author": { "name": by }, "created_time": 1_798_671_660, "body": { "text": text } } });
        let answers = json!({ "comment_list_renderer": { "feedback": { "comment_rendering_instance_for_feed_location": {
            "comments": { "total_count": 5, "edges": [said("Bob", "A rose"), { "node": { "author": null, "body": null } }, said("Cy", "No")] },
        }}}});
        let asked = json!({ "message": { "text": "long ".repeat(200) }, "attachments": [{ "media": { "__typename": "Video" } }] });
        let page = facebook_piece(link, 1_798_671_600, "Ann", asked, answers).repeat(2);
        let found = read(Reader::FacebookGroup, &page);
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0]["author"], "Ann");
        assert_eq!(found[0]["kind"], "video");
        assert_eq!(found[0]["url"], link);
        assert_eq!(
            found[1..],
            [
                json!({ "author": "Bob", "posted": "2026-12-30T23:01:00Z", "text": "A rose" }),
                json!({ "author": "Cy", "posted": "2026-12-30T23:01:00Z", "text": "No" }),
            ]
        );
        // The post that was asked for keeps all of its text.
        let mut one = Reader::FacebookGroup.read(&page, 1);
        assert_eq!(one.len(), 2);
        shorten(&mut one);
        assert_eq!(
            one[0].json()["text"].as_str().unwrap().len(),
            "long ".repeat(200).trim().len()
        );
        let sign_in = r#"<title>Log into Facebook</title><link rel="canonical" href="https://www.facebook.com/login" />"#;
        assert!(read(Reader::FacebookGroup, sign_in).is_empty());
    }

    fn story(id: u32, title: &str, link: &str, about: &str) -> String {
        format!(
            r#"<tr class="athing submission" id="{id}"><td><span class="rank">1.</span></td><td><a id='up_{id}' href='vote?id={id}'></a></td>
            <td class="title"><span class="titleline"><a href="{link}">{title}</a><span class="sitebit"> (<a href="from?site=e">e</a>)</span></span></td></tr>
            <tr><td class="subtext">{about}<span class="age" title="2026-12-30T22:47:32 1798670852"><a href="item?id={id}">2 hours ago</a></span>"#
        )
    }

    #[test]
    fn hacker_news_lists_its_stories_in_their_order() {
        let scored = r#"<span class="score" id="score_1">1,264 points</span> by <a href="user?id=ann"><font color="green">ann</font></a> "#;
        let page = format!(
            "<table>{} | <a href=\"item?id=1\">107&nbsp;comments</a></td></tr>{} | <a href=\"hide?id=2\">hide</a></td></tr></table><a href='?p=2' class='morelink' rel='next'>More</a>",
            story(1, "One &amp; two", "https://example.org/a?b=1&amp;c=2", scored),
            story(2, "Ask HN: Why?", "item?id=2", ""),
        );
        assert_eq!(
            read(Reader::Hackernews, &page),
            [
                json!({ "title": "One & two", "author": "ann", "posted": "2026-12-30T22:47:32Z", "points": 1264, "comments": 107, "link": "https://example.org/a?b=1&c=2", "url": "https://news.ycombinator.com/item?id=1" }),
                json!({ "title": "Ask HN: Why?", "posted": "2026-12-30T22:47:32Z", "url": "https://news.ycombinator.com/item?id=2" }),
            ]
        );
        assert_eq!(Reader::Hackernews.read(&page, 1).len(), 1);
        assert!(read(Reader::Hackernews, "No such item.").is_empty());
    }

    #[test]
    fn a_discussion_says_who_answers_whom() {
        let said = |indent: usize, by: &str, text: &str| {
            format!(
                r#"<tr class="athing comtr" id="9"><td class="ind" indent="{indent}"></td><td><a href="user?id={by}">{by}</a> <span class="age" title="2026-12-30T23:00:00"></span><span class="onstory"></span><div class="comment">{text}</div></td></tr>"#
            )
        };
        let words = |text: &str| {
            format!("<div class=\"commtext c00\">{text}</div><div class=\"reply\"></div>")
        };
        let tree = [
            said(0, "bob", &words("First<p>Then <a href=\"https:&#x2F;&#x2F;example.org&#x2F;long&#x2F;way\" rel=\"nofollow\">https:&#x2F;&#x2F;example.org&#x2F;lo...</a>")),
            said(1, "cy", &words("to bob")),
            said(2, "dee", "[flagged]"),
            said(3, "eve", &words("to dee")),
            said(1, "fay", &words("to bob too")),
            said(0, "gus", &words("to the story")),
            said(1, "", "[deleted]").replace("user?id=", "x"),
            said(2, "hal", &words("to one that is gone")),
        ]
        .concat();
        let head = format!(
            "<table class=\"fatitem\">{} | <a href=\"item?id=1\">6&nbsp;comments</a></td></tr><tr><td><div class=\"toptext\">What I <i>ask</i><p>And why</div></td></tr></table>",
            story(1, "Ask HN: Why?", "item?id=1", "")
        );
        let page = format!("{head}<table border=\"0\" class=\"comment-tree\">{tree}</table><a href='item?id=1&amp;p=2' class='morelink' rel='next'>More</a>");
        let found = read(Reader::Hackernews, &page);
        assert_eq!(
            found[0],
            json!({ "title": "Ask HN: Why?", "posted": "2026-12-30T22:47:32Z", "comments": 6, "url": "https://news.ycombinator.com/item?id=1", "next_page": "https://news.ycombinator.com/item?id=1&p=2", "text": "What I ask\n\nAnd why" })
        );
        assert_eq!(
            found[1],
            json!({ "author": "bob", "posted": "2026-12-30T23:00:00Z", "text": "First\n\nThen https://example.org/long/way" })
        );
        let answers: Vec<(Option<&str>, Option<&str>)> = found[1..]
            .iter()
            .map(|one| {
                (
                    one["author"].as_str(),
                    one.get("reply_to").and_then(Value::as_str),
                )
            })
            .collect();
        assert_eq!(
            answers,
            [
                (Some("bob"), None),
                (Some("cy"), Some("bob")),
                (Some("eve"), Some("dee")),
                (Some("fay"), Some("bob")),
                (Some("gus"), None),
                (Some("hal"), Some("[deleted]")),
            ]
        );
        // Its second page can begin under a comment on the first.
        let later = format!(
            "{head}<table class=\"comment-tree\">{}{}{}</table>",
            said(2, "ivy", &words("goes on")),
            said(3, "jo", &words("to ivy")),
            said(0, "kit", &words("to the story"))
        );
        let later = read(Reader::Hackernews, &later);
        assert_eq!(later[1]["reply_to"], "a comment that is not on this page");
        assert_eq!(later[2]["reply_to"], "ivy");
        assert!(later[3].get("reply_to").is_none());
        // The first is what was asked for, so a limit counts what is under it.
        assert_eq!(Reader::Hackernews.read(&page, 2).len(), 3);

        // A link to a comment starts at the comment, and says which story.
        let one = "<table class=\"fatitem\"><tr class=\"athing\" id=\"9\"><td><a href=\"user?id=bob\">bob</a> <span class=\"age\" title=\"2026-12-30T23:00:00\"></span><span class=\"onstory\"> | on: <a href=\"item?id=1\" title=\"T\">T</a></span><div class=\"commtext c00\">First</div></td></tr></table>";
        let page = format!(
            "{one}<table class=\"comment-tree\">{}</table>",
            said(0, "cy", &words("yes"))
        );
        assert_eq!(
            read(Reader::Hackernews, &page),
            [
                json!({ "author": "bob", "posted": "2026-12-30T23:00:00Z", "story": "https://news.ycombinator.com/item?id=1", "text": "First" }),
                json!({ "author": "cy", "posted": "2026-12-30T23:00:00Z", "text": "yes" }),
            ]
        );
    }

    #[test]
    fn xiaohongshu_reads_a_note_and_a_profile() {
        let page = r#"<script>window.__INITIAL_STATE__={"a":undefined,"note":{"noteDetailMap":{"n1":{"note":{"xsecToken":undefined,"noteId":"n1","title":"T","desc":"say \"undefined\" #tea[话题]#","time":1785154280000,"user":{"nickname":"ann"},"interactInfo":{"likedCount":"1,501","collectedCount":"1万+","commentCount":""}}}},"ids":new Set([])}}</script>"#;
        assert_eq!(
            read(Reader::XiaohongshuNote, page),
            [
                json!({ "title": "T", "author": "ann", "posted": "2026-07-27T12:11:20Z", "likes": 1501, "saves": "1万+", "text": "say \"undefined\" #tea" })
            ]
        );
        let page = r#"{"userPageData":{"basicInfo":{"nickname":"ann","desc":"bio"},"interactions":[{"type":"fans","count":"10+"}]},"notes":[[{"id":"","noteCard":{"displayTitle":"One","time":1777861944000,"cover":undefined,"interactInfo":{"likedCount":"12"}}}],[]]}"#;
        assert_eq!(
            read(Reader::XiaohongshuProfile, page),
            [
                json!({ "name": "ann", "followers": "10+", "text": "bio" }),
                json!({ "title": "One", "posted": "2026-05-04T02:32:24Z", "likes": 12 }),
            ]
        );
    }

    #[test]
    fn a_video_is_read_with_or_without_its_player() {
        let player = json!({ "videoDetails": { "videoId": "v1", "title": "T", "author": "Ann", "lengthSeconds": "3725", "viewCount": "1200", "shortDescription": "all of it" } });
        let page = format!("var ytInitialPlayerResponse = {player};var x;");
        assert_eq!(
            read(Reader::YoutubeVideo, &page),
            [
                json!({ "title": "T", "channel": "Ann", "length": "1:02:05", "views": 1200, "url": "https://www.youtube.com/watch?v=v1", "text": "all of it" })
            ]
        );
        let mut now = player.clone();
        now["videoDetails"]["lengthSeconds"] = json!("0");
        now["microformat"] = json!({ "playerMicroformatRenderer": { "publishDate": "2026-12-30T16:00:00-08:00", "liveBroadcastDetails": { "isLiveNow": true } } });
        let now = &read(
            Reader::YoutubeVideo,
            &format!("ytInitialPlayerResponse = {now};"),
        )[0];
        assert_eq!(now["live"], true);
        assert_eq!(now["posted"], "2026-12-31T00:00:00Z");
        assert!(now.get("length").is_none());
        let around = json!({
            "currentVideoEndpoint": { "watchEndpoint": { "videoId": "v1" } },
            "contents": [
                { "videoPrimaryInfoRenderer": { "title": { "runs": [{ "text": "T" }, { "text": "wo" }] }, "dateText": { "simpleText": "Apr 6, 2016" }, "viewCount": { "videoViewCountRenderer": { "originalViewCount": "62" } } } },
                { "videoSecondaryInfoRenderer": { "owner": { "videoOwnerRenderer": { "title": { "runs": [{ "text": "Ann" }] } } }, "attributedDescription": { "content": "all of it" } } },
            ],
        });
        let page = format!(
            "var ytInitialPlayerResponse = {{\"playabilityStatus\":{{}}}};var ytInitialData = {around};"
        );
        assert_eq!(
            read(Reader::YoutubeVideo, &page),
            [
                json!({ "title": "Two", "channel": "Ann", "posted": "2016-04-06", "views": 62, "url": "https://www.youtube.com/watch?v=v1", "text": "all of it" })
            ]
        );
        assert!(read(Reader::YoutubeVideo, "Before you continue to YouTube").is_empty());
    }

    /// The page the script ran in, as it comes back.
    fn spoken(said: &Value) -> String {
        let said = said.to_string().replace('&', "&amp;").replace('<', "&lt;");
        format!("<html><body><h1>Up to date</h1><pre id=\"transcript\">{said}</pre></body></html>")
    }

    #[test]
    fn a_transcript_gives_the_time_now_and_then() {
        let page = spoken(&json!({ "id": "v1", "status": 200, "lines": [
            ["0:12", "So this"], ["0:19", "is <b> & c."], ["0:41", "Half a"], ["0:45", "minute.\nMore"],
            ["1:12", "no stop"], ["1:40", "yet"], ["1:41", "it goes on"], ["1:02:05", "The end"], ["1:02:06", null],
        ] }));
        assert_eq!(
            read(Reader::YoutubeTranscript, &page),
            [json!({
                "url": "https://www.youtube.com/watch?v=v1",
                "text": "0:12 So this is <b> & c. Half a minute. More\n1:12 no stop yet it goes on\n1:02:05 The end",
            })]
        );
    }

    #[test]
    fn a_video_without_a_transcript_is_told_from_one_to_ask_for_again() {
        let reader = Reader::YoutubeTranscript;
        for (page, answered) in [
            (spoken(&json!({ "status": 200, "lines": [] })), true),
            (spoken(&json!({ "status": 429, "lines": [] })), false),
            (spoken(&json!({ "lines": [], "error": "TypeError" })), false),
            ("<html><body>Up to date</body></html>".to_string(), false),
        ] {
            assert!(read(reader, &page).is_empty(), "{page}");
            assert_eq!(reader.answered(&page), Some(answered), "{page}");
        }
        assert_eq!(Reader::YoutubeVideo.answered(""), None);
    }

    #[test]
    fn a_list_of_videos_is_read_from_every_kind_of_card() {
        let part = |text: &str| json!({ "text": { "content": text } });
        // The name of a channel leads to the channel.
        let tap = json!({ "innertubeCommand": { "browseEndpoint": { "browseId": "UC1" } } });
        let bob = json!({ "text": { "content": "Bob", "commandRuns": [{ "onTap": tap }] } });
        let strip = |text: &str, icon: &str| json!({ "thumbnailOverlayBottomPanelRenderer": { "text": { "simpleText": text }, "icon": { "iconType": icon } } });
        let list = json!({ "contents": [
            { "videoRenderer": { "videoId": "a", "title": { "runs": [{ "text": "A" }] }, "ownerText": { "runs": [{ "text": "Ann" }] }, "viewCountText": { "simpleText": "534,407 views" }, "lengthText": { "simpleText": "7:03" }, "publishedTimeText": { "simpleText": "1y ago" } } },
            { "lockupViewModel": { "contentType": "LOCKUP_CONTENT_TYPE_VIDEO", "contentId": "b", "contentImage": { "thumbnailBadgeViewModel": { "text": "1:32" } },
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "B" }, "metadata": { "contentMetadataViewModel": { "metadataRows": [{ "metadataParts": [part("85K"), part("8h ago")] }] } } } } } },
            { "lockupViewModel": { "contentType": "LOCKUP_CONTENT_TYPE_COURSE", "contentId": "PL1",
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "C" }, "metadata": { "contentMetadataViewModel": { "metadataRows": [{ "metadataParts": [bob, part("Course")] }] } } } } } },
            { "videoRenderer": { "title": { "runs": [{ "text": "no number" }] } } },
            // What a channel's courses, releases and shows are listed with.
            { "playlistRenderer": { "playlistId": "PL3", "title": { "simpleText": "G" }, "videoCount": "10", "videos": [{ "childVideoRenderer": { "title": { "simpleText": "no" } } }] } },
            { "playlistRenderer": { "playlistId": "PL4", "title": { "simpleText": "H" }, "videoCount": "1", "shortBylineText": { "runs": [{ "text": "Cat" }, { "text": ", " }, { "text": "Dan" }, { "text": " \u{b7} " }, { "text": "Album" }] }, "thumbnailOverlays": [strip("1 song", "MUSIC")] } },
            { "playlistRenderer": { "playlistId": "PL7", "title": { "simpleText": "K" }, "videoCount": "1" } },
            { "playlistRenderer": { "playlistId": "PL6", "title": { "simpleText": "J" }, "videoCount": "4", "thumbnailOverlays": [strip("4 lessons", "COURSE")] } },
            { "gridShowRenderer": { "title": { "simpleText": "I" }, "navigationEndpoint": { "browseEndpoint": { "browseId": "VLPL5" } }, "shortBylineText": { "runs": [{ "text": "Ann" }] }, "thumbnailOverlays": [strip("5 episodes", "")] } },
            // The kinds a narrow screen gets.
            { "compactVideoRenderer": { "videoId": "d", "title": { "runs": [{ "text": "D" }] }, "viewCountText": { "runs": [{ "text": "15" }, { "text": " waiting" }] }, "upcomingEventData": { "startTime": "1799236800" }, "thumbnailOverlays": [{ "thumbnailOverlayTimeStatusRenderer": { "style": "UPCOMING" } }] } },
            { "compactVideoRenderer": { "videoId": "f", "title": { "runs": [{ "text": "F" }] }, "viewCountText": { "runs": [{ "text": "179" }, { "text": " watching" }] }, "thumbnailOverlays": [{ "thumbnailOverlayTimeStatusRenderer": { "style": "LIVE" } }] } },
            { "compactPlaylistRenderer": { "playlistId": "PL2", "title": { "runs": [{ "text": "E" }] }, "shortBylineText": { "runs": [{ "text": "Ann" }, { "text": " · " }, { "text": "Playlist" }] }, "videoCountText": { "runs": [{ "text": "13" }, { "text": " videos" }] } } },
        ]});
        let want = [
            json!({ "title": "A", "channel": "Ann", "length": "7:03", "views": 534_407, "age": "1y ago", "url": "https://www.youtube.com/watch?v=a" }),
            json!({ "title": "B", "length": "1:32", "views": "85K", "age": "8h ago", "url": "https://www.youtube.com/watch?v=b" }),
            json!({ "title": "C", "channel": "Bob", "kind": "course", "url": "https://www.youtube.com/playlist?list=PL1" }),
            json!({ "title": "G", "kind": "playlist", "length": "10 videos", "url": "https://www.youtube.com/playlist?list=PL3" }),
            json!({ "title": "H", "channel": "Cat, Dan", "kind": "album", "length": "1 song", "url": "https://www.youtube.com/playlist?list=PL4" }),
            json!({ "title": "K", "kind": "playlist", "length": "1 video", "url": "https://www.youtube.com/playlist?list=PL7" }),
            json!({ "title": "J", "kind": "course", "length": "4 lessons", "url": "https://www.youtube.com/playlist?list=PL6" }),
            json!({ "title": "I", "channel": "Ann", "kind": "show", "length": "5 episodes", "url": "https://www.youtube.com/playlist?list=PL5" }),
            json!({ "title": "D", "views": "15 waiting", "starts": "2027-01-06T12:00:00Z", "url": "https://www.youtube.com/watch?v=d" }),
            json!({ "title": "F", "live": true, "views": "179 watching", "url": "https://www.youtube.com/watch?v=f" }),
            json!({ "title": "E", "channel": "Ann", "kind": "playlist", "length": "13 videos", "url": "https://www.youtube.com/playlist?list=PL2" }),
        ];
        let page = format!("<script>var ytInitialData = {list};</script>");
        assert_eq!(read(Reader::YoutubeVideos, &page), want);
        assert_eq!(Reader::YoutubeVideos.read(&page, 2).len(), 2);
        // A narrow screen gets the same data in a quoted string.
        let quoted = list
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\x22")
            .replace('{', "\\x7b\\n");
        let page = format!("<script>var ytInitialData = '{quoted}';</script>");
        assert_eq!(read(Reader::YoutubeVideos, &page), want);
        // A phone's page does not say on the card what kind of list it is.
        for (tab, kind) in [
            ("courses", "course"),
            ("releases", "album"),
            ("shows", "show"),
            ("podcasts", "podcast"),
            ("playlists", "playlist"),
            ("featured", "playlist"),
        ] {
            let cards = json!([
                { "compactPlaylistRenderer": { "playlistId": "PL1", "title": { "simpleText": "A" } } },
                { "lockupViewModel": { "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST", "contentId": "PL2",
                    "metadata": { "lockupMetadataViewModel": { "title": { "content": "B" } } } } },
            ]);
            let to = |name: &str| json!({ "commandMetadata": { "webCommandMetadata": { "url": format!("/@a/{name}") } } });
            let page = json!({ "contents": { "tabs": [
                { "tabRenderer": { "endpoint": to("courses") } },
                { "tabRenderer": { "endpoint": to(tab), "selected": true, "content": cards } },
            ] } });
            let found = read(Reader::YoutubeVideos, &format!("ytInitialData = {page};"));
            let kinds: Vec<&Value> = found.iter().map(|one| &one["kind"]).collect();
            assert_eq!(kinds, [kind, kind], "{tab}");
        }
    }

    /// A browser reads the script of a page, and it takes more than JSON allows.
    #[test]
    fn a_script_is_read_as_a_browser_reads_it() {
        for (written, said) in [
            (r"cut \ud83d", "cut "),
            (r"\udE00 end", " end"),
            (r"\ud83dx\ude00", "x"),
            (r"\ud83d\ud83d\ude00", "\u{1f600}"),
            (r"\ud83d\u0041", "A"),
            (r"a \x26 b", "a & b"),
            (r"it\'s \/ \n", "it's / \n"),
            ("a\tb\u{0}c", "a b c"),
            ("a\\\nb\\\tc", "a b c"),
            (r#"\\ud83d \"undefined\""#, r#"\ud83d "undefined""#),
        ] {
            for script in [
                format!(r#"{{"b":"{written}"}};"#),
                format!(r#"{{"a":undefined,"b":"{written}"}}"#),
            ] {
                let found = value(&script).unwrap_or_default();
                assert_eq!(found["b"], said, "{script}");
            }
        }
        for broken in [r#"{"a":"\"#, r#"{"a":"\x"#, r#"{"a":"\ud83"#, r#"{"a":"b"#] {
            assert_eq!(value(broken), None, "{broken}");
        }
        // One video with half of an emoji does not lose the others.
        let list = r#"{"contents":[{"videoRenderer":{"videoId":"a","title":{"simpleText":"A \ud83d"}}},{"videoRenderer":{"videoId":"b","title":{"simpleText":"B"}}}]}"#;
        let narrow = list.replace('\\', r"\\").replace('"', r"\x22");
        for page in [
            format!("var ytInitialData = {list};"),
            format!("var ytInitialData = '{narrow}';"),
        ] {
            let found = read(Reader::YoutubeVideos, &page);
            let titles: Vec<&Value> = found.iter().map(|one| &one["title"]).collect();
            assert_eq!(titles, ["A", "B"], "{page}");
        }
    }

    #[test]
    fn a_page_of_shorts_or_playlists_is_a_list_as_well() {
        let short = |id: &str, title: &str, views: Value| {
            let tap = json!({ "innertubeCommand": { "reelWatchEndpoint": { "videoId": id } } });
            let mut text = views;
            text["primaryText"] = json!({ "content": title });
            json!({ "shortsLockupViewModel": { "onTap": tap, "overlayMetadata": text } })
        };
        let row =
            json!({ "secondRow": { "metadataParts": [{ "text": { "content": "90K views" } }] } });
        let line = json!({ "secondaryText": { "content": "1 view" } });
        // As a hashtag lists them.
        let mut said = short("d", "", row.clone());
        said["shortsLockupViewModel"]["overlayMetadata"]["primaryText"] = Value::Null;
        said["shortsLockupViewModel"]["accessibilityText"] =
            json!("D, or not #d, 90 thousand views - play Short");
        let shorts = json!([
            short("a", "A", row),
            short("b", "B", line),
            short("c", "C", json!({})),
            said
        ]);
        let page = |list: &Value| format!("ytInitialData = {};", json!({ "contents": list }));
        let watch = |id: &str| format!("https://www.youtube.com/watch?v={id}");
        assert_eq!(
            read(Reader::YoutubeVideos, &page(&shorts)),
            [
                json!({ "title": "A", "kind": "short", "views": "90K", "url": watch("a") }),
                json!({ "title": "B", "kind": "short", "views": 1, "url": watch("b") }),
                json!({ "title": "C", "kind": "short", "url": watch("c") }),
                json!({ "title": "D, or not #d", "kind": "short", "views": "90K", "url": watch("d") }),
            ]
        );
        // On the channel's own page a playlist does not name the channel.
        let part = |text: &str, to: &str| {
            let tap = json!({ "innertubeCommand": { "browseEndpoint": { "browseId": to } } });
            let text = json!({ "content": text, "commandRuns": [{ "onTap": tap }] });
            json!({ "metadataParts": [{ "text": text }] })
        };
        let list = part("View full playlist", "VLPL1");
        let episode = json!({ "metadataParts": [{ "text": { "content": "The first one" } }] });
        for (kind, rows, videos) in [
            (
                "PLAYLIST",
                json!([part("Playlist", "UC1"), list]),
                "13 videos",
            ),
            ("PODCAST", json!([{}, list]), "14 episodes"),
            ("PODCAST", json!([list]), "14 episodes"),
            ("SHOW", json!([episode, list]), "2 episodes"),
        ] {
            let list = json!([shorts, { "lockupViewModel": {
                "contentType": format!("LOCKUP_CONTENT_TYPE_{kind}"), "contentId": "PL1",
                "contentImage": { "thumbnailBadgeViewModel": { "text": videos } },
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "P" }, "metadata": { "contentMetadataViewModel": { "metadataRows": rows } } } },
            } }]);
            let kind = kind.to_ascii_lowercase();
            assert_eq!(
                read(Reader::YoutubeVideos, &page(&list)),
                [
                    json!({ "title": "P", "kind": kind, "length": videos, "url": "https://www.youtube.com/playlist?list=PL1" })
                ]
            );
        }
    }

    /// What stands on a card moves with the list it is in, so each shape seen
    /// has a line here.
    #[test]
    fn a_card_says_whose_video_it_is_and_when_it_is_live() {
        let card = |rows: &[&[&str]], badge: &str, style: &str| {
            let rows: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let parts: Vec<Value> = row
                        .iter()
                        .map(|text| json!({ "text": { "content": text } }))
                        .collect();
                    json!({ "metadataParts": parts })
                })
                .collect();
            let list = json!({ "contents": [{ "lockupViewModel": {
                "contentType": "LOCKUP_CONTENT_TYPE_VIDEO", "contentId": "b",
                "contentImage": { "thumbnailBadgeViewModel": { "text": badge, "badgeStyle": style } },
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "B" }, "metadata": { "contentMetadataViewModel": { "metadataRows": rows } } } },
            } }] });
            let page = format!(r#"{{"timeZone":"UTC"}}; ytInitialData = {list};"#);
            read(Reader::YoutubeVideos, &page)
        };
        let video = |facts: Value| {
            let mut one = json!({ "title": "B", "url": "https://www.youtube.com/watch?v=b" });
            for (name, fact) in facts.as_object().unwrap() {
                one[name] = fact.clone();
            }
            [one]
        };
        let plain = "THUMBNAIL_OVERLAY_BADGE_STYLE_DEFAULT";
        for rows in [
            &[&["Ann"][..], &["85K views", "8h ago"]][..],
            &[&["Ann"], &["85K views", "8h ago"], &[]],
            &[&["Ann", "Verified"], &["85K views", "8h ago"]],
            &[&["Ann", "Verified", "85K views", "8h ago"]],
        ] {
            let want = video(
                json!({ "channel": "Ann", "length": "1:32", "views": "85K", "age": "8h ago" }),
            );
            assert_eq!(card(rows, "1:32", plain), want, "{rows:?}");
        }
        let live = "THUMBNAIL_OVERLAY_BADGE_STYLE_LIVE";
        assert_eq!(
            card(&[&["Ann"], &["2.4K watching"]], "LIVE", live),
            video(json!({ "channel": "Ann", "live": true, "views": "2.4K watching" }))
        );
        assert_eq!(
            card(
                &[&["15 waiting", "Scheduled for 1/6/27, 4:00 AM"]],
                "Upcoming",
                plain
            ),
            video(json!({ "views": "15 waiting", "starts": "2027-01-06T04:00:00Z" }))
        );
        assert_eq!(
            card(
                &[&["Ann"], &["Premieres 1/6/27, 4:00 AM"]],
                "Upcoming",
                plain
            ),
            video(json!({ "channel": "Ann", "starts": "2027-01-06T04:00:00Z" }))
        );
        for (line, views) in [("No views", 0), ("1 view", 1), ("1,204 views", 1_204)] {
            let want = video(json!({ "views": views, "age": "1m ago" }));
            assert_eq!(card(&[&[line, "1m ago"]], "4K", plain), want, "{line}");
        }
    }

    #[test]
    fn a_coming_video_starts_at_a_time_in_utc() {
        let starts = |zone: &str, line: &str| {
            let list = json!({ "contents": [{ "lockupViewModel": {
                "contentType": "LOCKUP_CONTENT_TYPE_VIDEO", "contentId": "b",
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "B" }, "metadata": { "contentMetadataViewModel": {
                    "metadataRows": [{ "metadataParts": [{ "text": { "content": line } }] }],
                } } } },
            } }] });
            let page = format!(r#"{{"timeZone":"{zone}"}}; ytInitialData = {list};"#);
            read(Reader::YoutubeVideos, &page)[0]["starts"].clone()
        };
        for (line, want) in [
            (
                "Scheduled for 1/6/27, 4:00\u{202f}AM",
                "2027-01-06T04:00:00Z",
            ),
            ("Premieres 12/31/26, 12:05 AM", "2026-12-31T00:05:00Z"),
            ("Premieres 12/31/26, 12:30 PM", "2026-12-31T12:30:00Z"),
            ("Scheduled for 11/16/27, 11:59 PM", "2027-11-16T23:59:00Z"),
            // Not a time of that form, so it stays as it is written.
            ("Scheduled for 06.01.27, 04:00", "06.01.27, 04:00"),
            ("Scheduled for 13/6/27, 4:00 AM", "13/6/27, 4:00 AM"),
            ("Premieres soon", "soon"),
        ] {
            assert_eq!(starts("UTC", line), want, "{line}");
        }
        // In another zone it is left out, because the time would be a wrong one.
        let line = "Scheduled for 1/6/27, 4:00 AM";
        assert_eq!(starts("Europe/Berlin", line), Value::Null);
    }

    #[test]
    fn a_time_with_a_zone_is_given_in_utc() {
        for (written, want) in [
            ("2012-08-29T20:01:36.428000+0000", "2012-08-29T20:01:36Z"),
            ("2026-12-16T21:30:15.000Z", "2026-12-16T21:30:15Z"),
            ("2026-12-30T07:31:20-08:00", "2026-12-30T15:31:20Z"),
            ("2025-12-31T20:00:00-0800", "2026-01-01T04:00:00Z"),
            ("2024-03-01T01:15:00+05:30", "2024-02-29T19:45:00Z"),
            ("2024-03-01T01:15:00-05", "2024-03-01T06:15:00Z"),
            (
                "2024-03-01T01:15:00+9223372036854775807",
                "2024-03-01T01:15:00+9223372036854775807",
            ),
            ("2024-03-01T01:15:00+-900", "2024-03-01T01:15:00+-900"),
            ("2005-04-23", "2005-04-23"),
            ("2026-12-30T07:31:20", "2026-12-30T07:31:20"),
            ("2026-12-30T07:31:20 PST", "2026-12-30T07:31:20 PST"),
            (
                "last week, or perhaps earlier",
                "last week, or perhaps earlier",
            ),
            ("", ""),
        ] {
            assert_eq!(stamp(written), want);
        }
    }

    #[test]
    fn a_time_is_read_on_both_sides_of_a_leap_day() {
        for (at, want) in [
            (1, "1970-01-01T00:00:01Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (1_709_251_199, "2024-02-29T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
            (1_785_154_280_000, "2026-07-27T12:11:20Z"),
        ] {
            assert_eq!(moment(at).unwrap(), want);
        }
        assert!(moment(0).is_none());
        assert!(moment(-5).is_none());
        assert!(moment(i64::MAX).is_none());
        assert_eq!(day("Premiered Apr 26, 2005"), "2005-04-26");
        assert_eq!(day("5 months ago"), "5 months ago");
    }

    #[test]
    fn a_short_number_is_not_read_as_its_first_digits() {
        for (written, want) in [
            ("View 1 comment", json!(1)),
            ("134,370 likes", json!(134_370)),
            // Other languages part the thousands with a space or a dot.
            ("134 370 mentions", json!(134_370)),
            ("134\u{a0}370 J'aime", json!(134_370)),
            ("1.234.567 Mal", json!(1_234_567)),
            ("Liked 12.", json!(12)),
            ("1 comment, 234 likes", json!(1)),
            ("2026 100", json!(2026)),
            ("2.3M likes", json!("2.3M")),
            ("2,3 M likes", json!("2,3")),
            ("12k likes", json!("12k")),
        ] {
            assert_eq!(digits(written), Some(want), "{written}");
        }
        assert_eq!(digits("Comment"), None);
    }

    #[test]
    fn broken_markup_costs_one_walk_and_not_a_failure() {
        let readers = [
            Reader::FacebookGroup,
            Reader::FacebookPage,
            Reader::FacebookPost,
            Reader::Hackernews,
            Reader::InstagramPost,
            Reader::InstagramProfile,
            Reader::InstagramTag,
            Reader::LinkedinCompany,
            Reader::LinkedinJob,
            Reader::LinkedinJobs,
            Reader::LinkedinPost,
            Reader::LinkedinProfile,
            Reader::RedditComment,
            Reader::RedditPost,
            Reader::RedditPosts,
            Reader::RedditThread,
            Reader::Tiktok,
            Reader::TiktokVideo,
            Reader::XPost,
            Reader::XiaohongshuNote,
            Reader::XiaohongshuProfile,
            Reader::YoutubeTranscript,
            Reader::YoutubeVideo,
            Reader::YoutubeVideos,
        ];
        let marks = "id=\"embed-title\" data-testid=\"upvote\" data-postdata=\" \"props\": \"notes\": \"contextJSON\": \"profile_header_renderer\": \"creation_time\": \"xig_logged_out_popular_search_media_info\": ytInitialData = ' class=\"Caption\" data-testid=\"post_message\" \u{8bdd}";
        for page in [
            String::new(),
            "\u{7f8e}<".to_string(),
            marks.to_string(),
            format!("<a {marks}"),
            format!("<a {marks}>\u{98df}</a><b>"),
            "< '".repeat(200_000),
            "<a id=\"embed-title\">".repeat(50_000),
            format!("<div class=\"Caption\">{}", "<div>".repeat(100_000)),
            format!("<div class=\"Caption\">{}", "<".repeat(200_000)),
            format!("<div class=\"Caption\">{}", "</".repeat(200_000)),
            format!("<div class=\"Caption\">{}</div>", "&".repeat(500_000)),
            format!("\"props\":{}", "[".repeat(500_000)),
            "<script type=\"application/json\">{\"creation_time\":[".repeat(20_000),
        ] {
            for reader in readers {
                let _ = reader.read(&page, usize::MAX);
            }
        }
        assert_eq!(
            plain(
                "A<ul><li> <br> </li><li>b</li></ul>c<ol><li></li></ol>",
                false
            ),
            "A\n\n- b\n\nc"
        );
        assert_eq!(plain("a <!-- never closed", false), "a");
        assert_eq!(plain("x<script>var a = '<p>';</script>y", false), "xy");
        assert_eq!(
            decoded("a &amp b &#x27;&#39;&nope; &\u{8bdd};"),
            "a &amp b ''&nope; &\u{8bdd};"
        );
    }
}
