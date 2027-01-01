//! `spider-agent setup`: tell the agent clients on this machine about the
//! server in `spider-agent mcp`, and give them the skill that says which
//! command to run.
//!
//! Each client keeps its list of servers its own way. Three of them have a
//! command for adding one, and this runs that command, because the client is
//! the authority on its own files. The other three keep a small JSON file,
//! and this adds one entry to it and leaves every other entry alone.
//!
//! A client can have a server of this name already. One that is hosted, turned
//! off or another program is the person's choice: it stays, and the answer says
//! so. In a file, an entry that starts this program from where it was before
//! is put right.
//!
//! The skill is one text file in a folder the client reads. Codex, Cursor and
//! Windsurf read the same folder, so they share one copy. A skill that is
//! there stays as it is. Claude Code and Codex can have it from a plugin, and
//! get no copy then. When Codex has the plugin, the other two get the skill in
//! folders of their own.
//!
//! Nothing is written for a client that is not on the machine, and running it
//! twice changes nothing the second time. `--dry-run` says what would happen
//! and touches nothing.
//!
//! The entry names this binary by its full path. A client started from a dock
//! or a launcher does not have the shell's `PATH`, so a bare `spider-agent`
//! that works in a terminal fails there.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Map, Value};

use crate::cli::{Client, Format, Global, SetupArgs};
use crate::emit::Item;
use crate::exit::{Code, Failure, Run};
use crate::progress::Log;
use crate::setup;

/// The name the server is registered under in every client.
const SERVER_NAME: &str = "spider";

/// This program's own name, which starts it where the shell's `PATH` is known.
const PROGRAM: &str = "spider-agent";

/// The skill: which command to run for what a person asks, and what an agent
/// must leave alone. The public plugin carries the same text.
const SKILL: &str = include_str!("../skill.md");

/// The skill's own folder inside a client's skills folder.
const SKILL_NAME: &str = "spider-reach";

/// The plugin that brings the same skill, as Claude Code and Codex list it.
const PLUGIN: &str = "spider-reach@spider-reach";

/// The most of a client's file this reads. They are a few kilobytes.
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// Every client this knows, in the order they are reported.
const CLIENTS: [Client; 6] = [
    Client::ClaudeCode,
    Client::Codex,
    Client::Cursor,
    Client::Windsurf,
    Client::ClaudeDesktop,
    Client::Vscode,
];

/// What happened for one client.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    client: Client,
    status: Status,
    /// The file that was written or the command that was run.
    how: String,
    /// The reason, when there is one worth saying.
    detail: Option<String>,
}

/// What happened to one copy of the skill.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SkillOutcome {
    /// The clients that read this copy.
    clients: Vec<Client>,
    status: Status,
    /// The file, or the plugin that already brings the skill.
    how: String,
    /// The reason, when there is one worth saying.
    detail: Option<String>,
}

/// How one client ended up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// The entry was written.
    Added,
    /// There is an entry already. It is right, or the detail says why it was
    /// left as it is.
    Already,
    /// `--dry-run`: the entry would be written.
    WouldAdd,
    /// The client is not on this machine.
    NotFound,
    /// The client is here and the entry could not be written.
    Failed,
}

impl Status {
    const fn label(self) -> &'static str {
        match self {
            Status::Added => "added",
            Status::Already => "already",
            Status::WouldAdd => "would_add",
            Status::NotFound => "not_found",
            Status::Failed => "failed",
        }
    }
}

/// Where a client keeps its servers, and so how to add one.
enum Place {
    /// The client has a command for it, and was asked first what it has under
    /// this name. Without that, a second run reports an "already exists" failure.
    Tool {
        program: &'static str,
        there: Option<Entry>,
        add: Vec<String>,
    },
    /// The client reads a JSON file with the servers under `key`.
    File { path: PathBuf, key: &'static str },
}

/// What a client has under this server's name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// It starts this program as a server.
    Ours,
    /// It is marked as disabled.
    Off,
    /// It reaches a server by its address, as Spider's hosted one.
    Address,
    /// It starts the program at this path.
    Starts(String),
    /// It does nothing, or the client does not say what it does.
    Unclear,
}

impl Entry {
    /// What an entry in JSON does. `ours` holds the ways to write this program
    /// that start it in this client.
    fn of(server: &Value, ours: &[&str]) -> Self {
        if server.get("disabled") == Some(&Value::Bool(true)) {
            return Entry::Off;
        }
        match server.get("command").and_then(Value::as_str) {
            Some(program) => Entry::starting(program, serves(server.get("args")), ours),
            None if has_address(server) => Entry::Address,
            None => Entry::Unclear,
        }
    }

    /// What an entry does that starts a program, with arguments that make a
    /// server of this one or not.
    fn starting(program: &str, serves: bool, ours: &[&str]) -> Self {
        if serves && ours.contains(&program) {
            return Entry::Ours;
        }
        Entry::Starts(program.to_string())
    }

    /// What Codex says it has, as JSON.
    fn from_codex(said: &str, binary: &str) -> Self {
        let said: Value = serde_json::from_str(said).unwrap_or_default();
        if said.get("enabled") == Some(&Value::Bool(false)) {
            return Entry::Off;
        }
        said.get("transport").map_or(Entry::Unclear, |server| {
            Entry::of(server, &[binary, PROGRAM])
        })
    }

    /// What Claude Code says it has, as lines of text, or `None` when only the
    /// folder it was asked in has it. Its `mcp add` does that unless it is told
    /// otherwise, and every other folder has no server then.
    fn from_claude(said: &str, binary: &str) -> Option<Self> {
        let after = |label: &str| {
            let mut lines = said.lines();
            lines.find_map(|line| line.trim().strip_prefix(label).map(str::trim))
        };
        let scope = after("Scope:").unwrap_or_default();
        if scope.starts_with("Local") || scope.starts_with("Project") {
            return None;
        }
        let serves = after("Args:").is_some_and(|words| words.split(' ').any(|one| one == "mcp"));
        Some(match after("Command:") {
            Some(program) => Entry::starting(program, serves, &[binary, PROGRAM]),
            None if after("URL:").is_some() => Entry::Address,
            None => Entry::Unclear,
        })
    }

