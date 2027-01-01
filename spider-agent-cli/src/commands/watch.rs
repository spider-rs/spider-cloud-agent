//! A remote browser, drawn live in the terminal.
//!
//! Each terminal cell shows two pixels, the upper as its foreground and the
//! lower as its background. When nobody is at a terminal the page's text is
//! written in its place, which is what an agent can use.

use std::fmt::Write as _;
use std::io::{IsTerminal, Read as _, Write as _};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::cli::{Format, Global, Ip, WatchArgs};
use crate::emit::Item;
use crate::exit::{Code, Failure, Run};
use crate::input::{self, Input, Reader, View};
use crate::progress::Log;
use crate::remote::{self, Event, Grid, Options, Seen, Session};
use crate::setup;
use crate::share::{self, Door, Job};

/// How long a page may take to give its text.
pub const READ_WITHIN: Duration = Duration::from_secs(45);
/// How often the page is asked where it is.
const LOOK_EVERY: Duration = Duration::from_millis(1_000);
/// How long the person's hands are off before an agent may open a page.
const HANDS_OFF: Duration = Duration::from_secs(5);
/// How long an Escape waits for the rest of a sequence.
const ESCAPE_WAIT: Duration = Duration::from_millis(100);
/// The size of the page's window. A page that lies about it only moves its own
/// clicks.
const WINDOW: &str = "JSON.stringify([innerWidth,innerHeight])";
/// The picture's header.
const HEADER: usize = 16;

/// Open the page, and draw it or write it.
pub async fn command(global: &Global, args: &WatchArgs, log: Log) -> Run<Code> {
    let url = setup::parse_all(std::slice::from_ref(&args.url))?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::usage("no address"))?;
    let draw =
        global.output.is_none() && !crate::session::active() && std::io::stdout().is_terminal();
    if global.budget.is_some() || global.wall.is_some() {
        return Err(Failure::usage(
            "--budget and --wall do not cover watch yet. --timeout caps how long a page may take to give its text.",
        ));
    }
    let grid = draw.then(size);
    if args.ip == Ip::Mine {
        log.note("the site will see this computer's address");
    }
    let mut door =
        match (args.share, draw && std::io::stdin().is_terminal()) {
            (false, _) => None,
            (true, true) => Some(Door::open().await?),
            (true, false) => return Err(Failure::usage(
                "--share needs a person at a terminal, so it cannot be piped or run by an agent.",
            )),
        };
    let options = Options {
        url: url.clone(),
        ip: args.ip,
        private: draw && std::io::stdin().is_terminal(),
        grid,
    };
    let mut tried = false;
    let (session, outcome) = loop {
        let mut session = Session::open(&options).await?;
        let outcome = if draw {
            watch(&mut session, &url, door.as_mut()).await
        } else {
            text(global, &mut session, &url).await
        };
        if outcome.is_ok() || tried || !session.never_started() {
            break (session, outcome);
        }
        tried = true;
        log.note("no browser started, trying once more");
    };
    if let Some(totals) = session.totals() {
        log.note(format!(
            "through this computer: {} connections, {} bytes in, {} bytes out, {} refused",
            totals.opened, totals.down, totals.up, totals.refused
        ));
    }
    session.close().await;
    outcome
}

/// Write the page's text.
async fn text(global: &Global, session: &mut Session, url: &url::Url) -> Run<Code> {
    let within = global.timeout.map_or(READ_WITHIN, Duration::from_secs);
    let page = session.read(within).await?;
    if page.text.trim().is_empty() {
        return Err(Failure::new(
            Code::Refused,
            format!("{url} came back empty"),
        ));
    }
    let mut emitter = setup::emitter(global, Format::Text)?;
    emitter.write(
        Item::structured(json!({
            "type": "page",
            "url": page.url,
            "title": page.title,
            "body": page.text,
        }))
        .with_url(url.clone())
        .with_text(page.text, "txt"),
    )?;
    emitter.finish()?;
    Ok(Code::Ok)
}

