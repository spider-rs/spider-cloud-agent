//! One session with a remote browser.
//!
//! The socket carries three things: commands and their replies as text,
//! pictures of the page, and the tunnel's frames when the session leaves from
//! this computer. The key goes in the header of the request that opens the
//! socket and nowhere else.

use std::time::Duration;

use futures_util::stream::SplitStream;
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{HeaderValue, AUTHORIZATION, CONNECTION, UPGRADE};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role};
use tokio_tungstenite::tungstenite::{Bytes, Message};
use tokio_tungstenite::WebSocketStream;
use url::Url;

use spider_cloud_agent::auth::store::Credentials;

use crate::cli::Ip;
use crate::exit::{Code, Failure, Run, ADD_CREDITS};
use crate::tunnel::{self, Totals, Tunnel};

/// Where sessions are opened.
const ENDPOINT: &str = "https://browser.spider.cloud/v1/browser";
/// How long opening the socket may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the service has to say the session leaves from here.
const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a question may go unanswered before it is asked again.
pub const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// How often the page is asked for its text while it loads.
const LOOK_EVERY: Duration = Duration::from_millis(1_500);
/// Tunnel frames waiting for the socket. Small, so commands do not queue
/// behind a second of page data.
const TUNNEL_QUEUE: usize = 16;
/// The close code that ends a session at once in place of keeping it warm.
const GOODBYE: u16 = 4000;

/// What the service closes with when it could not start a browser.
const NO_BROWSER: u16 = 4003;

/// The page's address and text, read in the page.
pub const READ: &str = "JSON.stringify([location.href,document.title,document.readyState,(document.body?document.body.innerText:'').slice(0,200000)])";

/// The size of a terminal picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
}

/// What a session is opened with.
#[derive(Debug, Clone)]
pub struct Options {
    /// The page.
    pub url: Url,
    /// Whose address the site sees.
    pub ip: Ip,
    /// Ask the service to keep nothing from the session. Needed before a
    /// person may type into it.
    pub private: bool,
    /// The picture to send, when somebody is watching.
    pub grid: Option<Grid>,
}

/// Something that arrived.
pub enum Event {
    /// A reply or an event from the browser.
    Reply(Value),
    /// A picture of the page.
    Picture(Bytes),
}

/// A page as the browser holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Its address, after any redirect.
    pub url: String,
    /// Its title.
    pub title: String,
    /// Its visible text.
    pub text: String,
    settled: bool,
}

impl Seen {
    /// A page read elsewhere, whole.
    pub fn from_parts(url: String, title: String, text: String) -> Seen {
        Seen {
            url,
            title,
            text,
            settled: true,
        }
    }

    /// Whether this is the page `before` saw, finished and with text.
    pub fn stands(&self, before: Option<&Seen>) -> bool {
        self.settled
            && !self.text.trim().is_empty()
            && before.is_some_and(|before| before.text == self.text && before.url == self.url)
    }
}

/// An open session. Dropping it closes the socket and every connection.
pub struct Session {
    incoming: SplitStream<WebSocketStream<reqwest::Upgraded>>,
    control: mpsc::UnboundedSender<Message>,
    writer: JoinHandle<()>,
    tunnel: Option<Tunnel>,
    private: bool,
    answered: bool,
    stillborn: bool,
    last_id: u64,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

impl Session {
    /// Open a session, and with `--ip mine` wait until the service says the
    /// session leaves from here.
    pub async fn open(options: &Options) -> Run<Session> {
        let key = Credentials::resolve().ok_or_else(|| {
            Failure::new(
                Code::Auth,
                "A browser session needs a Spider account. Run spider-agent login --device, then try again.",
            )
        })?;
        Session::open_at(ENDPOINT, key.expose(), options).await
    }

