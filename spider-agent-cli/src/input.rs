//! What a person does at the terminal, as the browser's own input commands.
//!
//! A terminal sends keys, clicks and pastes as one run of bytes, cut wherever
//! the system felt like cutting it. This reads that run and keeps what is not
//! finished. Nothing typed is logged or kept: it can be a password.

use serde_json::{json, Value};

/// The start and end a terminal puts around pasted text.
const PASTE: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
/// The most a paste may hold before it is dropped.
const PASTE_LIMIT: usize = 256 * 1024;
/// The longest escape sequence worth waiting for.
const SEQUENCE_LIMIT: usize = 64;
/// How far one notch of the wheel moves the page.
const NOTCH: i32 = 100;

/// What turns a terminal's reporting on, and off again.
pub const REPORT_ON: &str = "\x1b[?1002h\x1b[?1006h\x1b[?2004h";
/// See [`REPORT_ON`].
pub const REPORT_OFF: &str = "\x1b[?2004l\x1b[?1006l\x1b[?1002l";

/// A key with a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    key: &'static str,
    number: u16,
    text: &'static str,
    shift: bool,
}

const fn named(key: &'static str, number: u16) -> Named {
    Named {
        key,
        number,
        text: "",
        shift: false,
    }
}

const ENTER: Named = Named {
    text: "\r",
    ..named("Enter", 13)
};
const TAB: Named = named("Tab", 9);
const BACK_TAB: Named = Named { shift: true, ..TAB };
const ESCAPE: Named = named("Escape", 27);

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    /// The left button went down.
    Press,
    /// It moved while down.
    Drag,
    /// It came up.
    Release,
    /// The wheel turned, by this many pixels down the page.
    Wheel(i32),
}

/// One thing the person did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Ctrl-C.
    Leave,
    /// Ctrl-G, which lets agents in or keeps them out.
    Lend,
    /// Ctrl-A, which selects what is in a field.
    SelectAll,
    /// A key with a name.
    Key(Named),
    /// A character.
    Char(char),
    /// Pasted text.
    Paste(String),
    /// The mouse, at a column and row counted from 1.
    Mouse(Mouse, u16, u16),
}

/// Bytes from the terminal, and the ones that are not finished yet.
#[derive(Default)]
pub struct Reader {
    held: Vec<u8>,
    /// Inside a paste too large to use, until its end.
    dropping: bool,
}

impl Reader {
    /// Take bytes, and give what they complete.
    pub fn take(&mut self, bytes: &[u8]) -> Vec<Input> {
        self.held.extend_from_slice(bytes);
        let mut out = Vec::new();
        while !self.held.is_empty() {
            if !self.dropping && self.held.starts_with(PASTE) && self.held.len() > PASTE_LIMIT {
                self.dropping = find(&self.held, PASTE_END).is_none();
            }
            if self.dropping {
                // The rest is not typing. Read as keys, each line of it would
                // press Enter.
                match find(&self.held, PASTE_END) {
                    Some(at) => {
                        self.held.drain(..at + PASTE_END.len());
                        self.dropping = false;
                        continue;
                    }
                    None => {
                        let keep = self.held.len().saturating_sub(PASTE_END.len() - 1);
                        self.held.drain(..keep);
                        break;
                    }
                }
            }
            let Some((used, input)) = first(&self.held) else {
                break;
            };
            self.held.drain(..used.min(self.held.len()));
            out.extend(input);
        }
        out
    }

    /// Whether an Escape is waiting to see if more follows it.
    pub fn waiting(&self) -> bool {
        self.held == [0x1b]
    }

    /// Nothing followed, so it was the key.
    pub fn settle(&mut self) -> Option<Input> {
        self.waiting().then(|| {
            self.held.clear();
            Input::Key(ESCAPE)
        })
    }
}

/// Where a run of bytes starts inside another.
fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|part| part == wanted)
}