/// Draw pictures and pass on what the person does, until they leave.
async fn watch(session: &mut Session, opened: &url::Url, mut door: Option<&mut Door>) -> Run<Code> {
    let screen = Screen::take(std::io::stdin().is_terminal())?;
    let mut typed = if screen.raw() { listen() } else { None };
    let mut reader = Reader::default();
    let mut escape_at: Option<Instant> = None;
    let mut page = Page::default();
    let mut look = tokio::time::interval(LOOK_EVERY);
    let mut asked: Option<Asked> = None;
    let mut shown = String::new();
    let mut errand: Option<Errand> = None;
    let mut touched: Option<Instant> = None;
    // Agents stay out until the person says otherwise, which is after they
    // have signed in. A form they are halfway through is never replaced.
    let mut lent = false;
    let leave = stopped();
    tokio::pin!(leave);
    loop {
        // A password typed into a session the service has not promised to keep
        // to itself could end up where others read it, and one typed before
        // the site is known could go to anyone.
        let able = typed.is_some() && session.private();
        let known = !page.url.is_empty();
        let hands_on = able && known;
        let lending = door.is_some().then_some(lent);
        let line = page.line(&hint(
            able,
            known,
            lending,
            errand.as_ref().map(|one| &one.url),
        ));
        if line != shown {
            put(&line)?;
            shown = line;
        }
        let hands_off = touched.is_none_or(|at| at.elapsed() >= HANDS_OFF);
        let inputs = tokio::select! {
            () = &mut leave => return Ok(Code::Ok),
            _ = look.tick() => {
                // One question at a time, so a slow page's answers count.
                if asked.as_ref().is_none_or(|asked| asked.at.elapsed() >= remote::ANSWER_WAIT) {
                    asked = Some(Asked {
                        window: session.send(
                            "Runtime.evaluate",
                            json!({ "expression": WINDOW, "returnByValue": true }),
                        ),
                        place: session.send(remote::PLACE, json!({})),
                        at: Instant::now(),
                    });
                }
                if errand.as_mut().is_some_and(|errand| errand.look(session)) {
                    errand = None;
                }
                continue;
            }
            job = async {
                match door.as_mut() {
                    Some(door) => door.jobs.recv().await,
                    None => std::future::pending().await,
                }
            }, if errand.is_none() && hands_on && (!lent || hands_off) => {
                match job {
                    None => door = None,
                    // Whoever asked has gone.
                    Some(job) if job.answer.is_closed() => {}
                    Some(job) => match refusal(lent, opened, &job.url) {
                        Some(why) => {
                            let _ = job.answer.send(Err(why));
                        }
                        None => errand = Some(Errand::start(job, opened.clone(), session)),
                    },
                }
                continue;
            }
            event = session.next() => {
                match event? {
                    Event::Picture(bytes) => {
                        if let Some((drawn, size)) = draw(&bytes) {
                            put(&drawn)?;
                            page.picture = Some(size);
                        }
                    }
                    Event::Reply(reply) => {
                        let id = reply.get("id").and_then(Value::as_u64);
                        if let Some(sent) = &asked {
                            if id == Some(sent.window) {
                                page.window = window(&reply);
                            } else if id == Some(sent.place) {
                                page.url = remote::place(&reply).unwrap_or_default();
                                asked = None;
                            }
                        }
                        if errand.as_mut().is_some_and(|errand| errand.hear(&reply)) {
                            errand = None;
                        }
                    }
                }
                continue;
            }
            bytes = async {
                match typed.as_mut() {
                    Some(typed) => typed.recv().await,
                    None => std::future::pending().await,
                }
            } => match bytes {
                Some(bytes) => {
                    let inputs = reader.take(&bytes);
                    escape_at = reader.waiting().then(|| Instant::now() + ESCAPE_WAIT);
                    inputs
                }
                // The terminal closed.
                None => return Ok(Code::Ok),
            },
            () = tokio::time::sleep_until(escape_at.unwrap_or_else(Instant::now)), if escape_at.is_some() => {
                escape_at = None;
                reader.settle().into_iter().collect()
            }
        };
        for input in inputs {
            if input == Input::Leave {
                return Ok(Code::Ok);
            }
            if !hands_on && errand.is_none() {
                continue;
            }
            if input == Input::Lend {
                lent = !lent && door.is_some();
            } else {
                touched = Some(Instant::now());
            }
            // What the person did was meant for the page before the agent's,
            // so it stops the agent and goes no further.
            if let Some(mut stopped) = errand.take() {
                stopped.finish(Err("the person took the page back".to_string()));
                continue;
            }
            for (method, params) in input::commands(&input, page.view()) {
                session.send(method, params);
            }
        }
    }
}