    async fn connect(endpoint: &str, key: &str, options: &Options) -> Run<Session> {
        let mut bearer = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| Failure::new(Code::Auth, "the stored key is not a valid key"))?;
        bearer.set_sensitive(true);
        // No redirects, because the key would follow them.
        let client = reqwest::Client::builder()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| Failure::new(Code::Transport, plain(error)))?;
        let request = client
            .get(address(endpoint, options)?)
            .header(AUTHORIZATION, bearer)
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", nonce());
        let response = tokio::time::timeout(CONNECT_TIMEOUT, request.send())
            .await
            .map_err(|_| Failure::new(Code::Transport, "the browser service did not answer"))?
            .map_err(|error| Failure::new(Code::Transport, plain(error)))?;
        let status = response.status();
        if status != StatusCode::SWITCHING_PROTOCOLS {
            return Err(refused(status));
        }
        let socket = response
            .upgrade()
            .await
            .map_err(|error| Failure::new(Code::Transport, plain(error)))?;
        let socket = WebSocketStream::from_raw_socket(socket, Role::Client, None).await;
        let (mut sink, incoming) = socket.split();

        let (control, mut commands) = mpsc::unbounded_channel::<Message>();
        let (frames, mut bytes) = mpsc::channel::<Vec<u8>>(TUNNEL_QUEUE);
        let writer = tokio::spawn(async move {
            loop {
                // Commands first, so a page that is loading stays usable.
                let message = tokio::select! {
                    biased;
                    Some(message) = commands.recv() => message,
                    Some(frame) = bytes.recv() => Message::Binary(frame.into()),
                    else => break,
                };
                let last = matches!(message, Message::Close(_));
                if sink.send(message).await.is_err() || last {
                    break;
                }
            }
        });
        Ok(Session {
            incoming,
            control,
            writer,
            tunnel: (options.ip == Ip::Mine).then(|| Tunnel::new(frames)),
            private: false,
            answered: false,
            stillborn: false,
            last_id: 0,
        })
    }

    async fn open_at(endpoint: &str, key: &str, options: &Options) -> Run<Session> {
        let mut session = Session::connect(endpoint, key, options).await?;
        let mut ready = session.ready().await;
        if ready.is_err() && session.never_started() {
            session = Session::connect(endpoint, key, options).await?;
            ready = session.ready().await;
        }
        ready?;
        if options.ip == Ip::Mine {
            // A clock from another place than the address is a thing sites
            // notice, so it is set before the page is asked for.
            if let Some(zone) = zone() {
                session.send(
                    "Emulation.setTimezoneOverride",
                    json!({ "timezoneId": zone }),
                );
            }
            // The service leaves this session on a blank tab.
            session.send("Page.navigate", json!({ "url": options.url.as_str() }));
        }
        Ok(session)
    }

    /// Wait for the service to confirm the exit.
    ///
    /// A service that does not know the option ignores it, and the page would
    /// load from an address the person did not choose.
    async fn ready(&mut self) -> Run<()> {
        let deadline = Instant::now() + READY_TIMEOUT;
        while self.tunnel.as_ref().is_some_and(|tunnel| !tunnel.ready()) {
            match tokio::time::timeout_at(deadline, self.message()).await {
                Ok(message) => {
                    message?;
                }
                Err(_) => {
                    return Err(Failure::new(
                        Code::Transport,
                        "The service did not confirm that the session leaves from your connection, so it was closed.",
                    ))
                }
            }
        }
        Ok(())
    }

    /// Send a command and return its id.
    pub fn send(&mut self, method: &str, params: Value) -> u64 {
        self.last_id += 1;
        let command = json!({ "id": self.last_id, "method": method, "params": params });
        // A closed socket is reported by the next read.
        let _ = self.control.send(Message::text(command.to_string()));
        self.last_id
    }

    /// The next thing the browser says.
    pub async fn next(&mut self) -> Run<Event> {
        loop {
            if let Some(event) = self.message().await? {
                return Ok(event);
            }
        }
    }

    /// Take one message. Tunnel frames are handled here and give nothing.
    ///
    /// Dropping this future loses nothing: the only wait is for the message.
    async fn message(&mut self) -> Run<Option<Event>> {
        let message = match self.incoming.next().await {
            Some(Ok(message)) => message,
            Some(Err(error)) => {
                return Err(Failure::new(
                    Code::Transport,
                    format!("the browser session failed: {error}"),
                ))
            }
            None => return Err(ended(None)),
        };
        match message {
            Message::Text(text) => {
                let reply: Option<Value> = serde_json::from_str(&text).ok();
                self.answered |= reply
                    .as_ref()
                    .is_some_and(|reply| reply.get("id").is_some());
                Ok(reply.map(Event::Reply))
            }
            Message::Binary(bytes) if tunnel::is_private_notice(&bytes) => {
                self.private = true;
                Ok(None)
            }
            Message::Binary(bytes) if tunnel::is_frame(&bytes) => {
                let tunnel = self.tunnel.as_mut().ok_or_else(|| {
                    Failure::new(
                        Code::Transport,
                        "The service asked to use this connection without being told it could, so the session was closed.",
                    )
                })?;
                tunnel.receive(&bytes).map_err(|broken| {
                    Failure::new(
                        Code::Transport,
                        format!("{}, so the session was closed", broken.0),
                    )
                })?;
                Ok(None)
            }
            Message::Binary(bytes) => {
                self.answered = true;
                Ok(Some(Event::Picture(bytes)))
            }
            Message::Ping(bytes) => {
                let _ = self.control.send(Message::Pong(bytes));
                Ok(None)
            }
            Message::Close(frame) => {
                self.stillborn = !self.answered
                    && frame
                        .as_ref()
                        .is_some_and(|frame| u16::from(frame.code) == NO_BROWSER);
                Err(ended(frame))
            }
            Message::Pong(_) | Message::Frame(_) => Ok(None),
        }
    }

    /// The page's text, once it has stopped changing.
    ///
    /// A page that never settles gives what it had at the deadline. An empty
    /// one gives an empty text, and the caller decides what that means.
    pub async fn read(&mut self, within: Duration) -> Run<Seen> {
        let deadline = Instant::now() + within;
        let mut look = tokio::time::interval(LOOK_EVERY);
        let mut asked: Option<(u64, Instant)> = None;
        let mut last: Option<Seen> = None;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => {
                    return last.ok_or_else(|| {
                        Failure::new(Code::Refused, "the page did not load in time")
                    });
                }
                // One question at a time. A page slower than the clock would
                // otherwise have every answer thrown away as an old one.
                _ = look.tick(), if asked.is_none_or(|(_, at)| at.elapsed() >= ANSWER_WAIT) => {
                    let id = self.send(
                        "Runtime.evaluate",
                        json!({ "expression": READ, "returnByValue": true }),
                    );
                    asked = Some((id, Instant::now()));
                }
                event = self.next() => {
                    let Event::Reply(reply) = event? else { continue };
                    let id = reply.get("id").and_then(Value::as_u64);
                    if id.is_none() || id != asked.map(|(id, _)| id) {
                        continue;
                    }
                    asked = None;
                    let Some(seen) = seen(&reply) else { continue };
                    if seen.stands(last.as_ref()) {
                        return Ok(seen);
                    }
                    last = Some(seen);
                }
            }
        }
    }

    /// Whether the session ended because no browser could be started for it.
    ///
    /// Nothing was loaded and nothing typed, so trying again repeats nothing.
    pub fn never_started(&self) -> bool {
        self.stillborn
    }

    /// Whether the service confirmed that it keeps nothing from the session.
    pub fn private(&self) -> bool {
        self.private
    }

    /// What passed through this computer, when anything could.
    pub fn totals(&self) -> Option<Totals> {
        self.tunnel.as_ref().map(Tunnel::totals)
    }

    /// End the session at once.
    pub async fn close(mut self) {
        let _ = self.control.send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(GOODBYE),
            reason: "".into(),
        })));
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut self.writer).await;
    }
}

