//! The addresses that a player types into a menu: that of the matchmaking
//! server in the options, and that of another player in the mode select.

use std::net::{IpAddr, SocketAddr};

use winit::keyboard::KeyCode;

use crate::pause::Press;

/// The matchmaking server, unless the player names another one.
pub const DEFAULT_SERVER: &str = "195.252.199.200:7777";
/// The one of `toki-matchmaker`, which the browser build does without.
const SERVER_PORT: u16 = 7777;

/// Longer than any address with a port.
const LONGEST: usize = 48;
/// What a pad goes through for each character.
const PAD_CHARACTERS: &str = "0123456789.:";

/// Describes a row while its address is typed.
pub const TYPING: &str = "Type the address. On a controller, up and down change a digit, right adds one, left removes it.";

/// What an address belongs to. Only a server can have a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Of {
    Player,
    Server,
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
pub fn press(address: &mut String, press: Press) -> bool {
    match press {
        Press::Up => turn_character(address, 1),
        Press::Down => turn_character(address, -1),
        Press::Left => {
            address.pop();
        }
        Press::Right => type_text(address, Of::Player, "0"),
        Press::Confirm | Press::Back => return true,
        Press::Default | Press::Clear => {}
    }
    false
}

/// A whole address replaces the one before it, anything else is added to it.
fn paste(address: &mut String, of: Of, text: &str) {
    let text = text.trim();
    let is_whole = match of {
        Of::Server => server_address(text).is_some(),
        Of::Player => text.parse::<SocketAddr>().is_ok() || text.parse::<IpAddr>().is_ok(),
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
    };
    let room = LONGEST.saturating_sub(address.len());
    address.extend(text.chars().filter(is_wanted).take(room));
}

/// Changes the last character to the next one that a pad can choose.
fn turn_character(address: &mut String, by: i32) {
    let all = PAD_CHARACTERS.len() as i32;
    let last = address.pop().and_then(|c| PAD_CHARACTERS.find(c));
    let next = last.map_or(0, |at| (at as i32 + by).rem_euclid(all));
    address.extend(PAD_CHARACTERS.chars().nth(next as usize));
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
        let server = |text| paste(DEFAULT_SERVER, Of::Server, text);
        assert_eq!(server(" 203.0.113.7:7777\r\n"), "203.0.113.7:7777");
        assert_eq!(server("toki.example.org"), "toki.example.org");
        assert_eq!(server(""), DEFAULT_SERVER);
        assert_eq!(paste("1.2.3.4:", Of::Server, "7777"), "1.2.3.4:7777");
        assert_eq!(paste("1.2.3.4", Of::Player, "2001:db8::1"), "2001:db8::1");
        assert_eq!(paste("1.2.", Of::Player, "3.4"), "1.2.3.4");
        assert_eq!(server(&"1".repeat(99)).len(), LONGEST);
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