/// The first input in the bytes and how many it took, or nothing when it is
/// not finished.
fn first(bytes: &[u8]) -> Option<(usize, Option<Input>)> {
    let head = *bytes.first()?;
    let one = |input| Some((1, Some(input)));
    match head {
        0x1b => escape(bytes),
        0x03 => one(Input::Leave),
        0x01 => one(Input::SelectAll),
        0x07 => one(Input::Lend),
        b'\r' | b'\n' => one(Input::Key(ENTER)),
        b'\t' => one(Input::Key(TAB)),
        0x7f | 0x08 => one(Input::Key(named("Backspace", 8))),
        0..=0x1f => Some((1, None)),
        _ => {
            let size = match head {
                0..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return Some((1, None)),
            };
            let whole = bytes.get(..size)?;
            match std::str::from_utf8(whole)
                .ok()
                .and_then(|s| s.chars().next())
            {
                Some(letter) => Some((size, Some(Input::Char(letter)))),
                None => Some((1, None)),
            }
        }
    }
}

/// An escape sequence.
fn escape(bytes: &[u8]) -> Option<(usize, Option<Input>)> {
    if let Some(rest) = bytes.strip_prefix(PASTE) {
        let Some(end) = find(rest, PASTE_END) else {
            // A paste whose end never came must not swallow the way out.
            let leave = rest.iter().position(|byte| *byte == 0x03)?;
            return Some((PASTE.len() + leave, None));
        };
        let text = String::from_utf8_lossy(rest.get(..end)?)
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        // A copied password often brings the end of its line with it.
        let text = text.trim_end_matches('\n').to_string();
        let used = PASTE.len() + end + PASTE_END.len();
        return Some((used, (!text.is_empty()).then_some(Input::Paste(text))));
    }
    match bytes.get(1)? {
        b'[' => {
            let body = bytes.get(2..)?;
            let ends = |byte: &u8| *byte < 0x20 || (0x40..=0x7e).contains(byte);
            let Some(end) = body.iter().position(ends) else {
                return (body.len() > SEQUENCE_LIMIT).then_some((bytes.len(), None));
            };
            let last = *body.get(end)?;
            // A control key cuts a sequence short and is read on its own.
            if last < 0x20 {
                return Some((end + 2, None));
            }
            let middle = std::str::from_utf8(body.get(..end)?).unwrap_or_default();
            Some((end + 3, sequence(middle, last)))
        }
        0..=0x1f => Some((1, Some(Input::Key(ESCAPE)))),
        b'O' if bytes.get(2).is_some_and(|byte| *byte < 0x20) => Some((2, None)),
        b'O' => Some((3, sequence("", *bytes.get(2)?))),
        // Alt and a key. The key alone would type a letter nobody meant.
        _ => Some((2, None)),
    }
}

/// What an escape sequence stands for.
fn sequence(middle: &str, last: u8) -> Option<Input> {
    if let Some(report) = middle.strip_prefix('<') {
        return mouse(report, last);
    }
    let key = match (last, middle) {
        (b'A', _) => named("ArrowUp", 38),
        (b'B', _) => named("ArrowDown", 40),
        (b'C', _) => named("ArrowRight", 39),
        (b'D', _) => named("ArrowLeft", 37),
        (b'H', _) | (b'~', "1" | "7") => named("Home", 36),
        (b'F', _) | (b'~', "4" | "8") => named("End", 35),
        (b'~', "3") => named("Delete", 46),
        (b'~', "5") => named("PageUp", 33),
        (b'~', "6") => named("PageDown", 34),
        (b'Z', _) => BACK_TAB,
        _ => return None,
    };
    Some(Input::Key(key))
}

/// A mouse report: button, column, row, and M for down or m for up.
fn mouse(report: &str, last: u8) -> Option<Input> {
    let mut parts = report.split(';').map(str::parse::<u16>);
    let button = parts.next()?.ok()?;
    let (column, row) = (parts.next()?.ok()?, parts.next()?.ok()?);
    let what = match (button & 0b1100_0011, button & 32 != 0, last) {
        (0, false, b'M') => Mouse::Press,
        (0, true, b'M') => Mouse::Drag,
        (0, _, b'm') => Mouse::Release,
        (64, _, b'M') => Mouse::Wheel(-NOTCH),
        (65, _, b'M') => Mouse::Wheel(NOTCH),
        _ => return None,
    };
    Some(Input::Mouse(what, column, row))
}

/// How the picture lies over the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The picture, in cells.
    pub cols: u16,
    /// See `cols`.
    pub rows: u16,
    /// The page's window, in its own pixels.
    pub width: f64,
    /// See `width`.
    pub height: f64,
}

