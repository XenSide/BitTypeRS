//! Compile the template before resolving fields. Field values are always literal.
pub const DEFAULT: &str = "{USERNAME}{TAB}{PASSWORD}{ENTER}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Username,
    Password,
    Totp,
    Url,
    Text(String),
    Key(u16),
    /// Windows MOD_* mask and virtual key.
    Chord {
        mods: u16,
        key: u16,
    },
    Delay(u32),
    SetDelay(u32),
}

fn modifier(c: char) -> u16 {
    match c {
        '%' => 1,
        '^' => 2,
        '+' => 4,
        '#' => 8,
        _ => 0,
    }
}

fn keystroke(mods: u16, key: u16) -> Action {
    if mods == 0 {
        Action::Key(key)
    } else {
        Action::Chord { mods, key }
    }
}

fn virtual_key(name: &str) -> Option<u16> {
    Some(match name {
        "BACKSPACE" | "BS" | "BKSP" => 0x08,
        "TAB" => 0x09,
        "ENTER" | "RETURN" => 0x0d,
        "BREAK" => 0x13,
        "CAPSLOCK" => 0x14,
        "ESC" | "ESCAPE" => 0x1b,
        "SPACE" => 0x20,
        "PGUP" => 0x21,
        "PGDN" | "PGDOWN" => 0x22,
        "END" => 0x23,
        "HOME" => 0x24,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "PTRSC" | "PRTSC" => 0x2c,
        "INS" | "INSERT" => 0x2d,
        "DEL" | "DELETE" => 0x2e,
        "HELP" => 0x2f,
        "WIN" | "LWIN" => 0x5b,
        "RWIN" => 0x5c,
        "APPS" => 0x5d,
        "MULTIPLY" => 0x6a,
        "ADD" => 0x6b,
        "SUBTRACT" => 0x6d,
        "DIVIDE" => 0x6f,
        "NUMLOCK" => 0x90,
        "SCROLLLOCK" => 0x91,
        _ if name.starts_with('F') => {
            0x6f + name[1..]
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=16).contains(n))?
        }
        _ if name.starts_with("NUMPAD") => {
            0x60 + name[6..].parse::<u16>().ok().filter(|&n| n <= 9)?
        }
        _ => return None,
    })
}

fn number(s: &str, max: u32) -> Result<u32, String> {
    s.parse::<u32>()
        .ok()
        .filter(|&v| v <= max && !s.starts_with('+'))
        .ok_or_else(|| format!("Expected a number between 0 and {max} in the Auto-Type sequence."))
}

fn placeholder(token: &str, mods: u16, out: &mut Vec<Action>) -> Result<(), String> {
    let token = token.to_ascii_uppercase();
    if token.starts_with("C:") && mods == 0 {
        return Ok(());
    }
    let mut parts = token.split_ascii_whitespace();
    let name = parts.next().ok_or("Empty Auto-Type placeholder.")?;
    let arg = parts.next();
    if parts.next().is_some() {
        return Err("Too many arguments in Auto-Type placeholder.".into());
    }
    let literal = match name {
        "LEFTBRACE" => Some("{"),
        "RIGHTBRACE" => Some("}"),
        "LEFTPAREN" => Some("("),
        "RIGHTPAREN" => Some(")"),
        "(" | ")" | "[" | "]" | "+" | "%" | "^" | "#" | "~" => Some(name),
        _ => None,
    };
    if let Some(key) = virtual_key(name) {
        let count = number(arg.unwrap_or("1"), 100)?;
        out.extend(std::iter::repeat_n(keystroke(mods, key), count as usize));
    } else if mods != 0 {
        return Err("Modifiers require a key, not a field or delay.".into());
    } else if let Some(value) = literal {
        let count = number(arg.unwrap_or("1"), 100)?;
        if count > 0 {
            out.push(Action::Text(value.repeat(count as usize)));
        }
    } else if name == "DELAY" {
        out.push(Action::Delay(number(arg.unwrap_or("1"), 10_000)?));
    } else if arg.is_some() {
        return Err("This Auto-Type placeholder does not take a repeat count.".into());
    } else if let Some(ms) = name.strip_prefix("DELAY=") {
        out.push(Action::SetDelay(number(ms, 500)?));
    } else if name == "CLEARFIELD" {
        // Ctrl+Home, Ctrl+Shift+End, Backspace.
        out.extend([keystroke(2, 0x24), keystroke(6, 0x23), Action::Key(8)]);
    } else {
        out.push(match name {
            "USERNAME" => Action::Username,
            "PASSWORD" => Action::Password,
            "TOTP" | "TIMEOTP" => Action::Totp,
            "URL" => Action::Url,
            _ => return Err("Unsupported Auto-Type placeholder.".into()),
        });
    }
    Ok(())
}

