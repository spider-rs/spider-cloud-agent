//! The table of sites in the Spider Reach README, written from `reach`'s own table.
//!
//! The program and the README read one file, so neither can name a site that the
//! other does not know.

use std::path::Path;

use serde_json::Value;

const CHANNELS: &str = include_str!("../../spider-agent-cli/src/channels.json");
const START: &str = "<!-- channels:start -->";
const END: &str = "<!-- channels:end -->";

/// Channels whose name is not their word with a capital.
const NAMES: &[(&str, &str)] = &[
    ("apple", "Apple's docs"),
    ("appstore", "App Store"),
    ("boss", "BOSS Zhipin"),
    ("crates", "crates.io"),
    ("github", "GitHub"),
    ("gitlab", "GitLab"),
    ("googledocs", "Google Docs"),
    ("hackernews", "Hacker News"),
    ("linkedin", "LinkedIn"),
    ("npm", "npm"),
    ("pypi", "PyPI"),
    ("stackoverflow", "Stack Overflow"),
    ("tiktok", "TikTok"),
    ("v2ex", "V2EX"),
    ("youtube", "YouTube"),
];

/// Write the table into a README, or with `--check` say whether it is current.
pub fn run(args: &[String]) -> Result<bool, String> {
    let check = args.iter().any(|one| one == "--check");
    let files: Vec<&String> = args.iter().filter(|one| *one != "--check").collect();
    let [file] = files.as_slice() else {
        return Err("name one README, and --check to change nothing".to_string());
    };
    let path = Path::new(file.as_str());
    let old = std::fs::read_to_string(path).map_err(|error| format!("{file}: {error}"))?;
    let new = placed(&old, &table(CHANNELS)?)?;
    if new == old {
        println!("{file}: the table is current");
        return Ok(true);
    }
    if check {
        println!("{file}: the table is out of date");
        return Ok(false);
    }
    std::fs::write(path, new).map_err(|error| format!("{file}: {error}"))?;
    println!("{file}: wrote the table");
    Ok(true)
}

/// The text with the table between its two marks.
fn placed(text: &str, table: &str) -> Result<String, String> {
    let (head, rest) = text
        .split_once(START)
        .ok_or_else(|| format!("no {START}"))?;
    let (_, tail) = rest.split_once(END).ok_or_else(|| format!("no {END}"))?;
    Ok(format!("{head}{START}\n{table}\n{END}{tail}"))
}

fn table(channels: &str) -> Result<String, String> {
    let actions: Vec<Value> = serde_json::from_str(channels).map_err(|error| error.to_string())?;
    let mut rows = vec![
        "| Site | What it reads | Command |".to_string(),
        "| --- | --- | --- |".to_string(),
    ];
    let mut waiting = Vec::new();
    for one in &actions {
        let field = |name: &str| {
            one.get(name)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("a channel has no {name}"))
        };
        let (channel, action) = (field("channel")?, field("action")?);
        let name = named(channel);
        if one.get("spider_ip").and_then(Value::as_bool) == Some(true) {
            let about = field("about")?.replace('|', "\\|");
            rows.push(format!("| {name} | {about} | `reach {channel} {action}` |"));
        } else {
            waiting.push(format!("{name} {action}"));
        }
    }
    if !waiting.is_empty() {
        rows.push(String::new());
        rows.push(format!("Not working yet: {}.", waiting.join(", ")));
    }
    Ok(rows.join("\n"))
}

fn named(channel: &str) -> String {
    if let Some((_, name)) = NAMES.iter().find(|(word, _)| *word == channel) {
        return (*name).to_string();
    }
    let mut letters = channel.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_that_works_gets_a_row_and_the_rest_are_named_below() {
        let made = table(
            r#"[{"channel":"v2ex","action":"hot","about":"a | b","spider_ip":true},
                {"channel":"x","action":"post","about":"c","spider_ip":false}]"#,
        )
        .unwrap();
        assert_eq!(
            made,
            "| Site | What it reads | Command |\n| --- | --- | --- |\n\
             | V2EX | a \\| b | `reach v2ex hot` |\n\nNot working yet: X post."
        );
    }

    #[test]
    fn only_the_part_between_the_marks_changes() {
        let text = format!("top\n{START}\nold\n{END}\nend\n");
        let new = placed(&text, "new").unwrap();
        assert_eq!(new, format!("top\n{START}\nnew\n{END}\nend\n"));
        assert_eq!(placed(&new, "new").unwrap(), new);
        assert!(placed("no marks", "new").is_err());
    }

    #[test]
    fn the_real_table_reads() {
        assert!(table(CHANNELS).unwrap().contains("`reach web read`"));
    }
}