    /// Why this entry was left as it is, when that needs saying. `take_out` is
    /// how a person takes it out of this client.
    fn left(&self, take_out: &str) -> Option<String> {
        let does = match self {
            Entry::Ours | Entry::Unclear => return None,
            Entry::Off => {
                let detail = "its spider server is marked as disabled and was left as it is. To use it, turn it on there";
                return Some(detail.to_string());
            }
            Entry::Address => "has an address of its own".to_string(),
            Entry::Starts(program) => format!("starts {program}"),
        };
        Some(format!("its spider server {does} and was left as it is. To replace it, {take_out} and run setup again"))
    }
}

/// Register the server with every client found, or with the ones named, and
/// add the skill for the same clients.
pub fn command(global: &Global, args: &SetupArgs, log: Log) -> Run<Code> {
    // First, because a run that cannot write its answer must change nothing.
    let mut emitter = setup::emitter(global, Format::Text)?;
    let binary = this_binary()?;
    let home = home();
    let named = match args.client.as_slice() {
        [] => CLIENTS.as_slice(),
        named => named,
    };
    let mut chosen: Vec<Client> = Vec::new();
    for client in named {
        if !chosen.contains(client) {
            chosen.push(*client);
        }
    }

    let mut outcomes = Vec::new();
    for client in chosen {
        outcomes.push(match place(client, &binary, home.as_deref()) {
            Some(place) => apply(client, place, &binary, args.dry_run),
            None => Outcome {
                client,
                status: Status::NotFound,
                how: String::new(),
                detail: None,
            },
        });
    }
    let skills = home.as_deref().map_or_else(Vec::new, |home| {
        let found: Vec<Client> = outcomes
            .iter()
            .filter(|outcome| outcome.status != Status::NotFound)
            .map(|outcome| outcome.client)
            .collect();
        add_skills(&found, home, |one| has_plugin(one, home), args.dry_run)
    });

    for outcome in &outcomes {
        // A client that is not installed is noise in a list a person reads,
        // unless they asked for it by name.
        if outcome.status == Status::NotFound && args.client.is_empty() {
            continue;
        }
        emitter.write(item(outcome))?;
    }
    for outcome in &skills {
        emitter.write(skill_item(outcome))?;
    }
    emitter.finish()?;

    let found = outcomes.iter().any(|o| o.status != Status::NotFound);
    if !found {
        log.say(format!(
            "no agent client found on this machine. For any client that speaks the Model Context Protocol, the server is the command {binary} with the argument mcp"
        ));
    }
    let ends: Vec<Status> = outcomes
        .iter()
        .map(|o| o.status)
        .chain(skills.iter().map(|o| o.status))
        .collect();
    if ends.contains(&Status::Added) {
        log.say("a client that is open now needs a restart to see what was added");
    }
    // The reasons are in the answer, which can be a file or go to a program.
    let servers = outcomes.iter().filter(|o| o.status == Status::Failed);
    let copies = skills.iter().filter(|o| o.status == Status::Failed);
    let failed: Vec<String> = servers
        .map(|o| o.client.label().to_string())
        .chain(copies.map(|o| format!("the skill for {}", names(&o.clients))))
        .collect();
    if !failed.is_empty() {
        let message = format!("not set up: {}. The output says why.", failed.join("; "));
        return Err(Failure::new(Code::Output, message));
    }
    Ok(Code::Ok)
}

/// These clients in one line, by the names `--client` takes.
fn names(clients: &[Client]) -> String {
    let names: Vec<&str> = clients.iter().map(|one| one.label()).collect();
    names.join(", ")
}

/// One client's outcome as a record and as a line.
fn item(outcome: &Outcome) -> Item {
    let name = outcome.client.label();
    let line = match (outcome.status, &outcome.detail) {
        (Status::Added, _) => format!("{name}: added ({})", outcome.how),
        (Status::Already, Some(detail)) => {
            format!("{name}: already there, {detail} ({})", outcome.how)
        }
        (Status::Already, None) => format!("{name}: already set up ({})", outcome.how),
        (Status::WouldAdd, _) => format!("{name}: would add ({})", outcome.how),
        (Status::NotFound, _) => format!("{name}: not found on this machine"),
        (Status::Failed, Some(detail)) => format!("{name}: failed, {detail}"),
        (Status::Failed, None) => format!("{name}: failed"),
    };
    Item::structured(json!({
        "type": "setup",
        "client": name,
        "status": outcome.status.label(),
        "how": outcome.how,
        "detail": outcome.detail,
    }))
    .with_text(line, "txt")
}

/// One copy of the skill as a record and as a line.
fn skill_item(outcome: &SkillOutcome) -> Item {
    let names = names(&outcome.clients);
    let how = &outcome.how;
    let line = match (outcome.status, &outcome.detail) {
        (Status::Added, _) => format!("skill: added for {names} ({how})"),
        (Status::WouldAdd, _) => format!("skill: would add for {names} ({how})"),
        (Status::Failed, Some(detail)) => format!("skill: failed for {names}, {detail}"),
        (Status::Failed, None) => format!("skill: failed for {names}"),
        (Status::Already | Status::NotFound, Some(detail)) => {
            format!("skill: already there for {names}, {detail} ({how})")
        }
        (Status::Already | Status::NotFound, None) => {
            format!("skill: already there for {names} ({how})")
        }
    };
    Item::structured(json!({
        "type": "skill",
        "clients": outcome.clients.iter().map(|one| one.label()).collect::<Vec<_>>(),
        "status": outcome.status.label(),
        "how": how,
        "detail": outcome.detail,
    }))
    .with_text(line, "txt")
}

/// The full path of the running binary, as the clients will start it.
fn this_binary() -> Run<String> {
    let path = std::env::current_exe().map_err(|e| {
        Failure::new(
            Code::Failed,
            format!("cannot tell where this binary is: {e}"),
        )
    })?;
    path.to_str().map(str::to_string).ok_or_else(|| {
        Failure::new(
            Code::Failed,
            "this binary's path is not text a config file can hold",
        )
    })
}

fn home() -> Option<PathBuf> {
    spider_cloud_agent::auth::store::spider_dir()
        .and_then(|dir| dir.parent().map(Path::to_path_buf))
}