pub fn parse(input: &str) -> Result<Vec<Action>, String> {
    if input.len() > 4096 || input.chars().any(char::is_control) {
        return Err("Use a single-line Auto-Type sequence of up to 4096 bytes.".into());
    }
    let mut remaining = input;
    let mut out = Vec::new();
    while !remaining.is_empty() {
        let mut mods = 0;
        while let Some(c) = remaining.chars().next().filter(|&c| modifier(c) != 0) {
            mods |= modifier(c);
            remaining = &remaining[1..];
        }
        let c = remaining
            .chars()
            .next()
            .ok_or("Missing key after Auto-Type modifier.")?;
        if remaining.starts_with("{{}") || remaining.starts_with("{}}") {
            let brace = if remaining.starts_with("{{}") {
                "LEFTBRACE"
            } else {
                "RIGHTBRACE"
            };
            placeholder(brace, mods, &mut out)?;
            remaining = &remaining[3..];
        } else if c == '{' {
            let (token, tail) = remaining[1..]
                .split_once('}')
                .ok_or("Unclosed Auto-Type placeholder.")?;
            if token.contains('{') {
                return Err("Nested Auto-Type placeholders are unsupported.".into());
            }
            placeholder(token, mods, &mut out)?;
            remaining = tail;
        } else if c == '}' {
            return Err("Unexpected closing brace in Auto-Type sequence.".into());
        } else if mods != 0 {
            if !c.is_ascii_alphanumeric() {
                return Err("Use a letter, digit or named key after an Auto-Type modifier.".into());
            }
            out.push(keystroke(mods, c.to_ascii_uppercase() as u16));
            remaining = &remaining[1..];
        } else {
            let end = remaining
                .find(|ch| modifier(ch) != 0 || matches!(ch, '{' | '}'))
                .unwrap_or(remaining.len());
            out.push(Action::Text(remaining[..end].to_owned()));
            remaining = &remaining[end..];
        }
        if out.len() > 1024 {
            return Err("Auto-Type sequence exceeds 1024 actions.".into());
        }
    }
    if out.is_empty() {
        return Err("Empty Auto-Type sequence.".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Action::*, DEFAULT, parse};

    #[test]
    fn default_and_fields() {
        assert_eq!(
            parse(DEFAULT).unwrap(),
            [Username, Key(9), Password, Key(13)]
        );
        assert_eq!(
            parse("{url}{C: skipped}{timeotp}{TOTP}").unwrap(),
            [Url, Totp, Totp]
        );
    }

    #[test]
    fn literals_and_delays() {
        assert_eq!(
            parse("é猫{{}{}}{+ 2}{DELAY 350}{Delay=15}{Tab 2}").unwrap(),
            [
                Text("é猫".into()),
                Text("{".into()),
                Text("}".into()),
                Text("++".into()),
                Delay(350),
                SetDelay(15),
                Key(9),
                Key(9)
            ]
        );
    }

    #[test]
    fn chords_and_clear() {
        assert_eq!(
            parse("{clearfield}^a+{TAB}").unwrap(),
            [
                Chord { mods: 2, key: 36 },
                Chord { mods: 6, key: 35 },
                Key(8),
                Chord { mods: 2, key: 65 },
                Chord { mods: 4, key: 9 }
            ]
        );
    }

    #[test]
    fn invalid_commands_fail_as_a_whole() {
        for invalid in [
            "",
            "{USERNAME}{PASSWORD",
            "{}",
            "{TAB 101}",
            "{delay 10001}",
            "{Delay=501}",
            "{TAB -2}",
            "{TAB 4294967296}",
            "{URL 2}",
            "{C:{x}}",
            "{CMD}",
            "}",
            "^",
            "abc\n",
            "^🔥",
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
        assert!(parse(&"{tab 100}".repeat(11)).is_err());
        assert_eq!(parse("{tab 100}").unwrap().len(), 100);
    }
}
