//! What another program sees when it calls this tool.
//!
//! Nothing here makes a call. Every case is a path the binary takes before a
//! request would go out, which is the part a caller has to be able to rely on:
//! the stream the payload arrives on, the record shape, and the code the
//! process leaves with.

// A test may unwrap and may panic: a test that cannot set itself up should
// fail loudly rather than quietly measure nothing. It may also sleep: these
// tests drive a child process from a plain thread, and there is no runtime
// here for a sleep to stall.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::disallowed_methods
)]

use std::process::{Command, Output};

/// Run the binary with no key in the environment, so nothing can reach out.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spider-agent"))
        .args(args)
        // A key resolved from the machine would turn a parse test into a call.
        .env("SPIDER_API_KEY", "")
        .env("SPIDER_AGENT_NO_KEYLESS", "1")
        .env("SPIDER_CLOUD_API_KEY", "")
        // The credentials file is found under the home directory, which is
        // HOME on Unix and USERPROFILE on Windows. Both are pointed somewhere
        // empty so a developer machine with a key on it runs the same tests as
        // a build machine without one.
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .output()
        .expect("the binary runs")
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn help_leaves_with_zero_and_writes_to_stdout() {
    let output = run(&["--help"]);
    assert_eq!(code(&output), 0);
    assert!(stdout(&output).contains("spider-agent"));
    assert!(
        output.stderr.is_empty(),
        "help went to stderr as well: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn help_and_schema_share_the_key_resolution_wording() {
    let output = run(&["schema"]);
    assert_eq!(code(&output), 0);
    let document: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("a schema document");
    let note = document["notes"]
        .as_array()
        .expect("schema notes")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .find(|note| note.starts_with("The key comes from "))
        .expect("the key resolution note");
    assert!(note.contains("then the keychain, when the binary was built with the keyring feature"));

    let help = run(&["--help"]);
    assert_eq!(code(&help), 0);
    let normalized_help = stdout(&help)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        normalized_help.contains(note),
        "help differs from schema: {note}"
    );
}

#[test]
fn a_command_that_does_not_exist_is_a_usage_failure() {
    let output = run(&["frobnicate"]);
    assert_eq!(code(&output), 2);
    assert!(
        output.stdout.is_empty(),
        "a failure reached stdout: {}",
        stdout(&output)
    );
}

#[test]
fn a_local_route_makes_no_call_and_names_a_transport() {
    let output = run(&["route", "https://example.com", "--json"]);
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let document: serde_json::Value =
        serde_json::from_str(stdout(&output).trim()).expect("one document");
    let value = &document["items"][0];
    assert_eq!(value["type"], "route");
    assert!(value["mode"].is_string());
    assert!(value["proxy"].is_string());
}

/// A setting works on either side of the command. An address, or the value of
/// a setting, that happens to be a command's name is still what it was.
#[test]
fn a_setting_may_come_before_the_command() {
    let want = stdout(&run(&["route", "https://example.com", "--json"]));
    assert!(want.contains("\"route\""), "{want}");
    for before in [
        &["--json", "route", "https://example.com"][..],
        &["--json", "--timeout", "60", "route", "https://example.com"],
        &["--timeout=60", "route", "--json", "https://example.com"],
    ] {
        let output = run(before);
        assert_eq!(code(&output), 0, "{before:?}");
        assert_eq!(stdout(&output), want, "{before:?}");
    }
    let help = stdout(&run(&["--quiet", "reach", "--help"]));
    assert!(help.contains("--signed-in"), "{help}");
    let help = stdout(&run(&["--goal", "links", "crawl", "--help"]));
    assert!(help.contains("--depth"), "{help}");

    // `links` is the goal here and not the command, so this is a page read,
    // which hands over the page and not a record for each link on it.
    let base = stub_each(|_, _| served("words"));
    let output = run_against(&base, &["--goal", "links", "https://example.com", "--json"]);
    assert_eq!(code(&output), 0, "{output:?}");
    assert_eq!(document(&output)["items"][0]["type"], "page");
    // An address first makes the rest addresses too.
    let output = run(&["--json", "https://example.com", "route"]);
    assert_eq!(code(&output), 2);
}

#[test]
fn ndjson_is_one_object_per_line() {
    let output = run(&[
        "route",
        "https://example.com",
        "https://example.com/a",
        "--ndjson",
    ]);
    assert_eq!(code(&output), 0);
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 2, "{text}");
    for line in lines {
        let value: serde_json::Value = serde_json::from_str(line).expect("a line is one object");
        assert_eq!(value["type"], "route");
    }
}

#[test]
fn json_is_one_document_whatever_it_holds() {
    for count in [1usize, 2] {
        let mut args = vec!["route", "--json"];
        let addresses = ["https://example.com", "https://example.com/a"];
        args.extend(&addresses[..count]);
        let output = run(&args);
        let value: serde_json::Value =
            serde_json::from_str(stdout(&output).trim()).expect("a document");
        assert!(value.is_object(), "{value}");
        assert_eq!(value["items"].as_array().map(Vec::len), Some(count));
    }
}

#[test]
fn the_schema_is_machine_readable_and_lists_the_records() {
    let output = run(&["schema"]);
    assert_eq!(code(&output), 0);
    let value: serde_json::Value =
        serde_json::from_str(stdout(&output).trim()).expect("a document");
    assert_eq!(value["tool"], "spider-agent");
    assert!(value["records"]["page"].is_object());
    assert!(value["records"]["report"].is_object());
    assert_eq!(value["exit_codes"]["4"], "budget");
}

#[test]
fn an_address_that_is_not_one_stops_before_anything_is_sent() {
    let output = run(&["route", "not a url"]);
    assert_eq!(code(&output), 2);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("not a url"), "{said}");
}

#[test]
fn a_goal_of_fields_without_selectors_is_refused_before_a_call() {
    let output = run(&["fetch", "https://example.com", "--goal", "fields"]);
    assert_eq!(code(&output), 2);
    assert!(String::from_utf8_lossy(&output.stderr).contains("--selectors"));
}