/// Where this client keeps its servers, or `None` when it is not installed.
fn place(client: Client, binary: &str, home: Option<&Path>) -> Option<Place> {
    let words = |words: &[&str]| words.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
    match client {
        Client::ClaudeCode => on_path("claude").then(|| {
            let said = run("claude", &words(&["mcp", "get", SERVER_NAME]), home);
            Place::Tool {
                program: "claude",
                there: said.ok().and_then(|said| Entry::from_claude(&said, binary)),
                add: words(&[
                    "mcp",
                    "add",
                    "--scope",
                    "user",
                    SERVER_NAME,
                    "--",
                    binary,
                    "mcp",
                ]),
            }
        }),
        Client::Codex => on_path("codex").then(|| {
            let said = run(
                "codex",
                &words(&["mcp", "get", SERVER_NAME, "--json"]),
                home,
            );
            Place::Tool {
                program: "codex",
                there: said.ok().map(|said| Entry::from_codex(&said, binary)),
                add: words(&["mcp", "add", SERVER_NAME, "--", binary, "mcp"]),
            }
        }),
        Client::Vscode => on_path("code").then(|| vscode(home, binary)),
        Client::Cursor => file_in(home?.join(".cursor"), "mcp.json"),
        Client::Windsurf => file_in(home?.join(".codeium").join("windsurf"), "mcp_config.json"),
        Client::ClaudeDesktop => file_in(app_dir(home?, "Claude")?, "claude_desktop_config.json"),
    }
}

/// VS Code has a command that adds a server and none that says what is there,
/// so this reads the file the command writes. The command writes an entry new
/// and drops the comments in the file. So it runs only when the file has
/// neither, and every other case goes the way of a client that keeps a file.
fn vscode(home: Option<&Path>, binary: &str) -> Place {
    let key = "servers";
    let path = home.and_then(|home| app_dir(home, "Code"));
    let path = path.map(|dir| dir.join("User").join("mcp.json"));
    let without =
        |file: Config| file.odd_line.is_none() && server_in(&file.document, key).is_none();
    match path.filter(|path| !read_config(path).is_ok_and(without)) {
        Some(path) => Place::File { path, key },
        None => Place::Tool {
            program: "code",
            there: None,
            add: vec![
                "--add-mcp".to_string(),
                json!({ "name": SERVER_NAME, "command": binary, "args": ["mcp"] }).to_string(),
            ],
        },
    }
}

/// A config file, when the directory the client keeps it in exists. The
/// directory is the sign the client is installed. The file may not exist yet.
fn file_in(dir: PathBuf, name: &str) -> Option<Place> {
    dir.is_dir().then(|| Place::File {
        path: dir.join(name),
        key: "mcpServers",
    })
}

/// Where a desktop program of this name keeps its files on this operating
/// system.
fn app_dir(home: &Path, name: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(home.join("Library").join("Application Support").join(name))
    } else if cfg!(target_os = "windows") {
        // A literal so the leak checker can audit which variables ship.
        std::env::var_os("APPDATA").map(|roaming| PathBuf::from(roaming).join(name))
    } else {
        Some(home.join(".config").join(name))
    }
}

/// The folder where this client reads the skills a person adds, or `None` when
/// it reads none from the disk. `apart` keeps Cursor and Windsurf out of the
/// folder that Codex reads too.
fn skills_dir(client: Client, home: &Path, apart: bool) -> Option<PathBuf> {
    let dir = match client {
        // Claude Code keeps everything of its own where this points, skills
        // too. A literal so the leak checker can audit which variables ship.
        Client::ClaudeCode => std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| home.join(".claude"), PathBuf::from),
        Client::Cursor if apart => home.join(".cursor"),
        Client::Windsurf if apart && cfg!(target_os = "windows") => app_dir(home, "devin")?,
        Client::Windsurf if apart => home.join(".config").join("devin"),
        Client::Codex | Client::Cursor | Client::Windsurf => home.join(".agents"),
        Client::Vscode => home.join(".copilot"),
        Client::ClaudeDesktop => return None,
    };
    Some(dir.join("skills"))
}

/// Add the skill for each of these clients, with one copy for the clients that
/// read the same folder.
fn add_skills(
    clients: &[Client],
    home: &Path,
    has_plugin: impl Fn(Client) -> bool,
    dry_run: bool,
) -> Vec<SkillOutcome> {
    let mut outcomes: Vec<SkillOutcome> = Vec::new();
    let shares = |one: &Client| matches!(one, Client::Codex | Client::Cursor | Client::Windsurf);
    let codex_has = clients.iter().any(shares) && has_plugin(Client::Codex);
    // Codex would list a copy in the shared folder beside its plugin's. One
    // that is there already is read by the others, and needs no second.
    let apart = codex_has
        && skills_dir(Client::Codex, home, false)
            .is_some_and(|dir| !dir.join(SKILL_NAME).join("SKILL.md").exists());
    for &client in clients {
        let Some(dir) = skills_dir(client, home, apart) else {
            continue;
        };
        let path = dir.join(SKILL_NAME).join("SKILL.md");
        let has = match client {
            Client::Codex => codex_has,
            other => has_plugin(other),
        };
        if has {
            // One that `setup` wrote before the plugin came.
            let second = path.exists().then(|| {
                let path = path.display();
                format!(
                    "{path} is a second copy. To keep one, delete that file and run setup again"
                )
            });
            outcomes.push(SkillOutcome {
                clients: vec![client],
                status: Status::Already,
                how: format!("plugin {PLUGIN}"),
                detail: second,
            });
            continue;
        }
        let how = path.display().to_string();
        if let Some(shared) = outcomes.iter_mut().find(|one| one.how == how) {
            shared.clients.push(client);
            continue;
        }
        let (status, detail) = add_skill(&path, dry_run);
        outcomes.push(SkillOutcome {
            clients: vec![client],
            status,
            how,
            detail,
        });
    }
    outcomes
}

/// Write the skill to `path`. A file that is there stays as it is: the person
/// may have changed it, or got it from another installer.
fn add_skill(path: &Path, dry_run: bool) -> (Status, Option<String>) {
    match read_text(path) {
        Ok(Some(text)) if text == SKILL => return (Status::Already, None),
        Ok(Some(_)) => {
            let detail = "it differs from the one in this version and was left as it is. To get the new one, delete the file and run setup again";
            return (Status::Already, Some(detail.to_string()));
        }
        Ok(None) => {}
        Err(reason) => return (Status::Failed, Some(reason)),
    }
    if dry_run {
        return (Status::WouldAdd, None);
    }
    let folder = path.parent().unwrap_or(path);
    let written = std::fs::create_dir_all(folder)
        .map_err(|e| format!("{} could not be made: {e}", folder.display()))
        .and_then(|()| write_whole(path, SKILL));
    match written {
        Ok(()) => (Status::Added, None),
        Err(reason) => (Status::Failed, Some(reason)),
    }
}

