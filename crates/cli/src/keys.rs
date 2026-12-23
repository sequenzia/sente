//! Tells apart what the user types and what their terminal reports by itself. Both arrive mixed.

/// Ctrl-\ as a single byte.
const LEAVE: u8 = 0x1c;

/// Longer than any answer of a terminal.
const SEQUENCE_LIMIT: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    /// For the program.
    Input(Vec<u8>),
    Focus(bool),
    /// The key that leaves the terminal.
    Leave,
    /// The user's terminal has this text color, as `#rrggbb`.
    Foreground(String),
    Background(String),
    /// The user's terminal has said what it can do.
    Attributes,
}

#[derive(Default)]
pub struct Keys {
    /// The start of an escape sequence.
    unfinished: Vec<u8>,
}

impl Keys {
    pub fn read(&mut self, bytes: &[u8]) -> Vec<Typed> {
        self.unfinished.extend_from_slice(bytes);
        let bytes = std::mem::take(&mut self.unfinished);
        let mut typed = Vec::new();
        let mut rest = bytes.as_slice();
        while let Some(first) = rest.first() {
            let length = match first {
                0x1b => match sequence_length(rest) {
                    Some(length) => length,
                    None if rest.len() < SEQUENCE_LIMIT => {
                        self.unfinished = rest.to_vec();
                        break;
                    }
                    None => rest.len(),
                },
                _ => 1,
            };
            let (part, after) = rest.split_at(length);
            rest = after;
            match meaning(part) {
                Some(Typed::Input(new)) => match typed.last_mut() {
                    Some(Typed::Input(input)) => input.extend(new),
                    _ => typed.push(Typed::Input(new)),
                },
                Some(other) => typed.push(other),
                None => {}
            }
        }
        typed
    }

    /// The last bytes may be the Escape key or the start of something longer.
    pub fn is_waiting(&self) -> bool {
        !self.unfinished.is_empty()
    }

    pub fn stop_waiting(&mut self) -> Vec<Typed> {
        vec![Typed::Input(std::mem::take(&mut self.unfinished))]
    }
}

/// How long the escape sequence at the start is, or `None` if its end is missing.
fn sequence_length(bytes: &[u8]) -> Option<usize> {
    match bytes.get(1)? {
        b'[' => {
            let end = bytes[2..].iter().position(|b| (0x40..=0x7e).contains(b))?;
            Some(end + 3)
        }
        b'O' => (bytes.len() >= 3).then_some(3),
        b']' | b'P' | b'_' => (2..bytes.len()).find_map(|at| match bytes[at] {
            0x07 => Some(at + 1),
            0x1b if bytes.get(at + 1) == Some(&b'\\') => Some(at + 2),
            _ => None,
        }),
        // Escape twice, or Alt with a sequence.
        0x1b => Some(1),
        _ => Some(2),
    }
}

/// Returns `None` for reports that nobody needs, because herdr-core answers programs itself.
fn meaning(part: &[u8]) -> Option<Typed> {
    let input = || Some(Typed::Input(part.to_vec()));
    if part == [LEAVE] {
        return Some(Typed::Leave);
    }
    if part.len() < 3 {
        return input();
    }
    let body = &part[2..part.len() - 1];
    let body = std::str::from_utf8(body).unwrap_or_default();
    match (part[1], part[part.len() - 1]) {
        (b'[', b'I') if body.is_empty() => Some(Typed::Focus(true)),
        (b'[', b'O') if body.is_empty() => Some(Typed::Focus(false)),
        (b'[', b'u' | b'~') if is_leave(body, part[part.len() - 1]) => Some(Typed::Leave),
        (b'[', b'c') => Some(Typed::Attributes),
        (b'[', b'n' | b't') => None,
        (b'[', b'u' | b'y') if body.starts_with('?') => None,
        // A cursor position, unless it is F3 with a modifier key.
        (b'[', b'R') => {
            let is_key = matches!(body.split_once(';'), Some(("1", modifier))
                if modifier.parse().is_ok_and(|modifier: u8| modifier <= 16));
            if is_key || body.is_empty() {
                input()
            } else {
                None
            }
        }
        (b']', _) => {
            let color = |prefix| color(body.strip_prefix(prefix)?);
            color("10;rgb:")
                .map(Typed::Foreground)
                .or_else(|| color("11;rgb:").map(Typed::Background))
        }
        (b'P' | b'_', _) => None,
        _ => input(),
    }
}