/// The person or the system asked this command to end.
///
/// Every way out goes through the same return, so the terminal is given back
/// and the service is told to end the session.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let one = |kind| async move {
            match signal(kind) {
                Ok(mut signal) => {
                    signal.recv().await;
                }
                Err(_) => std::future::pending().await,
            }
        };
        tokio::select! {
            () = one(SignalKind::interrupt()) => {}
            () = one(SignalKind::terminate()) => {}
            () = one(SignalKind::hangup()) => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Questions about the page that are not answered yet.
struct Asked {
    window: u64,
    place: u64,
    at: Instant,
}

/// The size of the page's window.
fn window(reply: &Value) -> Option<(f64, f64)> {
    let text = reply.pointer("/result/result/value")?.as_str()?;
    let (width, height) = serde_json::from_str::<(f64, f64)>(text).ok()?;
    (width > 0.0 && height > 0.0).then_some((width, height))
}

/// Why an agent may not open a page, when it may not.
fn refusal(lent: bool, opened: &url::Url, asked: &url::Url) -> Option<String> {
    if !lent {
        return Some(
            "The person has not let agents in yet. Ask them to sign in and press Ctrl-G in the watch window.".to_string(),
        );
    }
    (!share::on_site(opened, asked)).then(|| {
        format!(
            "{asked} is not on {}, the site this session is shared for",
            opened.host_str().unwrap_or_default()
        )
    })
}

/// What the person can do now: `able` is whether this terminal can pass on what
/// they do, and `known` whether the browser has said which page it shows. A busy
/// page can keep it from saying so for a while.
fn hint(able: bool, known: bool, lent: Option<bool>, reading: Option<&url::Url>) -> String {
    if let Some(url) = reading {
        return format!("an agent is reading {}, any key stops it", url.path());
    }
    let words = match (able, known, lent) {
        (false, _, _) => "view only, Ctrl-C leaves",
        (true, false, _) => "the page is loading, Ctrl-C leaves",
        (true, true, Some(true)) => "agents may read, Ctrl-G keeps them out, Ctrl-C leaves",
        (true, true, Some(false)) => "sign in, then Ctrl-G lets agents read, Ctrl-C leaves",
        (true, true, None) => "click and type, Ctrl-C leaves",
    };
    words.to_string()
}

/// A page an agent asked for, while it loads.
struct Errand {
    url: url::Url,
    opened: url::Url,
    /// Taken when the answer is given.
    answer: Option<oneshot::Sender<Result<Seen, String>>>,
    deadline: Instant,
    /// The command that opens the page, until it is answered. The page before
    /// it is still there until then.
    opening: Option<u64>,
    round: Option<Round>,
    last: Option<Seen>,
}

/// One reading of the page, between two looks at where the browser is.
///
/// The text counts only when both looks agree, so a page that moved while it
/// was read is never taken for the one before or after.
struct Round {
    before: u64,
    text: u64,
    after: u64,
    at: Instant,
    place: Option<String>,
    seen: Option<Seen>,
}

impl Round {
    fn new(before: u64, text: u64, after: u64) -> Round {
        Round {
            before,
            text,
            after,
            at: Instant::now(),
            place: None,
            seen: None,
        }
    }
}

impl Errand {
    fn start(job: Job, opened: url::Url, session: &mut Session) -> Errand {
        let opening = session.send("Page.navigate", json!({ "url": job.url.as_str() }));
        Errand {
            url: job.url,
            opened,
            answer: Some(job.answer),
            deadline: Instant::now() + job.within,
            opening: Some(opening),
            round: None,
            last: None,
        }
    }

    /// Read the page again. True when it is over: time is up, or whoever
    /// asked has gone.
    fn look(&mut self, session: &mut Session) -> bool {
        if self.answer.as_ref().is_none_or(oneshot::Sender::is_closed) {
            return true;
        }
        if Instant::now() >= self.deadline {
            let had = self.last.take();
            return self.finish(had.ok_or_else(|| "the page did not load in time".to_string()));
        }
        let free = self
            .round
            .as_ref()
            .is_none_or(|round| round.at.elapsed() >= remote::ANSWER_WAIT);
        if self.opening.is_none() && free {
            let before = session.send(remote::PLACE, json!({}));
            let text = session.send(
                "Runtime.evaluate",
                json!({ "expression": remote::READ, "returnByValue": true }),
            );
            let after = session.send(remote::PLACE, json!({}));
            self.round = Some(Round::new(before, text, after));
        }
        false
    }

    /// Take a reply. True when it was the last one needed.
    fn hear(&mut self, reply: &Value) -> bool {
        let Some(id) = reply.get("id").and_then(Value::as_u64) else {
            return false;
        };
        if Some(id) == self.opening {
            self.opening = None;
            let failed = reply
                .pointer("/result/errorText")
                .or_else(|| reply.pointer("/error/message"))
                .and_then(Value::as_str);
            return match failed {
                Some(why) => self.finish(Err(format!("the page did not open: {why}"))),
                None => false,
            };
        }
        let Some(round) = &mut self.round else {
            return false;
        };
        if id == round.before {
            round.place = remote::place(reply);
        } else if id == round.text {
            round.seen = remote::seen(reply);
        } else if id == round.after {
            let (place, seen) = (round.place.take(), round.seen.take());
            self.round = None;
            return self.judge(place, seen, remote::place(reply));
        }
        false
    }

    /// Decide what one reading is worth.
    fn judge(&mut self, before: Option<String>, seen: Option<Seen>, after: Option<String>) -> bool {
        let (Some(before), Some(after)) = (before, after) else {
            return false;
        };
        if before != after {
            self.last = None;
            return false;
        }
        let stayed =
            url::Url::parse(&after).is_ok_and(|landed| share::on_site(&self.opened, &landed));
        if !stayed {
            return self.finish(Err(
                "the page led to another site, so it was not read".to_string()
            ));
        }
        let Some(mut seen) = seen else {
            return false;
        };
        seen.url = after;
        if seen.stands(self.last.as_ref()) {
            return self.finish(Ok(seen));
        }
        self.last = Some(seen);
        false
    }

    /// Give the answer.
    fn finish(&mut self, found: Result<Seen, String>) -> bool {
        if let Some(answer) = self.answer.take() {
            // The agent may have stopped waiting.
            let _ = answer.send(found);
        }
        true
    }
}

/// What is known of the page on screen.
#[derive(Default)]
struct Page {
    url: String,
    window: Option<(f64, f64)>,
    picture: Option<Grid>,
}

impl Page {
    /// How the picture lies over the page, once both are known.
    fn view(&self) -> Option<View> {
        let (width, height) = self.window?;
        let Grid { cols, rows } = self.picture?;
        Some(View {
            cols,
            rows,
            width,
            height,
        })
    }

    /// The line under the picture: where the page is, and how to leave.
    ///
    /// A person about to type a password needs to see whose page it is, so
    /// the host comes first and is never the part that is cut.
    fn line(&self, hint: &str) -> String {
        let Some(Grid { cols, rows }) = self.picture else {
            return String::new();
        };
        let host = url::Url::parse(&self.url)
            .ok()
            .map(|url| match (url.scheme(), url.host_str()) {
                ("https", Some(host)) => host.to_string(),
                ("http", Some(host)) => format!("not secure: {host}"),
                _ => String::new(),
            })
            .unwrap_or_default();
        let text: String = format!("{host}  {hint}")
            .chars()
            .filter(|letter| !letter.is_control())
            .take(usize::from(cols).max(host.chars().count()))
            .collect();
        format!("\x1b[{};1H\x1b[0m\x1b[2K{text}", rows + 1)
    }
}

/// Bytes from the keyboard and the mouse.
///
/// Read on a thread of its own. The runtime's reader would hold the process
/// open at the end until one more key was pressed.
fn listen() -> Option<mpsc::UnboundedReceiver<Vec<u8>>> {
    let (sender, receiver) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("keys".into())
        .spawn(move || {
            let mut buffer = [0u8; 4096];
            let mut stdin = std::io::stdin().lock();
            while let Ok(read @ 1..) = stdin.read(&mut buffer) {
                let bytes = buffer.get(..read).unwrap_or_default().to_vec();
                if sender.send(bytes).is_err() {
                    break;
                }
            }
        })
        .ok()?;
    Some(receiver)
}

fn put(text: &str) -> Run<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()?;
    Ok(())
}

