//! `#MSG` text tables (`data/msg/*.msg`): texts that the game looks up by name.
//!
//! Layout from `Common::Message::MsgData` in the decomp. The game keeps them in
//! `data1.cpk`, not in `data.cpk`.

use crate::Result;
use crate::bin_util::{check, cstr_at, expect_magic, u8_at, u16_at, u32_at};

const NAME_SIZE: usize = 0x10;
const LIST_SIZE: usize = 0x08;

/// The first text of every name in a `.msg` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MsgFile {
    entries: Vec<(String, Option<String>)>,
}

impl MsgFile {
    pub fn parse(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#MSG")?;
        let has_wide_names = u8_at(data, 0x05)? != 0;
        let has_wide_texts = u8_at(data, 0x06)? != 0;
        let string = |at: usize, is_wide: bool| {
            if is_wide {
                utf16_at(data, at)
            } else {
                cstr_at(data, at)
            }
        };
        let count = u32_at(data, 0x08)? as usize;
        let names = u32_at(data, 0x0C)? as usize;
        let lists = u32_at(data, 0x14)? as usize;
        let mut entries = Vec::new();
        for i in 0..count {
            let name = u32_at(data, names + i * NAME_SIZE)? as usize;
            let name = string(name, has_wide_names)?;
            let list = lists + i * LIST_SIZE;
            if u32_at(data, list)? == 0 {
                entries.push((name, None));
                continue;
            }
            let text = u32_at(data, list + 4)? as usize;
            let text = string(u32_at(data, text)? as usize, has_wide_texts)?;
            entries.push((name, Some(unescape(&text))));
        }
        Ok(Self { entries })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let mut named = self.entries.iter().filter(|(n, _)| n == name);
        named.find_map(|(_, text)| text.as_deref())
    }

    /// Every name and its text, in the order of the file.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        (self.entries.iter()).map(|(name, text)| (name.as_str(), text.as_deref()))
    }

    /// The text at a place in the file, by which items name theirs.
    pub fn nth(&self, index: usize) -> Option<&str> {
        self.entries.get(index)?.1.as_deref()
    }
}

/// The game's texts are written for a page with links: `God of Destruction&apos;s Roar`.
fn unescape(text: &str) -> String {
    let text = text.replace("&apos;", "'").replace("&quot;", "\"");
    let text = text.replace("&lt;", "<").replace("&gt;", ">");
    text.replace("&amp;", "&")
}

/// Reads NUL-terminated UTF-16.
fn utf16_at(data: &[u8], offset: usize) -> Result<String> {
    check(data, offset, 0)?;
    let mut units = Vec::new();
    loop {
        match u16_at(data, offset + units.len() * 2)? {
            0 => return Ok(String::from_utf16_lossy(&units)),
            unit => units.push(unit),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A `.msg` file with one text per name.
    pub(crate) fn msg(entries: &[(&str, &str)]) -> Vec<u8> {
        let n = entries.len();
        let (names, lists) = (0x20, 0x20 + n * NAME_SIZE);
        let texts = lists + n * LIST_SIZE;
        let mut d = vec![0; texts + n * NAME_SIZE];
        d[..4].copy_from_slice(b"#MSG");
        (d[5], d[6]) = (1, 1);
        let put = |d: &mut Vec<u8>, o: usize, v: usize| {
            d[o..o + 4].copy_from_slice(&(v as u32).to_le_bytes());
        };
        put(&mut d, 0x08, n);
        put(&mut d, 0x0C, names);
        put(&mut d, 0x14, lists);
        for (i, (name, text)) in entries.iter().enumerate() {
            put(&mut d, lists + i * LIST_SIZE, 1);
            put(&mut d, lists + i * LIST_SIZE + 4, texts + i * NAME_SIZE);
            for (table, s) in [(names, name), (texts, text)] {
                let at = d.len();
                put(&mut d, table + i * NAME_SIZE, at);
                d.extend(s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
            }
        }
        d
    }

    #[test]
    fn finds_texts_by_name() {
        let file = MsgFile::parse(&msg(&[("a_0000", "First"), ("a_0002", "Zweiter Ü")])).unwrap();
        assert_eq!(file.get("a_0002"), Some("Zweiter Ü"));
        assert_eq!(file.get("a_0001"), None);
    }

    #[test]
    fn escaped_characters_are_readable() {
        let text = "God of Destruction&apos;s Roar &amp; &lt;&quot;&amp;lt;&quot;&gt;";
        let file = MsgFile::parse(&msg(&[("a", text)])).unwrap();
        let shown = "God of Destruction's Roar & <\"&lt;\">";
        assert_eq!(file.get("a"), Some(shown));
        assert_eq!(file.nth(0), Some(shown));
    }

    #[test]
    fn names_can_be_8_bit() {
        let mut data = msg(&[("a", "First")]);
        // "a" and its zeros read the same in both.
        data[5] = 0;
        assert_eq!(MsgFile::parse(&data).unwrap().get("a"), Some("First"));
    }

    #[test]
    fn texts_can_be_8_bit() {
        let mut data = msg(&[("a", "B")]);
        data[6] = 0;
        assert_eq!(MsgFile::parse(&data).unwrap().get("a"), Some("B"));
    }

    #[test]
    fn cut_off_files_are_errors() {
        let whole = msg(&[("a_0000", "First")]);
        for len in 0..whole.len() {
            assert!(MsgFile::parse(&whole[..len]).is_err(), "{len}");
        }
    }
}