/// Programs can ask for keys in a longer form: `92;5u`, or `27;5;92~` in older terminals.
fn is_leave(body: &str, last: u8) -> bool {
    let fields: Vec<_> = body.split(';').collect();
    let (key, modifiers) = match (last, fields.as_slice()) {
        (b'u', [key, modifiers, ..]) => (key.split(':').next().unwrap_or_default(), *modifiers),
        (b'~', ["27", modifiers, key]) => (*key, *modifiers),
        _ => return false,
    };
    let (modifiers, event) = modifiers.split_once(':').unwrap_or((modifiers, "1"));
    // Caps Lock and Num Lock do not matter.
    let only_control = modifiers
        .parse::<u32>()
        .is_ok_and(|modifiers| modifiers >= 1 && (modifiers - 1) & !(64 | 128) == 4);
    key == "92" && only_control && event != "3"
}

/// `RRRR/GGGG/BBBB` with any number of digits as `#rrggbb`.
fn color(value: &str) -> Option<String> {
    let value = value.trim_end_matches('\x1b');
    let mut color = "#".to_owned();
    for part in value.split('/') {
        color += &format!("{:02x}", u8::from_str_radix(part.get(..2)?, 16).ok()?);
    }
    (color.len() == 7).then_some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8]) -> Vec<Typed> {
        let mut keys = Keys::default();
        let typed = keys.read(bytes);
        assert!(!keys.is_waiting(), "{bytes:?}");
        typed
    }

    fn input(bytes: &[u8]) -> Vec<Typed> {
        vec![Typed::Input(bytes.to_vec())]
    }

    #[test]
    fn keys_reach_the_program_unchanged() {
        let keys: &[&[u8]] = &[
            "é\r".as_bytes(),
            b"\x1b[A\x1bOB",
            b"\x1b[1;2R",
            b"\x1b[13;2u",
            b"\x1b[200~two\nlines\x1b[201~",
            b"\x1b\r",
            b"\x1b[<0;5;7M",
        ];
        for keys in keys {
            assert_eq!(read(keys), input(keys));
        }
    }

    #[test]
    fn answers_of_the_terminal_do_not_reach_the_program() {
        let answers = b"a\x1b[12;40R\x1b[?1u\x1b[?2026;2$y\x1b[0n\x1b[8;24;80t\x1bP>|x 1\x1b\\b";
        assert_eq!(read(answers), input(b"ab"));
        let colors = b"\x1b]10;rgb:ffff/8080/0000\x1b\\\x1b]11;rgb:11/22/33\x07\x1b[?62;22c";
        let expected = [
            Typed::Foreground("#ff8000".to_owned()),
            Typed::Background("#112233".to_owned()),
            Typed::Attributes,
        ];
        assert_eq!(read(colors), expected);
    }

    #[test]
    fn the_focus_and_the_key_to_leave_are_found_between_other_keys() {
        assert_eq!(
            read(b"a\x1b[Ib\x1b[O"),
            [
                Typed::Input(b"a".to_vec()),
                Typed::Focus(true),
                Typed::Input(b"b".to_vec()),
                Typed::Focus(false),
            ]
        );
        let leave: &[&[u8]] = &[
            b"\x1c",
            b"\x1b[92;5u",
            b"\x1b[92;5:1u",
            b"\x1b[92;69u",
            b"\x1b[27;5;92~",
        ];
        for key in leave {
            assert_eq!(read(key), [Typed::Leave], "{key:?}");
        }
        // The key is released, or was pressed with others, or is another key.
        for key in [&b"\x1b[92;5:3u"[..], b"\x1b[92;7u", b"\x1b[93;5u", b"\\"] {
            assert_eq!(read(key), input(key));
        }
    }

    #[test]
    fn a_sequence_can_arrive_in_pieces() {
        let mut keys = Keys::default();
        assert_eq!(keys.read(b"a\x1b["), input(b"a"));
        assert!(keys.is_waiting());
        assert_eq!(keys.read(b"I"), [Typed::Focus(true)]);
        assert!(!keys.is_waiting());

        assert_eq!(keys.read(b"\x1b"), []);
        assert_eq!(keys.stop_waiting(), input(b"\x1b"));
        assert_eq!(keys.read(b"b"), input(b"b"));
    }
}