impl View {
    /// The middle of a cell, in the page's pixels. Nothing outside the picture.
    fn point(self, column: u16, row: u16) -> Option<(f64, f64)> {
        let inside = (1..=self.cols).contains(&column) && (1..=self.rows).contains(&row);
        inside.then(|| {
            (
                (f64::from(column) - 0.5) / f64::from(self.cols) * self.width,
                (f64::from(row) - 0.5) / f64::from(self.rows) * self.height,
            )
        })
    }
}

/// The commands that repeat an input in the browser.
pub fn commands(input: &Input, view: Option<View>) -> Vec<(&'static str, Value)> {
    match input {
        Input::Leave | Input::Lend => Vec::new(),
        Input::Key(key) => press(
            json!({
                "key": key.key,
                "code": key.key,
                "windowsVirtualKeyCode": key.number,
                "modifiers": if key.shift { 8 } else { 0 },
            }),
            key.text,
        ),
        Input::SelectAll => {
            let key =
                json!({ "key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65, "modifiers": 2 });
            let mut both = press(key, "");
            // Named outright, because the shortcut differs by platform.
            if let Some((_, down)) = both.first_mut() {
                set(down, "commands", json!(["selectAll"]));
            }
            both
        }
        Input::Char(letter) => match physical(*letter) {
            Some((code, number, shift)) => press(
                json!({
                    "key": letter.to_string(),
                    "code": code,
                    "windowsVirtualKeyCode": number,
                    "modifiers": if shift { 8 } else { 0 },
                }),
                &letter.to_string(),
            ),
            None if letter.is_ascii() => {
                press(json!({ "key": letter.to_string() }), &letter.to_string())
            }
            None => vec![("Input.insertText", json!({ "text": letter.to_string() }))],
        },
        Input::Paste(text) => vec![("Input.insertText", json!({ "text": text }))],
        Input::Mouse(what, column, row) => {
            let Some((x, y)) = view.and_then(|view| view.point(*column, *row)) else {
                return Vec::new();
            };
            let event = |kind: &str, held: u8| {
                (
                    "Input.dispatchMouseEvent",
                    json!({ "type": kind, "x": x, "y": y, "button": "left", "buttons": held, "clickCount": 1 }),
                )
            };
            let moved = |button: &str, held: u8| {
                (
                    "Input.dispatchMouseEvent",
                    json!({ "type": "mouseMoved", "x": x, "y": y, "button": button, "buttons": held }),
                )
            };
            match what {
                Mouse::Press => vec![moved("none", 0), event("mousePressed", 1)],
                Mouse::Drag => vec![moved("left", 1)],
                Mouse::Release => vec![event("mouseReleased", 0)],
                Mouse::Wheel(by) => vec![(
                    "Input.dispatchMouseEvent",
                    json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": by }),
                )],
            }
        }
    }
}

/// Add a field to a command's parameters.
fn set(params: &mut Value, name: &str, value: Value) {
    if let Some(fields) = params.as_object_mut() {
        fields.insert(name.to_string(), value);
    }
}

/// A key going down and coming up.
fn press(key: Value, text: &str) -> Vec<(&'static str, Value)> {
    let mut down = key.clone();
    let mut up = key;
    set(&mut down, "type", json!("keyDown"));
    set(&mut up, "type", json!("keyUp"));
    if !text.is_empty() {
        set(&mut down, "text", json!(text));
    }
    vec![
        ("Input.dispatchKeyEvent", down),
        ("Input.dispatchKeyEvent", up),
    ]
}

/// Where a letter, a digit or a space sits on the keyboard.
fn physical(letter: char) -> Option<(String, u32, bool)> {
    let upper = letter.to_ascii_uppercase();
    match letter {
        'a'..='z' | 'A'..='Z' => Some((
            format!("Key{upper}"),
            u32::from(upper),
            letter.is_ascii_uppercase(),
        )),
        '0'..='9' => Some((format!("Digit{letter}"), u32::from(letter), false)),
        ' ' => Some(("Space".to_string(), 32, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    const VIEW: View = View {
        cols: 100,
        rows: 25,
        width: 1000.0,
        height: 500.0,
    };

    fn take(bytes: &[u8]) -> Vec<Input> {
        Reader::default().take(bytes)
    }

    #[test]
    fn typing_becomes_characters_and_keys() {
        assert_eq!(
            take("aé\t\r\x7f\x1b[A\x1bOB\x1b[3~\x1b[Z\x03".as_bytes()),
            vec![
                Input::Char('a'),
                Input::Char('é'),
                Input::Key(TAB),
                Input::Key(ENTER),
                Input::Key(named("Backspace", 8)),
                Input::Key(named("ArrowUp", 38)),
                Input::Key(named("ArrowDown", 40)),
                Input::Key(named("Delete", 46)),
                Input::Key(BACK_TAB),
                Input::Leave,
            ]
        );
    }

    #[test]
    fn a_run_cut_anywhere_reads_the_same() {
        let bytes = "p\x1b[<0;10;5M\x1b[<0;10;5m\x1b[200~pa ss\r\n\x1b[201~é".as_bytes();
        let whole = take(bytes);
        assert_eq!(
            whole,
            vec![
                Input::Char('p'),
                Input::Mouse(Mouse::Press, 10, 5),
                Input::Mouse(Mouse::Release, 10, 5),
                Input::Paste("pa ss".into()),
                Input::Char('é'),
            ]
        );
        for cut in 1..bytes.len() {
            let mut reader = Reader::default();
            let mut got = reader.take(&bytes[..cut]);
            got.extend(reader.take(&bytes[cut..]));
            assert_eq!(got, whole, "cut at {cut}");
        }
    }

    #[test]
    fn escape_alone_is_a_key_once_nothing_follows() {
        let mut reader = Reader::default();
        assert!(reader.take(b"\x1b").is_empty());
        assert!(reader.waiting());
        assert_eq!(reader.settle(), Some(Input::Key(ESCAPE)));
        assert_eq!(reader.settle(), None);
        assert_eq!(reader.take(b"a"), vec![Input::Char('a')]);
    }

    #[test]
    fn a_paste_too_large_types_none_of_itself() {
        let mut bytes = PASTE.to_vec();
        bytes.extend(b"line\r".repeat(80_000));
        bytes.extend_from_slice(PASTE_END);
        bytes.push(b'z');
        let mut reader = Reader::default();
        let got: Vec<Input> = bytes
            .chunks(4096)
            .flat_map(|part| reader.take(part))
            .collect();
        assert_eq!(got, vec![Input::Char('z')]);
    }

    #[test]
    fn the_way_out_works_in_the_middle_of_anything() {
        for start in [
            b"\x1b".as_slice(),
            b"\x1b[",
            b"\x1b[<0;1",
            b"\x1bO",
            b"\x1b[200~half",
        ] {
            let mut reader = Reader::default();
            reader.take(start);
            let got = reader.take(b"\x03");
            assert_eq!(got.last(), Some(&Input::Leave), "{start:?}");
        }
    }

    #[test]
    fn what_is_not_understood_types_nothing() {
        for bytes in [
            b"\x1b[?1;2c".as_slice(),
            b"\x1bx",
            b"\x00\x1a",
            b"\xff\xfe",
            b"\x1b[<2;1;1M",
            b"\x1b[<0;;1M",
        ] {
            assert_eq!(take(bytes), vec![], "{bytes:?}");
        }
    }

    #[test]
    fn a_click_lands_on_the_middle_of_its_cell() {
        let sent = commands(&Input::Mouse(Mouse::Press, 10, 5), Some(VIEW));
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].1["type"], "mousePressed");
        assert_eq!(sent[1].1["x"], 95.0);
        assert_eq!(sent[1].1["y"], 90.0);
        // Below the picture is the address line, and it is not the page.
        assert!(commands(&Input::Mouse(Mouse::Press, 10, 26), Some(VIEW)).is_empty());
        assert!(commands(&Input::Mouse(Mouse::Press, 10, 5), None).is_empty());
    }

    #[test]
    fn a_character_is_a_key_that_carries_its_text() {
        let sent = commands(&Input::Char('P'), None);
        assert_eq!(sent[0].1["code"], "KeyP");
        assert_eq!(sent[0].1["text"], "P");
        assert_eq!(sent[0].1["modifiers"], 8);
        assert!(sent[1].1.get("text").is_none());
        let sent = commands(&Input::Char('@'), None);
        assert_eq!(sent[0].1["text"], "@");
        assert_eq!(commands(&Input::Char('é'), None)[0].0, "Input.insertText");
        let sent = commands(&Input::SelectAll, None);
        assert_eq!(sent[0].1["commands"][0], "selectAll");
        assert!(sent[0].1.get("text").is_none());
    }
}