/// The address of the page, as the browser knows it.
///
/// The page is never asked. A page can replace what its own scripts see and
/// answer with another site's address.
pub const PLACE: &str = "Page.getFrameTree";

/// The address in the reply to [`PLACE`].
pub fn place(reply: &Value) -> Option<String> {
    reply
        .pointer("/result/frameTree/frame/url")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The page a reply describes. A blank tab is not one.
pub fn seen(reply: &Value) -> Option<Seen> {
    let packed = reply.pointer("/result/result/value")?.as_str()?;
    let (url, title, state, text): (String, String, String, String) =
        serde_json::from_str(packed).ok()?;
    if url == "about:blank" {
        return None;
    }
    Some(Seen {
        url,
        title,
        text,
        settled: state == "complete",
    })
}

/// This computer's time zone, by its usual name.
fn zone() -> Option<String> {
    let link = std::fs::read_link("/etc/localtime").ok()?;
    zone_of(link.to_str()?)
}

fn zone_of(link: &str) -> Option<String> {
    let (_, name) = link.split_once("zoneinfo/")?;
    let plain = name
        .chars()
        .all(|letter| letter.is_ascii_alphanumeric() || "/_+-".contains(letter));
    (plain && !name.is_empty()).then(|| name.to_string())
}

/// The address that opens a session. It never holds the key.
fn address(endpoint: &str, options: &Options) -> Run<Url> {
    if !matches!(options.url.scheme(), "http" | "https") {
        return Err(Failure::usage(format!(
            "{} is not a web address",
            options.url
        )));
    }
    let mut url = Url::parse(endpoint)
        .map_err(|error| Failure::new(Code::Failed, format!("{endpoint}: {error}")))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("browser", "spider");
        if let Some(grid) = options.grid {
            query
                .append_pair("live", "true")
                .append_pair("screencast", "terminal")
                .append_pair("terminal_cols", &grid.cols.to_string())
                .append_pair("terminal_rows", &grid.rows.to_string());
        }
        if options.private {
            query.append_pair("private", "true");
        }
        if options.ip == Ip::Mine {
            // The page is asked for once the session is confirmed. Named here
            // too, it could load twice.
            query.append_pair("exit", "client");
        } else {
            query.append_pair("url", options.url.as_str());
        }
    }
    Ok(url)
}