/// The terminal's second screen, given back when this is dropped, so the
/// person's own lines are still there afterwards.
struct Screen {
    /// The terminal's settings from before, when they were changed.
    before: Option<String>,
}

impl Screen {
    /// Take the screen, and the keyboard and mouse too when `hands_on`.
    fn take(hands_on: bool) -> Run<Screen> {
        // Without the old settings there is no way back, so nothing changes.
        let before = hands_on
            .then(|| stty(&["-g"]))
            .flatten()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        let screen = Screen {
            before: before.filter(|_| stty(&["raw", "-echo"]).is_some()),
        };
        put("\x1b[?1049h\x1b[?25l\x1b[2J")?;
        if screen.raw() {
            put(input::REPORT_ON)?;
        }
        Ok(screen)
    }

    /// Whether keys arrive one at a time.
    fn raw(&self) -> bool {
        self.before.is_some()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // Nothing can be done about a terminal that has gone.
        if let Some(before) = &self.before {
            let _ = put(input::REPORT_OFF);
            let _ = stty(&[before]);
        }
        let _ = put("\x1b[0m\x1b[?25h\x1b[?1049l");
    }
}

/// Ask the system's own tool about this terminal, or have it change it.
///
/// Doing it directly takes unsafe code. Windows has no such tool, so there the
/// page can be watched and not used.
fn stty(words: &[&str]) -> Option<String> {
    let out = Command::new("stty")
        .args(words)
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())
        .flatten()
}

