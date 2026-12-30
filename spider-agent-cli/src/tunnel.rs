//! Letting one remote browser session leave from this computer's connection.
//!
//! The browser stays remote. It asks for a connection, this end opens it, and
//! bytes pass both ways over the socket the session already holds. Only the
//! service opens streams, and only for the session that asked for them, so
//! nothing here listens on a port and nobody else can use it.
//!
//! What a page asks for is not trusted. A page that names a router, a
//! printer or this computer is refused here, after the name is resolved, and
//! the address that was checked is the address that is dialed.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio::task::JoinHandle;

/// What every tunnel frame starts with. Pictures of the page share the socket
/// and start with their own.
const MAGIC: &[u8; 4] = b"SXT1";
/// The version of the protocol this end speaks.
const VERSION: u8 = 1;
/// Magic, type and stream.
const HEADER: usize = 9;
/// The most data one frame carries.
const CHUNK: usize = 32 * 1024;
/// How many bytes may be on their way in one direction of a stream.
const WINDOW: usize = 256 * 1024;
/// The most streams open at once.
const STREAMS: usize = 128;
/// How long a name and a connection may take together.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a stream was not opened, as the service reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Refusal {
    Policy = 1,
    Dns = 2,
    Connect = 3,
    Timeout = 4,
    TooMany = 5,
}

/// One tunnel message.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    Open {
        port: u16,
        host: String,
    },
    Opened,
    OpenErr(u8),
    Data(Vec<u8>),
    Window(u32),
    Fin,
    Rst,
    /// The service bound the session to this end. Carries the version and
    /// the address it sees this computer at.
    Ready(u8, IpAddr),
}

impl Frame {
    fn encode(&self, stream: u32) -> Vec<u8> {
        let (kind, payload): (u8, Vec<u8>) = match self {
            Frame::Open { port, host } => {
                let mut bytes = port.to_be_bytes().to_vec();
                bytes.extend_from_slice(host.as_bytes());
                (1, bytes)
            }
            Frame::Opened => (2, Vec::new()),
            Frame::OpenErr(code) => (3, vec![*code]),
            Frame::Data(bytes) => return data(stream, bytes),
            Frame::Window(credit) => (5, credit.to_be_bytes().to_vec()),
            Frame::Fin => (6, Vec::new()),
            Frame::Rst => (7, Vec::new()),
            Frame::Ready(version, seen) => {
                let mut bytes = vec![*version];
                bytes.extend_from_slice(seen.to_string().as_bytes());
                (8, bytes)
            }
        };
        framed(kind, stream, &payload)
    }

    fn decode(bytes: &[u8]) -> Option<(u32, Frame)> {
        let rest = bytes.strip_prefix(MAGIC.as_slice())?;
        let (kind, rest) = rest.split_first()?;
        let (stream, payload) = rest.split_first_chunk::<4>()?;
        let frame = match kind {
            1 => {
                let (port, host) = payload.split_first_chunk::<2>()?;
                Frame::Open {
                    port: u16::from_be_bytes(*port),
                    host: std::str::from_utf8(host).ok()?.to_string(),
                }
            }
            2 if payload.is_empty() => Frame::Opened,
            3 => match payload {
                [code] => Frame::OpenErr(*code),
                _ => return None,
            },
            4 if !payload.is_empty() && payload.len() <= CHUNK => Frame::Data(payload.to_vec()),
            5 => Frame::Window(u32::from_be_bytes(payload.try_into().ok()?)),
            6 if payload.is_empty() => Frame::Fin,
            7 if payload.is_empty() => Frame::Rst,
            8 => {
                let (version, seen) = payload.split_first()?;
                Frame::Ready(*version, std::str::from_utf8(seen).ok()?.parse().ok()?)
            }
            _ => return None,
        };
        Some((u32::from_be_bytes(*stream), frame))
    }
}

fn framed(kind: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + payload.len());
    out.extend_from_slice(MAGIC);
    out.push(kind);
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn data(stream: u32, bytes: &[u8]) -> Vec<u8> {
    framed(4, stream, bytes)
}

