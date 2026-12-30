//! Letting an agent on this computer read in a session a person signed in to.
//!
//! The sign-in never moves. The person keeps the browser open in `watch`, the
//! agent's command asks that process for a page over a socket in `~/.spider`,
//! and the page's text comes back. Only the person's own account on this
//! computer can ask, only once the person lets agents in, and only for the site
//! they opened. There is no request that clicks, types or runs a script. Opening
//! a link can still do something on a site that acts on one.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use url::Url;

use crate::exit::{Code, Failure, Run};
use crate::remote::Seen;

/// The longest request worth reading.
const REQUEST_LIMIT: u64 = 16 * 1024;
/// The longest answer worth reading. A page's text is cut well under it.
const ANSWER_LIMIT: u64 = 4 * 1024 * 1024;
/// Requests waiting for the page to be free.
const QUEUE: usize = 8;
/// How long past its own limit a request may wait for its turn.
const PATIENCE: Duration = Duration::from_secs(120);

/// A page somebody asked for.
pub struct Job {
    /// The page.
    pub url: Url,
    /// How long it may take once it starts.
    pub within: Duration,
    /// Where the answer goes.
    pub answer: oneshot::Sender<Result<Seen, String>>,
}

#[derive(Serialize, Deserialize)]
struct Ask {
    url: String,
    seconds: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Page {
        url: String,
        title: String,
        text: String,
    },
    Refused(String),
}

/// Whether an address belongs to the site the person opened.
///
/// A page an agent reads can tell it to read something else. This is what
/// keeps that from reaching the other sites the browser may be signed in to.
/// It is the host itself, with or without `www`, and no other name under the
/// same domain: mail and search can share one of those.
pub fn on_site(opened: &Url, asked: &Url) -> bool {
    let (Some(home), Some(host)) = (opened.host_str(), asked.host_str()) else {
        return false;
    };
    let bare = |host: &str| host.strip_prefix("www.").unwrap_or(host).to_string();
    let port = if asked.scheme() == opened.scheme() {
        opened.port_or_known_default()
    } else {
        Some(443)
    };
    let plain = asked.scheme() == "http" && opened.scheme() == "http";
    (asked.scheme() == "https" || plain)
        && bare(host) == bare(home)
        && asked.port_or_known_default() == port
}

#[cfg(unix)]
pub use unix::{ask, Door};

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::task::JoinHandle;

    use spider_cloud_agent::auth::store::{ensure_spider_dir, spider_dir};

    const NAME: &str = "watch.sock";

    /// The open end in the process that holds the session. Dropping it closes
    /// the door.
    pub struct Door {
        path: PathBuf,
        /// Which file at `path` is this one.
        file: u64,
        task: JoinHandle<()>,
        /// What has been asked for.
        pub jobs: mpsc::Receiver<Job>,
    }

    impl Drop for Door {
        fn drop(&mut self) {
            self.task.abort();
            // Another session may have taken the name since.
            if std::fs::metadata(&self.path).is_ok_and(|found| found.ino() == self.file) {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    impl Door {
        /// Open the door for this account on this computer.
        pub async fn open() -> Run<Door> {
            let dir = ensure_spider_dir()
                .map_err(|error| Failure::output(format!("could not open ~/.spider: {error}")))?;
            Door::open_at(dir.join(NAME)).await
        }

        pub(super) async fn open_at(path: PathBuf) -> Run<Door> {
            if UnixStream::connect(&path).await.is_ok() {
                return Err(Failure::usage(
                    "Another spider-agent watch is already sharing its session. Close it first.",
                ));
            }
            // Left behind by a process that was killed. Nobody answers on it.
            let _ = std::fs::remove_file(&path);
            let fail = |error: std::io::Error| {
                Failure::output(format!("could not share the session: {error}"))
            };
            let listener = UnixListener::bind(&path).map_err(fail)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(fail)?;
            let made = std::fs::metadata(&path).map_err(fail)?;
            let (owner, file) = (made.uid(), made.ino());
            let (sender, jobs) = mpsc::channel(QUEUE);
            let task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        // Out of files, most likely. That passes.
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    };
                    // The directory may be older than this tool and more open.
                    let same = stream.peer_cred().is_ok_and(|peer| peer.uid() == owner);
                    if same {
                        tokio::spawn(serve(stream, sender.clone()));
                    }
                }
            });
            Ok(Door {
                path,
                file,
                task,
                jobs,
            })
        }
    }

    /// Answer one request.
    async fn serve(stream: UnixStream, jobs: mpsc::Sender<Job>) {
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::new(read.take(REQUEST_LIMIT));
        let mut line = String::new();
        let asked = tokio::time::timeout(Duration::from_secs(5), read.read_line(&mut line)).await;
        if !matches!(asked, Ok(Ok(1..))) {
            return;
        }
        let result = match serde_json::from_str::<Ask>(&line)
            .ok()
            .and_then(|ask| Some((Url::parse(&ask.url).ok()?, ask.seconds)))
        {
            None => Err("the request did not parse".to_string()),
            Some((url, seconds)) => {
                let (answer, heard) = oneshot::channel();
                let job = Job {
                    url,
                    within: Duration::from_secs(seconds.clamp(1, 300)),
                    answer,
                };
                let result = async {
                    match jobs.send(job).await {
                        Ok(()) => heard.await.unwrap_or_else(|_| Err(closed())),
                        Err(_) => Err(closed()),
                    }
                };
                tokio::select! {
                    result = result => result,
                    // The agent has gone. Dropping its answer is what tells
                    // the page not to be opened for it.
                    _ = read.read_u8() => return,
                }
            }
        };
        let answer = match result {
            Ok(seen) => Answer::Page {
                url: seen.url,
                title: seen.title,
                text: seen.text,
            },
            Err(why) => Answer::Refused(why),
        };
        if let Ok(mut text) = serde_json::to_string(&answer) {
            text.push('\n');
            let _ = write.write_all(text.as_bytes()).await;
        }
    }

    fn closed() -> String {
        "the shared session was closed".to_string()
    }

    /// Ask the process that holds the session for a page.
    pub async fn ask(url: &Url, within: Duration) -> Run<Seen> {
        let path = spider_dir()
            .map(|dir| dir.join(NAME))
            .ok_or_else(|| Failure::usage("there is no home directory"))?;
        ask_at(&path, url, within).await
    }

    pub(super) async fn ask_at(path: &Path, url: &Url, within: Duration) -> Run<Seen> {
        let stream = UnixStream::connect(path).await.map_err(|_| {
            Failure::new(
                Code::Auth,
                "No session is being shared. Ask the person to run spider-agent watch URL --share in their own terminal, sign in there, and leave it open.",
            )
        })?;
        let lost = || Failure::new(Code::Transport, "the shared session was closed");
        let (read, mut write) = stream.into_split();
        let mut line = serde_json::to_string(&Ask {
            url: url.to_string(),
            seconds: within.as_secs(),
        })
        .map_err(|_| lost())?;
        line.push('\n');
        write.write_all(line.as_bytes()).await.map_err(|_| lost())?;
        let mut text = String::new();
        tokio::time::timeout(
            within + PATIENCE,
            BufReader::new(read.take(ANSWER_LIMIT)).read_line(&mut text),
        )
        .await
        .map_err(|_| Failure::new(Code::Transport, "the shared session did not answer in time"))?
        .map_err(|_| lost())?;
        match serde_json::from_str(&text).map_err(|_| lost())? {
            Answer::Page { url, title, text } => Ok(Seen::from_parts(url, title, text)),
            Answer::Refused(why) => Err(Failure::new(Code::Refused, why)),
        }
    }
}