/// The terminal's size, or a common one when it cannot be read.
fn size() -> Grid {
    stty(&["size"])
        .as_deref()
        .and_then(parse_size)
        .unwrap_or(Grid {
            cols: 120,
            rows: 36,
        })
}

/// Rows and columns, with one row left free so the last line does not scroll.
fn parse_size(text: &str) -> Option<Grid> {
    let (rows, cols) = text.trim().split_once(' ')?;
    let grid = Grid {
        cols: cols.parse().ok()?,
        rows: rows.parse::<u16>().ok()?.checked_sub(1)?,
    };
    (grid.cols > 0 && grid.rows > 0).then_some(grid)
}

/// The text that draws one picture and its size, or nothing when it is not one.
fn draw(bytes: &[u8]) -> Option<(String, Grid)> {
    let header = bytes.get(..HEADER)?;
    if !header.starts_with(b"NVT1") {
        return None;
    }
    let number = |at: usize| {
        let pair = header.get(at..at + 2)?;
        Some(u16::from_le_bytes(pair.try_into().ok()?))
    };
    let size = Grid {
        cols: number(12)?,
        rows: number(14)?,
    };
    let (cols, rows) = (usize::from(size.cols), usize::from(size.rows));
    let pixels = bytes.get(HEADER..)?;
    let line = cols * 3;
    if line == 0 || rows == 0 || pixels.len() != line * 2 * rows {
        return None;
    }
    let mut out = String::with_capacity(cols * rows * 24);
    out.push_str("\x1b[H");
    for (row, pair) in pixels.chunks_exact(line * 2).enumerate() {
        if row > 0 {
            out.push_str("\r\n");
        }
        let (top, bottom) = pair.split_at(line);
        let mut before = None;
        for (upper, lower) in top.as_chunks::<3>().0.iter().zip(bottom.as_chunks::<3>().0) {
            // A run of one color is set once.
            if before != Some((upper, lower)) {
                let ([r, g, b], [x, y, z]) = (upper, lower);
                let _ = write!(out, "\x1b[38;2;{r};{g};{b};48;2;{x};{y};{z}m");
                before = Some((upper, lower));
            }
            out.push('▀');
        }
        out.push_str("\x1b[0m");
    }
    Some((out, size))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn picture(cols: u16, rows: u16, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = b"NVT1\x01\0\0\0\0\0\0\0".to_vec();
        bytes.extend_from_slice(&cols.to_le_bytes());
        bytes.extend_from_slice(&rows.to_le_bytes());
        bytes.extend_from_slice(pixels);
        bytes
    }

    #[test]
    fn a_picture_becomes_cells_of_two_pixels() {
        let (drawn, size) = draw(&picture(2, 1, &[1, 2, 3, 1, 2, 3, 4, 5, 6, 4, 5, 6])).unwrap();
        assert_eq!(size, Grid { cols: 2, rows: 1 });
        assert_eq!(drawn, "\x1b[H\x1b[38;2;1;2;3;48;2;4;5;6m▀▀\x1b[0m");
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_not_drawn() {
        assert!(draw(&picture(2, 1, &[0; 11])).is_none());
        assert!(draw(&picture(0, 0, &[])).is_none());
        assert!(draw(b"NVT1").is_none());
        assert!(draw(&[0; 40]).is_none());
    }

    #[test]
    fn the_line_under_the_picture_names_the_site() {
        let mut page = Page {
            picture: Some(Grid { cols: 20, rows: 10 }),
            window: window(&json!({ "result": { "result": { "value": "[800,600]" } } })),
            url: "https://accounts.example.com/login?x=1".into(),
        };
        let line = page.line("click and type");
        assert!(line.starts_with("\x1b[11;1H"));
        assert!(line.contains("accounts.example.com"));
        page.url = "http://example.com/".into();
        assert!(page.line("").contains("not secure: example.com"));
        assert_eq!(page.view().unwrap().width, 800.0);
    }

    #[test]
    fn an_agent_waits_outside_until_the_person_lets_it_in() {
        let opened = url::Url::parse("https://www.example.org/login").unwrap();
        let page = url::Url::parse("https://example.org/a").unwrap();
        let away = url::Url::parse("https://mail.example.org/").unwrap();
        assert!(refusal(false, &opened, &page).unwrap().contains("Ctrl-G"));
        assert!(refusal(true, &opened, &page).is_none());
        assert!(refusal(true, &opened, &away).is_some());
        assert!(hint(true, true, Some(false), None).contains("Ctrl-G lets agents read"));
        assert!(hint(true, false, Some(false), None).contains("the page is loading"));
        assert!(hint(false, true, Some(false), None).contains("view only"));
        assert!(hint(true, false, Some(true), Some(&page)).contains("any key stops it"));
    }

    fn errand(url: &str) -> (Errand, oneshot::Receiver<Result<Seen, String>>) {
        let (answer, heard) = oneshot::channel();
        let errand = Errand {
            url: url::Url::parse(url).unwrap(),
            opened: url::Url::parse("https://www.example.org/login").unwrap(),
            answer: Some(answer),
            deadline: Instant::now() + Duration::from_secs(60),
            opening: Some(1),
            round: None,
            last: None,
        };
        (errand, heard)
    }

    /// Run one reading: where the browser is before, what the page says of
    /// itself, and where the browser is after.
    fn round(errand: &mut Errand, before: &str, claims: &str, text: &str, after: &str) -> bool {
        errand.round = Some(Round::new(2, 3, 4));
        let place = |id: u64, url: &str| json!({ "id": id, "result": { "frameTree": { "frame": { "url": url } } } });
        let packed = json!([claims, "T", "complete", text]).to_string();
        assert!(!errand.hear(&place(2, before)));
        assert!(!errand.hear(&json!({ "id": 3, "result": { "result": { "value": packed } } })));
        errand.hear(&place(4, after))
    }

    #[test]
    fn an_agent_gets_the_page_it_asked_for_once_it_settles() {
        let page = "https://example.org/a";
        let (mut errand, mut heard) = errand(page);
        assert!(!errand.hear(&json!({ "id": 1, "result": { "frameId": "f" } })));
        assert!(!round(&mut errand, page, page, "New", page));
        assert!(!errand.hear(&json!({ "id": 9, "result": {} })));
        assert!(round(&mut errand, page, page, "New", page));
        assert_eq!(heard.try_recv().unwrap().unwrap().text, "New");
    }

    #[test]
    fn a_page_cannot_claim_to_be_on_the_shared_site() {
        let away = "https://mail.example.com/";
        let (mut errand, mut heard) = errand("https://example.org/out");
        errand.hear(&json!({ "id": 1, "result": {} }));
        assert!(round(
            &mut errand,
            away,
            "https://example.org/out",
            "Private",
            away
        ));
        assert!(heard.try_recv().unwrap().is_err());
    }

    #[test]
    fn a_page_that_moved_while_it_was_read_is_read_again() {
        let page = "https://example.org/a";
        let (mut errand, mut heard) = errand(page);
        errand.hear(&json!({ "id": 1, "result": {} }));
        assert!(!round(
            &mut errand,
            "https://mail.example.com/",
            page,
            "Private",
            page
        ));
        assert!(!round(&mut errand, page, page, "Public", page));
        assert!(round(&mut errand, page, page, "Public", page));
        assert_eq!(heard.try_recv().unwrap().unwrap().text, "Public");
    }

    #[test]
    fn the_size_leaves_a_row_free() {
        assert_eq!(
            parse_size("37 120\n"),
            Some(Grid {
                cols: 120,
                rows: 36
            })
        );
        assert_eq!(parse_size("0 0"), None);
        assert_eq!(parse_size(""), None);
    }
}