/// What a status that is not an open socket means.
fn refused(status: StatusCode) -> Failure {
    match status.as_u16() {
        401 | 403 => Failure::new(
            Code::Auth,
            "The browser service did not accept the key. Run spider-agent login --device to sign in again.",
        ),
        402 => Failure::new(Code::Auth, "This account has no credits left").and(ADD_CREDITS),
        400 => Failure::new(
            Code::Failed,
            "The browser service does not support this combination of options.",
        ),
        429 => Failure::new(
            Code::Transport,
            "Too many browser sessions are open for this account. Close one and try again.",
        ),
        other => Failure::new(
            Code::Transport,
            format!("The browser service answered {other} in place of a session."),
        ),
    }
}

fn ended(frame: Option<CloseFrame>) -> Failure {
    let why = frame
        .map(|frame| {
            // It is printed, and it comes from outside.
            let reason: String = frame
                .reason
                .chars()
                .filter(|letter| !letter.is_control())
                .take(200)
                .collect();
            format!(" ({} {reason})", u16::from(frame.code))
        })
        .unwrap_or_default();
    Failure::new(
        Code::Transport,
        format!("the browser session ended{}", why.trim_end()),
    )
}

/// A transport error without its address, which holds the page's.
fn plain(error: reqwest::Error) -> String {
    format!(
        "could not reach the browser service: {}",
        error.without_url()
    )
}