/// The service's word that it keeps and shares nothing from this session.
///
/// It comes on the same socket as the tunnel's frames, and also to a session
/// that has no tunnel.
pub fn is_private_notice(bytes: &[u8]) -> bool {
    bytes == b"SXT1\x09\0\0\0\0\x01"
}

/// Whether a binary message is the tunnel's.
pub fn is_frame(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// Bytes on their way into a stream's connection.
enum Inward {
    Data(Vec<u8>),
    Fin,
}

/// What the tunnel keeps for one stream.
struct Stream {
    inward: mpsc::UnboundedSender<Inward>,
    /// Bytes received and not yet written on. Never above the window.
    held: Arc<AtomicUsize>,
    /// How much this end may still send.
    credit: Arc<Semaphore>,
    /// Bytes sent and not yet credited back.
    owed: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

/// What passed through, for the person whose connection it was.
#[derive(Debug, Default)]
struct Tally {
    opened: AtomicU64,
    refused: AtomicU64,
    down: AtomicU64,
    up: AtomicU64,
}

/// The totals of one session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    /// Connections opened from this computer.
    pub opened: u64,
    /// Connections refused here.
    pub refused: u64,
    /// Bytes that came in over this connection.
    pub down: u64,
    /// Bytes that went out over it.
    pub up: u64,
}

/// The service broke the protocol, so the session has to end.
#[derive(Debug, PartialEq, Eq)]
pub struct Broken(pub &'static str);

/// One session's connections. Dropping it closes all of them.
pub struct Tunnel {
    streams: HashMap<u32, Stream>,
    last: u32,
    /// The address this computer has on the internet, once the service has
    /// said the session leaves from here.
    seen: Option<IpAddr>,
    out: mpsc::Sender<Vec<u8>>,
    allowed: fn(SocketAddr) -> bool,
    tally: Arc<Tally>,
}

impl Tunnel {
    /// A tunnel whose frames leave through `out`.
    ///
    /// Give `out` a small bound. It is what makes a slow socket slow the sites
    /// down in place of filling this computer's memory.
    pub fn new(out: mpsc::Sender<Vec<u8>>) -> Tunnel {
        Tunnel::with_policy(out, may_dial)
    }

    fn with_policy(out: mpsc::Sender<Vec<u8>>, allowed: fn(SocketAddr) -> bool) -> Tunnel {
        Tunnel {
            streams: HashMap::new(),
            last: 0,
            seen: None,
            out,
            allowed,
            tally: Arc::default(),
        }
    }

    /// Whether the service said this session leaves from here.
    pub fn ready(&self) -> bool {
        self.seen.is_some()
    }

    /// What has passed through so far.
    pub fn totals(&self) -> Totals {
        Totals {
            opened: self.tally.opened.load(Ordering::Relaxed),
            refused: self.tally.refused.load(Ordering::Relaxed),
            down: self.tally.down.load(Ordering::Relaxed),
            up: self.tally.up.load(Ordering::Relaxed),
        }
    }

    /// Take one frame from the service.
    ///
    /// It never waits, so a stalled site cannot hold up the page's commands,
    /// which arrive on the same socket.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<(), Broken> {
        let (id, frame) = Frame::decode(bytes).ok_or(Broken("a tunnel frame did not parse"))?;
        if let Frame::Ready(version, seen) = frame {
            if version != VERSION || id != 0 || self.ready() {
                return Err(Broken("the service speaks another version of the tunnel"));
            }
            self.seen = Some(seen.to_canonical());
            return Ok(());
        }
        // Nothing is dialed for a session that is not confirmed.
        let Some(seen) = self.seen else {
            return Err(Broken("the service used the tunnel before confirming it"));
        };
        if let Frame::Open { port, host } = frame {
            if id <= self.last {
                return Err(Broken("a tunnel stream was opened twice"));
            }
            self.last = id;
            self.open(id, host, port, seen);
            return Ok(());
        }
        if id == 0 || id > self.last {
            return Err(Broken(
                "a tunnel frame named a stream that was never opened",
            ));
        }
        // A frame can cross with this end's own close. That is not an error.
        let Some(stream) = self.streams.get(&id) else {
            return Ok(());
        };
        let sound = match frame {
            Frame::Data(bytes) => {
                let size = bytes.len();
                let held = stream.held.fetch_add(size, Ordering::AcqRel) + size;
                if held <= WINDOW {
                    // The task may have ended a moment ago. Its bytes have
                    // nowhere to go, and that is fine.
                    let _ = stream.inward.send(Inward::Data(bytes));
                }
                held <= WINDOW
            }
            Frame::Window(credit) => {
                let credit = credit as usize;
                // Credit for bytes never sent would widen the window.
                let fits = stream
                    .owed
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |owed| {
                        owed.checked_sub(credit)
                    })
                    .is_ok();
                if fits {
                    stream.credit.add_permits(credit);
                }
                fits
            }
            Frame::Fin => {
                let _ = stream.inward.send(Inward::Fin);
                true
            }
            Frame::Rst => {
                self.close(id);
                true
            }
            Frame::Open { .. } | Frame::Opened | Frame::OpenErr(_) | Frame::Ready(..) => {
                return Err(Broken("the service sent a frame only this end sends"));
            }
        };
        if !sound {
            self.close(id);
            self.answer(id, Frame::Rst);
        }
        Ok(())
    }

    fn close(&mut self, id: u32) {
        if let Some(stream) = self.streams.remove(&id) {
            stream.task.abort();
        }
    }

    /// Send a short frame without holding up the caller.
    fn answer(&self, id: u32, frame: Frame) {
        let out = self.out.clone();
        tokio::spawn(async move {
            let _ = out.send(frame.encode(id)).await;
        });
    }

    fn open(&mut self, id: u32, host: String, port: u16, seen: IpAddr) {
        self.streams.retain(|_, stream| !stream.task.is_finished());
        if self.streams.len() >= STREAMS {
            self.tally.refused.fetch_add(1, Ordering::Relaxed);
            self.answer(id, Frame::OpenErr(Refusal::TooMany as u8));
            return;
        }
        let (inward, queue) = mpsc::unbounded_channel();
        let held = Arc::new(AtomicUsize::new(0));
        let credit = Arc::new(Semaphore::new(WINDOW));
        let owed = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(run(
            id,
            host,
            port,
            Policy {
                allowed: self.allowed,
                seen,
            },
            Ends {
                out: self.out.clone(),
                queue,
                held: held.clone(),
                credit: credit.clone(),
                owed: owed.clone(),
                tally: self.tally.clone(),
            },
        ));
        self.streams.insert(
            id,
            Stream {
                inward,
                held,
                credit,
                owed,
                task,
            },
        );
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        for stream in self.streams.values() {
            stream.task.abort();
        }
    }
}

