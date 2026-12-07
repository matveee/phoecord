//! Your favourite emojis, read from the account's settings (task P.11, FavoriteEmojiFirst).
//!
//! The favourites are in Discord's `FrecencyUserSettings` protobuf (`/users/@me/settings-proto/2`,
//! base64; the gateway sends it as `USER_SETTINGS_PROTO_UPDATE` with `settings.type` 2): its
//! `favorite_emojis` (field 5) is a `FavoriteEmojis` message whose `emojis` (field 1) are strings,
//! one per emoji: the unicode character(s) of a standard emoji, the numeric id of a custom one.
//! Field numbers as published in dolfies/discord-protos (MIT). Everything else in the settings is
//! skipped and nothing is rewritten; settings that do not parse give no favourites.
//!
//! [`shared`] is the process-wide copy the on-screen side asks.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// `FrecencyUserSettings.favorite_emojis`.
const FAVORITE_EMOJIS: u64 = 5;
/// `FavoriteEmojis.emojis`.
const EMOJIS: u64 = 1;
/// The most favourites kept (Discord's own limit is far below).
const MOST: usize = 5_000;

/// The favourite emojis of the account, in the order the account lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Favourites {
    list: Vec<String>,
    set: HashSet<String>,
}

impl Favourites {
    /// The favourites of a settings message given as base64 (`None` if it is not one).
    pub fn from_base64(proto: &str) -> Option<Favourites> {
        decode(&crate::volume_booster::base64::decode(proto)?)
    }

    /// Whether `key` (a unicode emoji, or a custom emoji's id) is a favourite.
    pub fn contains(&self, key: &str) -> bool {
        self.set.contains(key)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(String::as_str)
    }

    fn new(list: Vec<String>) -> Favourites {
        let set = list.iter().cloned().collect();
        Favourites { list, set }
    }
}

fn varint(buf: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *buf.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// The `(number, bytes)` of each length-delimited field; other kinds are skipped. `None` if the
/// message is cut short or uses a group.
fn length_delimited(buf: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut at = 0;
    let mut out = Vec::new();
    while at < buf.len() {
        let tag = varint(buf, &mut at)?;
        let (number, wire) = (tag >> 3, tag & 7);
        match wire {
            0 => {
                varint(buf, &mut at)?;
            }
            1 => at = at.checked_add(8).filter(|&e| e <= buf.len())?,
            5 => at = at.checked_add(4).filter(|&e| e <= buf.len())?,
            2 => {
                let len = usize::try_from(varint(buf, &mut at)?).ok()?;
                let end = at.checked_add(len).filter(|&e| e <= buf.len())?;
                out.push((number, &buf[at..end]));
                at = end;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The favourites of a `FrecencyUserSettings` message. A settings message without
/// `favorite_emojis` has none; a message that does not parse is `None`.
pub fn decode(settings: &[u8]) -> Option<Favourites> {
    let mut list = Vec::new();
    // A repeated message field may come in pieces: merge them, as protobuf does.
    for (number, message) in length_delimited(settings)? {
        if number != FAVORITE_EMOJIS {
            continue;
        }
        for (number, text) in length_delimited(message)? {
            if number == EMOJIS && list.len() < MOST {
                list.push(String::from_utf8(text.to_vec()).ok()?);
            }
        }
    }
    Some(Favourites::new(list))
}

/// The process-wide favourites.
#[derive(Default)]
pub struct Shared(Mutex<Option<Favourites>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Option<Favourites>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace the favourites (a full settings message always carries all of them).
    pub fn set(&self, favourites: Favourites) {
        *self.lock() = Some(favourites);
    }

    /// Forget them (the plugin is off).
    pub fn clear(&self) {
        *self.lock() = None;
    }

    /// A copy; `None` until the account's settings were seen.
    pub fn get(&self) -> Option<Favourites> {
        self.lock().clone()
    }

    pub fn is_favourite(&self, key: &str) -> bool {
        self.lock().as_ref().is_some_and(|f| f.contains(key))
    }
}

/// The favourites of this process.
pub fn shared() -> Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_varint(out: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn message(number: u64, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint(&mut out, (number << 3) | 2);
        put_varint(&mut out, data.len() as u64);
        out.extend_from_slice(data);
        out
    }

    fn settings(emojis: &[&str]) -> Vec<u8> {
        let mut favourite = Vec::new();
        for e in emojis {
            favourite.extend(message(EMOJIS, e.as_bytes()));
        }
        // A neighbour field, and a varint field, around it.
        let mut out = message(4, b"sticker frecency");
        out.extend(message(FAVORITE_EMOJIS, &favourite));
        out.extend([0x08, 0x96, 0x01]);
        out
    }

    #[test]
    fn it_reads_unicode_and_custom_favourites_in_order() {
        let f = decode(&settings(&["😀", "1234567890123456", "👍🏽"])).unwrap();
        assert_eq!(
            f.iter().collect::<Vec<_>>(),
            ["😀", "1234567890123456", "👍🏽"]
        );
        assert!(f.contains("😀") && f.contains("1234567890123456"));
        assert!(!f.contains("😂"));
        assert_eq!(f.len(), 3);
    }

    #[test]
    fn settings_without_favourites_have_none() {
        let f = decode(&message(4, b"x")).unwrap();
        assert!(f.is_empty());
        assert!(decode(&[]).unwrap().is_empty());
    }

    #[test]
    fn what_does_not_parse_gives_nothing() {
        let mut cut = settings(&["😀"]);
        cut.truncate(cut.len() - 4);
        assert!(decode(&cut).is_none());
        // A group start (wire type 3) is refused.
        assert!(decode(&[0x0B]).is_none());
        // An emoji that is not UTF-8.
        assert!(decode(&message(FAVORITE_EMOJIS, &message(EMOJIS, &[0xFF, 0xFE]))).is_none());
        assert!(Favourites::from_base64("!!!").is_none());
    }

    #[test]
    fn it_reads_base64_settings() {
        let encoded = crate::volume_booster::base64::encode(&settings(&["🎉"]));
        let f = Favourites::from_base64(&encoded).unwrap();
        assert!(f.contains("🎉"));
    }

    #[test]
    fn the_shared_copy_is_replaced_and_cleared() {
        let s = Shared::default();
        assert!(s.get().is_none() && !s.is_favourite("🎉"));
        s.set(decode(&settings(&["🎉"])).unwrap());
        assert!(s.is_favourite("🎉"));
        s.set(decode(&settings(&[])).unwrap());
        assert!(!s.is_favourite("🎉"));
        s.clear();
        assert!(s.get().is_none());
    }
}