/// A fresh handshake value: 16 bytes in base64, as the protocol asks.
///
/// It guards against a cache answering in place of the service. It is not a
/// secret, so the seed the standard library gives each hasher is enough.
fn nonce() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let half = || u128::from(RandomState::new().build_hasher().finish());
    let bits = (half() << 64) | half();
    let mut out = String::with_capacity(24);
    for step in 0..22u32 {
        // 21 letters carry six bits each, and the last carries two and four
        // zeros.
        let six = if step < 21 {
            (bits >> (122 - 6 * step)) & 63
        } else {
            (bits & 3) << 4
        };
        out.push(LETTERS.get(six as usize).copied().map_or('A', char::from));
    }
    out.push_str("==");
    out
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
    use base64::Engine;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const KEY: &str = "sk-not-a-real-key";
    /// This computer, as it names itself.
    const HERE: std::net::Ipv4Addr = std::net::Ipv4Addr::new(127, 0, 0, 1);

    fn options(ip: Ip) -> Options {
        Options {
            url: Url::parse("https://example.org/a?b=c&d").unwrap(),
            ip,
            private: false,
            grid: None,
        }
    }

    fn block_on<F: std::future::Future>(work: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(20), work)
                    .await
                    .expect("finished in time")
            })
    }

    #[test]
    fn a_session_with_no_credits_left_says_where_to_add_some() {
        let empty = refused(StatusCode::PAYMENT_REQUIRED);
        assert_eq!(empty.code, Code::Auth);
        assert!(empty.message.ends_with(ADD_CREDITS), "{}", empty.message);
    }

    /// Accept one socket the way the service does, and return what was asked.
    async fn accept(listener: &TcpListener) -> (String, WebSocketStream<TcpStream>) {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
        socket
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n")
            .await
            .unwrap();
        let socket = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
        (String::from_utf8(head).unwrap(), socket)
    }

    #[test]
    fn the_key_is_in_the_header_and_not_in_the_address() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let (head, session) = tokio::join!(accept(&listener), async {
                let session = Session::open_at(&endpoint, KEY, &options(Ip::Remote)).await;
                assert!(session.is_ok());
                session
            });
            let (line, rest) = head.0.split_once("\r\n").unwrap();
            assert!(!line.contains(KEY));
            assert!(line.contains("url=https%3A%2F%2Fexample.org%2Fa%3Fb%3Dc%26d"));
            assert!(!line.contains("exit="));
            assert!(rest
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {KEY}")));
            drop(session);
        });
    }

    #[test]
    fn a_page_is_returned_once_it_stops_changing() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let service = tokio::spawn(async move {
                let (_, mut socket) = accept(&listener).await;
                let pages = [
                    ("about:blank", "complete", ""),
                    ("https://example.org/", "loading", "Load"),
                    ("https://example.org/", "complete", "Loaded"),
                    ("https://example.org/", "complete", "Loaded"),
                ];
                for (url, state, text) in pages {
                    let Message::Text(asked) = socket.next().await.unwrap().unwrap() else {
                        panic!("a command");
                    };
                    let asked: Value = serde_json::from_str(&asked).unwrap();
                    let packed = json!([url, "T", state, text]).to_string();
                    let reply =
                        json!({ "id": asked["id"], "result": { "result": { "value": packed } } });
                    socket.send(Message::text(reply.to_string())).await.unwrap();
                }
                match socket.next().await {
                    Some(Ok(Message::Close(Some(frame)))) => u16::from(frame.code),
                    other => panic!("{other:?}"),
                }
            });
            let mut session = Session::open_at(&endpoint, KEY, &options(Ip::Remote))
                .await
                .unwrap();
            let seen = session.read(Duration::from_secs(15)).await.unwrap();
            assert_eq!(seen.text, "Loaded");
            session.close().await;
            assert_eq!(service.await.unwrap(), GOODBYE);
        });
    }

    #[test]
    fn my_ip_waits_for_the_service_to_agree() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let service = tokio::spawn(async move {
                let (head, mut socket) = accept(&listener).await;
                assert!(head.contains("exit=client"));
                assert!(!head.contains("example.org"));
                socket
                    .send(Message::Binary(
                        b"SXT1\x08\0\0\0\0\x01203.0.113.9".to_vec().into(),
                    ))
                    .await
                    .unwrap();
                // An address on this computer, asked for by a page.
                let mut open = b"SXT1\x01\0\0\0\x01".to_vec();
                open.extend_from_slice(&8080u16.to_be_bytes());
                open.extend_from_slice(HERE.to_string().as_bytes());
                socket.send(Message::Binary(open.into())).await.unwrap();
                let mut commands = Vec::new();
                let mut answer = None;
                while commands.last() != Some(&"Page.navigate".to_string()) || answer.is_none() {
                    match socket.next().await.unwrap().unwrap() {
                        Message::Text(text) => {
                            let command: Value = serde_json::from_str(&text).unwrap();
                            if command["method"] == "Page.navigate" {
                                assert_eq!(command["params"]["url"], "https://example.org/a?b=c&d");
                            }
                            commands.push(command["method"].as_str().unwrap().to_string());
                        }
                        other => answer = Some(other.into_data()),
                    }
                }
                (answer.unwrap(), socket)
            });
            let mut session = Session::open_at(&endpoint, KEY, &options(Ip::Mine))
                .await
                .unwrap();
            let (answer, _socket) = tokio::select! {
                answer = service => answer.unwrap(),
                _ = session.next() => panic!("nothing for the caller"),
            };
            assert_eq!(answer.as_ref(), b"SXT1\x03\0\0\0\x01\x01");
            assert_eq!(session.totals().unwrap().refused, 1);
        });
    }

    #[test]
    fn a_session_is_private_only_once_the_service_says_so() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let service = tokio::spawn(async move {
                let (head, mut socket) = accept(&listener).await;
                assert!(head.contains("private=true"));
                for message in [
                    Message::text("{\"id\":1}"),
                    Message::Binary(b"SXT1\x09\0\0\0\0\x01".to_vec().into()),
                    Message::text("{\"id\":2}"),
                ] {
                    socket.send(message).await.unwrap();
                }
                socket
            });
            let asked = Options {
                private: true,
                ..options(Ip::Remote)
            };
            let mut session = Session::open_at(&endpoint, KEY, &asked).await.unwrap();
            session.next().await.unwrap();
            assert!(!session.private());
            session.next().await.unwrap();
            assert!(session.private());
            drop(service);
        });
    }

    #[test]
    fn only_a_session_with_no_browser_may_be_tried_again() {
        async fn closed_with(code: u16, answer_first: bool) -> bool {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let service = tokio::spawn(async move {
                let (_, mut socket) = accept(&listener).await;
                if answer_first {
                    socket.send(Message::text("{\"id\":1}")).await.unwrap();
                }
                let frame = CloseFrame {
                    code: CloseCode::from(code),
                    reason: "".into(),
                };
                socket.send(Message::Close(Some(frame))).await.unwrap();
                socket
            });
            let mut session = Session::open_at(&endpoint, KEY, &options(Ip::Remote))
                .await
                .unwrap();
            while session.next().await.is_ok() {}
            drop(service);
            session.never_started()
        }
        block_on(async {
            assert!(closed_with(NO_BROWSER, false).await);
            assert!(!closed_with(NO_BROWSER, true).await);
            assert!(!closed_with(1011, false).await);
        });
    }

    #[test]
    fn a_session_from_here_is_opened_again_when_no_browser_started() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let service = tokio::spawn(async move {
                let (_, mut first) = accept(&listener).await;
                let frame = CloseFrame {
                    code: CloseCode::from(NO_BROWSER),
                    reason: "".into(),
                };
                first.send(Message::Close(Some(frame))).await.unwrap();
                let (head, mut second) = accept(&listener).await;
                assert!(head.contains("exit=client"));
                second
                    .send(Message::Binary(
                        b"SXT1\x08\0\0\0\0\x01203.0.113.9".to_vec().into(),
                    ))
                    .await
                    .unwrap();
                second
            });
            assert!(Session::open_at(&endpoint, KEY, &options(Ip::Mine))
                .await
                .is_ok());
            drop(service);
        });
    }

    #[test]
    fn a_session_that_did_not_offer_this_connection_does_not_lend_it() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let endpoint = format!("http://{}/v1/browser", listener.local_addr().unwrap());
            let service = tokio::spawn(async move {
                let (_, mut socket) = accept(&listener).await;
                socket
                    .send(Message::Binary(
                        b"SXT1\x08\0\0\0\0\x01203.0.113.9".to_vec().into(),
                    ))
                    .await
                    .unwrap();
                socket
            });
            let mut session = Session::open_at(&endpoint, KEY, &options(Ip::Remote))
                .await
                .unwrap();
            assert!(session.next().await.is_err());
            drop(service);
        });
    }

    #[test]
    fn the_time_zone_is_read_from_the_systems_link() {
        assert_eq!(
            zone_of("/var/db/timezone/zoneinfo/America/New_York").as_deref(),
            Some("America/New_York")
        );
        assert_eq!(zone_of("/etc/somewhere"), None);
    }

    #[test]
    fn the_handshake_value_is_sixteen_bytes_and_new_each_time() {
        let one = nonce();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&one)
            .unwrap();
        assert_eq!(bytes.len(), 16);
        assert_ne!(one, nonce());
    }
}