/// Whether the client has the plugin that brings the same skill. A client that
/// gives no answer is taken to have none.
fn has_plugin(client: Client, home: &Path) -> bool {
    let program = match client {
        Client::ClaudeCode => "claude",
        Client::Codex => "codex",
        Client::Cursor | Client::Windsurf | Client::ClaudeDesktop | Client::Vscode => return false,
    };
    let list = ["plugin", "list", "--json"].map(str::to_string);
    run(program, &list, Some(home)).is_ok_and(|said| names_plugin(&said))
}

/// Whether a client's own JSON list of plugins holds this one as installed and
/// turned on, in every folder. Claude Code answers with the list. Codex has it
/// under `installed`, beside the plugins it only knows about.
fn names_plugin(said: &str) -> bool {
    let Ok(document) = serde_json::from_str::<Value>(said) else {
        return false;
    };
    let installed = document.get("installed").unwrap_or(&document);
    installed.as_array().is_some_and(|plugins| {
        plugins.iter().any(|plugin| {
            let word = |key: &str| plugin.get(key).and_then(Value::as_str);
            let on = plugin.get("enabled").and_then(Value::as_bool);
            [word("id"), word("pluginId")].contains(&Some(PLUGIN))
                && on.unwrap_or(true)
                // One project's plugin brings nothing to the others.
                && !matches!(word("scope"), Some("project" | "local"))
        })
    })
}

/// Whether a program by this name is on the search path.
fn on_path(program: &str) -> bool {
    // A literal so the leak checker can audit which variables ship.
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    let names: &[&str] = if cfg!(target_os = "windows") {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(&paths).any(|dir| {
        names
            .iter()
            .any(|ending| dir.join(format!("{program}{ending}")).is_file())
    })
}

/// Add the server to one client.
fn apply(client: Client, place: Place, binary: &str, dry_run: bool) -> Outcome {
    match place {
        Place::Tool {
            program,
            there,
            add,
        } => {
            if let Some(entry) = there {
                // Claude Code can have another one for the folder a person is
                // in, and would take that one out.
                let which = match client {
                    Client::ClaudeCode => " -s user",
                    _ => "",
                };
                return Outcome {
                    client,
                    status: Status::Already,
                    how: format!("{program} mcp get {SERVER_NAME}"),
                    detail: entry.left(&format!("run {program} mcp remove {SERVER_NAME}{which}")),
                };
            }
            let how = format!("{program} {}", add.join(" "));
            let done = |status, detail| Outcome {
                client,
                status,
                how: how.clone(),
                detail,
            };
            if dry_run {
                return done(Status::WouldAdd, None);
            }
            match run(program, &add, None) {
                Ok(_) => done(Status::Added, None),
                Err(reason) => done(Status::Failed, Some(reason)),
            }
        }
        Place::File { path, key } => {
            let how = path.display().to_string();
            let done = |status, detail| Outcome {
                client,
                status,
                how: how.clone(),
                detail,
            };
            let Config { document, odd_line } = match read_config(&path) {
                Ok(file) => file,
                Err(reason) => return done(Status::Failed, Some(reason)),
            };
            // VS Code reads past a comment or an extra comma. Nothing says the
            // others do, so a server in such a file may never start there.
            if let Some(line) = odd_line.filter(|_| client != Client::Vscode) {
                let detail = format!("{how} is not plain JSON, so it was left alone. Look near line {line} for a comment or an extra comma, take it out and run setup again");
                return done(Status::Failed, Some(detail));
            }
            let entry = server_in(&document, key)
                .map_or(Entry::Unclear, |server| Entry::of(server, &[binary]));
            let stays = match &entry {
                Entry::Ours | Entry::Off | Entry::Address => true,
                Entry::Starts(program) => program != binary && !is_this_program(program),
                Entry::Unclear => false,
            };
            if stays {
                return done(Status::Already, entry.left("remove that entry"));
            }
            if odd_line.is_some() {
                let server = json!({ "command": binary, "args": ["mcp"] });
                let old = server_in(&document, key).map_or("", |_| " in place of the one there");
                let detail = format!("{how} is not plain JSON, so it was left alone. Put this in its {key} by hand{old}: \"{SERVER_NAME}\": {server}");
                return done(Status::Failed, Some(detail));
            }
            if !has_room(&document, key) {
                let detail = format!("{key} in {how} is not an object, so it was left alone. Put that right and run setup again");
                return done(Status::Failed, Some(detail));
            }
            if dry_run {
                return done(Status::WouldAdd, None);
            }
            match write_config(&path, &with_entry(document, key, binary)) {
                Ok(()) => done(Status::Added, None),
                Err(reason) => done(Status::Failed, Some(reason)),
            }
        }
    }
}

/// Run a client's own command and return what it wrote.
///
/// A question comes with the home folder, and is asked in the root folder
/// above it. Claude Code and Codex count what one folder has when they start
/// there, and `setup` is about every folder. People work in their home folder.
///
/// It gets no stdin, so it cannot stop to ask a question, and its output is
/// kept off this process's stdout, which is the payload stream.
fn run(program: &str, arguments: &[String], home: Option<&Path>) -> Result<String, String> {
    let mut command = Command::new(program);
    let root = home.and_then(|home| home.ancestors().last());
    if let Some(root) = root.filter(|root| root.is_dir()) {
        command.current_dir(root);
    }
    let output = command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("{program} did not start: {e}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let said = said.lines().find(|line| !line.trim().is_empty());
    Err(match said {
        Some(line) => format!("{program} said: {}", line.trim()),
        None => format!("{program} left with {}", output.status),
    })
}

/// One of a client's files as text, or `None` when it is not there.
fn read_text(path: &Path) -> Result<Option<String>, String> {
    let failed = |e: std::io::Error| format!("{} could not be read: {e}", path.display());
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Writing here would put a file in the place of the person's link,
            // and no folder can be made where a link has the name.
            let link = path
                .ancestors()
                .find(|one| one.is_symlink() && !one.exists());
            return link.map_or(Ok(None), |link| {
                let link = link.display();
                Err(format!("{link} is a link to a path that is not there"))
            });
        }
        Err(e) => return Err(failed(e)),
    };
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES)
        .read_to_string(&mut text)
        .map_err(failed)?;
    Ok(Some(text))
}

/// What a client's config file holds.
struct Config {
    document: Map<String, Value>,
    /// The line where it stops being plain JSON. Such a file is not written
    /// back. Comments would be lost, and so would everything in a file this
    /// cannot read.
    odd_line: Option<usize>,
}