/// There is no way to type in `watch` here, so there is no session to share.
#[cfg(not(unix))]
pub struct Door {
    /// What has been asked for.
    pub jobs: mpsc::Receiver<Job>,
}

#[cfg(not(unix))]
impl Door {
    /// Always fails on this system.
    pub async fn open() -> Run<Door> {
        Err(Failure::usage(
            "Sharing a session works on macOS and Linux only for now.",
        ))
    }
}

/// Always fails on this system.
#[cfg(not(unix))]
pub async fn ask(_url: &Url, _within: Duration) -> Run<Seen> {
    Err(Failure::usage(
        "Reading in a shared session works on macOS and Linux only for now.",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::unix::ask_at;
    use super::*;
    use std::path::PathBuf;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    /// A short path, because a socket's name has a small limit.
    fn socket(name: &str) -> PathBuf {
        PathBuf::from(format!("/tmp/sr-{}-{name}.sock", std::process::id()))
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
    fn only_the_site_that_was_opened_can_be_read() {
        let opened = url("https://www.reddit.com/login");
        for good in ["https://www.reddit.com/r/rust/", "https://reddit.com/"] {
            assert!(on_site(&opened, &url(good)), "{good}");
        }
        for bad in [
            "https://mail.example.com/",
            "https://notreddit.com/",
            "https://old.reddit.com/r/rust/",
            "https://reddit.com.example.com/",
            "http://www.reddit.com/",
            "https://www.reddit.com:8443/",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            assert!(!on_site(&opened, &url(bad)), "{bad}");
        }
    }

    #[test]
    fn a_page_comes_back_through_the_door() {
        block_on(async {
            let path = socket("page");
            let mut door = Door::open_at(path.clone()).await.unwrap();
            let page = url("https://example.org/a");
            let (got, ()) = tokio::join!(ask_at(&path, &page, Duration::from_secs(5)), async {
                let job = door.jobs.recv().await.unwrap();
                assert_eq!(job.url.as_str(), "https://example.org/a");
                let seen = Seen::from_parts("u".into(), "t".into(), "line\nline".into());
                let _ = job.answer.send(Ok(seen));
            });
            assert_eq!(got.unwrap().text, "line\nline");
            // A second session cannot take the first one's place.
            assert!(Door::open_at(path.clone()).await.is_err());
            drop(door);
            assert!(!path.exists());
        });
    }

    #[test]
    fn a_request_whose_agent_has_gone_is_withdrawn() {
        block_on(async {
            let path = socket("gone");
            let mut door = Door::open_at(path.clone()).await.unwrap();
            let page = url("https://example.org/a");
            let asked = tokio::spawn(async move {
                let _ = ask_at(&path, &page, Duration::from_secs(5)).await;
            });
            let mut job = door.jobs.recv().await.unwrap();
            assert!(!job.answer.is_closed());
            asked.abort();
            job.answer.closed().await;
        });
    }

    #[test]
    fn a_refusal_and_a_missing_session_are_told_apart() {
        block_on(async {
            let path = socket("refusal");
            let page = url("https://example.org/a");
            let missing = ask_at(&path, &page, Duration::from_secs(1)).await;
            assert_eq!(missing.unwrap_err().code, Code::Auth);
            let mut door = Door::open_at(path.clone()).await.unwrap();
            let (got, ()) = tokio::join!(ask_at(&path, &page, Duration::from_secs(5)), async {
                let job = door.jobs.recv().await.unwrap();
                let _ = job.answer.send(Err("no".into()));
            });
            assert_eq!(got.unwrap_err().code, Code::Refused);
        });
    }
}