/// What a stream may connect to.
#[derive(Clone, Copy)]
struct Policy {
    allowed: fn(SocketAddr) -> bool,
    /// This computer's address on the internet.
    seen: IpAddr,
}

impl Policy {
    fn allows(self, address: SocketAddr) -> bool {
        // Many routers answer on their outside address from the inside too,
        // so a page naming the visitor's own address would reach the router.
        let home = match (address.ip().to_canonical(), self.seen) {
            (IpAddr::V6(one), IpAddr::V6(other)) => same_site(one, other),
            (one, other) => one == other,
        };
        !home && (self.allowed)(address)
    }
}

/// A stream's side of what [`Stream`] holds.
struct Ends {
    out: mpsc::Sender<Vec<u8>>,
    queue: mpsc::UnboundedReceiver<Inward>,
    held: Arc<AtomicUsize>,
    credit: Arc<Semaphore>,
    owed: Arc<AtomicUsize>,
    tally: Arc<Tally>,
}

/// One stream, from its name to its last byte.
async fn run(id: u32, host: String, port: u16, policy: Policy, ends: Ends) {
    let dialed = tokio::time::timeout(OPEN_TIMEOUT, dial(&host, port, policy))
        .await
        .unwrap_or(Err(Refusal::Timeout));
    let socket = match dialed {
        Ok(socket) => socket,
        Err(refusal) => {
            ends.tally.refused.fetch_add(1, Ordering::Relaxed);
            let _ = ends
                .out
                .send(Frame::OpenErr(refusal as u8).encode(id))
                .await;
            return;
        }
    };
    ends.tally.opened.fetch_add(1, Ordering::Relaxed);
    let _ = socket.set_nodelay(true);
    if ends.out.send(Frame::Opened.encode(id)).await.is_err() {
        return;
    }
    let (from_site, to_site) = socket.into_split();
    let answered = Notify::new();
    let done = tokio::try_join!(
        async {
            let ended = outward(
                id,
                from_site,
                &ends.out,
                &ends.credit,
                &ends.owed,
                &ends.tally,
            )
            .await;
            answered.notify_one();
            ended
        },
        inward(
            id,
            to_site,
            ends.queue,
            &ends.out,
            &ends.held,
            &ends.tally,
            &answered
        ),
    );
    if done.is_err() {
        let _ = ends.out.send(Frame::Rst.encode(id)).await;
    }
}

