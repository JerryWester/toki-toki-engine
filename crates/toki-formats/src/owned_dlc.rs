//! Which downloadable content somebody owns.
//!
//! The archives of every copy hold all of it, so they don't tell. The game asks
//! Steam for the numbers in its table at 0x14148dbc0. The engine reads the page
//! that Steam's store shows somebody who is signed in, as a saved file:
//! <https://store.steampowered.com/dynamicstore/userdata/>.

use std::collections::HashSet;

/// The key of what every copy has, and those of characters that the game gives
/// out while it is played. No pack has them.
const FREE_KEYS: [u32; 4] = [0, 19, 28, 29];

/// The keys of `chara_select_table.cst` (counted from 0), and the packs on Steam
/// that each comes with. Which key is which was found with the exe's list of
/// characters (0x1410cc670) and its conditions (0x1402b9d50). Those two do not
/// cover keys 1 and 12, which go by the packs' names, nor one of key 16's.
const PACKS: &[(u32, &[u32])] = &[
    (1, &[PRE_ORDER]),
    (2, &[SUPER_1]),
    (3, &[SUPER_2]),
    (4, &[SUPER_3]),
    (5, &[SUPER_4]),
    (6, &[EXTRA_1]),
    (7, &[EXTRA_2]),
    (8, &[EXTRA_3]),
    (9, &[EXTRA_4]),
    (10, &[ULTRA_1]),
    (11, &[ULTRA_2]),
    (12, &[SUPER_PASS, FUTURE_TRUNKS]),
    (16, &[SUPER_4]),
    (30, &[LEGENDARY_1]),
    (31, &[LEGENDARY_2]),
    (32, &[CONTON_CITY_VOTE]),
    (36, &[HERO_OF_JUSTICE_1]),
    (38, &[HERO_OF_JUSTICE_2]),
    (41, &[FUTURE_SAGA_1]),
    (43, &[FUTURE_SAGA_2]),
    (44, &[DAIMA]),
    (45, &[FUTURE_SAGA_3]),
    (49, &[FUTURE_SAGA_4]),
];

/// The conditions of items (0x1402b9d50) that ask for a pack. It is the one of
/// the same version of the game, by the exe's tables of packs (0x14148dbc0) and
/// of versions (0x1402ba640).
const ITEM_PACKS: &[(u16, u32)] = &[
    (0, PRE_ORDER),
    (1, SUPER_PASS),
    (2, PRE_ORDER),
    (5, SUPER_1),
    (6, SUPER_2),
    (7, SUPER_3),
    (8, SUPER_4),
    (22, EXTRA_1),
    (23, EXTRA_2),
    (27, FIGHTERZ_BONUS),
    (30, EXTRA_3),
    (31, EXTRA_4),
    (35, ULTRA_1),
    (36, ULTRA_2),
    (42, LEGENDARY_1),
    (44, LEGENDARY_2),
    (46, CONTON_CITY_VOTE),
    (48, HERO_OF_JUSTICE_1),
    (50, HERO_OF_JUSTICE_2),
    (55, FUTURE_SAGA_1),
    (57, FUTURE_SAGA_2),
    (59, DAIMA),
    (61, FUTURE_SAGA_3),
    (64, FUTURE_SAGA_4),
];

/// Those that ask for some other pack or are never met. 13 to 17 ask for one
/// too, but only skills have them that the instructors Cooler, Android 16, Gohan
/// (Future), Bardock and Whis teach everybody.
const CLOSED: &[u16] = &[18, 19, 20, 21, 26, 28, 39, 41, 53, 63];

const SUPER_PASS: u32 = 507_510;
const SUPER_1: u32 = 508_400;
pub(crate) const SUPER_2: u32 = 508_401;
const SUPER_3: u32 = 508_402;
pub(crate) const SUPER_4: u32 = 508_403;
const FUTURE_TRUNKS: u32 = 508_404;
const PRE_ORDER: u32 = 508_405;
const EXTRA_1: u32 = 739_281;
const EXTRA_2: u32 = 739_282;
/// The clothes of Android 21.
const FIGHTERZ_BONUS: u32 = 740_141;
const EXTRA_3: u32 = 740_142;
pub(crate) const EXTRA_4: u32 = 740_143;
const ULTRA_1: u32 = 740_160;
const ULTRA_2: u32 = 1_108_461;
const LEGENDARY_1: u32 = 1_507_380;
pub(crate) const LEGENDARY_2: u32 = 1_744_080;
const CONTON_CITY_VOTE: u32 = 1_999_190;
const HERO_OF_JUSTICE_1: u32 = 2_161_540;
pub(crate) const HERO_OF_JUSTICE_2: u32 = 2_377_310;
pub(crate) const FUTURE_SAGA_1: u32 = 2_814_240;
pub(crate) const FUTURE_SAGA_2: u32 = 3_188_680;
const DAIMA: u32 = 3_387_210;
pub(crate) const FUTURE_SAGA_3: u32 = 3_839_310;
pub(crate) const FUTURE_SAGA_4: u32 = 3_905_260;

