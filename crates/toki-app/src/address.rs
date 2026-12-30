//! What a player types into a menu: the address of the matchmaking server and
//! the player's own name in the options, and the address of another player and
//! the password of a room in the mode select.

use std::net::{IpAddr, SocketAddr};

use winit::keyboard::KeyCode;

use crate::pause::Press;

/// The matchmaking server, unless the player names another one.
pub const DEFAULT_SERVER: &str = "195.252.199.200:7777";
/// The one of `toki-matchmaker`, which the browser build does without.
const SERVER_PORT: u16 = 7777;

/// Longer than any address with a port.
const LONGEST: usize = 48;
/// The most characters of a name (`toki_matchmaker::LONGEST_NAME`) or a
/// password.
const LONGEST_NAME: usize = 16;
/// What a pad goes through for each character of an address, and of a name.
const PAD_CHARACTERS: &str = "0123456789.:";
const PAD_LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 -_.";

/// What an invite code is written with. No two of these look alike.
pub const CODE_LETTERS: &str = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
pub const CODE_LENGTH: usize = 6;

/// The name of a player who did not choose one.
pub const DEFAULT_NAME: &str = "Player";

/// Describes a row while its address is typed.
pub const TYPING: &str = "Type the address. On a controller, up and down change a digit, right adds one, left removes it.";

/// The same for a name or a password.
pub const TYPING_NAME: &str = "Type up to 16 characters. On a controller, up and down change one, right adds one, left removes it.";

/// The same for an invite code.
pub const TYPING_CODE: &str = "Type the 6 letters and digits. On a controller, up and down change one, right adds, left removes.";

/// What is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Of {
    /// The address of another player.
    Player,
    /// That of a server, which can have a name.
    Server,
    /// A name or a password.
    Name,
    /// The invite code of a room.
    Code,
}

impl Of {
    fn longest(self) -> usize {
        match self {
            Self::Player | Self::Server => LONGEST,
            Self::Name => LONGEST_NAME,
            Self::Code => CODE_LENGTH,
        }
    }

    fn pad_characters(self) -> &'static str {
        match self {
            Self::Player | Self::Server => PAD_CHARACTERS,
            Self::Name => PAD_LETTERS,
            Self::Code => CODE_LETTERS,
        }
    }

    /// What the menu says meanwhile.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Player | Self::Server => TYPING,
            Self::Name => TYPING_NAME,
            Self::Code => TYPING_CODE,
        }
    }
}

/// A key went down, or `repeat`s because it is held. `typed` is what it types.
/// Returns the press for [`press`] if it is one.
pub fn press_key(
    address: &mut String,
    of: Of,
    code: KeyCode,
    repeat: bool,
    typed: Option<&str>,
) -> Option<Press> {
    match code {
        KeyCode::Backspace => {
            address.pop();
        }
        KeyCode::Paste => paste(address, of, typed.unwrap_or_default()),
        KeyCode::ArrowUp => return Some(Press::Up),
        KeyCode::ArrowDown => return Some(Press::Down),
        KeyCode::ArrowLeft => return Some(Press::Left),
        KeyCode::ArrowRight => return Some(Press::Right),
        KeyCode::Enter | KeyCode::NumpadEnter if !repeat => return Some(Press::Confirm),
        KeyCode::Escape if !repeat => return Some(Press::Back),
        _ => type_text(address, of, typed.unwrap_or_default()),
    }
    None
}

/// A press while the address is typed. Says whether that ends it.
pub fn press(address: &mut String, of: Of, press: Press) -> bool {
    match press {
        Press::Up => turn_character(address, of, 1),
        Press::Down => turn_character(address, of, -1),
        Press::Left => {
            address.pop();
        }
        Press::Right => type_text(address, of, &of.pad_characters()[..1]),
        Press::Confirm | Press::Back => return true,
        Press::Default | Press::Clear => {}
    }
    false
}

/// A whole address or invite code replaces what was there, anything else is
/// added to it.
fn paste(address: &mut String, of: Of, text: &str) {
    let text = text.trim();
    let is_whole = match of {
        Of::Server => server_address(text).is_some(),
        Of::Player => text.parse::<SocketAddr>().is_ok() || text.parse::<IpAddr>().is_ok(),
        Of::Name => false,
        Of::Code => {
            let mut code = String::new();
            type_text(&mut code, of, text);
            code.len() == CODE_LENGTH
        }
    };
    if is_whole {
        address.clear();
    }
    type_text(address, of, text);
}

fn type_text(address: &mut String, of: Of, text: &str) {
    let is_wanted = |c: &char| match of {
        Of::Server => c.is_ascii_alphanumeric() || ".:[]-_".contains(*c),
        Of::Player => c.is_ascii_hexdigit() || ".:[]".contains(*c),
        // A # begins a comment in the file of the settings.
        Of::Name => !c.is_control() && *c != '#',
        Of::Code => CODE_LETTERS.contains(*c),
    };
    let text = match of {
        Of::Code => text.to_ascii_uppercase(),
        _ => text.to_owned(),
    };
    let room = of.longest().saturating_sub(address.chars().count());
    address.extend(text.chars().filter(is_wanted).take(room));
}