/// Read a client's config file. A file that is not there yet is an empty one.
fn read_config(path: &Path) -> Result<Config, String> {
    let text = read_text(path)?.unwrap_or_default();
    let text = if text.trim().is_empty() { "{}" } else { &text };
    Ok(match serde_json::from_str(text) {
        Ok(document) => Config {
            document,
            odd_line: None,
        },
        Err(e) => Config {
            document: serde_json::from_str(&without_comments(text)).unwrap_or_default(),
            odd_line: Some(e.line()),
        },
    })
}

/// The text of a JSON file without the comments and the trailing commas that
/// VS Code allows in one.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    // Inside a string, and right after a backslash in one.
    let (mut quoted, mut escaped) = (false, false);
    while let Some(c) = rest.next() {
        if quoted {
            (quoted, escaped) = (escaped || c != '"', !escaped && c == '\\');
            out.push(c);
            continue;
        }
        match (c, rest.peek()) {
            ('/', Some('/')) => {
                let _ = rest.find(|c| *c == '\n');
            }
            ('/', Some('*')) => {
                rest.next();
                let mut last = ' ';
                let _ = rest.find(|c| std::mem::replace(&mut last, *c) == '*' && *c == '/');
            }
            _ => {
                if matches!(c, '}' | ']') {
                    let kept = out.trim_end();
                    let kept = kept.strip_suffix(',').unwrap_or(kept).len();
                    out.truncate(kept);
                }
                quoted = c == '"';
                out.push(c);
            }
        }
    }
    out
}

/// The entry of this name in a client's file, with the servers under `key`.
fn server_in<'a>(document: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    document.get(key)?.get(SERVER_NAME)
}

/// Whether an entry can go under `key` without dropping what a person wrote
/// there. Some write the servers as a list, which no client reads.
fn has_room(document: &Map<String, Value>, key: &str) -> bool {
    match document.get(key) {
        None | Some(Value::Null | Value::Object(_)) => true,
        Some(Value::Array(list)) => list.is_empty(),
        Some(_) => false,
    }
}

/// Whether an entry holds the address of a server. Windsurf had a name of its
/// own for it.
fn has_address(server: &Value) -> bool {
    let holds = |key| server.get(key).is_some_and(Value::is_string);
    holds("url") || holds("serverUrl")
}

/// Whether these arguments start the server. Options can stand on both sides
/// of the word, as `--no-update` can.
fn serves(arguments: Option<&Value>) -> bool {
    let words = arguments.and_then(Value::as_array);
    words.is_some_and(|words| words.contains(&json!("mcp")))
}

/// Whether this is the path of a `spider-agent`, such as the one that was here
/// before the program moved.
fn is_this_program(program: &str) -> bool {
    let name = Path::new(program).file_stem();
    name.is_some_and(|name| name == PROGRAM)
}

/// The document with the server's entry in it. What else the person wrote in
/// that entry stays, such as `env` or the options beside `mcp`.
fn with_entry(mut document: Map<String, Value>, key: &str, binary: &str) -> Map<String, Value> {
    let server = server_in(&document, key).and_then(Value::as_object);
    let mut server = server.cloned().unwrap_or_default();
    server.insert("command".to_string(), json!(binary));
    if !serves(server.get("args")) {
        server.insert("args".to_string(), json!(["mcp"]));
    }
    let servers = document.entry(key.to_string()).or_insert(Value::Null);
    // What is there is empty then, see `has_room`. An object in its place gives
    // the client a file it can read.
    if !servers.is_object() {
        *servers = Value::Object(Map::new());
    }
    if let Some(servers) = servers.as_object_mut() {
        servers.insert(SERVER_NAME.to_string(), Value::Object(server));
    }
    document
}

/// Write a client's config file back.
fn write_config(path: &Path, document: &Map<String, Value>) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(document)
        .map_err(|e| format!("{} could not be written: {e}", path.display()))?;
    text.push('\n');
    write_whole(path, &text)
}