/// The site's bytes, on their way to the browser.
async fn outward(
    id: u32,
    mut site: OwnedReadHalf,
    out: &mpsc::Sender<Vec<u8>>,
    credit: &Semaphore,
    owed: &AtomicUsize,
    tally: &Tally,
) -> Result<(), ()> {
    let mut buffer = vec![0u8; CHUNK];
    loop {
        // Wait for room for one byte, then take what else there is.
        credit.acquire().await.map_err(drop)?.forget();
        let mut room = 1;
        let more = credit.available_permits().min(CHUNK - 1);
        if let Ok(permits) = credit.try_acquire_many(more as u32) {
            permits.forget();
            room += more;
        }
        let space = buffer.get_mut(..room).ok_or(())?;
        let read = site.read(space).await.map_err(drop)?;
        credit.add_permits(room - read);
        if read == 0 {
            return out.send(Frame::Fin.encode(id)).await.map_err(drop);
        }
        owed.fetch_add(read, Ordering::AcqRel);
        tally.down.fetch_add(read as u64, Ordering::Relaxed);
        let bytes = buffer.get(..read).ok_or(())?;
        out.send(data(id, bytes)).await.map_err(drop)?;
    }
}

/// The browser's bytes, on their way to the site.
async fn inward(
    id: u32,
    mut site: OwnedWriteHalf,
    mut queue: mpsc::UnboundedReceiver<Inward>,
    out: &mpsc::Sender<Vec<u8>>,
    held: &AtomicUsize,
    tally: &Tally,
    answered: &Notify,
) -> Result<(), ()> {
    // A site may answer an upload early and stop listening. Its answer is
    // still on its way out, so the rest of the upload is dropped in place of
    // the stream.
    let mut deaf = false;
    loop {
        let next = tokio::select! {
            next = queue.recv() => next.ok_or(())?,
            () = answered.notified(), if deaf => return Ok(()),
        };
        match next {
            Inward::Data(bytes) => {
                if !deaf {
                    deaf = site.write_all(&bytes).await.is_err();
                    tally.up.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                }
                held.fetch_sub(bytes.len(), Ordering::AcqRel);
                let credit = Frame::Window(bytes.len() as u32);
                out.send(credit.encode(id)).await.map_err(drop)?;
            }
            Inward::Fin => {
                // One that is already closed is what was wanted.
                let _ = site.shutdown().await;
                return Ok(());
            }
        }
    }
}

/// Resolve a name, check every address, and dial one that passed.
async fn dial(host: &str, port: u16, policy: Policy) -> Result<TcpStream, Refusal> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let found: Vec<SocketAddr> = match bare.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((bare, port))
            .await
            .map_err(|_| Refusal::Dns)?
            .collect(),
    };
    if found.is_empty() {
        return Err(Refusal::Dns);
    }
    // One private answer condemns the name. A public site has no reason to
    // give one, and a name that gives both is trying its luck.
    if !found.iter().all(|address| policy.allows(*address)) {
        return Err(Refusal::Policy);
    }
    TcpStream::connect(found.as_slice())
        .await
        .map_err(|_| Refusal::Connect)
}

/// Whether a page may reach this address through this computer.
fn may_dial(address: SocketAddr) -> bool {
    // Web ports, and the high ones sites also use. This leaves out mail, file
    // sharing and remote login.
    let port = matches!(address.port(), 80 | 443) || address.port() >= 1024;
    port && address.port() != 2525 && public(address.ip()) && !neighbor(address)
}