/// Changes the last character to the next one that a pad can choose.
fn turn_character(address: &mut String, of: Of, by: i32) {
    let characters = of.pad_characters();
    let last = address.pop().and_then(|c| characters.find(c));
    let next = last.map_or(0, |at| (at as i32 + by).rem_euclid(characters.len() as i32));
    address.extend(characters.chars().nth(next as usize));
}

/// The address of a matchmaking server from what somebody typed: a name or an
/// IP address, with a port or without. None if it can't be one.
pub fn server_address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.parse::<SocketAddr>().is_ok() {
        return Some(text.to_owned());
    }
    if let Ok(ip) = text.trim_matches(['[', ']']).parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, SERVER_PORT).to_string());
    }
    let (name, port) = match text.split_once(':') {
        Some((name, port)) => (name, port.parse().ok()?),
        None => (text, SERVER_PORT),
    };
    let is_name = |c: char| c.is_ascii_alphanumeric() || ".-_".contains(c);
    let is_number = name.chars().all(|c| c.is_ascii_digit() || c == '.');
    (!is_number && name.chars().all(is_name)).then(|| format!("{name}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_port_of_the_server() {
        assert_eq!(SERVER_PORT, toki_matchmaker::DEFAULT_PORT);
        assert_eq!(LONGEST_NAME, toki_matchmaker::LONGEST_NAME);
        assert!(toki_matchmaker::is_name(DEFAULT_NAME));
        assert_eq!(
            server_address(DEFAULT_SERVER).as_deref(),
            Some(DEFAULT_SERVER)
        );
    }

    #[test]
    fn a_pasted_address_replaces_the_old_one() {
        let paste = |before: &str, of, text| {
            let mut address = before.to_owned();
            assert_eq!(
                press_key(&mut address, of, KeyCode::Paste, false, Some(text)),
                None
            );
            address
        };
        let long = "1".repeat(99);
        let server = |text| paste(DEFAULT_SERVER, Of::Server, text);
        assert_eq!(server(" 203.0.113.7:7777\r\n"), "203.0.113.7:7777");
        assert_eq!(server("toki.example.org"), "toki.example.org");
        assert_eq!(server(""), DEFAULT_SERVER);
        assert_eq!(server(&long).len(), LONGEST);
        assert_eq!(paste("1.2.3.4:", Of::Server, "7777"), "1.2.3.4:7777");
        assert_eq!(paste("1.2.3.4", Of::Player, "2001:db8::1"), "2001:db8::1");
        assert_eq!(paste("1.2.", Of::Player, "3.4"), "1.2.3.4");
        assert_eq!(paste("ABCDEF", Of::Code, " k7m2qx\n"), "K7M2QX");
        assert_eq!(paste("K7M", Of::Code, "2qx"), "K7M2QX");
        assert_eq!(paste("Zo", Of::Name, "\u{eb} 1\r\n"), "Zo\u{eb} 1");
    }

    #[test]
    fn a_code_is_written_in_capitals() {
        let mut code = String::new();
        type_text(&mut code, Of::Code, "k7-m0o2qxyz");
        assert_eq!(code, "K7M2QX");
        press(&mut code, Of::Code, Press::Up);
        assert_eq!(code, "K7M2QY");
    }

    #[test]
    fn a_name_can_have_any_letters() {
        let mut name = String::new();
        type_text(&mut name, Of::Name, "Zo\u{eb} #1\n of the Time Patrol");
        assert_eq!(name, "Zo\u{eb} 1 of the Tim");
        name.clear();
        for step in [Press::Right, Press::Down, Press::Right, Press::Up] {
            assert!(!press(&mut name, Of::Name, step));
        }
        assert_eq!(name, ".B");
    }

    #[test]
    fn a_server_may_leave_out_the_port() {
        let read = |text| server_address(text).unwrap_or_default();
        assert_eq!(read(" 127.0.0.1 "), "127.0.0.1:7777");
        assert_eq!(read("127.0.0.1:9"), "127.0.0.1:9");
        assert_eq!(read("2001:db8::1"), "[2001:db8::1]:7777");
        assert_eq!(read("[2001:db8::1]:9"), "[2001:db8::1]:9");
        assert_eq!(read("toki.example.org"), "toki.example.org:7777");
        assert_eq!(read("localhost:9"), "localhost:9");
        for wrong in ["", "192.168", "300.1.1.1", "a b", "name:port", "name:70000"] {
            assert_eq!(server_address(wrong), None, "{wrong}");
        }
    }
}