#[test]
fn a_file_that_is_already_there_is_not_clobbered() {
    let path = std::env::temp_dir().join(format!(
        "spider-agent-clobber-{}.ndjson",
        std::process::id()
    ));
    std::fs::write(&path, "held\n").expect("a file");
    let name = path.to_string_lossy().to_string();

    let refused = run(&["route", "https://example.com", "-o", &name]);
    assert_eq!(code(&refused), 7);
    assert_eq!(
        std::fs::read_to_string(&path).expect("still there"),
        "held\n"
    );

    let replaced = run(&["route", "https://example.com", "-o", &name, "--force"]);
    assert_eq!(code(&replaced), 0);
    assert!(std::fs::read_to_string(&path)
        .expect("written")
        .contains("example.com"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_directory_destination_names_a_file_per_address() {
    let dir = std::env::temp_dir().join(format!("spider-agent-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let name = dir.to_string_lossy().to_string();

    let output = run(&[
        "route",
        "https://example.com/one",
        "https://example.com/two",
        "-d",
        &name,
        "--mkdir",
    ]);
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut written: Vec<String> = std::fs::read_dir(&dir)
        .expect("the directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    written.sort();
    assert_eq!(written.len(), 2, "{written:?}");
    assert!(written[0].starts_with("example-com-one-"), "{written:?}");
    assert!(!written[0].contains('/'), "{written:?}");

    // The same run again writes the same names, which is what makes two runs
    // comparable.
    let again = run(&[
        "route",
        "https://example.com/one",
        "https://example.com/two",
        "-d",
        &name,
        "--force",
    ]);
    assert_eq!(code(&again), 0);
    let mut second: Vec<String> = std::fs::read_dir(&dir)
        .expect("the directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    second.sort();
    assert_eq!(written, second);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn addresses_arrive_on_stdin() {
    use std::io::Write as _;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
        .args(["route", "--ndjson"])
        .env("SPIDER_API_KEY", "")
        .env("SPIDER_AGENT_NO_KEYLESS", "1")
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary runs");
    child
        .stdin
        .as_mut()
        .expect("a pipe")
        .write_all(b"# a note\nhttps://example.com\nhttps://example.com/a\n")
        .expect("written");
    let output = child.wait_with_output().expect("it finishes");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output).lines().count(), 2, "{}", stdout(&output));
}

#[test]
fn no_key_anywhere_is_an_auth_failure_and_not_a_crash() {
    let output = run(&["credits"]);
    assert_eq!(
        code(&output),
        3,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("SPIDER_API_KEY"), "{said}");
}

#[test]
fn nothing_the_tool_prints_carries_an_escape_code() {
    for args in [
        vec!["--help"],
        vec!["schema"],
        vec!["route", "https://example.com"],
        vec!["credits"],
    ] {
        let output = run(&args);
        let printed = format!(
            "{}{}",
            stdout(&output),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!printed.contains('\u{1b}'), "escape code in {args:?}");
    }
}

/// The defect this pins: on 0.1.x `spider-agent fetch` posted to `/scrape`,
/// and there was no `scrape` command at all. Both names now exist and they are
/// two different endpoints.
#[test]
fn scrape_and_fetch_are_both_commands_and_are_not_the_same_one() {
    let listed = stdout(&run(&["--help"]));
    assert!(listed.contains("scrape"), "no scrape command: {listed}");
    assert!(listed.contains("fetch"), "no fetch command: {listed}");

    let scrape = run(&["scrape", "--help"]);
    assert_eq!(code(&scrape), 0);
    let fetch = run(&["fetch", "--help"]);
    assert_eq!(code(&fetch), 0);
    assert_ne!(
        stdout(&scrape),
        stdout(&fetch),
        "the two commands print the same help, so nothing tells them apart"
    );
}

/// Someone who has not read the API docs has to be able to tell the two apart
/// from the help alone.
#[test]
fn the_fetch_help_says_what_makes_it_different_from_scrape() {
    let help = stdout(&run(&["fetch", "--help"]));
    assert!(
        help.contains("DOMAIN") && help.contains("PATH"),
        "the help does not say it takes a host and a path: {help}"
    );
    assert!(
        help.contains("not scrape") || help.contains("is not scrape"),
        "the help never mentions scrape, so nothing warns a caller off: {help}"
    );
    assert!(
        help.contains("config"),
        "the help does not say the service brings its own configuration: {help}"
    );
}

/// A command whose name is a host reads as a host, and `fetch` takes one
/// rather than an address.
#[test]
fn fetch_takes_a_host_and_not_an_address() {
    // No key is set, so this stops at auth rather than reaching the service.
    // What is being asserted is that the arguments parse at all, which is code
    // 3 and not code 2.
    let output = run(&["fetch", "example.com", "/docs"]);
    assert_eq!(
        code(&output),
        3,
        "a host and a path did not parse: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The schema is the contract another program reads instead of the help text,
/// so a renamed command has to show up in it.
#[test]
fn the_schema_names_scrape_and_fetch_separately() {
    let output = run(&["schema"]);
    let value: serde_json::Value =
        serde_json::from_str(stdout(&output).trim()).expect("a document");
    let scrape = value["command_notes"]["scrape"]
        .as_str()
        .expect("a scrape command");
    let fetch = value["command_notes"]["fetch"]
        .as_str()
        .expect("a fetch command");
    assert_ne!(scrape, fetch);
    assert!(
        fetch.contains("not scrape"),
        "the schema does not tell the two apart: {fetch}"
    );
}

/// The defect this pins: `table <name>` read whatever name it was given under
/// `/data`, so the tool was a way to ask the service for any table it holds.
/// 0.3.0 removed it in favour of commands that name their own thing. The
/// parser has to refuse the old spelling rather than treat `table` as an
/// address to scrape.
#[test]
fn there_is_no_command_that_reads_a_table_by_name() {
    let listed = stdout(&run(&["--help"]));
    assert!(
        !listed.contains("table"),
        "table is still in the help: {listed}"
    );

    // `table` on its own parses as an address, and `spider-agent` answers an
    // address that is not one with a usage failure. The pair below is what
    // proves the subcommand is gone: a subcommand would have read the name
    // after it and stopped at auth instead.
    let output = run(&["table", "websites"]);
    assert_eq!(
        code(&output),
        2,
        "table <name> still parses: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("table"), "{said}");

    // With the subcommand gone, `table --help` is the top level help, and that
    // page must not list it either.
    let help = stdout(&run(&["table", "--help"]));
    assert!(!help.contains("table"), "table is still listed: {help}");
}

/// The three reads that replaced it. Each parses, and each stops at auth
/// rather than at usage, which is what says the arguments were understood and
/// a call would have gone out.
#[test]
fn the_named_account_reads_parse_and_stop_at_auth() {
    for args in [
        vec!["sites"],
        vec!["sites", "--limit", "5"],
        vec!["keys"],
        vec!["keys", "--page", "2"],
        vec!["profile"],
    ] {
        let output = run(&args);
        assert_eq!(
            code(&output),
            3,
            "{args:?} did not reach auth: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty(), "{args:?} wrote to stdout");
    }
}

/// `profile` answers with one row, so paging it would mean nothing and the
/// flags are not offered.
#[test]
fn profile_takes_no_paging() {
    assert_eq!(code(&run(&["profile", "--limit", "5"])), 2);
    assert_eq!(code(&run(&["profile", "--page", "2"])), 2);
}

/// Anyone reading `keys --help` has to learn that no key comes back, because
/// the alternative is a caller who assumes one does.
#[test]
fn the_keys_help_says_no_key_is_returned() {
    let help = stdout(&run(&["keys", "--help"]));
    assert!(code(&run(&["keys", "--help"])) == 0);
    assert!(
        help.contains("No key is returned"),
        "the help does not say what it does not return: {help}"
    );
    assert!(
        help.contains("token_name"),
        "the help does not name the columns: {help}"
    );
}

/// The help for a read that pages has to name its columns, because the columns
/// belong to the service and a caller cannot guess them.
#[test]
fn the_sites_help_names_its_columns() {
    let help = stdout(&run(&["sites", "--help"]));
    for column in ["domain", "crawl_budget", "anti_bot", "headless"] {
        assert!(help.contains(column), "{column} is not in the help: {help}");
    }
}

/// The schema is what a calling program reads instead of the help, so the
/// three commands are named there and the one that went is not.
#[test]
fn the_schema_names_the_account_reads_and_not_table() {
    let output = run(&["schema"]);
    let value: serde_json::Value =
        serde_json::from_str(stdout(&output).trim()).expect("a document");
    let commands = value["commands"].as_object().expect("commands");
    for name in ["sites", "keys", "profile"] {
        assert!(commands.contains_key(name), "{name} is missing");
    }
    assert!(!commands.contains_key("table"), "table is back");
    let keys = value["command_notes"]["keys"].as_str().expect("a line");
    assert!(
        keys.contains("metadata"),
        "the schema does not say what keys returns: {keys}"
    );
}

/// A stub of the service, for the cases that have to read what the tool sent.
///
/// It answers one request from a script and hands the body back down a channel.
/// The binary is pointed at it with `SPIDER_API_URL`, so nothing here reaches
/// the network.
fn stub(reply: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{BufRead, BufReader, Read, Write};

    let listener =
        std::net::TcpListener::bind((std::net::Ipv4Addr::new(127, 0, 0, 1), 0)).expect("a port");
    let address = listener.local_addr().expect("an address");
    let (sender, seen) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let Ok(clone) = stream.try_clone() else { break };
            let mut reader = BufReader::new(clone);
            let mut length = 0usize;
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 {
                    break;
                }
                if header == "\r\n" {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            if reader.read_exact(&mut body).is_err() {
                break;
            }
            if sender
                .send(String::from_utf8_lossy(&body).to_string())
                .is_err()
            {
                break;
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                reply.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.flush();
        }
    });

    (format!("http://{address}"), seen)
}

/// The same stub with the status, extra header lines and body scripted per
/// request. Once the script runs out the last answer is repeated.
fn stub_script(script: &'static [(u16, &'static str, &'static str)]) -> String {
    use std::io::{BufRead, BufReader, Read, Write};

    let listener =
        std::net::TcpListener::bind((std::net::Ipv4Addr::new(127, 0, 0, 1), 0)).expect("a port");
    let address = listener.local_addr().expect("an address");

    std::thread::spawn(move || {
        for (answered, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { break };
            let Ok(clone) = stream.try_clone() else { break };
            let mut reader = BufReader::new(clone);
            let mut length = 0usize;
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 {
                    break;
                }
                if header == "\r\n" {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            if reader.read_exact(&mut body).is_err() {
                break;
            }
            let Some((status, headers, reply)) = script.get(answered).or(script.last()) else {
                break;
            };
            let head = format!(
                "HTTP/1.1 {status} Scripted\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n",
                reply.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.flush();
        }
    });

    format!("http://{address}")
}

/// Run the binary with a key and an address that go nowhere but the stub.
fn run_against(base: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spider-agent"))
        .args(args)
        .env("SPIDER_API_KEY", "not-a-real-key")
        .env("SPIDER_API_URL", base)
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .output()
        .expect("the binary runs")
}

#[test]
fn a_page_record_carries_the_service_timing_its_note_and_the_vendor_line() {
    let (base, _seen) = stub(
        r##"{"url":"https://example.com","status":200,"content":{"markdown":"# Example"},"error":"partial result","duration_elasped_ms":412,"costs":{"total_cost":0.003,"compute_cost":0.001,"vendor":{"provider":"example-vendor","route":"example-vendor.unlocker","vendor_cost":0.002,"billed_cost":0.002,"byok":false,"attempts":1}}}"##,
    );
    let output = run_against(
        &base,
        &[
            "scrape",
            "https://example.com",
            "--goal",
            "markdown",
            "--ndjson",
        ],
    );
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records: Vec<serde_json::Value> = stdout(&output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let page = records
        .iter()
        .find(|record| record["type"] == "page")
        .expect("page record");
    assert_eq!(page["body"], "# Example");
    assert_eq!(page["duration_ms"], 412);
    assert!(page["call_elapsed_ms"].is_number());
    assert_eq!(page["error"], "partial result");
    assert_eq!(page["cost_credits"], 30.0);
    assert_eq!(page["vendor"]["provider"], "example-vendor");
    assert_eq!(page["vendor"]["billed_credits"], 20.0);
    assert_eq!(page["vendor"]["attempts"], 1);
    assert!(page.get("headers").is_none() && page.get("json_data").is_none());
}

/// A site that refuses the fetch still answers with a page, and the record
/// for the refusal carries it, so a reader of the log can tell a block page
/// from a login wall. The reply holds a served page beside the refused one,
/// which is what stops the client from climbing the ladder over the refusal
/// and lets the run settle on the first call.
#[test]
fn a_failed_record_carries_the_body_the_site_refused_with() {
    let (base, _seen) = stub(
        r##"[{"url":"https://example.com/","status":200,"content":{"markdown":"# Home"},"duration_elasped_ms":80,"costs":{"total_cost":0.0002,"compute_cost":0.0002}},{"url":"https://example.com/account","status":403,"error":"the site refused the fetch","content":{"markdown":"# Access denied\n\nSign in to continue.\n"},"duration_elasped_ms":97,"costs":{"total_cost":0.0002,"compute_cost":0.0002}}]"##,
    );
    let output = run_against(
        &base,
        &[
            "scrape",
            "https://example.com/",
            "--goal",
            "markdown",
            "--ndjson",
        ],
    );
    let records: Vec<serde_json::Value> = stdout(&output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let failed = records
        .iter()
        .find(|record| record["type"] == "failed")
        .unwrap_or_else(|| panic!("failed record in {records:?}"));
    assert_eq!(failed["status"], 403);
    assert_eq!(failed["content"], "markdown");
    assert_eq!(failed["body"], "# Access denied\n\nSign in to continue.\n");
    assert_eq!(failed["bytes"], 38);
    assert_eq!(failed["duration_ms"], 97);
    assert_eq!(failed["hint"], "try_residential_proxy");
    assert_eq!(failed["billed"], true);
    assert!(failed.get("vendor").is_none());
}

/// One page and its links, the way the service answers a scrape that asked for
/// both.
const PAGE_AND_LINKS: &str = r##"[{"url":"https://example.com/","status":200,
    "content":"# Example","links":["https://example.com/a"],
    "costs":{"total_cost":0.0003}}]"##;

/// Every mode the service reads is a mode the tool takes.
#[test]
fn the_mode_flag_takes_the_three_the_service_reads() {
    for mode in ["http", "smart", "browser"] {
        let output = run(&["route", "https://example.com", "--mode", mode, "--json"]);
        assert_eq!(
            code(&output),
            0,
            "--mode {mode} was refused: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// An unrecognised mode is read as plain HTTP at the service and nothing says
/// so, so the tool refuses it here rather than sending a request that quietly
/// does something else.
#[test]
fn a_mode_that_is_not_one_is_a_usage_failure_rather_than_a_fallback() {
    let output = run(&["route", "https://example.com", "--mode", "headful"]);
    assert_eq!(code(&output), 2);
    assert!(output.stdout.is_empty(), "{}", stdout(&output));
    let said = String::from_utf8_lossy(&output.stderr);
    for mode in ["http", "smart", "browser"] {
        assert!(said.contains(mode), "the refusal names no modes: {said}");
    }
}

/// The mode the caller fixed reaches the socket with the spelling the service
/// reads, rather than stopping at the builder.
#[test]
fn the_mode_flag_reaches_the_wire() {
    for (mode, spelling) in [
        ("http", r#""request":"http""#),
        ("smart", r#""request":"smart""#),
        ("browser", r#""request":"browser""#),
    ] {
        let (base, seen) = stub(PAGE_AND_LINKS);
        let output = run_against(
            &base,
            &["scrape", "https://example.com", "--mode", mode, "--json"],
        );
        assert_eq!(
            code(&output),
            0,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let sent = seen.recv().expect("a request");
        assert!(sent.contains(spelling), "--mode {mode} sent {sent}");
    }
}

/// The links arrive with the page rather than costing a second call, and they
/// are written out with it.
#[test]
fn asking_for_links_sends_one_request_and_writes_them_out() {
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(
        &base,
        &["scrape", "https://example.com", "--with-links", "--json"],
    );
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sent = seen.recv().expect("a request");
    assert!(
        sent.contains(r#""return_page_links":true"#),
        "the flag never reached the wire: {sent}"
    );
    assert!(seen.try_recv().is_err(), "the links cost a second call");

    let document: serde_json::Value =
        serde_json::from_str(stdout(&output).trim()).expect("one document");
    let page = &document["items"][0];
    assert_eq!(page["links"][0], "https://example.com/a");
    assert!(
        page["body"]
            .as_str()
            .unwrap_or_default()
            .contains("Example"),
        "the content went missing: {page}"
    );
}

/// The help has to say the links come back in the same call, because the
/// reason to reach for the flag is that they cost no extra call.
#[test]
fn the_links_flag_help_says_it_costs_no_second_call() {
    let help = stdout(&run(&["--help"]));
    assert!(help.contains("--with-links"), "{help}");
    assert!(
        help.contains("same call"),
        "the help does not say where the links come from: {help}"
    );
}

/// Spawn the binary with no key and every stream piped, for a case that has
/// to write to stdin or close a pipe itself.
fn spawn(args: &[&str]) -> std::process::Child {
    use std::process::Stdio;
    Command::new(env!("CARGO_BIN_EXE_spider-agent"))
        .args(args)
        .env("SPIDER_API_KEY", "")
        .env("SPIDER_AGENT_NO_KEYLESS", "1")
        .env("SPIDER_CLOUD_API_KEY", "")
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary runs")
}

/// The same, pointed at a stub with a key that goes nowhere else.
fn against(base: &str, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_spider-agent"));
    command
        .args(args)
        .env("SPIDER_API_KEY", "not-a-real-key")
        .env("SPIDER_API_URL", base)
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .stdin(std::process::Stdio::null());
    command
}

/// Enough addresses that the run is still writing when a reader leaves.
fn many_addresses() -> Vec<String> {
    (0..400)
        .map(|n| format!("https://example.com/page/{n}"))
        .collect()
}

/// `spider-agent ... | head -1` is the ordinary way to look at the first
/// record. The reader leaving is not a failure of the run, so the run ends
/// with nothing on stderr and code 0, the way cat and grep end. The release
/// profile aborts on a panic, so a print macro that panics on a closed pipe
/// would hand a caller a core dump for having typed head.
#[test]
fn a_reader_that_closes_the_pipe_ends_the_run_quietly() {
    let addresses = many_addresses();
    for format in [&["--format", "text"][..], &["--ndjson"][..]] {
        let mut args: Vec<&str> = vec!["route"];
        args.extend(format.iter().copied());
        args.extend(addresses.iter().map(String::as_str));
        let mut child = spawn(&args);
        drop(child.stdin.take());
        // The reader takes nothing and goes away, which is head -0.
        drop(child.stdout.take());
        let output = child.wait_with_output().expect("it finishes");
        assert_eq!(
            output.status.code(),
            Some(0),
            "{format:?}: the run did not end quietly: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{format:?}: a closed pipe was reported as a failure: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// A closed pipe stops the run rather than only silencing it. Every page
/// fetched after the reader left would be paid for and thrown away.
#[cfg(unix)]
#[test]
fn a_closed_pipe_stops_the_run_before_the_next_page_is_paid_for() {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};

    let (base, seen) = stub(PAGE_AND_LINKS);
    // The reader has gone before the program starts, so that not even a fast
    // first page finds one. This is a socket, because a program that another
    // test starts in the same moment can keep the reader of a pipe open.
    let (writer, _reader) = UnixStream::pair().expect("a pair");
    writer.shutdown(std::net::Shutdown::Write).expect("shut");
    let output = against(
        &base,
        &[
            "scrape",
            "https://example.com/one",
            "https://example.com/two",
            "https://example.com/three",
            "--ndjson",
        ],
    )
    .stdout(OwnedFd::from(writer))
    .output()
    .expect("the binary runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    seen.recv().expect("the first page went out");
    assert!(
        seen.recv_timeout(std::time::Duration::from_millis(500))
            .is_err(),
        "a second page was fetched after the reader had gone"
    );
}

/// Diagnostics go to stderr, and stderr can be a pipe whose reader has gone
/// as well. A note that cannot be written is dropped, not turned into a panic.
#[test]
fn a_broken_stderr_does_not_bring_the_tool_down() {
    let addresses = many_addresses();
    let mut args: Vec<&str> = vec!["route", "--verbose"];
    args.extend(addresses.iter().map(String::as_str));
    let mut child = spawn(&args);
    drop(child.stdin.take());
    drop(child.stderr.take());
    let output = child.wait_with_output().expect("it finishes");
    assert_eq!(
        output.status.code(),
        Some(0),
        "the tool died on a note nobody was reading"
    );
    assert_eq!(
        stdout(&output).lines().count(),
        addresses.len(),
        "the payload was cut short"
    );
}

/// A list saved by an editor on Windows starts with a byte order mark and
/// ends its lines in CRLF. Neither is part of an address.
#[test]
fn a_byte_order_mark_and_crlf_are_not_part_of_an_address() {
    use std::io::Write as _;
    let mut child = spawn(&["route", "--ndjson"]);
    child
        .stdin
        .take()
        .expect("a pipe")
        .write_all(b"\xEF\xBB\xBFhttps://example.com\r\nhttps://example.com/a\r\n")
        .expect("written");
    let output = child.wait_with_output().expect("it finishes");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 2, "{text}");
    let first: serde_json::Value =
        serde_json::from_str(text.lines().next().expect("a line")).expect("a record");
    assert_eq!(first["url"], "https://example.com/");
}

/// `-` names stdin on every flag that reads a file, so on the one flag that
/// writes it names stdout. Before this it created a file called `-` in the
/// working directory and put the payload there.
#[test]
fn a_dash_as_the_output_is_stdout_and_not_a_file() {
    let dir = std::env::temp_dir().join(format!("spider-agent-dash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory");
    let output = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
        .args(["route", "https://example.com", "-o", "-"])
        .current_dir(&dir)
        .env("SPIDER_API_KEY", "")
        .env("SPIDER_AGENT_NO_KEYLESS", "1")
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .output()
        .expect("the binary runs");
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout(&output).contains("example.com"),
        "nothing reached stdout: {}",
        stdout(&output)
    );
    assert!(
        !dir.join("-").exists(),
        "a file called - was created in the working directory"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--budget` is documented as the most the whole run may spend. On a list
/// of addresses it was applied to every page afresh, so a run of a hundred
/// pages under a cap of one credit paid for a hundred pages. `run` had the
/// check and the other page commands did not.
#[test]
fn the_budget_caps_the_whole_run_and_not_each_page() {
    let selectors = std::env::temp_dir().join(format!(
        "spider-agent-budget-selectors-{}.json",
        std::process::id()
    ));
    std::fs::write(&selectors, r#"{"title":"h1"}"#).expect("a file");
    let name = selectors.to_string_lossy().to_string();
    for command in ["scrape", "crawl", "extract", "links", "screenshot"] {
        let (base, seen) = stub(PAGE_AND_LINKS);
        let mut args = vec![
            command,
            "https://example.com/one",
            "https://example.com/two",
            "https://example.com/three",
            "--budget",
            "0.5",
            "--ndjson",
        ];
        if command == "extract" {
            args.extend(["--selectors", &name]);
        }
        let output = run_against(&base, &args);
        // The stub prices a page above the cap. The first page goes out,
        // because a price is not known until it is asked for, and the cap
        // stops the second.
        seen.recv().expect("the first page went out");
        assert!(
            seen.recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "{command}: a page was fetched after the cap was spent"
        );
        assert_eq!(
            code(&output),
            4,
            "{command}: a run that ran out of budget left with {} rather than 4: {}",
            code(&output),
            String::from_utf8_lossy(&output.stderr)
        );
        let text = stdout(&output);
        let last = text.lines().last().expect("a report");
        let report: serde_json::Value = serde_json::from_str(last).expect("a record");
        assert_eq!(report["type"], "report", "{command}: {last}");
        assert_eq!(report["stopped"], "budget", "{command}: {last}");
    }
    let _ = std::fs::remove_file(&selectors);
}

/// The time cap is the same contract and was applied per page the same way.
/// Unlike a price, the clock is known before a page is asked for, so a wall
/// of zero seconds is spent before the first page and nothing goes out.
#[test]
fn the_wall_caps_the_whole_run_and_not_each_page() {
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(
        &base,
        &[
            "scrape",
            "https://example.com/one",
            "https://example.com/two",
            "--wall",
            "0",
            "--ndjson",
        ],
    );
    assert!(
        seen.recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "a page was fetched after the wall was spent"
    );
    assert_eq!(
        code(&output),
        4,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = stdout(&output);
    let last = text.lines().last().expect("a report");
    let report: serde_json::Value = serde_json::from_str(last).expect("a record");
    assert_eq!(report["stopped"], "time", "{last}");
}

/// A page that refuses every way there is, or costs more than one page may,
/// says nothing about the next one. Only a cap on the run ends the run.
#[test]
fn one_page_that_fails_does_not_end_a_list() {
    let base = stub_each(|call, _| {
        let url = call["url"].as_str().unwrap_or_default().to_string();
        let mut page = served(serde_json::json!({ "markdown": "# Read" }));
        page["status"] = serde_json::json!(if url.ends_with("/shut") { 403 } else { 200 });
        page["url"] = serde_json::json!(url);
        page
    });
    let links = ["https://example.com/shut", "https://example.com/open"];
    let list = |words: &[&'static str], more: &[&'static str]| {
        let args = [words, &links, &["--ndjson"], more].concat();
        run_against(&base, &args)
    };
    for (words, more) in [
        (&["scrape"][..], &[][..]),
        (&["scrape"], &["--attempts", "2"]),
        (&["scrape"], &["--attempts", "2", "--mode", "http"]),
        (&["reach", "read"], &["--attempts", "2"]),
        (&["run", "--goal", "markdown"], &["--attempts", "2"]),
    ] {
        let output = list(words, more);
        let text = stdout(&output);
        assert_eq!(code(&output), 5, "{words:?} {more:?}: {text}");
        let report = report(&output);
        assert_eq!(report["served"], 1, "{words:?} {more:?}: {text}");
        assert_eq!(report["refused"], 1, "{words:?} {more:?}: {text}");
        assert!(report["stopped"].is_null(), "{words:?} {more:?}: {text}");
        assert!(text.contains("target status 403"), "{words:?}: {text}");
    }
    for words in [&["scrape"][..], &["reach", "read"]] {
        let output = list(words, &["--max-per-page", "0.5"]);
        let text = stdout(&output);
        assert_eq!(code(&output), 4, "{words:?}: {text}");
        let report = report(&output);
        assert_eq!(report["served"], 1, "{words:?}: {text}");
        assert!(report["stopped"].is_null(), "{words:?}: {text}");
    }
}

/// The text format has no record for a page that failed, so each one is said
/// on stderr with its link, when there is more than one link.
#[test]
fn a_list_in_text_names_each_link_that_failed() {
    let base = stub_each(|call, _| {
        let url = call["url"].as_str().unwrap_or_default().to_string();
        let mut page = served(serde_json::json!({ "markdown": "# Read" }));
        page["status"] = serde_json::json!(if url.contains("shut") { 403 } else { 200 });
        page["url"] = serde_json::json!(url);
        page
    });
    let links = [
        "https://example.com/shut-1",
        "https://example.com/open",
        "https://example.com/shut-2",
    ];
    for words in [&["scrape"][..], &["reach", "read"]] {
        let run = |links: &[&'static str]| {
            let output = run_against(&base, &[words, links, &["--attempts", "2"]].concat());
            assert_eq!(code(&output), 5, "{words:?}: {}", stdout(&output));
            (stdout(&output), stderr(&output))
        };
        let (read, said) = run(&links);
        assert!(read.contains("# Read"), "{words:?}: {read}");
        let lines: Vec<&str> = said.lines().collect();
        assert!(
            lines[0].starts_with("https://example.com/shut-1: "),
            "{said}"
        );
        assert!(
            lines[1].starts_with("https://example.com/shut-2: "),
            "{said}"
        );
        assert!(
            lines[2].starts_with("1 served, 2 refused, 5 calls"),
            "{said}"
        );
        assert_eq!(lines.len(), 3, "{said}");
        assert_eq!(said.matches("https://").count(), 2, "{said}");
        // One link needs no name, and its reason comes last.
        let (_, said) = run(&links[..1]);
        let lines: Vec<&str> = said.lines().collect();
        assert!(lines[0].starts_with("0 served, 1 refused"), "{said}");
        assert!(lines[1].contains("target status 403"), "{said}");
        assert_eq!(lines.len(), 2, "{said}");
    }
    // So is one that nothing is asked for, because its page is known not to load.
    let school = "https://www.linkedin.com/school/mit/";
    let output = run_against(&base, &["reach", "read", school, links[1]]);
    assert_eq!(code(&output), 5);
    let said = stderr(&output);
    let reason = format!("{school}: linkedin school does not load through Spider yet");
    assert!(said.starts_with(&reason), "{said}");
    assert_eq!(said.matches(school).count(), 1, "{said}");
}

/// A cap that is not a number is no cap at all, and a caller who typed one
/// meant to be stopped. Refused at the command line rather than ignored.
#[test]
fn a_budget_that_is_not_a_number_is_refused() {
    for value in ["nan", "-1", "-inf"] {
        let flag = format!("--budget={value}");
        let output = run(&["route", "https://example.com", &flag]);
        assert_eq!(code(&output), 2, "{flag} was accepted");
        let flag = format!("--max-per-page={value}");
        let output = run(&["route", "https://example.com", &flag]);
        assert_eq!(code(&output), 2, "{flag} was accepted");
    }
    let output = run(&["route", "https://example.com", "--budget", "0.5"]);
    assert_eq!(code(&output), 0);
}

/// An argument that is not UTF-8 is a usage failure, not a panic.
#[cfg(unix)]
#[test]
fn an_argument_that_is_not_utf8_is_a_usage_failure() {
    use std::os::unix::ffi::OsStrExt as _;
    let output = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
        .arg("route")
        .arg(std::ffi::OsStr::from_bytes(b"https://example.com/\xff"))
        .env("SPIDER_API_KEY", "")
        .env("SPIDER_AGENT_NO_KEYLESS", "1")
        .env("HOME", std::env::temp_dir())
        .env("USERPROFILE", std::env::temp_dir())
        .output()
        .expect("the binary runs");
    assert_eq!(code(&output), 2);
    assert!(output.stdout.is_empty());
}

/// Ctrl-C in the middle of a run. Every record written before it is on disk,
/// because NDJSON and text are flushed per record, and the process is gone
/// promptly rather than waiting out the page it was on. The exit is the
/// signal itself, which a shell reports as 130. JSON output is the exception
/// by design: it buffers until the run ends, and an interrupted run has no
/// end.
#[cfg(unix)]
#[test]
fn an_interrupt_mid_run_keeps_what_was_written_and_leaves_promptly() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::process::ExitStatusExt as _;

    // A stub that answers the first request and holds every later one open
    // for as long as the process lives.
    let listener =
        std::net::TcpListener::bind((std::net::Ipv4Addr::new(127, 0, 0, 1), 0)).expect("a port");
    let address = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for (index, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { break };
            let Ok(clone) = stream.try_clone() else { break };
            let mut reader = BufReader::new(clone);
            let mut length = 0usize;
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            if index == 0 {
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    PAGE_AND_LINKS.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(PAGE_AND_LINKS.as_bytes());
                let _ = stream.flush();
            } else {
                held.push(stream);
            }
        }
    });

    let path = std::env::temp_dir().join(format!(
        "spider-agent-interrupt-{}.ndjson",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let name = path.to_string_lossy().to_string();
    let mut child = against(
        &format!("http://{address}"),
        &[
            "scrape",
            "https://example.com/one",
            "https://example.com/two",
            "--ndjson",
            "-o",
            &name,
        ],
    )
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .expect("the binary runs");

    // Wait for the first record to land, then interrupt while the second
    // page hangs.
    let started = std::time::Instant::now();
    while std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) == 0 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the first record never landed"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(sent.success());

    let interrupted = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        assert!(
            interrupted.elapsed() < std::time::Duration::from_secs(5),
            "the process did not leave on an interrupt"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(status.signal(), Some(2), "{status:?}");

    let written = std::fs::read_to_string(&path).expect("the file");
    let first: serde_json::Value =
        serde_json::from_str(written.lines().next().expect("a record")).expect("a record");
    assert_eq!(first["type"], "page", "{written}");
    let _ = std::fs::remove_file(&path);
}

/// Keep each plan private to its test, including concurrent test processes.
fn plan_file(label: &str, text: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "spider-agent-plan-{label}-{}.json",
        std::process::id()
    ));
    std::fs::write(&path, text).expect("write plan");
    path
}

fn report(output: &Output) -> serde_json::Value {
    serde_json::from_str(stdout(output).lines().last().expect("report")).expect("JSON report")
}

#[test]
fn a_bom_plan_reads_all_six_keys_and_stops_at_its_page_cap() {
    let path = plan_file("all", "\u{feff}{\"goal\":\"fields\",\"urls\":[\"https://example.com/\"],\"expand\":2,\"max_pages\":1,\"budget\":10,\"selectors\":{\"title\":[\"h1\",\"title\"]}}");
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(&base, &["run", "--plan", path.to_str().unwrap()]);
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request: serde_json::Value = serde_json::from_str(&seen.recv().unwrap()).unwrap();
    assert_eq!(request["return_page_links"], true, "{request}");
    assert!(request.to_string().contains("h1"), "{request}");
    assert_eq!(report(&output)["served"], 1);
    assert_eq!(report(&output)["stopped"], "pages");
    assert!(seen.try_recv().is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn plan_budget_is_enforced() {
    let path = plan_file(
        "budget",
        r#"{"urls":["https://example.com/","https://example.com/b"],"budget":1}"#,
    );
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(&base, &["run", "--plan", path.to_str().unwrap()]);
    assert_eq!(
        code(&output),
        4,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(report(&output)["served"], 1);
    assert_eq!(seen.try_iter().count(), 1);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn invalid_plan_values_fail_before_a_request_even_when_overridden() {
    for (index, invalid) in [r#""10""#, "-1", "true", "1e999"].iter().enumerate() {
        let path = plan_file(
            &format!("invalid-{index}"),
            &format!(r#"{{"urls":["https://example.com/"],"budget":{invalid}}}"#),
        );
        let (base, seen) = stub(PAGE_AND_LINKS);
        let output = run_against(
            &base,
            &["run", "--plan", path.to_str().unwrap(), "--budget", "20"],
        );
        assert_eq!(code(&output), 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("plan"));
        assert!(output.stdout.is_empty());
        assert!(seen.try_recv().is_err());
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn explicit_goal_and_zero_expand_win_and_urls_accumulate() {
    let path = plan_file(
        "override",
        r#"{"goal":"html","expand":3,"max_pages":1,"budget":0,"urls":["https://example.com/b"]}"#,
    );
    let urls = plan_file("urls", "https://example.com/c\n");
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(
        &base,
        &[
            "run",
            "https://example.com/",
            "--urls-from",
            urls.to_str().unwrap(),
            "--plan",
            path.to_str().unwrap(),
            "--goal",
            "markdown",
            "--expand",
            "0",
            "--max-pages",
            "3",
            "--budget",
            "10",
        ],
    );
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(report(&output)["targets"], 3);
    assert_eq!(report(&output)["served"], 3);
    let requests: Vec<serde_json::Value> = seen
        .try_iter()
        .map(|s| serde_json::from_str(&s).unwrap())
        .collect();
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request["return_format"], "markdown", "{request}");
        assert_ne!(request["return_page_links"], true, "{request}");
    }
    assert_eq!(requests[0]["url"], "https://example.com/");
    assert_eq!(requests[1]["url"], "https://example.com/b");
    assert_eq!(requests[2]["url"], "https://example.com/c");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(urls).unwrap();
}

#[test]
fn a_site_that_refuses_every_attempt_leaves_with_five() {
    let (base, seen) =
        stub(r#"[{"url":"https://example.com/","status":404,"content":"not found"}]"#);
    let output = run_against(&base, &["run", "https://example.com/"]);
    assert_eq!(
        code(&output),
        5,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("no usable page"));
    assert!(seen.try_iter().count() > 0);
}

/// A page came back blank, the walk climbed a step, and the service then rate
/// limited every retry. The run reached the site, so it leaves with the refused
/// code, the same as before, and the line says what stopped it.
#[test]
fn a_rate_limit_after_a_page_leaves_with_five() {
    const BLANK: &str = r#"[{"url":"https://example.com/","status":200,"content":"",
        "costs":{"total_cost":0.0001}}]"#;
    const LIMITED: (u16, &str, &str) = (429, "retry-after: 0\r\n", r#"{"error":"slow down"}"#);
    let base = stub_script(&[(200, "", BLANK), LIMITED, LIMITED, LIMITED, LIMITED]);
    let output = run_against(&base, &["run", "https://example.com/"]);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(code(&output), 5, "{said}");
    assert!(said.contains("no usable page"), "{said}");
    assert!(
        said.contains("429"),
        "the line does not say what stopped it: {said}"
    );
}

#[test]
fn an_unreachable_service_leaves_with_six() {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::new(127, 0, 0, 1), 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    for (words, what) in [
        (&["credits"][..], "transport"),
        (&["search", "rust"][..], "transport"),
        (
            &["scrape", "https://example.com/"][..],
            "no answer from the service",
        ),
    ] {
        let output = run_against(&base, words);
        let said = stderr(&output);
        assert_eq!(code(&output), 6, "{words:?}: {said}");
        assert!(said.contains(what), "{words:?}: {said}");
        assert!(said.contains("Check the network"), "{words:?}: {said}");
    }
}

#[test]
fn a_failed_conversion_leaves_with_one_and_names_the_reason() {
    let input = plan_file("conversion", "<h1>Example</h1>");
    let (base, seen) =
        stub(r#"[{"url":"https://example.com/","status":404,"content":"conversion failed"}]"#);
    let output = run_against(&base, &["transform", "--input", input.to_str().unwrap()]);
    assert_eq!(
        code(&output),
        1,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("transform produced no usable document")
    );
    assert!(seen.try_iter().count() > 0);
    std::fs::remove_file(input).unwrap();
}

#[test]
fn plan_goal_and_expansion_apply_without_flags() {
    let path = plan_file(
        "goal",
        r#"{"goal":"html","urls":["https://example.com/"],"expand":1}"#,
    );
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(&base, &["run", "--plan", path.to_str().unwrap()]);
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(report(&output)["served"], 2);
    let requests: Vec<serde_json::Value> = seen
        .try_iter()
        .map(|s| serde_json::from_str(&s).unwrap())
        .collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["return_format"], "raw");
    assert_eq!(requests[1]["url"], "https://example.com/a");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn command_line_selectors_replace_the_plan_map() {
    let path = plan_file(
        "selectors",
        r#"{"urls":["https://example.com/"],"selectors":{"title":"title"}}"#,
    );
    let fields = plan_file("fields", r#"{"price":".price"}"#);
    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = run_against(
        &base,
        &[
            "run",
            "--plan",
            path.to_str().unwrap(),
            "--selectors",
            fields.to_str().unwrap(),
        ],
    );
    assert_eq!(
        code(&output),
        0,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = seen.recv().unwrap();
    assert!(request.contains(".price"), "{request}");
    assert!(!request.contains("title"), "{request}");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(fields).unwrap();
}

/// A home directory of its own for each router test, so no test reads or
/// writes the developer's `~/.spider`, and no router one test stores reaches
/// another test that uses the temp directory as its home.
struct RouterHome(std::path::PathBuf);

impl RouterHome {
    fn new(tag: &str) -> RouterHome {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "spider-agent-router-{tag}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        RouterHome(path)
    }

    fn file(&self) -> std::path::PathBuf {
        self.0.join(".spider").join("router.json")
    }

    /// Run the binary under this home, with a key and an address that go
    /// nowhere but `base`, the named variables set, and `input` on stdin.
    fn run(&self, base: &str, args: &[&str], env: &[(&str, &str)], input: &str) -> Output {
        use std::io::Write;
        let mut command = Command::new(env!("CARGO_BIN_EXE_spider-agent"));
        command
            .args(args)
            .env("SPIDER_API_KEY", "not-a-real-key")
            .env("SPIDER_API_URL", base)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env_remove("SPIDER_ROUTER_TOKEN")
            .env_remove("SPIDER_AGENT_NO_ROUTER")
            .env("SPIDER_AGENT_NO_UPDATE", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("the binary runs");
        let mut stdin = child.stdin.take().expect("a stdin");
        stdin
            .write_all(input.as_bytes())
            .expect("stdin takes the input");
        drop(stdin);
        child.wait_with_output().expect("the binary finishes")
    }
}

impl Drop for RouterHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Synthetic, and never a key anywhere.
const PROVIDER_TOKEN: &str = "synthetic-provider-token";

/// No router subcommand makes a request, so this address is never dialled.
/// It only has to parse.
const NOWHERE: &str = "http://127.0.0.1:9";

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn router_set_refuses_a_token_on_the_command_line() {
    let home = RouterHome::new("refuse");
    for args in [
        vec![
            "router",
            "set",
            "--provider",
            "zyte",
            "--token",
            PROVIDER_TOKEN,
        ],
        vec![
            "router",
            "set",
            "--provider",
            "zyte",
            "--token=synthetic-provider-token",
        ],
        vec!["router", "set", "--provider", "zyte", "--token"],
    ] {
        let output = home.run(NOWHERE, &args, &[], "");
        let said = stderr(&output);
        assert_eq!(code(&output), 2, "{args:?}: {said}");
        assert!(said.contains("shell history"), "{args:?}: {said}");
        assert!(!said.contains(PROVIDER_TOKEN), "the refusal echoed the key");
        assert!(output.stdout.is_empty());
        assert!(!home.file().exists(), "{args:?} stored something");
    }
    // The same goes for a credential whose name says it is a secret.
    let output = home.run(
        NOWHERE,
        &[
            "router",
            "set",
            "--provider",
            "oxylabs",
            "--credential",
            "oxylabs_password=synthetic-provider-token",
        ],
        &[],
        "",
    );
    assert_eq!(code(&output), 2, "{}", stderr(&output));
    assert!(!stderr(&output).contains(PROVIDER_TOKEN));
    assert!(!home.file().exists());
}

#[test]
fn router_set_then_show_redacts_the_token() {
    let home = RouterHome::new("show");
    let output = home.run(
        NOWHERE,
        &[
            "router",
            "set",
            "--provider",
            "zyte",
            "--mode",
            "fallback",
            "--funding",
            "own",
            "--token-stdin",
        ],
        &[],
        &format!("{PROVIDER_TOKEN}\n"),
    );
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(!stderr(&output).contains(PROVIDER_TOKEN));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.file()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "router.json mode {mode:o}");
    }

    // A second set merges: the token stays, and the new fields join it.
    let output = home.run(
        NOWHERE,
        &[
            "router",
            "set",
            "--credential",
            "zyte_username=someone",
            "--option",
            "zyte.geolocation=US",
        ],
        &[],
        "",
    );
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(home.file()).unwrap()).unwrap();
    assert_eq!(stored["router"]["token"], PROVIDER_TOKEN);
    assert_eq!(stored["router"]["mode"], "fallback");
    assert_eq!(stored["provider_options"]["zyte"]["geolocation"], "US");

    let text = home.run(NOWHERE, &["router", "show"], &[], "");
    assert_eq!(code(&text), 0, "{}", stderr(&text));
    let shown = stdout(&text);
    assert!(!shown.contains(PROVIDER_TOKEN), "{shown}");
    assert!(
        !shown.contains("someone") && !shown.contains("US"),
        "{shown}"
    );
    for line in [
        "mode\tfallback",
        "provider\tzyte",
        "funding\town",
        "token\t<redacted>",
        "credential\tzyte_username\t<redacted>",
        "option\tzyte.geolocation\t<redacted>",
    ] {
        assert!(shown.lines().any(|l| l == line), "{line:?} not in {shown}");
    }

    let json = home.run(NOWHERE, &["router", "show", "--json"], &[], "");
    assert_eq!(code(&json), 0, "{}", stderr(&json));
    let shown = stdout(&json);
    assert!(!shown.contains(PROVIDER_TOKEN), "{shown}");
    let record: serde_json::Value = serde_json::from_str(shown.trim()).unwrap();
    assert_eq!(record["type"], "router");
    assert_eq!(record["stored"], true);
    assert_eq!(record["provider"], "zyte");
    assert_eq!(record["token"], "<redacted>");
    assert_eq!(record["credentials"]["zyte_username"], "<redacted>");
    assert_eq!(
        record["provider_options"]["zyte"]["geolocation"],
        "<redacted>"
    );

    // --no-token removes it and leaves the rest.
    let output = home.run(NOWHERE, &["router", "set", "--no-token"], &[], "");
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let stored = std::fs::read_to_string(home.file()).unwrap();
    assert!(!stored.contains(PROVIDER_TOKEN), "{stored}");
    assert!(stored.contains("zyte_username"), "{stored}");
}

#[test]
fn router_clear_removes_the_file() {
    let home = RouterHome::new("clear");
    let output = home.run(
        NOWHERE,
        &["router", "set", "--provider", "zyte", "--mode", "fallback"],
        &[("SPIDER_ROUTER_TOKEN", PROVIDER_TOKEN)],
        "",
    );
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(home.file().exists());

    let output = home.run(NOWHERE, &["router", "clear"], &[], "");
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(stderr(&output).contains("deleted"), "{}", stderr(&output));
    assert!(!home.file().exists(), "the file is still there");

    let again = home.run(NOWHERE, &["router", "clear"], &[], "");
    assert_eq!(code(&again), 0, "{}", stderr(&again));
    assert!(stderr(&again).contains("nothing was deleted"));

    // Nothing stored is an answer, not a failure.
    let shown = home.run(NOWHERE, &["router", "show"], &[], "");
    assert_eq!(code(&shown), 0, "{}", stderr(&shown));
    assert!(shown.stdout.is_empty(), "{}", stdout(&shown));
    assert!(stderr(&shown).contains("no router is stored"));
    let shown = home.run(NOWHERE, &["router", "show", "--json"], &[], "");
    let record: serde_json::Value = serde_json::from_str(stdout(&shown).trim()).unwrap();
    assert_eq!(
        record,
        serde_json::json!({"type": "router", "stored": false})
    );
}

#[test]
fn a_scrape_carries_the_stored_router_unless_no_router() {
    let home = RouterHome::new("scrape");
    let output = home.run(
        NOWHERE,
        &[
            "router",
            "set",
            "--provider",
            "zyte",
            "--mode",
            "fallback",
            "--funding",
            "own",
            "--option",
            "zyte.geolocation=US",
        ],
        &[("SPIDER_ROUTER_TOKEN", PROVIDER_TOKEN)],
        "",
    );
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let (base, seen) = stub(PAGE_AND_LINKS);
    let output = home.run(&base, &["scrape", "https://example.com", "--json"], &[], "");
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let sent: serde_json::Value = serde_json::from_str(&seen.recv().unwrap()).unwrap();
    assert_eq!(
        sent["router"],
        serde_json::json!({
            "mode": "fallback",
            "provider": "zyte",
            "token": PROVIDER_TOKEN,
            "funding": "own"
        })
    );
    assert_eq!(sent["provider_options"]["zyte"]["geolocation"], "US");
    let said = stderr(&output);
    assert_eq!(
        said.matches("using stored router: provider zyte, mode fallback, funding own")
            .count(),
        1,
        "{said}"
    );
    assert!(!said.contains(PROVIDER_TOKEN), "{said}");
    assert!(!stdout(&output).contains(PROVIDER_TOKEN));

    for (args, env) in [
        (
            vec!["scrape", "https://example.com", "--json", "--no-router"],
            vec![],
        ),
        (
            vec!["scrape", "https://example.com", "--json"],
            vec![("SPIDER_AGENT_NO_ROUTER", "1")],
        ),
    ] {
        let (base, seen) = stub(PAGE_AND_LINKS);
        let output = home.run(&base, &args, &env, "");
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let sent = seen.recv().unwrap();
        assert!(!sent.contains("router"), "{args:?} {env:?} sent {sent}");
        assert!(!sent.contains("provider_options"), "{sent}");
        assert!(!stderr(&output).contains("using stored router"));
    }
}

/// A router file that cannot be used stops a page command before a call, and
/// says how to get past it. It does not stop a command that fetches no page.
#[test]
fn a_broken_router_file_stops_a_scrape_and_not_a_route() {
    let home = RouterHome::new("broken");
    std::fs::create_dir_all(home.file().parent().unwrap()).unwrap();
    std::fs::write(home.file(), format!(r#"{{"router":"{PROVIDER_TOKEN}"}}"#)).unwrap();

    let output = home.run(NOWHERE, &["scrape", "https://example.com"], &[], "");
    let said = stderr(&output);
    assert_eq!(code(&output), 2, "{said}");
    assert!(said.contains("--no-router"), "{said}");
    assert!(!said.contains(PROVIDER_TOKEN), "{said}");

    let output = home.run(NOWHERE, &["route", "https://example.com"], &[], "");
    assert_eq!(code(&output), 0, "{}", stderr(&output));
}

#[test]
fn the_schema_names_the_router_command_and_the_no_router_flag() {
    let output = run(&["schema"]);
    let value: serde_json::Value =
        serde_json::from_str(stdout(&output).trim()).expect("a document");
    let router = &value["commands"]["router"];
    for name in ["set", "show", "clear"] {
        assert!(
            router["commands"].get(name).is_some(),
            "router {name} is missing"
        );
    }
    let set = &router["commands"]["set"]["arguments"];
    for flag in [
        "provider",
        "mode",
        "funding",
        "token_stdin",
        "credential",
        "option",
    ] {
        assert!(set.get(flag).is_some(), "router set --{flag} is missing");
    }
    assert_eq!(
        set["mode"]["possible_values"],
        serde_json::json!(["fallback", "first", "off"])
    );
    assert_eq!(
        value["command_tree"]["arguments"]["no_router"]["global"],
        true
    );
    assert!(value["records"]["router"].is_object());
    assert!(value["command_notes"]["router"].is_string());
    let help = stdout(&run(&["--help"]));
    assert!(help.contains("router"), "{help}");
    assert!(stdout(&run(&["scrape", "--help"])).contains("--no-router"));
}

/// The binary on a machine that has no key, pointed at the stub.
fn without_a_key(base: &str, args: &[&str]) -> Command {
    let nobody = std::env::temp_dir().join("spider-agent-no-such-home");
    let mut command = Command::new(env!("CARGO_BIN_EXE_spider-agent"));
    command
        .args(args)
        .env("SPIDER_API_KEY", "")
        .env("SPIDER_CLOUD_API_KEY", "")
        .env_remove("SPIDER_AGENT_NO_KEYLESS")
        .env("SPIDER_AGENT_NO_UPDATE", "1")
        .env("SPIDER_API_URL", base)
        .env("HOME", &nobody)
        .env("USERPROFILE", &nobody);
    command
}

/// With no key on the machine, `scrape` still goes out, and says once on
/// stderr that it did so without one.
#[test]
fn scrape_with_no_key_still_goes_out_and_says_so() {
    let (base, seen) =
        stub(r##"{"url":"https://example.com","status":200,"content":{"markdown":"# Example"}}"##);
    let output = without_a_key(&base, &["scrape", "https://example.com", "--json"])
        .output()
        .expect("the binary runs");
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(code(&output), 0, "{said}");
    assert!(seen.try_recv().is_ok(), "no request reached the service");
    assert!(said.contains("without an account"), "{said}");
    assert!(stdout(&output).contains("# Example"));
}

/// Every other command still stops at the missing key and names the way in.
#[test]
fn a_command_other_than_scrape_with_no_key_names_how_to_sign_in() {
    let output = without_a_key(NOWHERE, &["crawl", "https://example.com", "--limit", "1"])
        .output()
        .expect("the binary runs");
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(code(&output), 3, "{said}");
    assert!(said.contains("login --device"), "{said}");
}

/// What the service answers a call with no key once the day's are gone.
const FREE_USED_UP: (u16, &str, &str) = (
    429,
    "retry-after: 44324\r\nratelimit-remaining: 0\r\n",
    r#"{"error":"Free tier rate limit reached. Slow down, or create an account.","code":"free_tier_rate_limited"}"#,
);

/// A page that came back, on any site whose pages are markdown.
const A_PAGE: (u16, &str, &str) = (
    200,
    "",
    r##"[{"url":"https://example.com/","status":200,"content":"# A page with a few words on it.","costs":{"total_cost":0.0}}]"##,
);

/// The bug this pins: the last free read of a day ended a list with "budget
/// exceeded: time", about a cap nobody had set, and nothing said that an
/// account is the way on. The list now ends there, the link after it is not
/// asked for, and the message names the next step.
#[test]
fn the_end_of_the_free_reads_ends_a_list_and_says_how_to_sign_in() {
    let links = [
        "https://example.com/1",
        "https://example.com/2",
        "https://example.com/3",
    ];
    for command in [&["scrape"][..], &["reach", "read"]] {
        let base = stub_script(&[A_PAGE, FREE_USED_UP, A_PAGE]);
        let args = [command, &links, &["--json"]].concat();
        let output = without_a_key(&base, &args).output().expect("it runs");
        let answer = document(&output);
        assert_eq!(code(&output), 3, "{command:?}: {answer}");
        let items = answer["items"].as_array().expect("items");
        assert_eq!(items.len(), 2, "{command:?}: {answer}");
        assert_eq!(items[0]["type"], "page", "{command:?}: {answer}");
        let said = items[1]["message"].as_str().unwrap_or_default();
        assert!(said.contains("about 13 hours"), "{command:?}: {said}");
        assert!(said.contains("spider-agent login"), "{command:?}: {said}");
        assert_eq!(answer["report"]["attempts"], 2, "{command:?}: {answer}");
        assert!(stderr(&output).contains("used up"), "{command:?}");
    }
}

/// An account that has to wait for longer than a run takes is told how long,
/// and its list ends there too.
#[test]
fn a_wait_longer_than_a_run_ends_a_list_and_says_how_long() {
    const CLOSED: (u16, &str, &str) = (
        429,
        "retry-after: 7200\r\n",
        r#"{"error":"Rate limit exceeded","status":429}"#,
    );
    let base = stub_script(&[CLOSED, A_PAGE]);
    let args = [
        "scrape",
        "https://example.com/1",
        "https://example.com/2",
        "--json",
    ];
    let output = run_against(&base, &args);
    let answer = document(&output);
    assert_eq!(code(&output), 6, "{answer}");
    assert_eq!(
        answer["items"].as_array().map(Vec::len),
        Some(1),
        "{answer}"
    );
    let said = answer["items"][0]["message"].as_str().unwrap_or_default();
    assert!(said.contains("about 2 hours"), "{said}");
    assert!(!said.contains("login"), "{said}");
}

/// A page that a site turned away says what an account adds, once in a run. It
/// is no help with a page that is not there, and no news to somebody who has
/// an account.
#[test]
fn a_refused_page_says_once_what_an_account_adds() {
    const REFUSED: (u16, &str, &str) = (
        200,
        "",
        r#"[{"url":"https://example.com/","status":403,"content":"no","costs":{"total_cost":0.0}}]"#,
    );
    const MISSING: (u16, &str, &str) = (
        200,
        "",
        r#"[{"url":"https://example.com/","status":404,"content":"no","costs":{"total_cost":0.0}}]"#,
    );
    const CHECK: (u16, &str, &str) = (
        200,
        "",
        r#"[{"url":"https://example.com/","status":200,"content":"Verify you are human","costs":{"total_cost":0.0}}]"#,
    );
    const BLANK: (u16, &str, &str) = (
        200,
        "",
        r#"[{"url":"https://example.com/","status":200,"content":"","costs":{"total_cost":0.0}}]"#,
    );
    let links = ["https://example.com/1", "https://example.com/2"];
    for (command, answer, free, paid) in [
        (&["scrape"][..], &[REFUSED], 1, 0),
        (&["scrape"], &[MISSING], 0, 0),
        (&["scrape"], &[BLANK], 0, 0),
        (&["reach", "read"], &[REFUSED], 1, 0),
        (&["reach", "read"], &[CHECK], 1, 0),
    ] {
        let base = stub_script(answer);
        let args = [command, &links, &["--attempts", "1", "--json"]].concat();
        let told = |output: Output| {
            assert_eq!(code(&output), 5, "{command:?}: {}", stdout(&output));
            let items = document(&output)["items"].clone();
            assert_eq!(items.as_array().map(Vec::len), Some(2), "{items}");
            items.to_string().matches("more ways to load it").count()
        };
        let output = without_a_key(&base, &args).output().expect("it runs");
        assert_eq!(told(output), free, "{command:?} {answer:?} with no key");
        assert_eq!(
            told(run_against(&base, &args)),
            paid,
            "{command:?} {answer:?}"
        );
    }
}

/// The caller of the tool server may have no shell, so what it reads there
/// names the tool that signs in and not the command.
#[test]
fn the_tool_server_names_its_own_way_to_sign_in() {
    use std::io::Write;
    use std::process::Stdio;

    let base = stub_script(&[FREE_USED_UP]);
    let mut server = without_a_key(&base, &["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary runs");
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"spider_reach","arguments":{"url":"https://example.com"}}}"#;
    // Dropped at the end of the line, which tells the server to finish.
    writeln!(server.stdin.take().expect("stdin"), "{call}").expect("the call is sent");
    let output = server.wait_with_output().expect("the server leaves");
    let said = stdout(&output);
    assert!(said.contains("about 13 hours"), "{said}");
    assert!(said.contains("call spider_login"), "{said}");
    assert!(!said.contains("spider-agent login"), "{said}");
}

/// One request off a connection, as its first line and its body.
fn heard(stream: &std::net::TcpStream) -> Option<(String, Vec<u8>)> {
    use std::io::{BufRead, BufReader, Read};

    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let (mut first, mut length) = (String::new(), 0usize);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
        if first.is_empty() {
            first = line;
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    Some((first, body))
}

/// One request off a connection, as its body.
fn asked(stream: &std::net::TcpStream) -> Option<serde_json::Value> {
    serde_json::from_slice(&heard(stream)?.1).ok()
}

/// A server to sign in at, with a code that nobody approves. It still waits the
/// first time it is asked about, and has expired after that.
#[cfg(feature = "oauth")]
fn sign_in_server() -> String {
    use std::io::Write;

    let listener =
        std::net::TcpListener::bind((std::net::Ipv4Addr::new(127, 0, 0, 1), 0)).expect("a port");
    let base = format!("http://{}", listener.local_addr().expect("an address"));
    let own = base.clone();
    std::thread::spawn(move || {
        let mut polls = 0;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let Some((line, _)) = heard(&stream) else {
                continue;
            };
            let (status, reply) = match line.split(' ').nth(1).unwrap_or_default() {
                "/register" => (200, serde_json::json!({ "client_id": "c" })),
                "/device" => (
                    200,
                    serde_json::json!({
                        "device_code": "d",
                        "user_code": "ABCD-EFGH",
                        "verification_uri": "https://example.com/device",
                        // Longer than a tool call waits, so it does not.
                        "interval": 30,
                    }),
                ),
                "/token" => {
                    polls += 1;
                    let error = if polls == 1 {
                        "authorization_pending"
                    } else {
                        "expired_token"
                    };
                    (400, serde_json::json!({ "error": error }))
                }
                _ => (
                    200,
                    serde_json::json!({
                        "authorization_servers": [own],
                        "authorization_endpoint": format!("{own}/authorize"),
                        "token_endpoint": format!("{own}/token"),
                        "registration_endpoint": format!("{own}/register"),
                        "device_authorization_endpoint": format!("{own}/device"),
                    }),
                ),
            };
            let reply = reply.to_string();
            let head = format!(
                "HTTP/1.1 {status} Scripted\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                reply.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    base
}

/// So does each step of a sign in, which the tool takes in two calls.
#[cfg(feature = "oauth")]
#[test]
fn each_step_of_a_sign_in_names_the_next_one() {
    let (base, home) = (sign_in_server(), RouterHome::new("sign-in"));
    let env = [("SPIDER_MCP_SERVER", base.as_str())];
    let finish = "call spider_login with finish set to true";
    for (finishes, said) in [
        (true, "Call spider_login with no arguments to start one"),
        (false, finish),
        (true, finish),
        (true, "Call spider_login again"),
    ] {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "spider_login", "arguments": { "finish": finishes } },
        });
        let output = home.run(NOWHERE, &["mcp"], &env, &format!("{call}\n"));
        let answer = stdout(&output);
        assert!(answer.contains(said), "{answer}");
        assert!(!answer.contains("spider-agent login"), "{answer}");
    }
    for (step, said) in [
        ("--no-wait", "Then run spider-agent login --device --resume"),
        ("--resume", "Run spider-agent login again"),
        (
            "--resume",
            "Start one with spider-agent login --device --no-wait",
        ),
    ] {
        let output = home.run(NOWHERE, &["login", "--device", step], &env, "");
        let answer = stdout(&output) + &stderr(&output);
        assert!(answer.contains(said), "{answer}");
        assert!(!answer.contains("spider_login"), "{answer}");
    }
}

/// A stub that answers each call on a thread of its own, with whatever `reply`
/// makes of the call and of how many came in before it.
fn stub_each(
    reply: impl Fn(&serde_json::Value, &std::sync::atomic::AtomicUsize) -> serde_json::Value
        + Send
        + Sync
        + 'static,
) -> String {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let listener =
        std::net::TcpListener::bind((std::net::Ipv4Addr::new(127, 0, 0, 1), 0)).expect("a port");
    let address = listener.local_addr().expect("an address");
    let shared = Arc::new((reply, AtomicUsize::new(0)));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let Some(call) = asked(&stream) else { return };
                shared.1.fetch_add(1, Ordering::SeqCst);
                let reply = shared.0(&call, &shared.1).to_string();
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    reply.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.flush();
            });
        }
    });
    format!("http://{address}")
}

/// A page the service served.
fn served(content: impl Into<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({
        "url": "https://example.com/where-it-was-read",
        "status": 200,
        "content": content.into(),
        "costs": { "total_cost": 0.0001 },
    })
}

fn document(output: &Output) -> serde_json::Value {
    serde_json::from_str(stdout(output).trim()).unwrap_or_else(|_| {
        panic!(
            "not one document: {}{}",
            stdout(output),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// A post is read at the address its site publishes it at for other sites to
/// show, and the answer is for the link that was given.
#[test]
fn reach_reads_a_post_as_facts_and_answers_for_the_link_given() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call.clone());
        let post = serde_json::json!({
            "url": "https://x.com/ann/status/1585841080431321088",
            "author_name": "Ann",
            "author_url": "https://x.com/ann",
            "html": "<blockquote><p>one &amp; two</p>&mdash; Ann <a href=\"u\">October 28, 2022</a></blockquote>",
        });
        served(post.to_string())
    });
    let link = "https://x.com/ann/status/1585841080431321088?s=20";
    let from = "https://publish.x.com/oembed?omit_script=1&url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F1585841080431321088";
    let output = run_against(&base, &["reach", "read", link, "--json"]);
    let page = &document(&output)["items"][0];
    assert_eq!(code(&output), 0, "{page}");
    let call = seen.recv().expect("a call");
    assert_eq!(call["url"], from);
    assert_eq!(call["request"], "http");
    assert_eq!(page["type"], "page");
    assert_eq!(page["url"], link);
    assert_eq!(page["read_from"], "https://example.com/where-it-was-read");
    assert_eq!(page["channel"], "x");
    assert_eq!(page["action"], "post");
    assert_eq!(page["content"], "records");
    assert!(page["body"].is_null());
    assert_eq!(page["records"][0]["handle"], "ann");
    assert_eq!(page["records"][0]["posted"], "2022-10-28T03:49:11Z");
    assert_eq!(page["records"][0]["text"], "one & two");
    assert!(page["note"].as_str().unwrap().contains("Replies"));

    // The mode a caller types wins over the one in the table.
    let output = run_against(&base, &["reach", "read", link, "--mode", "smart"]);
    assert_eq!(code(&output), 0);
    assert_eq!(seen.recv().expect("a call")["request"], "smart");
    assert!(stdout(&output).starts_with("author: Ann\nhandle: ann\n"));
}

/// A plain request is the first choice for some pages and not the only one, so
/// a site that refuses it is asked again with a browser. A browser shows JSON
/// in a page of its own. The mode a caller types is the only one used.
#[test]
fn reach_asks_with_a_browser_when_a_plain_request_is_refused() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["request"].clone());
        if call["request"] == "http" {
            let mut page = served("");
            page["status"] = serde_json::json!(403);
            return page;
        }
        if call["url"].as_str().unwrap_or_default().contains("youtube") {
            return served(
                "ytInitialPlayerResponse = {\"videoDetails\":{\"title\":\"T\",\"videoId\":\"v\"}};",
            );
        }
        let post = r#"{"url":"https://x.com/ann/status/20","author_name":"Ann","html":"<p>one &amp; two</p>"}"#;
        let shown = post
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        served(format!("<html><body><pre>{shown}</pre></body></html>"))
    });
    for (link, fact, value) in [
        ("https://youtu.be/v", "title", "T"),
        ("https://x.com/ann/status/20", "text", "one & two"),
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let document = document(&output);
        assert_eq!(code(&output), 0, "{document}");
        assert_eq!(document["items"][0]["records"][0][fact], value);
        let modes: Vec<serde_json::Value> = seen.try_iter().collect();
        assert_eq!(modes, ["http", "browser"], "{link}");

        let args = ["reach", "read", link, "--mode", "http", "--attempts", "2"];
        assert_eq!(code(&run_against(&base, &args)), 5);
        assert!(seen.try_iter().all(|mode| mode == "http"), "{link}");
    }

    // A site that refused the links before is not asked the plain way again.
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["request"].clone());
        let mut page = served("");
        page["status"] = serde_json::json!(403);
        page
    });
    let posts = ["https://x.com/ann/status/1", "https://x.com/ann/status/2"];
    let args = ["reach", "read", posts[0], posts[1], "--budget", "1000"];
    assert_eq!(code(&run_against(&base, &args)), 5);
    let modes: Vec<serde_json::Value> = seen.try_iter().collect();
    assert_eq!(modes.first(), Some(&serde_json::json!("http")));
    assert_eq!(modes.iter().filter(|mode| *mode == "http").count(), 1);
    assert!(modes.len() > 5, "{modes:?}");
}

/// A site can turn a request away with a 200, and the next one can get the
/// page. One that says there is nothing there has answered.
#[test]
fn reach_asks_once_more_for_a_page_that_comes_back_blank() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (sender, seen) = std::sync::mpsc::channel();
    let asked = AtomicUsize::new(0);
    let base = stub_each(move |call, _| {
        let _ = sender.send(format!("{}:{}", call["request"], call["cache"]["maxAge"]));
        let blank = "<html><head><script>check()</script></head><body></body></html>";
        match call["url"].as_str().unwrap_or_default() {
            url if url.contains("=blank") => served(blank),
            // This one never closes its body.
            url if url.contains("facebook") => served("<html><body><script>x()</script>"),
            url if url.contains("=gone") => served("<html><body>No such page</body></html>"),
            url if url.contains("=refused") => {
                let mut page = served(blank);
                if call["cache"]["maxAge"] == 0 {
                    page["status"] = serde_json::json!(403);
                }
                page
            }
            _ => match asked.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    let mut page = served("");
                    page["status"] = serde_json::json!(403);
                    page
                }
                1 => served(blank),
                _ => served(
                    r#"<html><head><script type="application/ld+json">{"@type":"ItemList","itemListElement":[{"name":"Cook","url":"https://www.linkedin.com/jobs/view/1"}]}</script></head><body>1 job</body></html>"#,
                ),
            },
        }
    });
    let jobs = |words: &str, more: &[&str]| {
        let args = ["reach", "linkedin", "jobs", words, "--json"];
        let output = run_against(&base, &[&args[..], more].concat());
        let sent: Vec<String> = seen.try_iter().collect();
        let sent = sent.join(" ").replace('"', "");
        (code(&output), document(&output), sent)
    };
    let (exit, answer, sent) = jobs("cook", &[]);
    assert_eq!(exit, 0, "{answer}");
    assert_eq!(
        answer["items"][0]["records"][0]["title"], "Cook",
        "{answer}"
    );
    assert_eq!(answer["report"]["attempts"], 3);
    // A stored copy could be the blank page again, so the last one takes none.
    assert_eq!(sent, "smart:600000 browser:600000 smart:0");
    for (words, more, calls, said) in [
        ("blank", &[][..], "smart:600000 smart:0", "came back empty"),
        (
            "blank",
            &["--mode", "browser", "--max-age", "60"],
            "browser:60000 browser:0",
            "came back empty",
        ),
        (
            "blank",
            &["--attempts", "1"],
            "smart:600000",
            "came back empty",
        ),
        ("gone", &[], "smart:600000", "without its content"),
        // A site that refuses it then is asked another way, as it is at first.
        (
            "refused",
            &["--attempts", "3"],
            "smart:600000 smart:0 browser:0",
            "came back empty",
        ),
    ] {
        let (exit, answer, sent) = jobs(words, more);
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert_eq!(exit, 5, "{answer}");
        assert!(message.contains(said), "{message}");
        assert_eq!(sent, calls, "{words} {more:?}");
    }
    // The plain request the table names is a first choice as well.
    let args = ["reach", "read", "https://www.facebook.com/nasa", "--json"];
    assert_eq!(code(&run_against(&base, &args)), 5);
    let sent: Vec<String> = seen.try_iter().collect();
    assert_eq!(sent, ["\"http\":600000", "\"smart\":0"]);
}

/// A cap on tokens is on what is handed over. A page cut to it first would be
/// short enough to pass for the check it quotes, and be paid for twice.
#[test]
fn reach_looks_at_all_of_a_page_before_it_cuts_it() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |_, _| {
        let _ = sender.send(());
        let page = format!(
            "# On checks\nVerify you are human, they say.\n{}",
            "A sentence about them. ".repeat(400)
        );
        served(serde_json::json!({ "markdown": page }))
    });
    for cap in ["600", "0"] {
        let link = "https://example.com/a";
        let args = ["reach", "read", link, "--max-tokens", cap, "--json"];
        let output = run_against(&base, &args);
        let answer = document(&output);
        assert_eq!(code(&output), 0, "{answer}");
        assert_eq!(seen.try_iter().count(), 1);
        let body = answer["items"][0]["body"].as_str().unwrap_or_default();
        assert!(body.len() < 3_000, "{body}");
        assert_eq!(answer["report"]["returned_bytes"], body.len());
    }
}

/// The time ran out while the page was asked for again. The link is told by its
/// first answer, and the run still says that a cap ended it.
#[test]
fn reach_says_when_a_cap_ends_the_second_ask() {
    let base = stub_each(|_, arrived| {
        if arrived.load(std::sync::atomic::Ordering::SeqCst) > 1 {
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        served("<html><body></body></html>")
    });
    let args = ["reach", "linkedin", "jobs", "cook", "--wall", "1", "--json"];
    let output = run_against(&base, &args);
    let answer = document(&output);
    assert_eq!(code(&output), 4, "{answer}");
    assert_eq!(answer["report"]["stopped"], "time", "{answer}");
    let message = answer["items"][0]["message"].as_str().unwrap_or_default();
    assert!(message.contains("came back empty"), "{message}");
}

/// The service may answer with a copy of up to two days, which is no answer to
/// what is on a front page now. The other commands leave the age to the caller.
#[test]
fn reach_takes_a_stored_page_only_when_it_is_young() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["cache"].clone());
        served(serde_json::json!({ "markdown": "# Read" }))
    });
    let link = "https://example.com/a";
    for (args, age) in [
        (&["reach", "read", link][..], Some(600_000)),
        (&["reach", "read", link, "--max-age", "0"], Some(0)),
        (&["scrape", link, "--max-age", "5"], Some(5_000)),
        (&["scrape", link], None),
    ] {
        assert_eq!(code(&run_against(&base, args)), 0);
        let cache = age.map_or(
            serde_json::Value::Null,
            |age| serde_json::json!({ "maxAge": age, "skipBrowser": true }),
        );
        assert_eq!(seen.recv().expect("a call"), cache, "{args:?}");
    }
}

/// A page that scripts draw came back as its title alone, as a success, and
/// that is all an agent got to read. A browser is asked for it once, and where
/// it has no more the answer says how little came back.
#[test]
fn a_page_that_came_back_undrawn_is_read_in_a_browser_or_says_so() {
    let calls = |stays: bool| {
        let (sender, seen) = std::sync::mpsc::channel();
        let base = stub_each(move |call, _| {
            let browser = call["request"] == "browser";
            let _ = sender.send(browser);
            let pets = format!(
                "Swagger UI\n\n## pet\n\n{}",
                "A pet in the store. ".repeat(9)
            );
            served(if browser && !stays {
                pets.as_str()
            } else {
                "Swagger UI"
            })
        });
        (base, seen)
    };
    let note = "run spider-agent watch URL to see it live.";
    for words in [&["scrape"][..], &["reach", "read"]] {
        for stays in [false, true] {
            let (base, seen) = calls(stays);
            let args = [words, &["https://example.com/app"]].concat();
            let output = run_against(&base, &[&args[..], &["--json"]].concat());
            let answer = document(&output);
            let page = &answer["items"][0];
            assert_eq!(code(&output), 0, "{answer}");
            assert_eq!(seen.try_iter().collect::<Vec<_>>(), [false, true]);
            assert_eq!(answer["report"]["attempts"], 2, "{answer}");
            let body = page["body"].as_str().unwrap_or_default();
            assert_eq!(body.contains("A pet in the store."), !stays, "{page}");
            let said = page["note"].as_str().unwrap_or_default();
            assert_eq!(said.contains(note), stays, "{page}");

            // A person is told on stderr, so that what is piped is the page.
            let output = run_against(&base, &args);
            assert!(!stdout(&output).contains(note), "{words:?}");
            assert_eq!(stderr(&output).contains(note), stays, "{words:?}");
        }
    }
    // Said once for a list, with how many pages it is about.
    let (base, _seen) = calls(true);
    let links = ["https://example.com/1", "https://example.com/2"];
    let output = run_against(&base, &[&["scrape"][..], &links].concat());
    let said = stderr(&output);
    assert_eq!(said.matches("with little text").count(), 1, "{said}");
    assert!(said.contains("2 pages came back with little"), "{said}");
}

/// The service can keep only what it takes for the article of a page. An issue
/// then comes back without its comments, and nothing says so.
#[test]
fn reach_asks_for_all_of_a_page() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call.clone());
        served(serde_json::json!({ "markdown": "# Read" }))
    });
    for link in ["https://github.com/a/b/issues/1", "https://example.com/a"] {
        assert_eq!(code(&run_against(&base, &["reach", "read", link])), 0);
        let call = seen.recv().expect("a call");
        assert_eq!(call["return_format"], "markdown", "{call}");
        assert_eq!(call["readability"], false, "{call}");
        assert_eq!(call["clean_html"], false, "{call}");
    }
}

/// YouTube asks a visitor from some countries about optional cookies before it
/// shows a page, so the no is sent with the call. No other site gets one.
#[test]
fn reach_declines_the_optional_cookies_on_youtube_only() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call.clone());
        if call["return_format"] == "markdown" {
            return served("# Read");
        }
        served("ytInitialPlayerResponse = {\"videoDetails\":{\"title\":\"T\",\"videoId\":\"v\"}};")
    });
    let output = run_against(&base, &["reach", "read", "https://youtu.be/v?t=10"]);
    assert_eq!(code(&output), 0);
    let call = seen.recv().expect("a call");
    assert_eq!(call["cookies"], "SOCS=CAI");
    assert_eq!(call["url"], "https://www.youtube.com/watch?v=v");
    run_against(&base, &["reach", "read", "https://example.com/a"]);
    let call = seen.recv().expect("a call");
    assert!(call.get("cookies").is_none(), "{call}");
    // The page as it is, which no reader looks at.
    run_against(&base, &["reach", "web", "read", "https://youtu.be/v"]);
    let call = seen.recv().expect("a call");
    assert_eq!(call["cookies"], "SOCS=CAI");
    assert_eq!(call["url"], "https://youtu.be/v");
}

/// YouTube shows a channel's home page for a list the channel does not have. Its
/// videos are not an answer, and asking again would bring the same page.
#[test]
fn reach_says_when_a_channel_has_no_such_list() {
    const HOME: &str = r#"ytInitialData = {"contents":[{"tabRenderer":{"selected":true,"endpoint":{"commandMetadata":{"webCommandMetadata":{"url":"/@ann/featured"}}},"content":{"videoRenderer":{"videoId":"a","title":{"simpleText":"A"}}}}},{"tabRenderer":{"endpoint":{"commandMetadata":{"webCommandMetadata":{"url":"/@ann/streams"}}}}}]};"#;
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["url"].clone());
        // The home page of a channel can have nothing on it.
        let bare = call["url"].as_str().is_some_and(|url| url.contains("/c/"));
        served(HOME.replace("videoRenderer", if bare { "none" } else { "videoRenderer" }))
    });
    for words in [
        &["read", "https://www.youtube.com/@ann/shorts"][..],
        &["youtube", "list", "https://www.youtube.com/@ann/shorts"],
        &["read", "https://www.youtube.com/c/ann/shorts"],
    ] {
        let output = run_against(&base, &[&["reach"], words, &["--json"]].concat());
        let answer = document(&output);
        assert_eq!(code(&output), 5, "{answer}");
        assert_eq!(seen.try_iter().count(), 1);
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        let said = "this channel has no shorts. It has streams";
        assert!(message.ends_with(said), "{message}");
    }
}

/// A key refused on the second ask is told as that. What the first answer said
/// about the site would send the reader looking in the wrong place.
#[test]
fn reach_says_why_a_page_could_not_be_asked_for_again() {
    const BLANK: &str = r#"[{"url":"https://example.com","status":200,"content":"<html><body></body></html>","costs":{"total_cost":0.0001}}]"#;
    for (status, body, exit) in [
        (401, r#"{"error":"invalid key"}"#, 3),
        (402, r#"{"error":"no credits"}"#, 3),
        (400, r#"{"error":"bad request"}"#, 2),
    ] {
        let script = Vec::leak(vec![(200, "", BLANK), (status, "", body)]);
        let base = stub_script(script);
        let args = ["reach", "linkedin", "jobs", "cook", "--json"];
        let output = run_against(&base, &args);
        let answer = document(&output);
        assert_eq!(code(&output), exit, "{status}: {answer}");
        assert_eq!(answer["report"]["attempts"], 2, "{status}: {answer}");
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert!(!message.contains("came back empty"), "{status}: {message}");
    }
}

/// Bilibili states a page's facts in its head, and its check page has a title
/// there as well.
#[test]
fn reach_asks_again_for_a_check_page_that_has_a_title() {
    let base = stub_each(|call, _| {
        let title = if call["cache"]["maxAge"] == 0 {
            "The video"
        } else {
            "The request was rejected because of the bilibili security control policy."
        };
        let mut page = served("<html></html>");
        page["metadata"] = serde_json::json!({ "title": title, "description": "D" });
        page
    });
    let args = ["reach", "bilibili", "video", "BV1", "--json"];
    let output = run_against(&base, &args);
    let answer = document(&output);
    assert_eq!(code(&output), 0, "{answer}");
    assert_eq!(answer["items"][0]["body"], "The video\n\nD", "{answer}");
    assert_eq!(answer["report"]["attempts"], 2);
}

/// A transcript is asked for from inside a page of YouTube's own, so the script
/// that asks goes with the call and the call takes a browser.
#[test]
fn reach_reads_a_transcript_with_a_script_in_the_page() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (sender, seen) = std::sync::mpsc::channel();
    let asked = AtomicUsize::new(0);
    let base = stub_each(move |call, _| {
        let _ = sender.send(call.clone());
        let left = match call["url"].as_str().unwrap_or_default() {
            url if url.ends_with("=said") => {
                r#"<pre id="transcript">{"id":"said","status":200,"lines":[["0:05","one &amp;"],["1:07","two"]]}</pre>"#
            }
            url if url.ends_with("=none") => {
                r#"<pre id="transcript">{"id":"none","status":200,"lines":[]}</pre>"#
            }
            url if url.ends_with("=late") && asked.fetch_add(1, Ordering::SeqCst) == 1 => {
                r#"<pre id="transcript">{"id":"late","status":200,"lines":[["0:01","now"]]}</pre>"#
            }
            _ => "",
        };
        served(format!("<html><body>Up to date{left}</body></html>"))
    });
    let transcript = |id: &str, more: &[&str]| {
        let args = ["reach", "youtube", "transcript", id];
        run_against(&base, &[&args[..], more].concat())
    };
    // A mode that runs no script would hand back the page without an answer.
    let output = transcript("https://youtu.be/said?t=9", &["--mode", "http"]);
    let call = seen.recv().expect("a call");
    assert_eq!(
        call["url"],
        "https://m.youtube.com/supported_browsers?v=said"
    );
    assert_eq!(call["request"], "browser");
    let script = call["execution_scripts"]["/"].as_str().expect("a script");
    assert!(script.contains("id = 'transcript'"), "{script}");
    assert_eq!(code(&output), 0);
    assert_eq!(
        stdout(&output),
        "url: https://www.youtube.com/watch?v=said\ntext: 0:05 one &\n1:07 two\n"
    );
    // A page that did not run the script is asked for once more. One that says
    // there is no transcript has answered.
    for (id, calls, exit, said) in [
        ("none", 1, 5, "no captions"),
        ("late", 2, 0, "now"),
        ("lost", 2, 5, "Ask again"),
    ] {
        let output = transcript(id, &["--ndjson"]);
        let answer = stdout(&output);
        assert_eq!(code(&output), exit, "{answer}");
        assert!(answer.contains(said), "{answer}");
        assert!(
            answer.contains(&format!("\"attempts\":{calls},")),
            "{answer}"
        );
        assert_eq!(seen.try_iter().count(), calls, "{id}");
    }
    // The second time is one of the calls a page may take.
    let output = transcript("lost", &["--attempts", "1"]);
    assert_eq!(code(&output), 5);
    assert_eq!(seen.try_iter().count(), 1);
}

/// What is said in a TikTok is in a file that the video's page names, and that
/// is asked for next. The address of the file is signed and good for a day or
/// two, so the answer names the page instead.
#[test]
fn reach_reads_what_is_said_in_a_tiktok() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (sender, seen) = std::sync::mpsc::channel();
    let late = AtomicUsize::new(0);
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(format!(
            "{asked} {} {}",
            call["request"].as_str().unwrap_or("smart"),
            call["return_format"].as_str().unwrap_or("raw"),
        ));
        let page = |id: &str, file: Option<&str>| {
            let files: Vec<serde_json::Value> = file
                .map(|name| serde_json::json!({ "Format": "webvtt", "Source": "ASR", "LanguageCodeName": "eng-US", "Url": format!("https://v16.tiktokcdn.com/{name}?sign=SECRET") }))
                .into_iter()
                .collect();
            let video = serde_json::json!({ "id": id, "desc": "Cat", "author": { "uniqueId": "ann" }, "video": { "duration": 84, "subtitleInfos": files } });
            let state = serde_json::json!({ "__DEFAULT_SCOPE__": { "webapp.video-detail": { "itemInfo": { "itemStruct": video } } } });
            // The body of TikTok's page has no words in it, only scripts.
            format!("<html><head></head><body><script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">{state}</script><div id=\"app\"></div></body></html>")
        };
        let words = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello &amp; bye\n";
        let (at, content) = match asked.split_once("://").map_or("", |(_, link)| link) {
            "www.tiktok.com/@_/video/1" => (asked.as_str(), page("1", Some("said"))),
            "www.tiktok.com/@_/video/2" => (asked.as_str(), page("2", None)),
            "www.tiktok.com/@_/video/3" => (asked.as_str(), page("3", Some("late"))),
            "www.tiktok.com/@_/video/4" => (asked.as_str(), page("4", Some("lost"))),
            "vm.tiktok.com/said" => (
                "https://www.tiktok.com/@ann/video/1?_r=1",
                page("1", Some("said")),
            ),
            "vm.tiktok.com/silent" => ("https://www.tiktok.com/@ann/video/2?_r=1", page("2", None)),
            "v16.tiktokcdn.com/said?sign=SECRET" => (asked.as_str(), words.to_string()),
            "v16.tiktokcdn.com/late?sign=SECRET" if late.fetch_add(1, Ordering::SeqCst) > 0 => {
                (asked.as_str(), words.to_string())
            }
            _ => (asked.as_str(), String::new()),
        };
        let mut reply = served(content);
        reply["url"] = serde_json::json!(at);
        reply
    });
    let transcript = |link: &str, more: &[&str]| {
        let args = ["reach", "tiktok", "transcript", link];
        run_against(&base, &[&args[..], more].concat())
    };
    let output = transcript("https://www.tiktok.com/@ann/video/1?lang=en", &[]);
    assert_eq!(
        (code(&output), stdout(&output).as_str()),
        (
            0,
            "author: ann\nlength: 1:24\nlanguage: eng-US\nurl: https://www.tiktok.com/@ann/video/1\ntext: 0:01 Hello & bye\n"
        )
    );
    let file = |name: &str| format!("https://v16.tiktokcdn.com/{name}?sign=SECRET http raw");
    let page = |id: u32| format!("https://www.tiktok.com/@_/video/{id} http raw");
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), [page(1), file("said")]);

    // A link from the app leads to the same file, or to a video without one.
    for (link, leaves, from, to, calls) in [
        (
            "https://www.tiktok.com/@ann/video/1",
            0,
            Some("https://www.tiktok.com/@_/video/1"),
            None,
            vec![page(1), file("said")],
        ),
        (
            "https://vm.tiktok.com/said",
            0,
            Some("https://www.tiktok.com/@_/video/1"),
            Some("https://www.tiktok.com/@ann/video/1?_r=1"),
            vec![
                "https://vm.tiktok.com/said http raw".to_string(),
                file("said"),
            ],
        ),
        (
            "https://vm.tiktok.com/silent",
            5,
            None,
            None,
            vec!["https://vm.tiktok.com/silent http raw".to_string()],
        ),
        (
            "https://www.tiktok.com/@ann/video/2",
            5,
            None,
            None,
            vec![page(2)],
        ),
        // A file that comes back empty is asked for again, and never by a
        // browser.
        (
            "https://www.tiktok.com/@ann/video/3",
            0,
            Some("https://www.tiktok.com/@_/video/3"),
            None,
            vec![page(3), file("late"), file("late")],
        ),
        (
            "https://www.tiktok.com/@ann/video/4",
            5,
            None,
            None,
            vec![
                page(4),
                file("lost"),
                file("lost"),
                file("lost"),
                file("lost"),
            ],
        ),
    ] {
        let output = transcript(link, &["--json"]);
        let text = stdout(&output);
        assert_eq!(code(&output), leaves, "{text}");
        assert!(!text.contains("SECRET"), "{text}");
        let document = document(&output);
        let item = &document["items"][0];
        assert_eq!(item["url"], link);
        assert_eq!(item["read_from"].as_str(), from, "{item}");
        assert_eq!(item["leads_to"].as_str(), to, "{item}");
        if leaves == 0 {
            assert_eq!(
                (&item["channel"], &item["action"]),
                (&"tiktok".into(), &"transcript".into())
            );
            assert_eq!(item["records"][0]["text"], "0:01 Hello & bye");
        } else {
            let silent = item["message"]
                .as_str()
                .unwrap_or_default()
                .contains("TikTok has no captions");
            assert_eq!(silent, calls.len() == 1, "{item}");
        }
        assert_eq!(document["report"]["attempts"], calls.len(), "{text}");
        assert_eq!(document["report"]["cost_credits"], calls.len() as f64);
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), calls, "{link}");
    }

    // The page and its file are both calls that a link may take.
    let output = transcript("https://www.tiktok.com/@ann/video/1", &["--attempts", "1"]);
    let said = stderr(&output);
    assert_eq!(code(&output), 4, "{said}");
    assert!(
        said.contains("before the file that its page names"),
        "{said}"
    );
    assert_eq!(seen.try_iter().count(), 1);
    // What a browser shows of the page has none of it.
    let output = transcript("https://www.tiktok.com/@ann/video/1", &["--ip", "mine"]);
    let said = stderr(&output);
    assert_eq!(code(&output), 2, "{said}");
    assert!(said.contains("works without --ip mine"), "{said}");
}

/// A file is handed over as its site keeps it, whatever is in it, and a page in
/// its place is not taken for one.
#[test]
fn reach_hands_over_a_file_as_it_came() {
    const CODE: &str = "fn a<T>() {\n    b::<T>();\n}\n// Log in to continue\n";
    let long = "let a = 1;\n".repeat(200);
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(format!(
            "{asked} {} {}",
            call["request"].as_str().unwrap_or("smart"),
            call["return_format"].as_str().unwrap_or("raw"),
        ));
        let (at, content) = match asked.split_once("://").map_or("", |(_, link)| link) {
            "github.com/a/b/blob/main/c.rs?raw=true" => (
                "https://raw.githubusercontent.com/a/b/refs/heads/main/c.rs",
                CODE,
            ),
            "github.com/a/b/blob/main/shown.rs?raw=true" => (
                asked.as_str(),
                "<html><head><meta name=\"color-scheme\" content=\"light dark\"></head><body><pre>a &lt;b&gt;\n</pre></body></html>",
            ),
            "github.com/a/b/blob/main/long.rs?raw=true" => (asked.as_str(), long.as_str()),
            "github.com/a/b/blob/main/logo.png?raw=true" => (asked.as_str(), "\u{fffd}PNG\r\n\u{1a}\n\0"),
            "github.com/a/b/blob/main/src?raw=true" => (
                "https://github.com/a/b/tree/main/src",
                "\n<!DOCTYPE html>\n<html><head><meta name=\"route-pattern\" content=\"/a\"></head><body>src</body></html>",
            ),
            "docs.google.com/document/d/A1/export?format=md" => (
                "https://doc-0.googleusercontent.com/export/SECRET",
                "# T\n![][image1]\n\n[image1]: <data:image/png;base64,AAAA>\n",
            ),
            "docs.google.com/document/d/A1/export?format=md&tab=t.b2" => (asked.as_str(), "# Two\n"),
            "docs.google.com/document/d/A1/export?format=md&tab=t.c3" => (
                asked.as_str(),
                "![][image1] ![][image2]\n\n[image1]: <data:image/png;base64,AAAA>\n\n[image2]: <data:image/png;base64,AAAA>\n",
            ),
            "docs.google.com/document/d/CLOSED/export?format=md" | "intranet.example/a" => (
                "https://accounts.google.com/v3/signin/identifier?continue=a",
                "<html><body>Sign in to continue to Docs</body></html>",
            ),
            // The service reads a PDF, and would hand over its bytes otherwise.
            "github.com/a/b/blob/main/c.PDF?raw=true" if call["return_format"] == "markdown" => {
                (asked.as_str(), "# Page 1\n\nLog in to continue")
            }
            "docs.google.com/spreadsheets/d/A1/export?format=csv&gid=5" => (asked.as_str(), "a,b\r\n1,\"2\n3\"\r\n"),
            "accounts.google.com/ServiceLogin" => (asked.as_str(), "# One account\n\nIt opens all that Google has."),
            _ => (asked.as_str(), ""),
        };
        let mut reply = served(content);
        reply["url"] = serde_json::json!(at);
        reply
    });
    let read = |link: &str, more: &[&str]| {
        let args = ["reach", "read", link];
        let output = run_against(&base, &[&args[..], more].concat());
        (output, seen.try_iter().collect::<Vec<String>>())
    };
    let blob = |rest: &str| format!("https://github.com/a/b/blob/main/{rest}");
    let (output, calls) = read(&blob("c.rs"), &[]);
    assert_eq!((code(&output), stdout(&output).as_str()), (0, CODE));
    assert_eq!(calls, [format!("{}?raw=true http raw", blob("c.rs"))]);

    for (link, kind, body, note, from) in [
        (blob("c.rs"), "text", CODE, None, blob("c.rs?raw=true")),
        (
            blob("c.rs#L2-L3"),
            "text",
            "    b::<T>();\n}",
            Some("Lines 2 to 3 of 4. The link without its # part gives the whole file."),
            blob("c.rs?raw=true"),
        ),
        (
            blob("c.rs#L3-L9"),
            "text",
            "}\n// Log in to continue",
            Some("Lines 3 to 4 of 4. The link without its # part gives the whole file."),
            blob("c.rs?raw=true"),
        ),
        (
            blob("c.rs#L2"),
            "text",
            CODE,
            Some("The link points to line 2: b::<T>();"),
            blob("c.rs?raw=true"),
        ),
        (
            blob("c.rs#L9"),
            "text",
            CODE,
            Some("The link points to line 9, and the file has 4 now."),
            blob("c.rs?raw=true"),
        ),
        (
            blob("shown.rs"),
            "text",
            "a <b>\n",
            None,
            blob("shown.rs?raw=true"),
        ),
        (
            "https://docs.google.com/document/d/A1/edit?tab=t.0".to_string(),
            "markdown",
            "# T\n![][image1]\n\n",
            Some("This is the document, without its picture."),
            "https://docs.google.com/document/d/A1/export?format=md".to_string(),
        ),
        (
            "https://docs.google.com/document/d/A1/edit?tab=t.b2".to_string(),
            "markdown",
            "# Two\n",
            Some("This is one tab of the document. The link without its tab gives all tabs."),
            "https://docs.google.com/document/d/A1/export?format=md&tab=t.b2".to_string(),
        ),
        (
            "https://docs.google.com/document/d/A1/edit?tab=t.c3".to_string(),
            "markdown",
            "![][image1] ![][image2]\n\n\n",
            Some("This is one tab of the document, without its 2 pictures. The link without its tab gives all tabs."),
            "https://docs.google.com/document/d/A1/export?format=md&tab=t.c3".to_string(),
        ),
        (
            "https://docs.google.com/spreadsheets/d/A1/edit#gid=5".to_string(),
            "csv",
            "a,b\r\n1,\"2\n3\"\r\n",
            Some("This is one sheet of the file: the one in the link, or else the first."),
            "https://docs.google.com/spreadsheets/d/A1/export?format=csv&gid=5".to_string(),
        ),
    ] {
        let (output, calls) = read(&link, &["--json"]);
        let item = &document(&output)["items"][0];
        assert_eq!(code(&output), 0, "{item}");
        assert_eq!(
            (&item["url"], &item["content"], &item["body"]),
            (&link.as_str().into(), &kind.into(), &body.into())
        );
        assert_eq!(item["note"].as_str(), note, "{link}");
        assert_eq!(item["read_from"], from.as_str());
        assert_eq!(calls, [format!("{from} http raw")]);
    }
    let (output, calls) = read(&blob("c.PDF"), &["--json"]);
    let item = &document(&output)["items"][0];
    assert_eq!(code(&output), 0, "{item}");
    assert_eq!(item["body"], "# Page 1\n\nLog in to continue");
    assert_eq!(item["content"], "markdown");
    assert_eq!(calls, [format!("{}?raw=true http markdown", blob("c.PDF"))]);
    // In text, the note goes beside the file and not into it.
    let (output, _) = read(&blob("c.rs#L2-L3"), &[]);
    assert_eq!(stdout(&output), "    b::<T>();\n}\n");
    assert!(stderr(&output).contains("Lines 2 to 3 of 4."));

    // A file with nothing in it can be just that, and is asked for once more.
    let (output, calls) = read(&blob("empty.rs"), &["--json"]);
    let answer = document(&output);
    assert_eq!(code(&output), 0, "{answer}");
    assert_eq!(answer["items"][0]["body"], "");
    assert_eq!(answer["items"][0]["note"], "The file is empty.");
    assert_eq!((calls.len(), &answer["report"]["attempts"]), (2, &2.into()));

    for (link, says) in [
        (blob("logo.png"), "no text in that file"),
        (blob("src"), "has tree in it"),
        (
            "https://docs.google.com/document/d/CLOSED/edit".to_string(),
            "share it with anyone who has the link",
        ),
        (
            "https://intranet.example/a".to_string(),
            "answered with a sign-in page",
        ),
    ] {
        let (output, calls) = read(&link, &["--json"]);
        let answer = document(&output);
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert_eq!((code(&output), calls.len()), (5, 1), "{answer}");
        assert!(message.contains(says), "{message}");
    }
    // That page is what there is when the link is its own.
    let (output, _) = read("https://accounts.google.com/ServiceLogin", &[]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(stdout(&output).contains("It opens all that Google has."));
    // A cap cuts a file as it cuts any page, and in a folder each has the end
    // of a name for what it is.
    let (output, _) = read(&blob("long.rs"), &["--json", "--max-tokens", "100"]);
    let body = document(&output)["items"][0]["body"].clone();
    let body = body.as_str().unwrap_or_default();
    let cut = body.starts_with("let a = 1;\n") && body.contains("[truncated");
    assert!(cut && body.len() < 500, "{body}");
    let dir = std::env::temp_dir().join(format!("spider-agent-files-{}", std::process::id()));
    let place = dir.to_string_lossy().to_string();
    for link in [
        blob("c.rs"),
        "https://docs.google.com/spreadsheets/d/A1/edit#gid=5".to_string(),
        "https://docs.google.com/document/d/A1/edit".to_string(),
    ] {
        let (output, _) = read(&link, &["--output-dir", &place, "--mkdir"]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
    }
    let files = std::fs::read_dir(&dir).expect("a folder");
    let names = files.map(|file| file.expect("a file").path());
    let mut ends: Vec<_> = names
        .filter_map(|name| Some(name.extension()?.to_string_lossy().to_string()))
        .collect();
    ends.sort();
    assert_eq!(ends, ["csv", "md", "txt"]);
    let _ = std::fs::remove_dir_all(&dir);
    // What a browser shows of a document is painted, and has no words in it.
    let (output, calls) = read("https://docs.google.com/document/d/A1", &["--ip", "mine"]);
    assert_eq!((code(&output), calls.len()), (2, 0), "{}", stderr(&output));
}

/// GitLab keeps a file at another address than the page that shows it, in
/// groups as deep as they go, and on the hosts of others too. Its sign-in page
/// and a site's check are refused, and not taken for the file.
#[test]
fn reach_reads_a_file_on_gitlab_and_not_what_stands_in_its_place() {
    const LOGIN: &str = "<!DOCTYPE html>\n<html><body data-page=\"sessions:new\">a</body></html>";
    const TITLED: &str = "Sign in \u{b7} GitLab\n# Sign in to GitLab\nUsername or primary email\nPassword\nRemember me\nBy signing in you accept the terms of use and the privacy statement.";
    // As long as the real one, which a page that has not drawn is not.
    let check = format!(
        "Making sure you're not a bot!\n# Making sure you're not a bot!\nLoading...\n{}",
        "It keeps programs from this site. ".repeat(20)
    );
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(asked.clone());
        let (at, content) = match asked.as_str() {
            "https://gitlab.com/g/s/t/p/-/raw/main/src/a.rs" => (asked.as_str(), "1\n2\n3\n"),
            "https://invent.kde.org/g/p/-/raw/main/a.rs" => (asked.as_str(), "1\n"),
            // A browser brings that page back with the address that was asked
            // for, and a plain request with its own.
            "https://gitlab.com/g/closed/-/raw/main/a.rs" => (asked.as_str(), LOGIN),
            "https://gitlab.gnome.org/g/closed/-/raw/main/a.rs" => {
                ("https://gitlab.gnome.org/users/sign_in", "Sign in")
            }
            "https://gitlab.com/g/closed" => (asked.as_str(), TITLED),
            _ => (asked.as_str(), check.as_str()),
        };
        let mut reply = served(content);
        reply["url"] = serde_json::json!(at);
        reply
    });
    let read = |link: &str| {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        (code(&output), document(&output), seen.try_iter().count())
    };
    let (exit, answer, calls) = read("gitlab.com/g/s/t/p/-/blob/main/src/a.rs?ref_type=heads#L2-3");
    let item = &answer["items"][0];
    assert_eq!((exit, calls), (0, 1), "{answer}");
    assert_eq!(
        (&item["channel"], &item["content"], &item["body"]),
        (&"gitlab".into(), &"text".into(), &"2\n3".into())
    );
    assert_eq!(
        item["read_from"],
        "https://gitlab.com/g/s/t/p/-/raw/main/src/a.rs"
    );
    let note = item["note"].as_str().unwrap_or_default();
    assert!(note.starts_with("Lines 2 to 3 of 3."), "{note}");
    let (exit, answer, calls) = read("https://invent.kde.org/g/p/-/raw/main/a.rs");
    assert_eq!((exit, calls), (0, 1), "{answer}");
    assert_eq!(answer["items"][0]["body"], "1\n");

    let closed = "GitLab asks for a sign-in there";
    for (link, says, asked) in [
        ("https://gitlab.com/g/closed/-/blob/main/a.rs", closed, 1),
        (
            "https://gitlab.gnome.org/g/closed/-/blob/main/a.rs",
            closed,
            1,
        ),
        ("https://gitlab.com/g/closed", closed, 1),
        // This one can go another way a moment later.
        ("https://code.example/a", "answered with a sign-in page", 2),
    ] {
        let (exit, answer, calls) = read(link);
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert_eq!((exit, calls), (5, asked), "{answer}");
        assert!(message.contains(says), "{message}");
    }
}

/// What is not open to everyone on GitLab leads to its sign-in page, which
/// refuses the service after a minute. A heavier request ends there too and
/// costs a hundred times as much, so the address is looked at first. Any other
/// refusal is asked about again, as it is on other sites.
#[test]
fn reach_asks_once_for_what_gitlab_shows_only_to_its_members() {
    const SHELL: &str = "Drawn \u{b7} GitLab\n# Drawn\nProject ID: 1\n*Loading\u{2026}*";
    const DRAWN: &str = "Drawn \u{b7} GitLab\n# Drawn\nProject ID: 1\nIt has words for a person now, and more of them than a title.";
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(asked.clone());
        let again = call["cache"]["maxAge"] == 0;
        let file = asked.contains("/-/raw/");
        let name = asked.split('/').nth(4).unwrap_or_default();
        let (status, content) = match name {
            "refused" => (403, ""),
            "late" => (504, ""),
            "once" if !again => (403, ""),
            "busy" if !again => (502, ""),
            "once" | "busy" if file => (200, "1\n"),
            "once" | "busy" => (200, DRAWN),
            "empty" => (200, ""),
            "drawn" if call["request"] == "browser" => (200, DRAWN),
            "drawn" => (200, SHELL),
            _ => (403, "Enable JavaScript and cookies to continue"),
        };
        let mut reply = served(content);
        reply["url"] = match name {
            "refused" | "late" => "https://gitlab.com/users/sign_in".into(),
            _ => asked.into(),
        };
        reply["status"] = status.into();
        reply
    });
    for link in [
        "https://gitlab.com/g/refused",
        "https://gitlab.com/g/refused/-/blob/main/a.rs",
        "https://gitlab.com/g/late",
        "https://gitlab.com/g/late/-/blob/main/a.rs",
    ] {
        let output = without_a_key(&base, &["reach", "read", link, "--json"])
            .output()
            .expect("it runs");
        let answer = document(&output);
        let calls = (seen.try_iter().count(), &answer["report"]["attempts"]);
        assert_eq!((code(&output), calls), (5, (1, &1.into())), "{answer}");
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert!(message.contains("GitLab asks for a sign-in"), "{message}");
        // An account with Spider opens nobody's project.
        assert!(!message.contains("An account gives"), "{message}");
    }
    for (link, body) in [
        ("https://gitlab.com/g/once", DRAWN),
        ("https://gitlab.com/g/once/-/blob/main/a.rs", "1\n"),
        ("https://gitlab.com/g/busy", DRAWN),
        ("https://gitlab.com/g/busy/-/blob/main/a.rs", "1\n"),
        ("https://gitlab.com/g/drawn", DRAWN),
        ("https://gitlab.com/g/empty/-/blob/main/a.rs", ""),
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let answer = document(&output);
        let calls = seen.try_iter().count();
        assert_eq!((code(&output), calls), (0, 2), "{link}: {answer}");
        assert_eq!(answer["items"][0]["body"], body, "{link}");
    }
    for link in [
        "https://gitlab.com/g/never",
        "https://gitlab.com/g/never/-/blob/main/a.rs",
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let answer = document(&output);
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert_eq!(code(&output), 5, "{answer}");
        assert!(seen.try_iter().count() > 1, "{answer}");
        assert!(!message.contains("GitLab asks"), "{message}");
    }
}

/// A notebook is read, wherever a link opens it, and the file itself is still
/// there to ask for.
#[test]
fn reach_reads_a_notebook() {
    const BOOK: &str = r##"{"nbformat":4,"metadata":{"language_info":{"name":"python"}},"cells":[
        {"cell_type":"markdown","source":["# T"]},
        {"cell_type":"code","source":"a","outputs":[{"data":{"image/png":"AAAA","text/plain":"<Figure>"}}]}]}"##;
    const READ: &str = "# T\n\n```python\na\n```\n\n```output\n<Figure>\n```";
    const NOTE: &str =
        "This is the notebook as Markdown, without its picture. The file itself is at ";
    let base = stub_each(|call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let (at, content) = match asked.as_str() {
            "https://github.com/a/b/blob/main/n.ipynb?raw=true"
            | "https://raw.githubusercontent.com/a/b/main/n.ipynb?raw=true" => {
                (asked.as_str(), BOOK)
            }
            "https://drive.google.com/uc?export=download&id=A1" => {
                ("https://drive.usercontent.google.com/download?id=A1", BOOK)
            }
            _ => (
                "https://accounts.google.com/v3/signin/identifier?continue=a",
                "<html><body>Sign in</body></html>",
            ),
        };
        let mut reply = served(content);
        reply["url"] = serde_json::json!(at);
        reply
    });
    let blob = "https://github.com/a/b/blob/main/n.ipynb";
    let github = format!("{blob}?raw=true");
    let drive = "https://drive.google.com/uc?export=download&id=A1";
    let hosted = "https://raw.githubusercontent.com/a/b/main/n.ipynb";
    let at = |link: &str| format!("{NOTE}{link}");
    let noted = at(&format!("{blob}?plain=1"));
    let noted_hosted = at(&format!("{hosted}?plain=1"));
    let noted_drive = at("https://colab.research.google.com/drive/A1?usp=sharing&plain=1");
    for (link, from, kind, body, note) in [
        (blob, github.as_str(), "markdown", READ, Some(&*noted)),
        (
            hosted,
            "https://raw.githubusercontent.com/a/b/main/n.ipynb?raw=true",
            "markdown",
            READ,
            Some(&*noted_hosted),
        ),
        (
            "https://colab.research.google.com/github/a/b/blob/main/n.ipynb#scrollTo=x",
            github.as_str(),
            "markdown",
            READ,
            Some(&*noted),
        ),
        (
            "https://colab.research.google.com/drive/A1?usp=sharing",
            drive,
            "markdown",
            READ,
            Some(&*noted_drive),
        ),
        (
            "https://github.com/a/b/blob/main/n.ipynb?plain=1",
            github.as_str(),
            "text",
            BOOK,
            None,
        ),
        (
            "https://github.com/a/b/blob/main/n.ipynb#L2-L2",
            github.as_str(),
            "text",
            BOOK,
            Some("The link points to line 2: {\"cell_type\":\"markdown\",\"source\":[\"# T\"]},"),
        ),
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let item = &document(&output)["items"][0];
        assert_eq!(code(&output), 0, "{item}");
        assert_eq!(
            (&item["url"], &item["content"], &item["body"]),
            (&link.into(), &kind.into(), &body.into())
        );
        assert_eq!(item["read_from"], from);
        assert_eq!(item["note"].as_str(), note, "{link}");
    }
    let output = run_against(&base, &["reach", "read", blob]);
    assert_eq!(stdout(&output), format!("{READ}\n"));
    assert!(stderr(&output).contains(NOTE), "{}", stderr(&output));
    let closed = "https://colab.research.google.com/drive/CLOSED";
    let output = run_against(&base, &["reach", "read", closed, "--json"]);
    let answer = document(&output);
    let message = answer["items"][0]["message"].as_str().unwrap_or_default();
    assert_eq!(code(&output), 5, "{answer}");
    assert!(
        message.contains("share it with anyone who has the link"),
        "{message}"
    );
}

/// What a browser meets on a site says nothing of its files. A list of them is
/// read as they are, whatever the pages among them and the empty ones taught.
#[test]
fn a_list_of_files_is_never_opened_in_a_browser() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let plain = call["request"] == "http";
        let _ = sender.send((asked.clone(), plain));
        let text = match asked.as_str() {
            _ if asked.contains("/wiki/") => "",
            _ if asked.contains("__init__") => "",
            _ if asked.contains("dead") => "gone",
            _ => "let a = 1;\n",
        };
        let mut reply = served(if plain { text } else { "Not for browsers" });
        reply["url"] = serde_json::json!(asked);
        if !plain || asked.contains("dead") {
            reply["status"] = serde_json::json!(if plain { 404 } else { 403 });
        }
        reply
    });
    let blob = |name: &str| format!("https://github.com/a/b/blob/main/{name}");
    let mut links = vec![blob("__init__.py"), blob("c/__init__.py"), blob("dead.rs")];
    links.extend((0..14).map(|one| blob(&format!("f{one}.rs"))));
    let mut args = vec!["reach", "read", "--json"];
    args.extend(links.iter().map(String::as_str));
    let output = run_against(&base, &args);
    let answer = document(&output);
    assert_eq!(answer["report"]["served"], 16, "{}", answer["report"]);
    let in_browser: Vec<_> = seen.try_iter().filter(|(_, plain)| !plain).collect();
    assert_eq!(in_browser, [], "{}", answer["report"]);
}

/// A site that is busy can answer for a file with a page that says so, and with
/// a status that says all is well.
#[test]
fn a_page_in_place_of_a_file_is_refused() {
    let base = stub_each(|call, _| {
        let page = "<!DOCTYPE html>\n<html><body><h1>Too many requests</h1></body></html>";
        let mut reply = served(page);
        reply["url"] = call["url"].clone();
        reply
    });
    for (link, want) in [
        ("https://github.com/a/b/blob/main/c.rs", 5),
        ("https://github.com/a/b/pull/12.diff", 5),
        ("https://docs.google.com/spreadsheets/d/A1/edit", 5),
        ("https://docs.google.com/document/d/A1/edit", 5),
        ("https://github.com/a/b/blob/main/c.html", 0),
    ] {
        let output = run_against(&base, &["reach", "read", link]);
        assert_eq!(code(&output), want, "{link}: {}", stderr(&output));
        let said = stderr(&output).contains("a page of its own and not with the file");
        assert_eq!(said, want == 5, "{link}: {}", stderr(&output));
    }
}

/// The facts of a package are short, and nothing about them says that the page
/// did not load.
#[test]
fn a_short_record_is_not_a_page_that_did_not_load() {
    let base = stub_each(|call, _| {
        let mut reply = served("{\"name\":\"a\",\"version\":\"1.0.0\",\"readme\":\"# A\"}");
        reply["url"] = call["url"].clone();
        reply
    });
    let output = run_against(&base, &["reach", "npm", "package", "a", "--json"]);
    let answer = document(&output);
    assert_eq!(code(&output), 0, "{answer}");
    assert_eq!(answer["items"][0].get("note"), None, "{answer}");
    assert!(!stderr(&output).contains("little"), "{}", stderr(&output));
    let link = "https://www.npmjs.com/package/a?activeTab=other";
    let answer = document(&run_against(&base, &["reach", "read", link, "--json"]));
    let note = answer["items"][0]["note"].as_str().unwrap_or_default();
    assert!(note.contains("the other tab"), "{answer}");
}

/// A file with one line in it is not a short page.
#[test]
fn a_short_file_is_not_a_page_that_did_not_load() {
    let base = stub_each(|call, _| {
        let mut reply = served("Holiday.pdf");
        reply["url"] = call["url"].clone();
        reply["metadata"] = serde_json::json!({ "title": "Holiday pictures" });
        reply
    });
    // The text of the first begins with its own name, as some do, and the second
    // states its facts.
    for (link, thin) in [
        ("https://github.com/a/b/blob/main/Holiday.pdf", false),
        ("https://www.bilibili.com/video/BV1/", false),
        ("https://example.com/a", true),
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let answer = document(&output);
        assert_eq!(code(&output), 0, "{answer}");
        let note = answer["items"][0]["note"].as_str().unwrap_or_default();
        assert_eq!(note.contains("little text"), thin, "{answer}");
        let output = run_against(&base, &["reach", "read", link]);
        let said = stderr(&output);
        assert_eq!(said.contains("little text"), thin, "{link}: {said}");
    }
}

/// The headers say what a file in Google Drive is, and only this tool asked for
/// them.
#[test]
fn a_file_in_google_drive_is_asked_for_with_its_headers() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(call["return_headers"] == true);
        let mut reply = if asked.contains("/file/d/") {
            served("<title>a.pdf</title><script>a = {itemJson: [null,\"a.pdf\",\"application/pdf\",\"https://drive.usercontent.google.com/uc?id=A1&export=download\"]}</script>")
        } else {
            served("Words in a file.")
        };
        reply["url"] = call["url"].clone();
        reply["headers"] = serde_json::json!({ "content-type": "application/pdf" });
        reply
    });
    let link = "https://drive.google.com/file/d/A1/view";
    let answer = document(&run_against(&base, &["reach", "read", link, "--json"]));
    let item = &answer["items"][0];
    assert_eq!(item["body"], "Words in a file.", "{answer}");
    assert_eq!(item.get("headers"), None, "{answer}");
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), [false, true]);
}

/// A document in a gist is drawn on its page, and its file has all of it. A link
/// to some lines of one file gives those.
#[test]
fn a_gist_gives_its_documents_as_their_files() {
    let base = stub_each(|call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let found = if asked.ends_with("12.json") {
            let file = |name: &str| {
                format!("<div class=\"gist-file\"><article itemprop=\"text\"><p>x</p></article><a href=\"https://gist.github.com/ann/12/raw/ab/{name}\">raw</a><a href=\"https://gist.github.com/ann/12#file-a\">{name}</a></div>")
            };
            let shown = [file("a.md"), file("b.md")].concat();
            serde_json::json!({ "owner": "ann", "div": shown }).to_string()
        } else {
            "1. x\r\n2. y\r\n3. z\r\n".to_string()
        };
        let mut reply = served(found);
        reply["url"] = call["url"].clone();
        reply
    });
    let read = |link: &str| stdout(&run_against(&base, &["reach", "read", link]));
    let all = read("https://gist.github.com/ann/12");
    assert_eq!(all.matches("1. x\r\n2. y\r\n3. z").count(), 2, "{all}");
    let some = read("https://gist.github.com/ann/12#file-b-md-L2-L3");
    assert!(
        some.contains("file: b.md") && !some.contains("a.md"),
        "{some}"
    );
    assert!(
        some.contains("text: 2. y\r\n3. z") && !some.contains("1. x"),
        "{some}"
    );
    let lines = read("https://github.com/a/b/blob/main/c.rs#L1-L2");
    assert_eq!(lines, "1. x\r\n2. y\n");
}

/// A person types an address the way a browser takes it.
#[test]
fn an_address_can_be_typed_without_its_scheme() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["url"].as_str().unwrap_or_default().to_string());
        let mut reply = served("# A page\n\nIt has a few words on it, and then some more.");
        reply["url"] = call["url"].clone();
        reply
    });
    for command in [
        &["scrape"][..],
        &["links"],
        &["reach", "read"],
        &["reach", "web", "read"],
    ] {
        let args = [command, &["example.com/a?b=c"]].concat();
        let output = run_against(&base, &args);
        assert_eq!(code(&output), 0, "{args:?}: {}", stderr(&output));
        let asked: Vec<String> = seen.try_iter().collect();
        assert_eq!(asked, ["https://example.com/a?b=c"], "{args:?}");
    }
}

/// Google has a status of its own for a file that it does not turn into a
/// document, and the number alone says nothing to a reader.
#[test]
fn reach_says_when_google_finds_a_file_too_large() {
    let base = stub_each(|call, _| {
        let gone = call["url"].as_str().is_some_and(|url| url.contains("gone"));
        let mut reply = served("<title>Error</title>The file is too large to open.");
        reply["status"] = serde_json::json!(if gone { 404 } else { 432 });
        reply["url"] = call["url"].clone();
        reply
    });
    let large = "too large for it to open";
    for (link, said) in [
        ("https://docs.google.com/document/d/A1/edit", true),
        ("https://docs.google.com/document/d/gone/edit", false),
        ("https://example.com/a", false),
    ] {
        let output = run_against(&base, &["reach", "read", link]);
        assert_eq!(code(&output), 5, "{link}: {}", stderr(&output));
        assert_eq!(stderr(&output).contains(large), said, "{}", stderr(&output));
    }
}

/// The bytes of a picture are no answer, and neither is the nothing that comes
/// of an archive. One call says so, whichever command asks.
#[test]
fn a_file_without_text_is_refused_after_one_call() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let picture = "\u{2030}PNG\r\n\u{1a}\n\0\0\0\rIHDR\0\0\0";
        let mut reply = served(if asked.ends_with(".zip") { "" } else { picture });
        reply["url"] = call["url"].clone();
        reply["headers"] = serde_json::json!({ "content-type": "application/zip" });
        let _ = sender.send(asked);
        reply
    });
    for command in [
        &["scrape"][..],
        &["reach", "read"],
        &["reach", "web", "read"],
    ] {
        for link in ["https://example.com/a.zip", "https://example.com/a"] {
            let args = [command, &[link]].concat();
            let output = run_against(&base, &args);
            assert_eq!(code(&output), 5, "{args:?}: {}", stderr(&output));
            assert_eq!(stdout(&output), "", "{args:?}");
            let said = "no text came out of that file";
            assert!(stderr(&output).contains(said), "{}", stderr(&output));
            assert_eq!(seen.try_iter().count(), 1, "{args:?}");
        }
    }
}

/// A link to a file in Google Drive opens a page that only draws it. The page
/// says what kind of file it is, and the text is read where that kind has it.
#[test]
fn reach_reads_a_file_in_google_drive() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let form = call["return_format"].as_str().unwrap_or("raw");
        let way = call["request"].as_str().unwrap_or("smart");
        let _ = sender.send(format!("{asked} {way} {form}"));
        let id = asked
            .split(['=', '/', '&', '?', '#'])
            .find(|one| one.starts_with("id-"));
        let id = id.unwrap_or_default();
        let (name, kind) = match id {
            "id-pdf" => ("a b.pdf", "application/pdf"),
            "id-named" | "id-large" => ("a", "application/pdf"),
            "id-csv" | "id-asks" => ("a.csv", "text/csv"),
            "id-book" => ("a.ipynb", "application/octet-stream"),
            "id-word" => ("a.doc", "application/msword"),
            _ => ("a.zip", "application/zip"),
        };
        let asks = "Google Drive - Virus scan warning";
        let found = if asked.contains("/file/d/") {
            let at = format!("https://drive.usercontent.google.com/uc?id={id}&export=download");
            let about = serde_json::json!([null, name, kind, at]);
            format!("<title>{name}</title><script>a = {{itemJson: {about}}}</script>")
        } else {
            match id {
                "id-pdf" | "id-named" => "# Page 1\n\nWords".to_string(),
                "id-large" => format!("{asks}\nGoogle Drive can't scan this file for viruses.\na.pdf (3.0G) is too large for Google to scan for viruses. Would you still like to download this file?"),
                "id-asks" => format!("<!DOCTYPE html><html><head><title>{asks}</title>"),
                "id-csv" => "x,y\n1,2\n".to_string(),
                "id-book" => serde_json::json!({
                    "nbformat": 4, "metadata": {},
                    "cells": [{ "cell_type": "markdown", "source": ["# A\n"] }],
                })
                .to_string(),
                _ => "# A document".to_string(),
            }
        };
        let mut reply = served(found);
        reply["url"] = if id == "id-shut" {
            serde_json::json!("https://accounts.google.com/v3/signin/identifier?continue=a")
        } else {
            serde_json::json!(asked)
        };
        reply
    });
    let file = |id: &str, name: &str| {
        format!("https://drive.usercontent.google.com/uc?id={id}&export=download#{name}")
    };
    let word = "https://docs.google.com/document/d/id-word";
    for (id, text, content, second, to) in [
        (
            "id-pdf",
            "# Page 1\n\nWords",
            "markdown",
            format!("{} http markdown", file("id-pdf", "a%20b.pdf")),
            file("id-pdf", "a%20b.pdf"),
        ),
        (
            "id-named",
            "# Page 1\n\nWords",
            "markdown",
            format!("{} http markdown", file("id-named", "a.pdf")),
            file("id-named", "a.pdf"),
        ),
        (
            "id-csv",
            "x,y\n1,2\n",
            "text",
            format!("{} http raw", file("id-csv", "a.csv")),
            file("id-csv", "a.csv"),
        ),
        (
            "id-book",
            "# A",
            "markdown",
            format!("{} http raw", file("id-book", "a.ipynb")),
            file("id-book", "a.ipynb"),
        ),
        (
            "id-word",
            "# A document",
            "markdown",
            format!("{word}/export?format=md http raw"),
            format!("{word}/edit"),
        ),
    ] {
        let page = format!("https://drive.google.com/file/d/{id}/view?usp=sharing http raw");
        for link in [
            format!("https://drive.google.com/file/d/{id}/edit"),
            format!("https://drive.google.com/uc?export=download&id={id}"),
        ] {
            let output = run_against(&base, &["reach", "read", &link, "--json"]);
            assert_eq!(code(&output), 0, "{link}: {}", stderr(&output));
            let item = &document(&output)["items"][0];
            assert_eq!(
                item["body"].as_str().map(str::trim_end),
                Some(text.trim_end()),
                "{link}"
            );
            assert_eq!(item["content"], content, "{link}");
            assert_eq!(item["url"], link.as_str());
            assert_eq!(item["leads_to"], to.as_str());
            let asked: Vec<String> = seen.try_iter().collect();
            assert_eq!(asked, [page.as_str(), second.as_str()], "{link}");
        }
    }
    for (id, reason, calls) in [
        (
            "id-zip",
            "no text to read in a.zip, which is application/zip",
            1,
        ),
        ("id-shut", "Google asks for a sign-in there", 1),
        ("id-large", "very large", 2),
        ("id-asks", "very large", 2),
    ] {
        let link = format!("https://drive.google.com/file/d/{id}/view");
        let output = run_against(&base, &["reach", "read", &link]);
        assert_eq!(code(&output), 5, "{id}: {}", stderr(&output));
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert_eq!(seen.try_iter().count(), calls, "{id}");
    }

    // The address that the file itself is at does not say what it is.
    let bare = "https://drive.usercontent.google.com/uc?id=id-pdf&export=download";
    let output = run_against(&base, &["reach", "read", bare]);
    assert_eq!(
        stdout(&output),
        "# Page 1\n\nWords\n",
        "{}",
        stderr(&output)
    );
    let asked: Vec<String> = seen.try_iter().collect();
    assert_eq!(asked, [format!("{bare} http markdown")]);
}

/// GitHub's page of a gist has no text of a notebook or a table in it, and for
/// a notebook it says "Sorry, something went wrong". Each is read from its own
/// file, and the page is an answer without them.
#[test]
fn reach_reads_the_files_a_gist_leaves_out() {
    let (sender, seen) = std::sync::mpsc::channel();
    let table = "x,y\n1,2\n";
    let book = serde_json::json!({
        "nbformat": 4, "metadata": {},
        "cells": [{ "cell_type": "markdown", "source": ["# A\n", "\n", "Words"] }],
    })
    .to_string();
    let apart = book.len() + table.len();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(format!(
            "{asked} {} {}",
            call["request"].as_str().unwrap_or("smart"),
            call["return_format"].as_str().unwrap_or("raw"),
        ));
        let file = |name: &str, shown: &str| {
            let raw = format!("<a href=\"https://gist.github.com/ann/12/raw/ab/{name}\">raw</a>");
            let named = format!("<a href=\"https://gist.github.com/ann/12#file-a\">{name}</a>");
            format!("<div class=\"gist-file\">{shown}{raw}{named}</div>")
        };
        let sorry = "<div itemprop=\"text\"><p>Sorry, something went wrong.</p></div>";
        let rows = "<div itemprop=\"text\"><table class=\"js-csv-data\"><td>x</td></table></div>";
        let drawn = "<article itemprop=\"text\"><h2>C</h2></article>";
        let found = match asked.rsplit('/').next().unwrap_or_default() {
            "12.json" => {
                let shown = [
                    file("a.ipynb", sorry),
                    file("b.csv", rows),
                    file("c.md", drawn),
                    file("d.tsv", rows),
                    file("e.csv", rows),
                    file("f.geojson", sorry),
                ]
                .concat();
                serde_json::json!({ "owner": "ann", "div": shown }).to_string()
            }
            "13.json" => {
                let shown = [file("g.csv", rows), file("h.csv", rows)].concat();
                serde_json::json!({ "owner": "ann", "div": shown }).to_string()
            }
            "g.csv" => "<body></body>".to_string(),
            "h.csv" => String::new(),
            "a.ipynb" => book.clone(),
            "b.csv" => table.to_string(),
            "e.csv" => " \n".to_string(),
            _ => {
                let mut gone = served("Not found");
                gone["status"] = serde_json::json!(404);
                return gone;
            }
        };
        let mut reply = served(found);
        reply["url"] = serde_json::json!(asked);
        reply
    });
    let calls = |files: &[&str]| -> Vec<String> {
        let page = "https://gist.github.com/ann/12.json http raw".to_string();
        let raw = |file: &&str| format!("https://gist.github.com/ann/12/raw/ab/{file} http raw");
        std::iter::once(page).chain(files.iter().map(raw)).collect()
    };
    let entry = |name: &str, text: &str| {
        let url = format!("https://gist.github.com/ann/12/raw/ab/{name}");
        format!("file: {name}\nurl: {url}{text}")
    };
    let book = "What is in a notebook is given as Markdown.";
    let own = "The url of a file has the file itself.";
    let a = entry("a.ipynb", "\ntext: # A\n\nWords");
    let b = entry("b.csv", "\ntext: x,y\n1,2");
    let c = entry("c.md", "\ntext: ## C");
    let (bare_a, bare_b) = (entry("a.ipynb", ""), entry("b.csv", ""));
    let (d, e) = (entry("d.tsv", ""), entry("e.csv", ""));
    let f = entry("f.geojson", "");
    for (link, more, want, note, files) in [
        // One that is not there or is blank is asked for once, and a map is not.
        (
            "https://gist.github.com/ann/12",
            &[][..],
            &[&a, &b, &c, &d, &e, &f][..],
            format!("{book} 3 of the files have no text here. One of the files is given the way GitHub shows it, without some of its marks. {own}"),
            &["a.ipynb", "b.csv", "d.tsv", "e.csv"][..],
        ),
        // The places that show a notebook of a gist lead to the gist.
        (
            "https://colab.research.google.com/gist/ann/12/a.ipynb",
            &["--limit", "1"],
            &[&a],
            format!("{book} {own}"),
            &["a.ipynb"],
        ),
        // A cap that leaves no room for the files leaves the page.
        (
            "https://nbviewer.org/gist/ann/12",
            &["--attempts", "1"],
            &[&bare_a, &bare_b, &c, &d, &e, &f],
            format!("5 of the files have no text here. One of the files is given the way GitHub shows it, without some of its marks. {own}"),
            &[],
        ),
    ] {
        let args = [&["reach", "read", link][..], more].concat();
        let output = run_against(&base, &args);
        let want: String = want.iter().map(|one| format!("\n{one}\n")).collect();
        let said = (code(&output), stdout(&output));
        let all = format!("author: ann\n{want}");
        assert_eq!(said, (0, all), "{}", stderr(&output));
        assert!(stderr(&output).contains(&note), "{}", stderr(&output));
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), calls(files), "{link}");
    }

    // A file can be empty, or read like a page that is not there yet. Each is
    // asked for once.
    let output = run_against(&base, &["reach", "read", "https://gist.github.com/ann/13"]);
    let (g, h) = (entry("g.csv", "\ntext: <body></body>"), entry("h.csv", ""));
    assert_eq!(stdout(&output), format!("author: ann\n\n{g}\n\n{h}\n"));
    assert!(stderr(&output).contains("One of the files has no text here."));
    let asked: Vec<String> = seen.try_iter().collect();
    assert_eq!(asked.len(), 3, "{asked:?}");

    let read = |more: &[&str]| {
        let args = ["reach", "read", "https://gist.github.com/ann/12", "--json"];
        document(&run_against(&base, &[&args[..], more].concat()))
    };
    let (said, alone) = (read(&[]), read(&["--attempts", "1"]));
    assert_eq!(said["items"][0]["records"][2]["text"], "x,y\n1,2");
    let note = said["items"][0]["note"].as_str().unwrap_or_default();
    assert!(note.starts_with(book) && note.ends_with(own), "{note}");
    // What the files took is counted with the page.
    let count = |said: &serde_json::Value, name: &str| said["report"][name].as_u64().unwrap();
    let took = (count(&said, "attempts"), count(&alone, "attempts"));
    assert_eq!(took, (5, 1));
    let more = |name: &str| count(&said, name) - count(&alone, name);
    assert!(more("wire_bytes") > apart as u64);
    assert!(more("approx_tokens_in") > 0);
}

/// A package's facts come first, and its readme from where that is kept. The
/// facts are an answer without one.
#[test]
fn reach_reads_a_package_with_its_readme() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(format!(
            "{asked} {} {}{}",
            call["request"].as_str().unwrap_or("smart"),
            call["return_format"].as_str().unwrap_or("raw"),
            if call["user_agent"].is_string() {
                " named"
            } else {
                ""
            },
        ));
        let package = |name: &str| format!(r#"{{"name":"{name}","version":"1.0.0"}}"#);
        let found = match asked.split_once("://").map_or("", |(_, link)| link) {
            "registry.npmjs.org/a/latest" => package("a"),
            "registry.npmjs.org/b/latest" => package("b"),
            "registry.npmjs.org/c/latest" => package("c"),
            "registry.npmjs.org/e/latest" => package("e"),
            "registry.npmjs.org/f/latest" => package("f"),
            "cdn.jsdelivr.net/npm/a@1.0.0/README.md" => "# A\n\n    b <c>".to_string(),
            "cdn.jsdelivr.net/npm/b@1.0.0/readme.md" => "# B".to_string(),
            "cdn.jsdelivr.net/npm/e@1.0.0/README.md" => " \n".to_string(),
            "cdn.jsdelivr.net/npm/e@1.0.0/readme.md" => "# E".to_string(),
            "cdn.jsdelivr.net/npm/f@1.0.0/README.md" => {
                "# F\n\nA check says: Verify you are human".to_string()
            }
            "crates.io/api/v1/crates/d?include=default_version" => {
                r#"{"crate":{"name":"d"},"versions":[{"num":"2.0.0"}]}"#.to_string()
            }
            "static.crates.io/readmes/d/d-2.0.0.html" => {
                "<h1 id=\"d\">D</h1>\n<p>It is <em>one</em>.</p>".to_string()
            }
            _ => {
                let mut gone = served("Not found");
                gone["status"] = serde_json::json!(404);
                return gone;
            }
        };
        let mut reply = served(found);
        reply["url"] = serde_json::json!(asked);
        reply
    });
    let npm = |name: &str, readme: &[&str]| {
        let facts = format!("https://registry.npmjs.org/{name}/latest http raw");
        let places = readme
            .iter()
            .map(|file| format!("https://cdn.jsdelivr.net/npm/{name}@1.0.0/{file} http markdown"));
        std::iter::once(facts)
            .chain(places)
            .collect::<Vec<String>>()
    };
    let said = |name: &str, more: &str| {
        format!("name: {name}\nversion: 1.0.0\nurl: https://www.npmjs.com/package/{name}\n{more}")
    };
    for (kind, name, more, prints, calls) in [
        (
            ["npm", "package"],
            "a",
            &[][..],
            said("a", "text: # A\n\n    b <c>\n"),
            npm("a", &["README.md"]),
        ),
        (
            ["npm", "package"],
            "b",
            &[],
            said("b", "text: # B\n"),
            npm("b", &["README.md", "readme.md"]),
        ),
        (
            ["npm", "package"],
            "c",
            &[],
            said("c", ""),
            npm("c", &["README.md", "readme.md", "Readme.md"]),
        ),
        // One with nothing in it is not one, and is asked for once.
        (
            ["npm", "package"],
            "e",
            &[],
            said("e", "text: # E\n"),
            npm("e", &["README.md", "readme.md"]),
        ),
        // One can quote what a check says.
        (
            ["npm", "package"],
            "f",
            &[],
            said("f", "text: # F\n\nA check says: Verify you are human\n"),
            npm("f", &["README.md"]),
        ),
        // A cap that leaves no room for the readme leaves the facts.
        (
            ["npm", "package"],
            "a",
            &["--attempts", "1"],
            said("a", ""),
            npm("a", &[]),
        ),
        (
            ["crates", "crate"],
            "d",
            &[],
            "name: d\nversion: 2.0.0\nurl: https://crates.io/crates/d\ntext: # D\n\nIt is one.\n"
                .to_string(),
            vec![
                "https://crates.io/api/v1/crates/d?include=default_version http raw named"
                    .to_string(),
                "https://static.crates.io/readmes/d/d-2.0.0.html http raw named".to_string(),
            ],
        ),
    ] {
        let args = [&["reach"][..], &kind, &[name], more].concat();
        let output = run_against(&base, &args);
        assert_eq!(
            (code(&output), stdout(&output)),
            (0, prints),
            "{}",
            stderr(&output)
        );
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), calls, "{name}");
        let output = run_against(&base, &[&args[..], &["--json"]].concat());
        let answer = document(&output);
        assert_eq!(answer["report"]["attempts"], calls.len(), "{answer}");
        assert_eq!(answer["report"]["cost_credits"], calls.len() as f64);
        assert_eq!(answer["report"]["served"], 1);
        let from = calls[0].split(' ').next().unwrap_or_default();
        assert_eq!(answer["items"][0]["read_from"], from);
        assert_eq!(seen.try_iter().count(), calls.len());
    }
    // A name that no package has is a missing page, and nothing else is asked.
    let output = run_against(&base, &["reach", "npm", "package", "none"]);
    assert_eq!(code(&output), 5, "{}", stderr(&output));
    assert_eq!(seen.try_iter().count(), 1);
}

/// Sites send their visitors out through an address that says where it goes,
/// and that page is read without opening the one in between.
#[test]
fn reach_reads_the_page_that_a_way_out_goes_to() {
    let (base, seen) = shared_links();
    let post = "https://publish.x.com/oembed?omit_script=1&url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20 http raw 600";
    for (link, row, to, calls) in [
        (
            "https://l.facebook.com/l.php?h=AT0&u=https%3A%2F%2Fx.com%2Fann%2Fstatus%2F20",
            "x post",
            "https://x.com/ann/status/20",
            vec![post],
        ),
        (
            "https://www.youtube.com/redirect?q=https%3A%2F%2Fexample.org%2F",
            "web read",
            "https://example.org/",
            vec!["https://example.org/ smart markdown 600"],
        ),
        // The page it goes to can be a link from an app's share button.
        (
            "https://www.google.com/url?q=https%3A%2F%2Fvm.tiktok.com%2Fvideo",
            "tiktok video",
            "https://www.tiktok.com/@/video/7?_r=1",
            vec!["https://vm.tiktok.com/video http raw 0"],
        ),
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let page = &document(&output)["items"][0];
        assert_eq!(code(&output), 0, "{page}");
        let read = format!("{} {}", page["channel"], page["action"]).replace('"', "");
        assert_eq!(read, row, "{page}");
        assert_eq!(
            (&page["url"], &page["leads_to"]),
            (&link.into(), &to.into())
        );
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), calls, "{link}");
    }
    // A page that does not load says so, and where that is.
    let link = "https://l.facebook.com/l.php?u=https%3A%2F%2Fx.com%2FNASA";
    let output = run_against(&base, &["reach", "read", link]);
    let said = stderr(&output);
    assert_eq!(code(&output), 5, "{said}");
    assert!(
        said.contains("it leads to https://x.com/NASA, and x profile does not load"),
        "{said}"
    );
    assert_eq!(seen.try_iter().count(), 0);
}

/// Some pages have nothing on them until a browser draws them, so a browser is
/// asked for right away, and no stored copy is: it can be from before that. The
/// browser waits for what the page shows last. What a caller types still wins. A
/// page without its results is asked for once more. Xueqiu puts its sign-in form
/// above the page, and that is left out.
#[test]
fn reach_opens_a_page_in_a_browser_where_the_table_says_so() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let age = &call["cache"]["maxAge"];
        let wait = &call["wait_for"]["selector"];
        let wait = match wait["timeout"]["secs"].as_u64() {
            Some(seconds) => format!(" {} {seconds}s", wait["selector"]),
            None => String::new(),
        };
        let _ = sender.send(format!("{}:{age}{wait}", call["request"]).replace('"', ""));
        let page = if *age == 60_000 {
            "T\n### Topics"
        } else {
            "T\n+86 +1\n![xueqiu_logo](https://a.example/b.png \"xueqiu_logo\")\n[#rust#](https://xueqiu.com/hashtag/rust)"
        };
        served(serde_json::json!({ "markdown": page }))
    });
    for (more, sent) in [
        (&[][..], "browser:0 article 15s"),
        (&["--mode", "smart"], "smart:600000 article 15s"),
        (&["--mode", "http"], "http:600000"),
        (
            &["--max-age", "60"],
            "browser:60000 article 15s browser:0 article 15s",
        ),
    ] {
        let output = run_against(&base, &[&["reach", "xueqiu", "hot"][..], more].concat());
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert_eq!(
            stdout(&output),
            "T\n[#rust#](https://xueqiu.com/hashtag/rust)\n"
        );
        assert_eq!(seen.try_iter().collect::<Vec<_>>().join(" "), sent);
    }
}

/// A slow link does not hold back the ones after it, and the answers still come
/// in the order of the links. A budget cannot be kept by calls that go out
/// together, so under one they go out one by one.
#[test]
fn reach_reads_links_together_and_answers_in_their_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let links: Vec<String> = (0..6).map(|n| format!("https://example.com/{n}")).collect();
    // How many calls had come in when the first link was answered.
    let run = |extra: &[&str], patience: Duration| {
        let seen = Arc::new(AtomicUsize::new(0));
        let at_first = Arc::clone(&seen);
        let base = stub_each(move |call, arrived| {
            let url = call["url"].as_str().unwrap_or_default().to_string();
            if url.ends_with("/0") {
                let until = Instant::now() + patience;
                while arrived.load(Ordering::SeqCst) < 6 && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                at_first.store(arrived.load(Ordering::SeqCst), Ordering::SeqCst);
            }
            let mut page = served(serde_json::json!({ "markdown": format!("# {url}") }));
            page["url"] = serde_json::json!(url);
            page
        });
        let mut args = vec!["reach", "read", "--ndjson"];
        args.extend(links.iter().map(String::as_str));
        args.extend(extra);
        let output = run_against(&base, &args);
        assert_eq!(code(&output), 0, "{}", stdout(&output));
        let answered: Vec<String> = stdout(&output)
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("a record"))
            .filter(|record| record["type"] == "page")
            .map(|record| {
                record["body"]
                    .as_str()
                    .unwrap_or_default()
                    .replace("# ", "")
            })
            .collect();
        assert_eq!(answered, links);
        seen.load(Ordering::SeqCst)
    };
    assert_eq!(run(&[], Duration::from_secs(20)), 6);
    assert_eq!(run(&["--budget", "1000"], Duration::from_millis(300)), 1);
}

/// The calls were made and paid for, so what they cost is said even when there
/// is nowhere to write what they brought.
#[test]
fn reach_reports_the_cost_when_an_answer_cannot_be_written() {
    let base = stub_each(|call, _| {
        let check = call["url"].as_str().unwrap_or_default().ends_with("/check");
        if check {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        let text = if check {
            "# Verify you are human"
        } else {
            "# Read"
        };
        let mut page = served(serde_json::json!({ "markdown": text }));
        page["url"] = call["url"].clone();
        page
    });
    let dir = std::env::temp_dir().join(format!("spider-agent-reach-dir-{}", std::process::id()));
    let place = dir.to_string_lossy().to_string();
    let read = |links: &[&str]| {
        let args = [&["reach", "read", "--output-dir", &place, "--mkdir"], links].concat();
        run_against(&base, &args)
    };
    let links: Vec<String> = (0..12)
        .map(|n| format!("https://example.com/{n}"))
        .collect();
    let links: Vec<&str> = links.iter().map(String::as_str).collect();
    assert_eq!(code(&read(&links[..1])), 0);
    // The ones on their way were waited for. No other went out, and one that
    // came back as a check was not asked for again.
    for (links, calls) in [
        (&links[..], ", 8 calls, "),
        (&[links[0], "https://example.com/check"], ", 2 calls, "),
    ] {
        let output = read(links);
        let said = String::from_utf8_lossy(&output.stderr).to_string();
        assert_eq!(code(&output), 7, "{said}");
        assert!(said.contains("already there"), "{said}");
        assert!(said.contains(calls), "{said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder holds what was read. A page that failed leaves nothing there, and
/// leaves the copy of it from an earlier run alone.
#[test]
fn a_page_that_failed_leaves_no_file() {
    use std::sync::atomic::Ordering;
    let base = stub_each(|call, arrived| {
        let mut page = served(serde_json::json!({ "markdown": "# Read" }));
        page["url"] = call["url"].clone();
        if arrived.load(Ordering::SeqCst) > 1 {
            page["status"] = serde_json::json!(404);
            page["content"] = serde_json::json!("");
        }
        page
    });
    let dir = std::env::temp_dir().join(format!("spider-agent-no-file-{}", std::process::id()));
    let place = dir.to_string_lossy().to_string();
    let read = |link: &str| {
        let into = ["--output-dir", &place, "--mkdir", "--force"];
        run_against(&base, &[&["reach", "read", link], &into[..]].concat())
    };
    let kept = || -> Vec<String> {
        let files = std::fs::read_dir(&dir).expect("a folder");
        files
            .map(|file| std::fs::read_to_string(file.expect("a file").path()).expect("its text"))
            .collect()
    };
    assert_eq!(code(&read("https://example.com/page")), 0);
    assert_eq!(kept(), ["# Read\n"]);
    for link in ["https://example.com/page", "https://example.com/other"] {
        let output = read(link);
        assert_eq!(code(&output), 5, "{}", stderr(&output));
        assert_eq!(kept(), ["# Read\n"], "{link}");
    }
    // As JSON its entry says what became of it, so that one is kept.
    let link = "https://example.com/page";
    let args = [
        "reach",
        "read",
        link,
        "--json",
        "--output-dir",
        &place,
        "--force",
    ];
    assert_eq!(code(&run_against(&base, &args)), 5);
    let files = kept();
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(
        files.iter().any(|file| file.contains("\"message\":")),
        "{files:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a site said when it refused a page is worth a file, and nothing is not.
#[test]
fn a_refused_page_of_a_crawl_leaves_a_file_only_when_it_says_something() {
    for (said, want) in [("", 1), (" \n", 1), ("No such page here.", 2)] {
        let base = stub_each(move |_, _| {
            let mut gone = served(said);
            gone["url"] = serde_json::json!("https://example.com/gone");
            gone["status"] = serde_json::json!(404);
            serde_json::json!([served("# Read"), gone])
        });
        let name = format!("spider-agent-crawl-{}-{}", std::process::id(), said.len());
        let dir = std::env::temp_dir().join(name);
        let place = dir.to_string_lossy().to_string();
        let into = ["--output-dir", &place, "--mkdir", "--format", "text"];
        let output = run_against(
            &base,
            &[&["crawl", "https://example.com/"], &into[..]].concat(),
        );
        let files = std::fs::read_dir(&dir).expect("a folder").count();
        assert_eq!(files, want, "{said:?} {}", stderr(&output));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A picture has no text, and it is still what was asked for.
#[test]
fn a_folder_gets_the_pictures_it_was_asked_for() {
    let base = stub_each(|call, _| {
        let mut page = served(serde_json::json!([137, 80, 78, 71]));
        page["url"] = call["url"].clone();
        page
    });
    let dir = std::env::temp_dir().join(format!("spider-agent-pictures-{}", std::process::id()));
    let place = dir.to_string_lossy().to_string();
    let links = ["https://example.com/a", "https://example.com/b"];
    let into = ["screenshot", "--output-dir", &place, "--mkdir"];
    let output = run_against(&base, &[&into[..], &links[..]].concat());
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let files: Vec<_> = std::fs::read_dir(&dir)
        .expect("a folder")
        .map(|file| file.expect("a file").path())
        .collect();
    assert_eq!(files.len(), 2, "{files:?}");
    for file in files {
        let end = file.extension().and_then(|end| end.to_str());
        assert_eq!(end, Some("png"), "{file:?}");
        let held = std::fs::read(&file).expect("its bytes");
        assert_eq!(held, [137, 80, 78, 71], "{file:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A search that matches nothing was answered, and a program can tell it from
/// one that failed.
#[test]
fn reach_says_when_a_search_matched_nothing() {
    let base = stub_each(|_, _| served(r#"{"hits":[]}"#));
    let args = ["reach", "hackernews", "search", "no such words"];
    let output = run_against(&base, &args);
    assert_eq!(code(&output), 0);
    assert_eq!(stdout(&output), "No story matches these words.\n");
    let output = run_against(&base, &[&args[..], &["--json"]].concat());
    let page = &document(&output)["items"][0];
    assert_eq!(page["content"], "records");
    assert_eq!(page["records"], serde_json::json!([]));
    assert!(page["body"].is_null(), "{page}");
    assert_eq!(page["note"], "No story matches these words.");
}

/// A country goes to the search itself, whichever command makes it. Without
/// one the service picks.
#[test]
fn a_search_is_made_from_the_country_it_names() {
    let base = stub_each(|call, _| {
        let asked = call["country"].as_str().unwrap_or("none");
        let url = format!("https://www.reddit.com/r/{asked}/");
        serde_json::json!({ "content": [{ "url": url, "title": "T", "description": "D" }] })
    });
    let from = |args: &[&str]| {
        let output = run_against(&base, args);
        let found = document(&output);
        assert_eq!(code(&output), 0, "{found}");
        found["items"][0]["url"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    for words in [&["search", "a"][..], &["reach", "reddit", "search", "a"]] {
        let named = from(&[words, &["--json", "--country", "de"]].concat()).to_lowercase();
        assert_eq!(named, "https://www.reddit.com/r/de/", "{words:?}");
        let bare = from(&[words, &["--json"]].concat());
        assert_eq!(bare, "https://www.reddit.com/r/none/", "{words:?}");
    }
    for (code_given, says) in [("germany", "germany is not"), ("", "the country is empty")] {
        let output = run_against(&base, &["search", "a", "--country", code_given]);
        assert_eq!(code(&output), 2);
        assert!(stderr(&output).contains(says), "{output:?}");
    }
}

/// The closing report says what arrived and what was handed over, as it does
/// for pages. A search of one site leaves out the results from others.
#[test]
fn a_search_reports_the_size_of_its_results() {
    let url = "https://example.com/a";
    let answer =
        serde_json::json!({ "content": [{ "url": url, "title": "T", "description": "D" }] });
    let arrived = answer.to_string().len();
    let base = stub_each(move |_, _| answer.clone());
    let handed = format!("T\n{url}\nD").len();
    for (words, exit, bytes) in [
        (&["search", "a", "--json"][..], 0, handed),
        (&["reach", "reddit", "search", "a", "--json"], 1, 0),
    ] {
        let output = run_against(&base, words);
        assert_eq!(code(&output), exit, "{output:?}");
        let report = &document(&output)["report"];
        assert_eq!(report["wire_bytes"], arrived, "{report}");
        assert_eq!(report["returned_bytes"], bytes, "{report}");
        assert_ne!(report["approx_tokens_in"], 0, "{report}");
        assert_eq!(report["approx_tokens_out"] == 0, bytes == 0, "{report}");
    }
}

/// The service keeps lists of results too. An age that was given and not sent
/// would pass an older list off as the one from now.
#[test]
fn a_search_sends_the_age_its_results_may_have() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["cache"]["maxAge"].clone());
        serde_json::json!({ "content": [{ "url": "https://www.reddit.com/r/a/", "title": "T" }] })
    });
    for words in [&["search", "a"][..], &["reach", "reddit", "search", "a"]] {
        for (more, age) in [
            (&[][..], serde_json::Value::Null),
            (&["--max-age", "0"], serde_json::json!(0)),
            (&["--max-age", "60"], serde_json::json!(60_000)),
        ] {
            assert_eq!(code(&run_against(&base, &[words, more].concat())), 0);
            assert_eq!(seen.recv().expect("a call"), age, "{words:?} {more:?}");
        }
    }
}

/// A list that comes as markdown keeps whole entries under a limit, and a cap
/// on tokens is on what is left of it.
#[test]
fn reach_keeps_a_limit_on_a_list_that_is_markdown() {
    let base = stub_each(|_, _| {
        let list: Vec<String> = (1..=5)
            .map(|n| format!("* ### [Issue {n}](https://github.com/a/b/issues/{n})\nopened by ann"))
            .collect();
        served(serde_json::json!({ "markdown": list.join("\n") }))
    });
    let read = |more: &[&str]| {
        let args = ["reach", "github", "issues", "a/b", "--json"];
        let output = run_against(&base, &[&args[..], more].concat());
        let page = document(&output)["items"][0].clone();
        assert_eq!(code(&output), 0, "{page}");
        page["body"].as_str().unwrap_or_default().to_string()
    };
    assert_eq!(read(&[]).matches("### ").count(), 5);
    let two = read(&["--limit", "2"]);
    assert_eq!(two.matches("### ").count(), 2, "{two}");
    assert!(two.ends_with("opened by ann"), "{two}");
    let cut = read(&["--limit", "2", "--max-tokens", "60"]);
    assert!(
        cut.contains("[truncated ") && cut.len() < two.len(),
        "{cut}"
    );

    for (args, says) in [
        (
            &["reach", "github", "issues", "a/b", "--limit", "0"][..],
            "0 is not in",
        ),
        (
            &[
                "reach", "github", "issues", "a/b", "--limit", "2", "--ip", "mine",
            ],
            "as text",
        ),
        (
            &["reach", "x", "post", "https://x.com/NASA"],
            "x.com/*/status/*",
        ),
    ] {
        let output = run_against(&base, args);
        assert_eq!(code(&output), 2, "{args:?}");
        let said = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(said.contains(says), "{args:?}: {said}");
    }
}

/// A site can answer 200 with a page that has none of what was asked for.
#[test]
fn reach_refuses_a_page_without_its_facts() {
    let link = "https://www.reddit.com/r/rust/comments/abc/";
    for (page, reason) in [
        ("<p>Not supported post</p>", "came back without its content"),
        ("<p>Prove your humanity</p>", "sign-in page or a check"),
    ] {
        let base = stub_each(move |_, _| served(page));
        let output = run_against(&base, &["reach", "read", link, "--ndjson"]);
        assert_eq!(code(&output), 5, "{}", stdout(&output));
        let text = stdout(&output);
        let error: serde_json::Value =
            serde_json::from_str(text.lines().next().expect("a record")).expect("a record");
        assert_eq!(error["type"], "error", "{text}");
        let said = error["message"].as_str().unwrap_or_default();
        assert!(said.contains(link) && said.contains(reason), "{text}");
        assert!(!text.contains("\"type\":\"page\""), "{text}");
    }
}

/// A site can send a link on to another address. The answer keeps the link that
/// was given, so a caller with a list can match the two.
#[test]
fn reach_answers_for_the_link_given_when_the_site_sends_it_on() {
    let base = stub_each(|call, _| {
        let url = call["url"].as_str().unwrap_or_default();
        let mut page = served(serde_json::json!({ "markdown": "# Read" }));
        page["url"] = serde_json::json!(url.replace("/old", "/new"));
        page
    });
    let output = run_against(
        &base,
        &[
            "reach",
            "read",
            "https://example.com/old",
            "https://example.com/a",
            "--json",
        ],
    );
    let items = document(&output)["items"].clone();
    assert_eq!(code(&output), 0, "{items}");
    assert_eq!(items[0]["url"], "https://example.com/old");
    assert_eq!(items[0]["read_from"], "https://example.com/new");
    assert_eq!(items[1]["url"], "https://example.com/a");
    assert!(items[1].get("read_from").is_none(), "{items}");
}

/// A service for the links that apps share. What it was asked goes down the
/// channel as the address, the mode, the format and the oldest copy in seconds.
fn shared_links() -> (String, std::sync::mpsc::Receiver<String>) {
    let (sender, seen) = std::sync::mpsc::channel();
    let soon = std::sync::atomic::AtomicUsize::new(0);
    let base = stub_each(move |call, _| {
        let asked = call["url"].as_str().unwrap_or_default().to_string();
        let _ = sender.send(format!(
            "{asked} {} {} {}",
            call["request"].as_str().unwrap_or("smart"),
            call["return_format"].as_str().unwrap_or("raw"),
            call["cache"]["maxAge"].as_u64().unwrap_or(u64::MAX) / 1000
        ));
        let refresh =
            |to: &str| format!("<META http-equiv=\"refresh\" content=\"0;URL=https://{to}\">");
        let video = r#"<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{"__DEFAULT_SCOPE__":{"webapp.video-detail":{"itemInfo":{"itemStruct":{"id":"7","desc":"Cat","author":{"uniqueId":"ann"}}}}}}</script>"#;
        let thread = r#"<shreddit-post view-context="CommentsPage" permalink="/r/rust/comments/a1/t/" post-title="T" comment-count="1"></shreddit-post><shreddit-comment author="bob" thingid="t1_b" depth="0"><b id="t1_b-post-rtjson-content"><p>Yes.</p></b></shreddit-comment>"#;
        let post = r#"<a id="embed-title" href="https://www.reddit.com/r/rust/comments/a2/t/"><h1>Two</h1></a>"#;
        let x = r#"{"url":"https://x.com/ann/status/20","author_name":"Ann","html":"<p>Hi</p>"}"#;
        let list = r#"<div data-postdata="{&quot;url&quot;:&quot;https://www.reddit.com/r/rust/comments/a3/t/&quot;}"><a data-testid="post-title">Three</a></div>"#;
        // Another site can state the same facts about its article.
        let article = r#"<script type="application/ld+json">{"@type":"NewsArticle","datePublished":"2026-12-01","headline":"Not a post","articleBody":"No."}</script>"#;
        let tabs = |open: &str| {
            let tab = |name: &str| {
                let at =
                    serde_json::json!({ "webCommandMetadata": { "url": format!("/@ann/{name}") } });
                serde_json::json!({ "tabRenderer": { "selected": name == open, "endpoint": { "commandMetadata": at } } })
            };
            let video = serde_json::json!({ "videoRenderer": { "videoId": "a", "title": { "simpleText": open } } });
            let shown = serde_json::json!({ "contents": [tab("featured"), tab("videos"), video] });
            format!("ytInitialData = {shown};")
        };
        // The page behind "https://t.co/503" refuses a plain request with that.
        let refused_with = |link: &str| link.split_once("t.co/")?.1.parse::<u16>().ok();
        let (answered, page) = match asked.split_once("://").map_or("", |(_, link)| link) {
            "t.co/post" => (asked.as_str(), refresh("twitter.com/ann/status/20/photo/1")),
            "t.co/video" => (asked.as_str(), refresh("vm.tiktok.com/video")),
            "t.co/profile" => (asked.as_str(), refresh("x.com/NASA")),
            "t.co/empty" => (asked.as_str(), refresh("www.instagram.com/reel/b1/")),
            "t.co/private" => (asked.as_str(), refresh("www.instagram.com/reel/b2/")),
            "www.instagram.com/p/b2/embed/captioned/" => (asked.as_str(), "<p>No.</p>".to_string()),
            "t.co/gone" => (asked.as_str(), refresh("vm.tiktok.com/gone")),
            "t.co/page" => ("https://example.org/", "<p>raw</p>".to_string()),
            "t.co/blank" => ("https://www.tiktok.com/@ann/video/7", String::new()),
            "www.tiktok.com/@_/video/7" => (asked.as_str(), video.to_string()),
            "t.co/login" => (
                "https://www.tiktok.com/login?redirect_url=https%3A%2F%2Fwww.tiktok.com%2F%40ann%2Fvideo%2F7",
                "<p>Log in</p>".to_string(),
            ),
            "t.co/wall" => (
                "https://www.instagram.com/accounts/login/",
                "<p>Log in</p>".to_string(),
            ),
            "t.co/channel" => ("https://www.youtube.com/@ann", tabs("featured")),
            "www.youtube.com/@ann/videos" => (asked.as_str(), tabs("videos")),
            "t.co/round" => (asked.as_str(), refresh("t.co/back")),
            "t.co/back" => (asked.as_str(), refresh("t.co/round")),
            "lnkd.in/article" => ("https://example.org/", article.to_string()),
            "lnkd.in/unsaid" => (asked.as_str(), article.to_string()),
            "www.reddit.com/r/rust/s/dead" => (
                "https://www.reddit.com/r/rust/",
                thread.replace("CommentsPage", "SubredditFeed"),
            ),
            "embed.reddit.com/r/rust/" => (asked.as_str(), list.to_string()),
            "vm.tiktok.com/video" => ("https://www.tiktok.com/@/video/7?_r=1", video.to_string()),
            "vm.tiktok.com/late" if call["request"] == "browser" => {
                ("https://www.tiktok.com/@/video/7?_r=1", video.to_string())
            }
            "vm.tiktok.com/gone" => ("https://www.tiktok.com/?_r=1", "<p>For you</p>".to_string()),
            "www.reddit.com/r/rust/s/one" | "www.reddit.com/r/rust/s/soon" => {
                (asked.as_str(), thread.to_string())
            }
            "www.reddit.com/u/ann/s/own" => {
                (asked.as_str(), thread.replace("/r/rust/", "/user/ann/"))
            }
            "www.reddit.com/r/rust/s/two" => (
                "https://www.reddit.com/r/rust/comments/a2/t/?share_id=b",
                "<title>Prove your humanity</title>".to_string(),
            ),
            "embed.reddit.com/r/rust/comments/a2/" => (asked.as_str(), post.to_string()),
            // Refused on the way, at the page the link leads to. What such a
            // page holds is not an answer.
            "www.reddit.com/r/rust/s/five" | "www.reddit.com/r/rust/s/busy" => (
                "https://www.reddit.com/r/rust/comments/a2/t/?share_id=b",
                thread.to_string(),
            ),
            link if refused_with(link).is_some() => {
                ("https://example.org/", "<p>No.</p>".to_string())
            }
            // Another form of the same short link, with the page at it.
            "m.reddit.com/r/rust/s/one" => {
                ("https://www.reddit.com/r/rust/s/one", thread.to_string())
            }
            "redd.it/erased" => ("https://www.reddit.com/comments/erased", String::new()),
            "redd.it/five" | "www.reddit.com/comments/five" => {
                ("https://www.reddit.com/comments/five", thread.to_string())
            }
            // Refused before it says anything, and not when asked another way.
            "lnkd.in/five" if call["request"] == "http" => (asked.as_str(), String::new()),
            "lnkd.in/five" => (asked.as_str(), refresh("example.org")),
            "redd.it/three" | "www.reddit.com/comments/three" => (
                "https://www.reddit.com/comments/three",
                if call["request"] == "http" && asked.contains("redd.it") {
                    "<title>Prove your humanity</title>".to_string()
                } else {
                    thread.to_string()
                },
            ),
            "redd.it/four" | "www.reddit.com/comments/four" => (
                "https://www.reddit.com/comments/four",
                "<title>Prove your humanity</title>".to_string(),
            ),
            "example.org/" => (asked.as_str(), "# Read".to_string()),
            link if link.starts_with("t.co/long") => {
                let next = format!("{link}-");
                (asked.as_str(), refresh(&next))
            }
            link if link.contains("status%2F20") => (asked.as_str(), x.to_string()),
            _ => (asked.as_str(), String::new()),
        };
        let mut reply = served(page);
        reply["url"] = serde_json::json!(answered);
        let shy = !asked.contains("lnkd.in") || call["request"] == "http";
        let status = match asked.rsplit('/').next() {
            Some("five") if shy => Some(403),
            Some("busy") => Some(429),
            // Refused until a browser asks.
            Some("late") if call["request"] != "browser" => Some(403),
            // Busy for the first two requests.
            Some("soon") if soon.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2 => {
                Some(503)
            }
            Some("shut") => Some(401),
            Some("missing" | "erased") => Some(404),
            _ => refused_with(&asked),
        };
        if let Some(status) = status {
            reply["status"] = serde_json::json!(status);
            reply["error"] = serde_json::json!("The site did not serve the page.");
        }
        reply
    });
    (base, seen)
}

/// A link from an app's share button says nothing about its page. It is opened
/// with one plain request, and the page it leads to is read as if it had been
/// given, unless it came back right away.
#[test]
fn reach_follows_a_shared_link_to_its_page() {
    let (base, seen) = shared_links();
    let post =
        "https://publish.x.com/oembed?omit_script=1&url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20";
    for (link, row, fact, to, calls) in [
        (
            "https://t.co/post",
            "x post",
            ("author", "Ann"),
            "https://twitter.com/ann/status/20/photo/1",
            vec![
                "https://t.co/post http raw 0".to_string(),
                format!("{post} http raw 600"),
            ],
        ),
        (
            "https://vm.tiktok.com/video",
            "tiktok video",
            ("text", "Cat"),
            "https://www.tiktok.com/@/video/7?_r=1",
            vec!["https://vm.tiktok.com/video http raw 0".to_string()],
        ),
        (
            "https://t.co/video",
            "tiktok video",
            ("text", "Cat"),
            "https://www.tiktok.com/@/video/7?_r=1",
            vec![
                "https://t.co/video http raw 0".to_string(),
                "https://vm.tiktok.com/video http raw 0".to_string(),
            ],
        ),
        (
            "https://www.reddit.com/r/rust/s/two",
            "reddit post",
            ("title", "Two"),
            "https://www.reddit.com/r/rust/comments/a2/t/?share_id=b",
            vec![
                "https://www.reddit.com/r/rust/s/two http raw 0".to_string(),
                "https://embed.reddit.com/r/rust/comments/a2/ smart raw 600".to_string(),
            ],
        ),
        // A refusal says where the link leads as well, so it is not asked for
        // a heavier way.
        (
            "https://www.reddit.com/r/rust/s/five",
            "reddit post",
            ("title", "Two"),
            "https://www.reddit.com/r/rust/comments/a2/t/?share_id=b",
            vec![
                "https://www.reddit.com/r/rust/s/five http raw 0".to_string(),
                "https://embed.reddit.com/r/rust/comments/a2/ smart raw 600".to_string(),
            ],
        ),
        // It does so whatever the site says no with. One that is asked too often
        // is asked the lightest way next.
        (
            "https://www.reddit.com/r/rust/s/busy",
            "reddit post",
            ("title", "Two"),
            "https://www.reddit.com/r/rust/comments/a2/t/?share_id=b",
            vec![
                "https://www.reddit.com/r/rust/s/busy http raw 0".to_string(),
                "https://embed.reddit.com/r/rust/comments/a2/ http raw 600".to_string(),
            ],
        ),
        // Refused without a word, it is asked every way there is.
        (
            "https://vm.tiktok.com/late",
            "tiktok video",
            ("text", "Cat"),
            "https://www.tiktok.com/@/video/7?_r=1",
            vec![
                "https://vm.tiktok.com/late http raw 0".to_string(),
                "https://vm.tiktok.com/late smart raw 0".to_string(),
                "https://vm.tiktok.com/late browser raw 0".to_string(),
            ],
        ),
        // A blank page says it too.
        (
            "https://t.co/blank",
            "tiktok video",
            ("text", "Cat"),
            "https://www.tiktok.com/@ann/video/7",
            vec![
                "https://t.co/blank http raw 0".to_string(),
                "https://www.tiktok.com/@_/video/7 http raw 600".to_string(),
            ],
        ),
        // So does a place to sign in.
        (
            "https://t.co/login",
            "tiktok video",
            ("text", "Cat"),
            "https://www.tiktok.com/@ann/video/7",
            vec![
                "https://t.co/login http raw 0".to_string(),
                "https://www.tiktok.com/@_/video/7 http raw 600".to_string(),
            ],
        ),
        // Its home page has videos on it, and they are not the list of them.
        (
            "https://t.co/channel",
            "youtube channel",
            ("title", "videos"),
            "https://www.youtube.com/@ann",
            vec![
                "https://t.co/channel http raw 0".to_string(),
                "https://www.youtube.com/@ann/videos http raw 600".to_string(),
            ],
        ),
        // A link that is no longer good leads to the subreddit. The first post
        // there is not the thread.
        (
            "https://www.reddit.com/r/rust/s/dead",
            "reddit subreddit",
            ("title", "Three"),
            "https://www.reddit.com/r/rust/",
            vec![
                "https://www.reddit.com/r/rust/s/dead http raw 0".to_string(),
                "https://embed.reddit.com/r/rust/ smart raw 600".to_string(),
            ],
        ),
        // The plain request got as far as this page, and was shown a check. The
        // thread names its whole address.
        (
            "https://redd.it/three",
            "reddit thread",
            ("title", "T"),
            "https://www.reddit.com/r/rust/comments/a1/t/",
            vec![
                "https://redd.it/three http raw 0".to_string(),
                "https://www.reddit.com/comments/three smart raw 0".to_string(),
            ],
        ),
    ] {
        let output = run_against(&base, &["reach", "read", link, "--json"]);
        let document = document(&output);
        let page = &document["items"][0];
        assert_eq!(code(&output), 0, "{document}");
        assert_eq!(page["url"], link);
        assert_eq!(page["leads_to"], to);
        assert_ne!(page["read_from"], to, "an address is said once");
        let read = format!("{} {}", page["channel"], page["action"]).replace('"', "");
        assert_eq!(read, row, "{page}");
        assert_eq!(page["records"][0][fact.0], fact.1, "{page}");
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), calls, "{link}");
        assert_eq!(document["report"]["attempts"], calls.len());
        assert_eq!(document["report"]["cost_credits"], calls.len() as f64);
    }

    // The page itself can be all there is to say where it was. A post can also
    // be in its writer's own place, which no row reads by its address.
    for (link, place, calls) in [
        ("www.reddit.com/r/rust/s/one", "r/rust", 1),
        ("m.reddit.com/r/rust/s/one", "r/rust", 1),
        ("www.reddit.com/u/ann/s/own", "user/ann", 1),
        // A busy site is asked once more, and then again after a moment.
        ("www.reddit.com/r/rust/s/soon", "r/rust", 3),
    ] {
        let thread = format!("https://{link}");
        let output = run_against(&base, &["reach", "read", &thread, "--json"]);
        let page = &document(&output)["items"][0];
        assert_eq!(code(&output), 0, "{page}");
        assert_eq!(
            (&page["channel"], &page["action"]),
            (&"reddit".into(), &"thread".into())
        );
        assert_eq!(page["records"][1]["text"], "Yes.");
        let to = format!("https://www.reddit.com/{place}/comments/a1/t/");
        assert_eq!(page["leads_to"], to);
        let other = link
            .starts_with("m.")
            .then_some("https://www.reddit.com/r/rust/s/one");
        assert_eq!(page["read_from"].as_str(), other, "{page}");
        assert!(page["note"].as_str().unwrap_or_default().contains("first"));
        assert_eq!(seen.try_iter().count(), calls, "{link}");
    }

    // A refusal that names no other page is asked for another way.
    let output = run_against(&base, &["reach", "read", "https://lnkd.in/five"]);
    assert_eq!((code(&output), stdout(&output).as_str()), (0, "# Read\n"));
    let calls: Vec<String> = seen.try_iter().collect();
    assert_eq!(
        calls,
        [
            "https://lnkd.in/five http raw 0",
            "https://lnkd.in/five smart raw 0",
            "https://example.org/ smart markdown 600"
        ]
    );

    // An ordinary page is handed over as markdown, and not as it was opened. It
    // is not a post either, whatever it states about itself.
    //
    // A page can refuse the plain request in any way and still be there.
    let refusals = [
        400, 401, 403, 404, 406, 410, 412, 429, 451, 500, 503, 520, 999,
    ];
    let refusals = refusals.map(|status| format!("https://t.co/{status}"));
    let links = ["https://t.co/page", "https://lnkd.in/article"].map(String::from);
    for link in links.iter().chain(&refusals) {
        let output = run_against(&base, &["reach", "read", link]);
        assert_eq!((code(&output), stdout(&output).as_str()), (0, "# Read\n"));
        let calls: Vec<String> = seen.try_iter().collect();
        assert_eq!(
            calls,
            [
                format!("{link} http raw 0"),
                "https://example.org/ smart markdown 600".to_string()
            ]
        );
        // What a post on X leaves out is not said of a page that it links to.
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!said.contains("Replies"), "{said}");
    }
}

/// The browser that a person shares from `watch`, with a stand-in for that
/// command at the other end of its socket.
#[cfg(unix)]
#[test]
fn reach_reads_in_the_session_a_person_shares() {
    use std::io::{BufRead, BufReader, Write};

    let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
    let name = format!("sr-{}-{}", std::process::id(), now.subsec_micros());
    let home = std::env::temp_dir().join(name);
    std::fs::create_dir_all(home.join(".spider")).unwrap();
    let door = std::os::unix::net::UnixListener::bind(home.join(".spider/watch.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in door.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let asked: serde_json::Value = serde_json::from_str(&line).unwrap();
            let page = |url: &str, title: &str| serde_json::json!({ "page": { "url": url, "title": title, "text": "A cat." } });
            let answer = match asked["url"].as_str().unwrap() {
                "https://www.tiktok.com/t/out" => page("https://www.tiktok.com/login?a=b", "T"),
                "https://www.tiktok.com/t/old" => page("https://www.tiktok.com/?_r=1", "TikTok"),
                "https://www.tiktok.com/t/in" => page("https://www.tiktok.com/@ann/video/7", "Cat"),
                _ => serde_json::json!({ "refused": "The person has not let agents in yet." }),
            };
            writeln!(stream, "{answer}").unwrap();
        }
    });
    let read = |link: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
            .args(["reach", "read", link, "--signed-in", "--json"])
            .env("SPIDER_API_KEY", "not-a-real-key")
            .env("SPIDER_API_URL", "http://127.0.0.1:9")
            .env("HOME", &home)
            .output()
            .expect("the binary runs");
        (code(&output), document(&output)["items"][0].clone())
    };

    let (left, page) = read("https://www.tiktok.com/t/in");
    assert_eq!(left, 0, "{page}");
    for (name, want) in [
        ("url", "https://www.tiktok.com/t/in"),
        ("leads_to", "https://www.tiktok.com/@ann/video/7"),
        ("action", "video"),
        ("session", "signed_in"),
        ("title", "Cat"),
        ("body", "A cat."),
    ] {
        assert_eq!(page[name], want, "{page}");
    }

    // The site sent the browser to its sign-in page, which is not the video.
    let (left, error) = read("https://www.tiktok.com/t/out");
    let message = error["message"].as_str().unwrap_or_default();
    assert_eq!((left, &error["type"]), (5, &"error".into()), "{error}");
    assert!(message.contains("sign-in page"), "{message}");
    assert!(message.contains("in the watch window, then"), "{message}");

    // The front page is not what an old link was for either.
    let (left, error) = read("https://www.tiktok.com/t/old");
    let message = error["message"].as_str().unwrap_or_default();
    assert_eq!((left, &error["type"]), (5, &"error".into()), "{error}");
    assert!(message.contains("did not say where it leads"), "{message}");

    let (left, error) = read("https://www.tiktok.com/@ann");
    assert_eq!((left, &error["type"]), (5, &"error".into()), "{error}");
    let _ = std::fs::remove_dir_all(&home);
}

/// Every way a shared link can end without its page says which one it was, and
/// none of them is taken for an answer.
#[test]
fn reach_says_where_a_shared_link_stopped() {
    let (base, seen) = shared_links();
    for (link, more, leaves, said, calls) in [
        (
            "https://vm.tiktok.com/gone",
            vec![],
            5,
            vec!["did not say where it leads"],
            vec!["http", "smart"],
        ),
        (
            "https://t.co/profile",
            vec![],
            5,
            vec![
                "it leads to https://x.com/NASA, and x profile does not load",
                "reach x with post",
            ],
            vec!["http"],
        ),
        (
            "https://t.co/private",
            vec![],
            5,
            vec!["it leads to https://www.instagram.com/reel/b2/, and the page came back"],
            vec!["http", "smart"],
        ),
        (
            "https://t.co/empty",
            vec!["--attempts", "2"],
            5,
            vec!["it leads to https://www.instagram.com/reel/b1/, and no usable page"],
            vec!["http", "smart"],
        ),
        (
            "https://redd.it/four",
            vec![],
            5,
            vec!["it leads to https://www.reddit.com/comments/four, and the site answered with"],
            vec!["http", "smart"],
        ),
        (
            "https://www.reddit.com/comments/five",
            vec![],
            5,
            vec!["no usable page after 2 attempts, target status 403"],
            vec!["http", "smart"],
        ),
        // Refused both times. It loads only sometimes, so that is enough.
        (
            "https://redd.it/five",
            vec![],
            5,
            vec!["it leads to https://www.reddit.com/comments/five, and no usable page after 2"],
            vec!["http", "smart"],
        ),
        // Nothing is there, and asking again will not change that.
        (
            "https://t.co/missing",
            vec![],
            5,
            vec!["after 1 attempt: asking again will not change the answer, target status 404"],
            vec!["http"],
        ),
        (
            "https://t.co/shut",
            vec![],
            5,
            vec!["after 1 attempt: the page is behind a login, target status 401"],
            vec!["http"],
        ),
        (
            "https://redd.it/erased",
            vec![],
            5,
            vec!["it leads to https://www.reddit.com/comments/erased, and no usable page after 1 attempt: asking again"],
            vec!["http"],
        ),
        (
            "https://t.co/gone",
            vec![],
            5,
            vec!["it leads to https://vm.tiktok.com/gone, and the link did not say where"],
            vec!["http", "http", "smart"],
        ),
        // One link leads to the next for as long as someone pleases.
        (
            "https://t.co/long",
            vec![],
            5,
            vec!["it leads to https://t.co/long----, and that is one link too many"],
            vec!["http"; 4],
        ),
        (
            "https://t.co/round",
            vec![],
            5,
            vec!["it leads to https://t.co/round, and that link was opened already"],
            vec!["http"; 2],
        ),
        // Facts that any site could state, on a page that does not say whose
        // it is.
        (
            "https://lnkd.in/unsaid",
            vec![],
            5,
            vec!["did not say where it leads"],
            vec!["http", "smart"],
        ),
        (
            "https://t.co/wall",
            vec![],
            5,
            vec!["https://t.co/wall: the site answered with a sign-in page"],
            vec!["http", "smart"],
        ),
        // The page was not asked for, so nobody refused it.
        (
            "https://t.co/post",
            vec!["--attempts", "1"],
            4,
            vec!["it leads to https://twitter.com/ann/status/20/photo/1, and the cap on attempts"],
            vec!["http"],
        ),
        (
            "https://t.co/post",
            vec!["--budget", "1"],
            4,
            vec!["it leads to https://twitter.com/ann/status/20/photo/1, and the cap on credits"],
            vec!["http"],
        ),
        // Here the page came back blank, and the cap left no way to ask again.
        (
            "https://t.co/empty",
            vec!["--max-per-page", "2"],
            4,
            vec!["it leads to https://www.instagram.com/reel/b1/, and the cap on credits"],
            vec!["http", "smart"],
        ),
    ] {
        let args = [&["reach", "read", link, "--json"], more.as_slice()].concat();
        let output = run_against(&base, &args);
        let document = document(&output);
        assert_eq!(code(&output), leaves, "{document}");
        let error = &document["items"][0];
        assert_eq!(
            (&error["type"], &error["url"]),
            (&"error".into(), &link.into())
        );
        let message = error["message"].as_str().unwrap_or_default();
        for said in said {
            assert!(message.contains(said), "{message}");
        }
        assert!(message.starts_with(&format!("{link}: ")), "{message}");
        assert!(!message.contains("nothing was spent"), "{message}");
        let refused = document["report"]["refused"].as_u64().unwrap_or_default();
        assert_eq!(refused, u64::from(leaves == 5), "{document}");
        let modes: Vec<String> = seen.try_iter().collect();
        let modes: Vec<&str> = modes
            .iter()
            .filter_map(|one| one.split(' ').nth(1))
            .collect();
        assert_eq!(modes, calls, "{link}");
        assert_eq!(document["report"]["attempts"], calls.len());
    }
}

/// LinkedIn refuses with 999, which no other site uses. It is a refusal like
/// 403, so the page is asked for another way before the reader is told no.
#[test]
fn reach_asks_another_way_when_linkedin_refuses() {
    use std::sync::atomic::Ordering;

    let link = "https://www.linkedin.com/in/ann/";
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, arrived| {
        let _ = sender.send(call.clone());
        if arrived.load(Ordering::SeqCst) > 1 {
            return served("<script type=\"application/ld+json\">{\"@type\":\"Person\",\"name\":\"Ann\"}</script>");
        }
        let mut page = served("");
        page["status"] = serde_json::json!(999);
        page
    });
    let output = run_against(&base, &["reach", "read", link, "--json"]);
    let page = &document(&output)["items"][0];
    assert_eq!(code(&output), 0, "{page}");
    assert_eq!(page["records"][0]["name"], "Ann");
    let calls: Vec<serde_json::Value> = seen.try_iter().collect();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0], calls[1], "the same call was sent again");

    // Refused every way there is, the answer names what the site said.
    let base = stub_each(|_, _| {
        let mut page = served("");
        page["status"] = serde_json::json!(999);
        page
    });
    let output = run_against(&base, &["reach", "read", link, "--json"]);
    let error = &document(&output)["items"][0];
    assert_eq!(code(&output), 5, "{error}");
    let said = error["message"].as_str().unwrap_or_default();
    assert!(said.contains("target status 999"), "{said}");
}

/// A link to a page that is known not to load costs nothing and does not stop
/// the ones around it.
#[test]
fn reach_sends_nothing_for_a_page_known_not_to_load() {
    let (sender, seen) = std::sync::mpsc::channel();
    let base = stub_each(move |call, _| {
        let _ = sender.send(call["url"].clone());
        served(serde_json::json!({ "markdown": "# Read" }))
    });
    let output = run_against(
        &base,
        &[
            "reach",
            "read",
            "https://www.tiktok.com/music/a-1",
            "https://example.com/b",
            "--json",
        ],
    );
    let items = document(&output)["items"].clone();
    assert_eq!(code(&output), 5, "{items}");
    assert_eq!(items[0]["type"], "error");
    let reason = items[0]["message"].as_str().unwrap_or_default();
    assert!(reason.contains("nothing was spent"), "{reason}");
    assert!(reason.contains("reach tiktok with profile"), "{reason}");
    assert_eq!(items[1]["body"], "# Read");
    assert_eq!(seen.recv().expect("a call"), "https://example.com/b");
    assert!(seen.try_recv().is_err(), "the closed page was asked for");
}

/// A cap on tokens drops whole entries from the end of a list. What is left is
/// still data, and the answer says how many went.
#[test]
fn reach_keeps_whole_records_under_a_token_cap() {
    let base = stub_each(|_, _| {
        let topics: Vec<serde_json::Value> = (0..5)
            .map(|n| {
                serde_json::json!({
                    "title": format!("Topic {n}"),
                    "member": { "username": "ann" },
                    "created": 1_798_671_600,
                    "url": format!("https://www.v2ex.com/t/{n}"),
                    "content": "word ".repeat(200),
                })
            })
            .collect();
        served(serde_json::Value::from(topics).to_string())
    });
    let titles = |args: &[&str]| {
        let output = run_against(&base, args);
        let page = document(&output)["items"][0].clone();
        assert_eq!(code(&output), 0, "{page}");
        let titles: Vec<String> = page["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|one| one["title"].as_str().unwrap_or_default().to_string())
            .collect();
        (titles, page)
    };
    let (all, page) = titles(&["reach", "v2ex", "hot", "--json"]);
    assert_eq!(all.len(), 5);
    assert_eq!(page["records"][0]["posted"], "2026-12-30T23:00:00Z");
    assert!(page.get("left_out").is_none());
    let (some, page) = titles(&["reach", "v2ex", "hot", "--json", "--max-tokens", "800"]);
    assert!(!some.is_empty() && some.len() < 5, "{some:?}");
    assert_eq!(some, all[..some.len()]);
    assert_eq!(page["left_out"], 5 - some.len());
    let (two, _) = titles(&["reach", "v2ex", "hot", "--json", "--limit", "2"]);
    assert_eq!(two, all[..2]);
}

/// An engine is free to answer a search for one site with pages of another.
#[test]
fn reach_keeps_a_site_search_on_its_site() {
    let found = |urls: &'static [&'static str]| {
        stub_each(move |call, _| {
            assert!(
                call["search"]
                    .as_str()
                    .is_some_and(|query| query.starts_with("site:reddit.com ")),
                "{call}"
            );
            let results: Vec<serde_json::Value> = urls
                .iter()
                .map(|url| serde_json::json!({ "url": url, "title": "T", "description": "D" }))
                .collect();
            serde_json::json!({ "content": results })
        })
    };
    let args = ["reach", "reddit", "search", "async", "rust", "--json"];
    let base = found(&[
        "https://example.com/reddit.com/r/rust",
        "https://www.reddit.com/r/rust/comments/a/",
        "https://notreddit.com/r/rust",
    ]);
    let output = run_against(&base, &args);
    let found_ = document(&output);
    let items = found_["items"].as_array().expect("items");
    assert_eq!(code(&output), 0, "{found_}");
    assert_eq!(items.len(), 1, "{found_}");
    assert_eq!(items[0]["url"], "https://www.reddit.com/r/rust/comments/a/");
    assert_eq!(items[0]["channel"], "reddit");

    let output = run_against(&found(&["https://example.com/a"]), &args);
    let found_ = document(&output);
    assert_eq!(code(&output), 1, "{found_}");
    let message = found_["items"][0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("no page on ") && message.contains("reddit.com"),
        "{found_}"
    );
}

/// Put a stand-in for a client's own program in `folder`.
#[cfg(unix)]
fn stand_in(folder: &std::path::Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let program = folder.join(name);
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("the stand-in");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

/// VS Code cannot be asked which servers it has, so `setup` reads the file that
/// its command writes, and runs the command when the server is not in it. The
/// command writes an entry new and drops comments, so it is not run when the
/// file has either.
#[cfg(unix)]
#[test]
fn setup_adds_the_server_to_vs_code_once() {
    let root = std::env::temp_dir().join(format!("spider-agent-code-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let kept = if cfg!(target_os = "macos") {
        "Library/Application Support/Code/User"
    } else {
        ".config/Code/User"
    };
    for folder in ["bin", kept] {
        std::fs::create_dir_all(root.join(folder)).expect("a folder");
    }
    stand_in(&root.join("bin"), "code", "echo \"$2\" >> \"$HOME/asked\"");
    let setup = |ends: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
            .args(["setup", "--client", "vscode", "--ndjson"])
            .env("HOME", &root)
            .env("PATH", root.join("bin"))
            .env("SPIDER_AGENT_NO_UPDATE", "1")
            .output()
            .expect("the binary runs");
        assert_eq!(code(&output), ends, "{output:?}");
        let first = stdout(&output)
            .lines()
            .next()
            .expect("a record")
            .to_string();
        let record: serde_json::Value = serde_json::from_str(&first).expect("JSON");
        record["status"].as_str().unwrap_or_default().to_string()
    };
    let asked = || std::fs::read_to_string(root.join("asked")).expect("what it was asked");

    assert_eq!(setup(0), "added");
    let server: serde_json::Value = serde_json::from_str(&asked()).expect("one server");
    assert_eq!(server["name"], "spider");

    let file = root.join(kept).join("mcp.json");
    let read = || std::fs::read_to_string(&file).expect("its file");
    let mut mine = serde_json::json!({ "servers": { "spider": {
        "type": "stdio", "command": server["command"], "args": server["args"],
        "env": { "TZ": "UTC" },
    } } });
    std::fs::write(&file, mine.to_string()).expect("its file");
    assert_eq!(setup(0), "already");

    let right = mine.clone();
    mine["servers"]["spider"]["command"] = "/old/spider-agent".into();
    std::fs::write(&file, mine.to_string()).expect("its file");
    assert_eq!(setup(0), "added");
    let written: serde_json::Value = serde_json::from_str(&read()).expect("JSON");
    assert_eq!(written, right);

    let servers = right["servers"].to_string();
    for (servers, ends, status) in [("{}", 7, "failed"), (servers.as_str(), 0, "already")] {
        let commented = format!("{{ // mine\n \"servers\": {servers} }}");
        std::fs::write(&file, &commented).expect("its file");
        assert_eq!(setup(ends), status);
        assert_eq!(read(), commented);
    }
    assert_eq!(asked().lines().count(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// Claude Code and Codex also name a server that only the folder has in which
/// they are asked, and one whose program is gone or that is turned off.
#[cfg(unix)]
#[test]
fn setup_asks_about_every_folder_and_says_what_it_leaves() {
    let root = std::env::temp_dir().join(format!("spider-agent-asks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    for folder in ["bin", "project"] {
        std::fs::create_dir_all(root.join(folder)).expect("a folder");
    }
    let setup = |client: &str, program: &str, everywhere: &str| {
        let script = format!(
            "[ \"$1 $2\" = 'mcp get' ] || exit 0
if [ . -ef / ]; then {everywhere}; else echo 'Command: /this/folder/has'; fi"
        );
        stand_in(&root.join("bin"), program, &script);
        let output = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
            .args(["setup", "--client", client, "--ndjson"])
            .env("HOME", &root)
            .env("PATH", root.join("bin"))
            .env("SPIDER_AGENT_NO_UPDATE", "1")
            .env("CLAUDE_CONFIG_DIR", "")
            .current_dir(&project)
            .output()
            .expect("the binary runs");
        assert_eq!(code(&output), 0, "{output:?}");
        let said = stdout(&output);
        let first = said.lines().next().expect("a record");
        let record: serde_json::Value = serde_json::from_str(first).expect("JSON");
        let word = |name: &str| record[name].as_str().unwrap_or_default().to_string();
        (word("status"), word("detail"))
    };

    let scope = |scope: &str| {
        format!("echo '  Scope: {scope}'; echo '  Command: /gone/spider-agent'; echo '  Args: mcp'")
    };
    let only_here = scope("Local config (private to you in this project)");
    for nothing in ["exit 1", only_here.as_str()] {
        let (status, _) = setup("claude-code", "claude", nothing);
        assert_eq!(status, "added");
    }

    let gone = scope("User config (available in all your projects)");
    let (status, detail) = setup("claude-code", "claude", &gone);
    assert_eq!(status, "already");
    for words in [
        "starts /gone/spider-agent",
        "run claude mcp remove spider -s user and",
    ] {
        assert!(detail.contains(words), "{detail}");
    }

    let (status, detail) = setup("codex", "codex", "echo '{\"enabled\":false}'");
    assert_eq!(status, "already");
    assert!(detail.contains("marked as disabled"), "{detail}");
    let _ = std::fs::remove_dir_all(&root);
}

/// `setup` with a stand-in for Claude Code that answers every question with
/// yes. Nothing is read or written outside the folder this makes.
#[cfg(unix)]
#[test]
fn setup_with_claude_code_writes_where_it_reads_or_nowhere() {
    let root = std::env::temp_dir().join(format!("spider-agent-claude-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let here = root.join("here");
    for folder in ["bin", "here"] {
        std::fs::create_dir_all(root.join(folder)).expect("a folder");
    }
    stand_in(&root.join("bin"), "claude", "exit 0");
    let setup = |home: &str, words: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spider-agent"))
            .args(["setup", "--client", "claude-code", "--ndjson"])
            .args(words)
            .env("HOME", root.join(home))
            .env("PATH", root.join("bin"))
            .env("SPIDER_AGENT_NO_UPDATE", "1")
            // Set and empty is how a shell script hands over what it has not.
            .env("CLAUDE_CONFIG_DIR", "")
            .current_dir(&here)
            .output()
            .expect("the binary runs")
    };
    let skill = |home: &str| root.join(home).join(".claude/skills/spider-reach/SKILL.md");

    // An answer that has nowhere to go stops the run before it changes anything.
    std::fs::write(here.join("taken"), "mine").expect("a file");
    let output = setup("one", &["--output", "taken"]);
    assert_eq!(code(&output), 7, "{output:?}");
    assert!(!skill("one").exists());

    // Named twice, set up once.
    let output = setup("one", &["--client", "claude-code"]);
    assert_eq!(code(&output), 0, "{output:?}");
    assert_eq!(stdout(&output).lines().count(), 2, "{output:?}");
    assert!(skill("one").exists());
    assert!(!here.join("skills").exists());

    // What failed is on stderr when the answer itself goes to a file.
    std::fs::create_dir_all(root.join("two")).expect("a folder");
    std::fs::write(root.join("two/.claude"), "a file in the way").expect("a file");
    let output = setup("two", &["--quiet", "--output", "answer"]);
    assert_eq!(code(&output), 7, "{output:?}");
    let said = stderr(&output);
    assert!(said.contains("the skill for claude-code"), "{said}");
    let _ = std::fs::remove_dir_all(&root);
}

/// `setup` on a machine with one client: the server goes in the client's own
/// file, the skill in the folder it reads, and a second run changes neither.
#[test]
fn setup_adds_the_server_and_the_skill_once() {
    let home = std::env::temp_dir().join(format!("spider-agent-setup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".cursor")).expect("a home with one client");
    // Each record's type and status, and whether it asked for a restart.
    let setup = |words: &[&str]| -> (Vec<(String, String)>, bool) {
        let output = Command::new(env!("CARGO_BIN_EXE_spider-agent"))
            .args(["setup", "--ndjson"])
            .args(words)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", &home)
            // No client's own command is on the path, so none is run.
            .env("PATH", "")
            .env("SPIDER_AGENT_NO_UPDATE", "1")
            .output()
            .expect("the binary runs");
        assert_eq!(code(&output), 0, "{output:?}");
        let records = stdout(&output)
            .lines()
            .map(|line| {
                let record: serde_json::Value = serde_json::from_str(line).expect("a record");
                let word = |name: &str| record[name].as_str().unwrap_or_default().to_string();
                (word("type"), word("status"))
            })
            .collect();
        (records, stderr(&output).contains("needs a restart"))
    };
    let both = |status: &str| {
        let records = ["setup", "skill"].map(|kind| (kind.to_string(), status.to_string()));
        (records.to_vec(), status == "added")
    };
    let server = home.join(".cursor/mcp.json");
    let skill = home.join(".agents/skills/spider-reach/SKILL.md");

    assert_eq!(setup(&["--dry-run"]), both("would_add"));
    assert!(!server.exists() && !skill.exists());

    assert_eq!(setup(&[]), both("added"));
    let written = std::fs::read_to_string(&skill).expect("the skill");
    assert!(
        written.starts_with("---\nname: spider-reach\n"),
        "{written}"
    );
    assert!(server.exists());

    assert_eq!(setup(&[]), both("already"));
    assert_eq!(std::fs::read_to_string(&skill).expect("the skill"), written);
    let _ = std::fs::remove_dir_all(&home);
}