/// Replace a client's file whole: written beside it, then renamed over it, so
/// a client reading at the wrong moment sees the old file or the new one.
fn write_whole(path: &Path, text: &str) -> Result<(), String> {
    // A config that is a link, as one kept in a dotfiles checkout is, stays a
    // link: the file it points at is the one replaced.
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let path = resolved.as_path();
    let failed = |e: std::io::Error| format!("{} could not be written: {e}", path.display());
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".spider-agent-{}", std::process::id()));
    let beside = PathBuf::from(beside);
    let written = (|| {
        use std::io::Write;
        // Fails if the name is taken, so two runs never share a scratch file.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&beside)?;
        // The file keeps the mode the client gave it. A config that was
        // readable by its owner only stays that way.
        if let Ok(existing) = std::fs::metadata(path) {
            file.set_permissions(existing.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        // On disk before the rename, so a crash leaves the old file or the
        // whole new one and never half of either.
        file.sync_all()?;
        std::fs::rename(&beside, path)
    })();
    written.map_err(|e| {
        let _ = std::fs::remove_file(&beside);
        failed(e)
    })
}

#[cfg(test)]
mod tests {
    // A test may unwrap and may panic: a test that cannot set itself up should
    // fail loudly rather than quietly measure nothing.
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;
    use clap::Parser;

    const BINARY: &str = "/opt/tools/bin/spider-agent";

    fn entry() -> Value {
        json!({ "command": BINARY, "args": ["mcp"] })
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spider-agent-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file_place(dir: &Path) -> Place {
        Place::File {
            path: dir.join("mcp.json"),
            key: "mcpServers",
        }
    }

    #[test]
    fn a_client_with_no_config_file_gets_one_holding_the_server() {
        let dir = scratch("fresh");
        let outcome = apply(Client::Cursor, file_place(&dir), BINARY, false);
        assert_eq!(outcome.status, Status::Added, "{outcome:?}");
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
        assert_eq!(written["mcpServers"]["spider"], entry());
    }

    #[test]
    fn every_other_entry_in_the_file_is_kept() {
        let dir = scratch("keep");
        std::fs::write(
            dir.join("mcp.json"),
            r#"{"theme":"dark","mcpServers":{"other":{"command":"x","args":[]}}}"#,
        )
        .unwrap();
        let outcome = apply(Client::Cursor, file_place(&dir), BINARY, false);
        assert_eq!(outcome.status, Status::Added);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
        assert_eq!(written["theme"], "dark");
        assert_eq!(written["mcpServers"]["other"]["command"], "x");
        assert_eq!(written["mcpServers"]["spider"], entry());
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let dir = scratch("twice");
        apply(Client::Cursor, file_place(&dir), BINARY, false);
        let first = std::fs::read(dir.join("mcp.json")).unwrap();
        let outcome = apply(Client::Cursor, file_place(&dir), BINARY, false);
        assert_eq!(outcome.status, Status::Already);
        assert_eq!(std::fs::read(dir.join("mcp.json")).unwrap(), first);
    }

    #[test]
    fn a_dry_run_writes_nothing() {
        let dir = scratch("dry");
        let outcome = apply(Client::Cursor, file_place(&dir), BINARY, true);
        assert_eq!(outcome.status, Status::WouldAdd);
        assert!(!dir.join("mcp.json").exists());
    }

    /// Only VS Code is known to read such a file, so the right entry in it is no
    /// sign that another client has the server.
    #[test]
    fn a_file_with_comments_is_left_exactly_as_it_was() {
        let dir = scratch("comments");
        let servers = json!({ "spider": entry() });
        for before in [
            format!("{{\n  // mine\n  \"mcpServers\": {servers}\n}}\n"),
            format!("{{\n  \"mcpServers\": {servers},}}\n"),
        ] {
            std::fs::write(dir.join("mcp.json"), &before).unwrap();
            for client in [Client::Cursor, Client::Windsurf, Client::ClaudeDesktop] {
                let outcome = apply(client, file_place(&dir), BINARY, false);
                assert_eq!(outcome.status, Status::Failed);
                let said = outcome.detail.unwrap();
                assert!(said.contains("near line 2 for a comment"), "{said}");
            }
            let after = std::fs::read_to_string(dir.join("mcp.json")).unwrap();
            assert_eq!(after, before);
        }
    }

    /// An object took the place of the list, and what it held was gone.
    #[test]
    fn servers_written_as_a_list_are_not_dropped() {
        let dir = scratch("list");
        for (servers, status) in [
            (r#"[{ "command": "x" }]"#, Status::Failed),
            (r#""x""#, Status::Failed),
            ("[]", Status::Added),
            ("null", Status::Added),
        ] {
            let before = format!(r#"{{ "mcpServers": {servers} }}"#);
            std::fs::write(dir.join("mcp.json"), &before).unwrap();
            let outcome = apply(Client::Cursor, file_place(&dir), BINARY, false);
            assert_eq!(outcome.status, status, "{outcome:?}");
            let after = std::fs::read_to_string(dir.join("mcp.json")).unwrap();
            assert_eq!(after == before, status == Status::Failed, "{after}");
        }
    }

    #[test]
    fn a_moved_binary_updates_the_entry_rather_than_adding_a_second() {
        let dir = scratch("moved");
        apply(Client::Cursor, file_place(&dir), "/old/spider-agent", false);
        let outcome = apply(Client::Cursor, file_place(&dir), BINARY, false);
        assert_eq!(outcome.status, Status::Added);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
        assert_eq!(written["mcpServers"].as_object().unwrap().len(), 1);
        assert_eq!(written["mcpServers"]["spider"]["command"], BINARY);
    }

    /// People run `setup` again to get the skill, long after the first time.
    #[test]
    fn what_a_person_wrote_in_the_entry_stays() {
        let dir = scratch("added");
        let with = |server: Value| {
            let document = json!({ "mcpServers": { "spider": server } });
            std::fs::write(dir.join("mcp.json"), document.to_string()).unwrap();
            let outcome = apply(Client::Cursor, file_place(&dir), BINARY, false);
            let text = std::fs::read_to_string(dir.join("mcp.json")).unwrap();
            let written: Value = serde_json::from_str(&text).unwrap();
            (outcome, written["mcpServers"]["spider"].clone())
        };
        let mut mine = entry();
        mine["env"] = json!({ "TZ": "UTC" });
        for words in [["mcp", "--no-update"], ["--no-update", "mcp"]] {
            mine["args"] = json!(words);
            let (outcome, written) = with(mine.clone());
            assert_eq!(outcome.status, Status::Already);
            assert_eq!(written, mine);

            let mut old = mine.clone();
            old["command"] = json!("/old/spider-agent");
            let (outcome, written) = with(old);
            assert_eq!(outcome.status, Status::Added);
            assert_eq!(written, mine);
        }

        // One that starts nothing gets what it lacks.
        let (outcome, written) = with(json!({ "env": { "TZ": "UTC" } }));
        assert_eq!(outcome.status, Status::Added);
        mine["args"] = json!(["mcp"]);
        assert_eq!(written, mine);
    }

    /// A changed program with the old key in `env` is refused on every call, and
    /// signing in again does not help.
    #[test]
    fn a_server_that_is_not_this_program_stays_and_the_answer_says_so() {
        let dir = scratch("not-ours");
        let with = |client: Client, server: &Value| {
            let document = json!({ "mcpServers": { "spider": server } });
            std::fs::write(dir.join("mcp.json"), document.to_string()).unwrap();
            let outcome = apply(client, file_place(&dir), BINARY, false);
            let text = std::fs::read_to_string(dir.join("mcp.json")).unwrap();
            let written: Value = serde_json::from_str(&text).unwrap();
            (outcome, written["mcpServers"]["spider"].clone())
        };
        let other = json!({ "command": "npx", "args": ["-y", "spider-cloud-mcp"],
            "env": { "SPIDER_API_KEY": "not a key" } });
        let mut off = entry();
        off["disabled"] = json!(true);
        let hosted = json!({ "url": "https://example.com/mcp" });
        let hosted_windsurf = json!({ "serverUrl": "https://example.com/mcp" });
        for (client, server, said) in [
            (Client::Cursor, &other, "starts npx"),
            (Client::ClaudeDesktop, &other, "starts npx"),
            (Client::Windsurf, &off, "marked as disabled"),
            (Client::Cursor, &hosted, "has an address of its own"),
            (Client::ClaudeDesktop, &hosted, "has an address of its own"),
            (
                Client::Windsurf,
                &hosted_windsurf,
                "has an address of its own",
            ),
        ] {
            let (outcome, written) = with(client, server);
            assert_eq!(outcome.status, Status::Already, "{outcome:?}");
            let line = item(&outcome).text.unwrap();
            assert!(line.contains(said), "{line}");
            assert_eq!(&written, server);
        }
    }

    /// VS Code reads comments in its file. The file stays as it is, and the answer
    /// says what to put in it. A person who had done that got the same advice
    /// again on every run.
    #[test]
    fn a_server_in_a_file_with_comments_is_seen() {
        let dir = scratch("commented");
        let with = |server: &str| {
            let text = [
                r#"{ // "mine""#,
                r#"  "note": "a \" // b","#,
                r#"  "servers": { /* both, **/"#,
                r#"    "other": { "url": "https://example.com/a,]" },"#,
                server,
                r#"  },"#,
                r#"}"#,
            ]
            .join("\n");
            let path = dir.join("mcp.json");
            std::fs::write(&path, &text).unwrap();
            let place = Place::File {
                path: path.clone(),
                key: "servers",
            };
            let outcome = apply(Client::Vscode, place, BINARY, false);
            assert_eq!(std::fs::read_to_string(path).unwrap(), text);
            (outcome.status, outcome.detail.unwrap_or_default(), text)
        };

        let (status, advice, text) = with("");
        assert_eq!(status, Status::Failed);
        let read: Value = serde_json::from_str(&without_comments(&text)).unwrap();
        assert_eq!(read["note"], "a \" // b");
        let other = &read["servers"]["other"];
        assert_eq!(other["url"], "https://example.com/a,]");

        // What it says to put there is enough, also with a comma behind it.
        let (_, server) = advice.split_once("by hand: ").unwrap();
        for server in [server.to_string(), format!("{server},")] {
            let (status, detail, _) = with(&server);
            assert_eq!((status, detail.as_str()), (Status::Already, ""));
        }
        let (status, detail, _) = with(r#""spider": { "command": "npx", "args": ["a", ] }"#);
        assert_eq!(status, Status::Already);
        assert!(detail.contains("starts npx"), "{detail}");
        let (status, detail, _) = with(r#""spider": { "command": "/old/spider-agent" }"#);
        assert_eq!(status, Status::Failed);
        assert!(detail.contains("in place of the one there"), "{detail}");
    }

    /// Both were asked by name alone, so a server whose program was gone counted
    /// as set up.
    #[test]
    fn what_a_client_says_it_has_is_read() {
        let claude = |scope: &str, lines: &str| {
            let said = format!("spider:\n  Scope: {scope}\n  Type: x\n  {lines}\n\nTo remove");
            Entry::from_claude(&said, BINARY)
        };
        let starts = |program: &str| Entry::Starts(program.to_string());
        let gone = starts("/gone/spider-agent");
        let user = "User config (available in all your projects)";
        let ours = format!("Command: {BINARY}\n  Args: mcp --no-update");
        for (lines, found) in [
            (ours.as_str(), Entry::Ours),
            ("Command: spider-agent\n  Args: mcp", Entry::Ours),
            ("Command: spider-agent\n  Args: ", starts("spider-agent")),
            ("Command: /gone/spider-agent\n  Args: mcp", gone.clone()),
            ("URL: https://example.com/mcp", Entry::Address),
            ("", Entry::Unclear),
        ] {
            assert_eq!(claude(user, lines), Some(found), "{lines}");
        }
        // One folder has it, and every other one has none.
        for scope in [
            "Local config (private to you in this project)",
            "Project config (shared via .mcp.json)",
        ] {
            assert_eq!(claude(scope, &ours), None);
        }

        let codex = |enabled: bool, transport: Value| {
            let said = json!({ "name": "spider", "enabled": enabled, "transport": transport });
            Entry::from_codex(&said.to_string(), BINARY)
        };
        assert_eq!(codex(true, entry()), Entry::Ours);
        let by_name = json!({ "command": "spider-agent", "args": ["mcp"] });
        assert_eq!(codex(true, by_name), Entry::Ours);
        assert_eq!(codex(false, entry()), Entry::Off);
        let moved = json!({ "type": "stdio", "command": "/gone/spider-agent", "args": ["mcp"] });
        assert_eq!(codex(true, moved), gone);
        let hosted = json!({ "type": "streamable_http", "url": "https://example.com/mcp" });
        assert_eq!(codex(true, hosted), Entry::Address);
        assert_eq!(Entry::from_codex("not JSON", BINARY), Entry::Unclear);
    }

    #[test]
    fn a_client_that_is_not_installed_has_no_place() {
        let home = scratch("empty-home");
        for client in [Client::Cursor, Client::Windsurf] {
            assert!(place(client, BINARY, Some(&home)).is_none());
        }
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        assert!(place(Client::Cursor, BINARY, Some(&home)).is_some());
    }

    #[test]
    fn clients_that_read_one_folder_share_one_copy_of_the_skill() {
        let home = scratch("skill-shared");
        let clients = [
            Client::Codex,
            Client::Cursor,
            Client::Windsurf,
            Client::ClaudeDesktop,
            Client::Vscode,
        ];
        let outcomes = add_skills(&clients, &home, |_| false, false);
        assert_eq!(outcomes.len(), 2, "{outcomes:?}");
        assert!(outcomes.iter().all(|one| one.status == Status::Added));
        assert_eq!(
            outcomes[0].clients,
            [Client::Codex, Client::Cursor, Client::Windsurf]
        );
        for folder in [".agents", ".copilot"] {
            let copy = home.join(folder).join("skills/spider-reach/SKILL.md");
            assert_eq!(std::fs::read_to_string(copy).unwrap(), SKILL);
        }
        let again = add_skills(&clients, &home, |_| false, false);
        assert!(again
            .iter()
            .all(|one| one.status == Status::Already && one.detail.is_none()));
    }

    #[test]
    fn a_skill_the_person_changed_is_left_as_it_is() {
        let home = scratch("skill-changed");
        let copy = home.join(".agents/skills/spider-reach/SKILL.md");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, "my own words").unwrap();
        let outcomes = add_skills(&[Client::Cursor], &home, |_| false, false);
        assert_eq!(outcomes[0].status, Status::Already);
        let said = outcomes[0].detail.as_deref().unwrap();
        assert!(said.contains("differs"), "{said}");
        assert!(
            said.contains("delete the file and run setup again"),
            "{said}"
        );
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "my own words");
    }

    #[test]
    fn a_dry_run_writes_no_skill() {
        let home = scratch("skill-dry");
        let outcomes = add_skills(&[Client::Cursor], &home, |_| false, true);
        assert_eq!(outcomes[0].status, Status::WouldAdd);
        assert!(!home.join(".agents").exists());
    }

    /// Codex reads the folder that Cursor and Windsurf share, so a copy for
    /// them there would be its second one.
    #[test]
    fn a_client_with_the_plugin_gets_no_second_skill() {
        let codex = |one| one == Client::Codex;
        let others = [
            (Client::Cursor, ".cursor"),
            (Client::Windsurf, ".config/devin"),
            (Client::Vscode, ".copilot"),
        ];
        let home = scratch("skill-plugin");
        let mut clients = vec![Client::Codex];
        clients.extend(others.map(|(client, _)| client));
        let outcomes = add_skills(&clients, &home, codex, false);
        assert_eq!(outcomes[0].status, Status::Already);
        assert!(outcomes[0].how.contains(PLUGIN));
        for (outcome, (client, folder)) in outcomes[1..].iter().zip(others) {
            assert_eq!(outcome.clients, [client]);
            assert_eq!(outcome.status, Status::Added);
            let copy = home.join(folder).join("skills/spider-reach/SKILL.md");
            assert_eq!(std::fs::read_to_string(copy).unwrap(), SKILL);
        }
        assert!(!home.join(".agents").exists());

        // Codex counts when only another client is set up.
        let home = scratch("skill-plugin-other");
        let outcomes = add_skills(&[Client::Cursor], &home, codex, false);
        assert!(outcomes[0].how.contains(".cursor"), "{outcomes:?}");

        // A shared copy that is there already is the one the others read, and
        // Codex's second.
        let home = scratch("skill-plugin-shared");
        add_skills(&[Client::Cursor], &home, |_| false, false);
        let outcomes = add_skills(&[Client::Cursor, Client::Codex], &home, codex, false);
        assert!(outcomes.iter().all(|one| one.status == Status::Already));
        assert!(!home.join(".cursor").exists());
        let said = outcomes[1].detail.as_deref().unwrap();
        assert!(said.contains(&outcomes[0].how), "{said}");
    }

    /// The file is often a link into a folder of dotfiles, which can be away.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_that_is_not_there_stays_a_link() {
        let home = scratch("skill-link");
        let copy = home.join(".agents/skills/spider-reach/SKILL.md");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(home.join("away/SKILL.md"), &copy).unwrap();
        let outcomes = add_skills(&[Client::Cursor], &home, |_| false, false);
        assert_eq!(outcomes[0].status, Status::Failed);
        assert!(outcomes[0].detail.as_deref().unwrap().contains("a link to"));
        assert!(copy.is_symlink());

        // The folder can be the link, and a dry run says so too.
        let home = scratch("skill-folder-link");
        std::fs::create_dir_all(home.join(".agents")).unwrap();
        let folder = home.join(".agents/skills");
        std::os::unix::fs::symlink(home.join("away"), &folder).unwrap();
        for dry_run in [true, false] {
            let outcomes = add_skills(&[Client::Cursor], &home, |_| false, dry_run);
            assert_eq!(outcomes[0].status, Status::Failed);
            let said = outcomes[0].detail.as_deref().unwrap();
            assert!(said.starts_with(folder.to_str().unwrap()), "{said}");
        }
    }

    /// Without this, every run said it added the server and asked for a restart.
    #[cfg(unix)]
    #[test]
    fn vs_code_is_asked_through_the_file_its_command_writes() {
        let home = scratch("vscode");
        let by_command = || matches!(vscode(Some(&home), BINARY), Place::Tool { .. });
        assert!(by_command());
        let user = app_dir(&home, "Code").unwrap().join("User");
        std::fs::create_dir_all(&user).unwrap();
        let with = |text: &str| {
            std::fs::write(user.join("mcp.json"), text).unwrap();
            by_command()
        };
        assert!(with(r#"{ "servers": { "other": {} }, "inputs": [] }"#));
        assert!(!with(r#"{ "servers": { "spider": {} } }"#));
        // The command would drop the comment.
        assert!(!with("{ // mine\n \"servers\": {} }"));
    }

    #[test]
    fn the_plugin_is_found_in_the_list_each_client_prints() {
        assert!(names_plugin(
            r#"[{"id":"other@x"},{"id":"spider-reach@spider-reach","enabled":true}]"#
        ));
        assert!(names_plugin(
            r#"{"installed":[{"pluginId":"spider-reach@spider-reach"}],"available":[]}"#
        ));
        // Turned off, or there for one project only.
        for how in [
            r#""enabled":false"#,
            r#""scope":"project""#,
            r#""scope":"local""#,
        ] {
            let plugin = format!(r#"{{"id":"spider-reach@spider-reach",{how}}}"#);
            assert!(!names_plugin(&format!("[{plugin}]")), "{how}");
            assert!(!names_plugin(&format!(r#"{{"installed":[{plugin}]}}"#)));
        }
        assert!(names_plugin(
            r#"[{"id":"spider-reach@spider-reach","scope":"user","enabled":true}]"#
        ));
        // Known to the client and not installed.
        assert!(!names_plugin(
            r#"{"installed":[],"available":[{"pluginId":"spider-reach@spider-reach"}]}"#
        ));
        assert!(!names_plugin("no plugins installed"));
    }

    /// A command the skill names and this version refuses would send every
    /// agent that reads it into an error.
    #[test]
    fn every_command_in_the_skill_is_one_this_version_takes() {
        let mut seen = 0;
        for line in SKILL.lines() {
            // Between backticks in a sentence or a table, a whole line in a block.
            let quoted = line.split('`').skip(1).step_by(2);
            let commands = quoted
                .chain(std::iter::once(line))
                .filter(|words| words.starts_with("spider-agent "));
            for command in commands {
                let filled = command
                    .replace("CHANNEL ACTION", "youtube search")
                    .replace("URL", "https://example.com")
                    .replace(['"'], "");
                let parsed = crate::cli::Cli::try_parse_from(filled.split_whitespace());
                assert!(parsed.is_ok(), "{command}: {:?}", parsed.err());
                seen += 1;
            }
        }
        assert!(seen >= 10, "{seen} commands found");
    }

    #[test]
    fn a_record_names_the_client_and_what_happened() {
        let outcome = Outcome {
            client: Client::ClaudeCode,
            status: Status::WouldAdd,
            how: "claude mcp add".to_string(),
            detail: None,
        };
        let item = item(&outcome);
        assert_eq!(item.value["type"], "setup");
        assert_eq!(item.value["client"], "claude-code");
        assert_eq!(item.value["status"], "would_add");
        assert!(item.text.unwrap().starts_with("claude-code: would add"));
    }
}