/// Whether an address is on the open internet.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19)))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(inner) = ip.to_ipv4_mapped() {
        return public_v4(inner);
    }
    let parts = ip.segments();
    let [a, b, c, d, e, f, high, low] = parts;
    // A network without IPv4 reaches it through this prefix.
    if [a, b, c, d, e, f] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [w, x] = high.to_be_bytes();
        let [y, z] = low.to_be_bytes();
        return public_v4(Ipv4Addr::new(w, x, y, z));
    }
    let global = a & 0xe000 == 0x2000;
    let special =
        (a == 0x2001 && (b < 0x0200 || b == 0x0db8)) || a == 0x2002 || (a == 0x3fff && b < 0x1000);
    global && !special
}

/// Whether an address is on this computer's own network.
///
/// A device can hold a public address, so [`public`] alone would let a page
/// reach it. Asking the system which address it would leave from sends
/// nothing.
fn neighbor(target: SocketAddr) -> bool {
    let any: IpAddr = match target {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let ours = std::net::UdpSocket::bind((any, 0)).and_then(|socket| {
        socket.connect(target)?;
        socket.local_addr()
    });
    match (ours.map(|local| local.ip()), target.ip()) {
        (Ok(IpAddr::V6(ours)), IpAddr::V6(target)) => same_site(ours, target),
        (Ok(IpAddr::V4(ours)), IpAddr::V4(target)) => ours
            .octets()
            .iter()
            .take(3)
            .eq(target.octets().iter().take(3)),
        _ => false,
    }
}

/// Whether two addresses share the first 48 bits, the most a home is given.
fn same_site(one: Ipv6Addr, other: Ipv6Addr) -> bool {
    one.segments()
        .iter()
        .take(3)
        .eq(other.segments().iter().take(3))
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
    use tokio::net::TcpListener;

    /// This computer, as it names itself.
    const HERE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 1);
    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));

    fn anywhere(_: SocketAddr) -> bool {
        true
    }

    /// A tunnel the service has confirmed.
    fn lent(out: mpsc::Sender<Vec<u8>>, allowed: fn(SocketAddr) -> bool) -> Tunnel {
        let mut tunnel = Tunnel::with_policy(out, allowed);
        tunnel.receive(&Frame::Ready(1, HOME).encode(0)).unwrap();
        tunnel
    }

    #[test]
    fn a_page_cannot_reach_this_computers_own_public_address() {
        let policy = |seen: &str| Policy {
            allowed: anywhere,
            seen: seen.parse().unwrap(),
        };
        let at = |text: &str| text.parse::<SocketAddr>().unwrap();
        assert!(!policy("198.51.100.7").allows(at("198.51.100.7:8080")));
        assert!(!policy("198.51.100.7").allows(at("[::ffff:198.51.100.7]:80")));
        assert!(policy("198.51.100.7").allows(at("198.51.100.8:443")));
        let home = policy("2600:1700:aaaa:10::5");
        assert!(!home.allows(at("[2600:1700:aaaa:1f::9]:443")));
        assert!(home.allows(at("[2606:4700::1111]:443")));
    }

    #[test]
    fn a_site_that_answers_an_upload_early_is_still_heard() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (sender, mut out) = mpsc::channel(64);
            let mut tunnel = lent(sender, anywhere);
            tunnel.receive(&open(port)).unwrap();
            assert_eq!(next(&mut out).await, (1, Frame::Opened));
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"413").await.unwrap();
            socket.shutdown().await.unwrap();
            let mut heard = Vec::new();
            loop {
                match next(&mut out).await {
                    (1, Frame::Data(bytes)) => heard.extend(bytes),
                    (1, Frame::Fin) => break,
                    other => panic!("{other:?}"),
                }
            }
            assert_eq!(heard, b"413");
        });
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

    async fn next(out: &mut mpsc::Receiver<Vec<u8>>) -> (u32, Frame) {
        Frame::decode(&out.recv().await.expect("a frame")).expect("it parses")
    }

    fn open(port: u16) -> Vec<u8> {
        Frame::Open {
            port,
            host: HERE.to_string(),
        }
        .encode(1)
    }

    #[test]
    fn every_frame_survives_the_trip() {
        for frame in [
            Frame::Open {
                port: 443,
                host: "example.com".into(),
            },
            Frame::Opened,
            Frame::OpenErr(3),
            Frame::Data(vec![1, 2, 3]),
            Frame::Window(70_000),
            Frame::Fin,
            Frame::Rst,
            Frame::Ready(1, "203.0.113.9".parse().unwrap()),
        ] {
            assert_eq!(Frame::decode(&frame.encode(9)), Some((9, frame)));
        }
        assert_eq!(
            Frame::Window(1).encode(2),
            b"SXT1\x05\x00\x00\x00\x02\x00\x00\x00\x01"
        );
    }

    #[test]
    fn a_malformed_frame_is_not_guessed_at() {
        for bytes in [
            b"".to_vec(),
            b"NVT1\x04\x00\x00\x00\x01x".to_vec(),
            b"SXT1".to_vec(),
            b"SXT1\x04\x00\x00\x00\x01".to_vec(),
            b"SXT1\x05\x00\x00\x00\x01\x00".to_vec(),
            b"SXT1\x09\x00\x00\x00\x01".to_vec(),
            data(1, &vec![0; CHUNK + 1]),
        ] {
            assert_eq!(Frame::decode(&bytes), None);
        }
    }

    #[test]
    fn a_page_cannot_reach_the_network_this_computer_is_on() {
        for ip in [
            [127, 0, 0, 1],
            [10, 0, 0, 1],
            [172, 16, 0, 1],
            [192, 168, 1, 1],
            [169, 254, 169, 254],
            [100, 64, 0, 1],
            [0, 0, 0, 0],
            [224, 0, 0, 1],
            [255, 255, 255, 255],
            [198, 18, 0, 1],
        ] {
            let ip = Ipv4Addr::from(ip);
            assert!(!public(ip.into()), "{ip}");
            assert!(!public(ip.to_ipv6_mapped().into()), "{ip} inside IPv6");
        }
        for ip in [
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "64:ff9b::c0a8:101",
            "2002:c0a8:101::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [[1, 1, 1, 1], [172, 32, 0, 1], [100, 128, 0, 1]] {
            let ip = Ipv4Addr::from(ip);
            assert!(public(ip.into()), "{ip}");
        }
        for ip in ["2606:4700::1111", "64:ff9b::101:101"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
        let device: Ipv6Addr = "2600:1700:aaaa:10::5".parse().unwrap();
        assert!(same_site("2600:1700:aaaa:1f::9".parse().unwrap(), device));
        assert!(!same_site("2600:1700:aaab::9".parse().unwrap(), device));
    }

    #[test]
    fn mail_and_login_ports_are_closed() {
        let at = |port| SocketAddr::from(([1, 1, 1, 1], port));
        for port in [22, 25, 139, 445, 465, 587, 2525] {
            assert!(!may_dial(at(port)));
        }
        assert!(may_dial(at(443)));
        assert!(may_dial(at(8443)));
    }

    #[test]
    fn a_name_that_resolves_to_this_computer_is_refused() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (sender, mut out) = mpsc::channel(8);
            let mut tunnel = lent(sender, may_dial);
            let frame = Frame::Open {
                port,
                // The loopback address as one number. It is not an address
                // to a parser, and it is to the system's resolver.
                host: u32::from(HERE).to_string(),
            };
            tunnel.receive(&frame.encode(1)).unwrap();
            assert_eq!(
                next(&mut out).await,
                (1, Frame::OpenErr(Refusal::Policy as u8))
            );
            assert_eq!(tunnel.totals().refused, 1);
        });
    }

    #[test]
    fn bytes_pass_both_ways_past_a_full_window() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let size = WINDOW * 3 + 17;
            let site = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut asked = Vec::new();
                socket.read_to_end(&mut asked).await.unwrap();
                socket.write_all(&vec![7u8; size]).await.unwrap();
                asked
            });
            let (sender, mut out) = mpsc::channel(4);
            let mut tunnel = lent(sender, anywhere);
            tunnel.receive(&open(port)).unwrap();
            assert_eq!(next(&mut out).await, (1, Frame::Opened));
            tunnel.receive(&data(1, b"GET /")).unwrap();
            assert_eq!(next(&mut out).await, (1, Frame::Window(5)));
            tunnel.receive(&Frame::Fin.encode(1)).unwrap();

            // Nothing more than a window arrives until some of it is granted
            // back.
            let mut got = 0;
            while got < WINDOW {
                match next(&mut out).await {
                    (1, Frame::Data(bytes)) => got += bytes.len(),
                    other => panic!("{other:?}"),
                }
            }
            assert_eq!(got, WINDOW);
            let quiet = tokio::time::timeout(Duration::from_millis(100), out.recv()).await;
            assert!(quiet.is_err());

            tunnel
                .receive(&Frame::Window(WINDOW as u32).encode(1))
                .unwrap();
            loop {
                match next(&mut out).await {
                    (1, Frame::Data(bytes)) => {
                        got += bytes.len();
                        let credit = Frame::Window(bytes.len() as u32);
                        tunnel.receive(&credit.encode(1)).unwrap();
                    }
                    (1, Frame::Fin) => break,
                    other => panic!("{other:?}"),
                }
            }
            assert_eq!(got, size);
            assert_eq!(site.await.unwrap(), b"GET /");
            assert_eq!(tunnel.totals().down, size as u64);
            assert_eq!(tunnel.totals().up, 5);
        });
    }

    #[test]
    fn a_service_that_overruns_a_window_loses_the_stream() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (sender, mut out) = mpsc::channel(4);
            let mut tunnel = lent(sender, anywhere);
            tunnel.receive(&open(port)).unwrap();
            assert_eq!(next(&mut out).await, (1, Frame::Opened));
            tunnel.receive(&Frame::Window(1).encode(1)).unwrap();
            assert_eq!(next(&mut out).await, (1, Frame::Rst));
            // What was already on its way is dropped without complaint.
            tunnel.receive(&data(1, b"late")).unwrap();
        });
    }

    #[test]
    fn a_session_is_ready_only_when_the_service_says_so() {
        block_on(async {
            let (sender, _out) = mpsc::channel(4);
            let mut tunnel = Tunnel::with_policy(sender, anywhere);
            assert!(!tunnel.ready());
            assert!(tunnel.receive(&open(80)).is_err());
            assert_eq!(tunnel.last, 0);
            assert!(tunnel.receive(&Frame::Ready(2, HOME).encode(0)).is_err());
            assert!(tunnel.receive(b"SXT1\x08\0\0\0\0\x01").is_err());
            assert!(!tunnel.ready());
            tunnel.receive(&Frame::Ready(1, HOME).encode(0)).unwrap();
            assert!(tunnel.ready());
            assert!(tunnel.receive(&Frame::Ready(1, HOME).encode(0)).is_err());
        });
    }

    #[test]
    fn a_stream_nobody_opened_ends_the_session() {
        block_on(async {
            let (sender, _out) = mpsc::channel(4);
            let mut tunnel = lent(sender, anywhere);
            assert!(tunnel.receive(&data(1, b"x")).is_err());
            assert!(tunnel.receive(b"SXT1\x63").is_err());
            tunnel.receive(&open(1)).unwrap();
            assert!(tunnel.receive(&open(1)).is_err());
            assert!(tunnel.receive(&Frame::Opened.encode(1)).is_err());
        });
    }

    #[test]
    fn closing_the_session_closes_its_connections() {
        block_on(async {
            let listener = TcpListener::bind((HERE, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (sender, mut out) = mpsc::channel(4);
            let mut tunnel = lent(sender, anywhere);
            tunnel.receive(&open(port)).unwrap();
            assert_eq!(next(&mut out).await, (1, Frame::Opened));
            let (mut socket, _) = listener.accept().await.unwrap();
            drop(tunnel);
            let mut rest = Vec::new();
            // Closed, cleanly or not, and not left open.
            let _ = socket.read_to_end(&mut rest).await;
            assert!(rest.is_empty());
        });
    }
}