/// The packs that somebody owns, by their numbers on Steam.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnedDlc {
    apps: HashSet<u32>,
}

impl OwnedDlc {
    /// Reads the saved page. Keeps only what the select screens ask for.
    /// `None` if it is another file.
    pub fn parse(page: &str) -> Option<Self> {
        let (_, list) = page.split_once("\"rgOwnedApps\"")?;
        let list = list.trim_start().strip_prefix(':')?.trim_start();
        let (list, _) = list.strip_prefix('[')?.split_once(']')?;
        let is_pack = |app: &u32| {
            (PACKS.iter()).any(|(_, packs)| packs.contains(app))
                || ITEM_PACKS.iter().any(|(_, pack)| pack == app)
        };
        let apps = list.split(',').filter_map(|app| app.trim().parse().ok());
        Some(Self {
            apps: apps.filter(is_pack).collect(),
        })
    }

    /// Every pack there is.
    pub fn everything() -> Self {
        let packs = PACKS.iter().flat_map(|(_, packs)| packs.iter());
        let packs = packs.chain(ITEM_PACKS.iter().map(|(_, pack)| pack));
        Self {
            apps: packs.copied().collect(),
        }
    }

    pub fn packs(&self) -> usize {
        self.apps.len()
    }

    pub(crate) fn has_any(&self, packs: &[u32]) -> bool {
        packs.iter().any(|app| self.apps.contains(app))
    }

    /// Whether the condition of an item is met. The others only ask for a version
    /// of the game, and 29 for something that is 0.
    pub fn meets(&self, condition: u16) -> bool {
        match ITEM_PACKS.iter().find(|(c, _)| *c == condition) {
            Some((_, pack)) => self.apps.contains(pack),
            None => !CLOSED.contains(&condition),
        }
    }

    /// Whether one of the keys (one per bit) is there. Unknown ones are not.
    pub fn opens(&self, keys: u64) -> bool {
        let has = |key: u32| keys >> key & 1 != 0;
        FREE_KEYS.into_iter().any(has)
            || (PACKS.iter()).any(|&(key, packs)| has(key) && self.has_any(packs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_ask_for_a_version_or_a_pack() {
        let page = format!("{{\"rgOwnedApps\":[{DAIMA}]}}");
        let owned = OwnedDlc::parse(&page).unwrap();
        for condition in [9, 13, 16, 24, 29, 59, 66, 0x44, 0xFFFF] {
            assert!(owned.meets(condition), "{condition}");
        }
        for condition in [5, 18, 39, 61, 63] {
            assert!(!owned.meets(condition), "{condition}");
        }
        let all = OwnedDlc::everything();
        assert!(all.meets(5) && all.meets(61) && !all.meets(18));
    }

    #[test]
    fn only_owned_packs_open_something() {
        let page = r#"{"rgWishlist":[508401],"rgOwnedApps": [10, 454650,508400 ],"rgX":[739281]}"#;
        let owned = OwnedDlc::parse(page).unwrap();
        assert_eq!(owned.packs(), 1);
        assert!(owned.opens(1 << 2));
        for closed in [1, 3, 6, 12, 40] {
            assert!(!owned.opens(1 << closed), "{closed}");
        }
        for owned in [owned, OwnedDlc::default()] {
            assert!(owned.opens(1) && owned.opens(1 << 29) && !owned.opens(0));
        }
    }

    #[test]
    fn other_files_are_not_taken_for_the_page() {
        for page in [
            "",
            "{}",
            "\"rgOwnedApps\"",
            "\"rgOwnedApps\":[1,2",
            "\"rgOwnedApps\":{}",
        ] {
            assert_eq!(OwnedDlc::parse(page), None, "{page}");
        }
        assert_eq!(OwnedDlc::parse("\"rgOwnedApps\":[]").unwrap().packs(), 0);
    }
}
