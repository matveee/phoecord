//! FavoriteEmojiFirst: your favourite emojis first in the emoji autocomplete (Vencord:
//! FavoriteEmojiFirst).
//!
//! Vencord `src/plugins/favEmojiFirst/index.ts` (GPL-3.0-or-later, Copyright (c) 2023 Vendicated
//! and contributors; authors Aria, Ven) sorts the `:` autocomplete's emoji results so favourites
//! come before the rest, keeping the order inside each group, then cuts the list back to the
//! length Discord would have shown. It has no settings.
//!
//! This is the account side: the plugin learns your favourites from the account's frecency
//! settings (`GET` and `PATCH /users/@me/settings-proto/2`, and `USER_SETTINGS_PROTO_UPDATE` of
//! type 2; [`crate::favourites`] decodes them) and keeps them in [`crate::favourites::shared`].
//! The reorder is the loader's part on Phoenix, which asks that copy. Nothing in the traffic is
//! changed. Turning the plugin off forgets the favourites.

use crate::favourites::{self, Favourites};
use crate::state::{dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "favorite_emoji_first";
const ROUTE: &str = "/users/@me/settings-proto/2";
const EVENT: &[&str] = &["USER_SETTINGS_PROTO_UPDATE"];

pub struct FavoriteEmojiFirst {
    manifest: Manifest,
}

impl FavoriteEmojiFirst {
    pub fn new() -> FavoriteEmojiFirst {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "FavoriteEmojiFirst",
            env!("CARGO_PKG_VERSION"),
            "Puts your favorite emoji first in the emoji autocomplete",
        );
        m.authors = vec!["Aria".into(), "Ven".into()];
        m.vencord = Some("FavoriteEmojiFirst".into());
        FavoriteEmojiFirst { manifest: m }
    }
}

impl Default for FavoriteEmojiFirst {
    fn default() -> Self {
        Self::new()
    }
}

/// Keep what a frecency settings message (base64) says; a message that does not parse changes
/// nothing.
fn learn(proto: &Val) {
    if let Some(favourites) = proto.as_str().and_then(Favourites::from_base64) {
        favourites::shared().set(favourites);
    }
}

impl Plugin for FavoriteEmojiFirst {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestResponse { method, route } => {
                matches!(*method, "GET" | "PATCH") && *route == ROUTE
            }
            EventKind::Dispatch { name } => is_one_of(name, EVENT),
            _ => false,
        }
    }

    fn on_event(&self, _: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestResponse {
                method: "GET" | "PATCH",
                route: ROUTE,
                status: 200..=299,
                body,
            } => {
                if let Some(settings) = body.get("settings") {
                    learn(settings);
                }
            }
            Event::Dispatch { name, payload, .. } if is_one_of(name, EVENT) => {
                if let Some(settings) = dispatch_data(payload)
                    .get("settings")
                    .filter(|s| s.get("type").and_then(Val::as_i64) == Some(2))
                    .and_then(|s| s.get("proto"))
                {
                    learn(settings);
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use crate::volume_booster::base64;

    /// The favourites are process-wide: tests that set them run one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// `FrecencyUserSettings { favorite_emojis { emojis } }` in base64.
    fn proto(emojis: &[&str]) -> String {
        let mut inner = Vec::new();
        for e in emojis {
            inner.push(0x0A);
            inner.push(e.len() as u8);
            inner.extend_from_slice(e.as_bytes());
        }
        let mut out = vec![0x2A, inner.len() as u8]; // field 5
        out.extend(inner);
        base64::encode(&out)
    }

    fn response(method: &'static str, route: &'static str, status: u16, body: &str) -> Verdict {
        let mut body = j(body);
        FavoriteEmojiFirst::new().on_event(
            &mut Rec::default(),
            Event::RestResponse {
                method,
                route,
                status,
                body: &mut body,
            },
        )
    }

    #[test]
    fn it_asks_for_the_frecency_settings_only() {
        let p = FavoriteEmojiFirst::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: ROUTE
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/@me/settings-proto/1"
        }));
        assert!(!p.wants(&EventKind::RestRequest {
            method: "PATCH",
            route: ROUTE
        }));
        assert!(p.wants(&EventKind::Dispatch {
            name: "USER_SETTINGS_PROTO_UPDATE"
        }));
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }

    #[test]
    fn the_rest_answer_and_the_gateway_update_set_the_favourites() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let shared = favourites::shared();
        let v = response(
            "GET",
            ROUTE,
            200,
            &format!(r#"{{"settings":"{}"}}"#, proto(&["\u{1F9EA}"])),
        );
        assert_eq!(v, Verdict::Pass);
        assert!(shared.is_favourite("\u{1F9EA}"));

        let plugin = FavoriteEmojiFirst::new();
        let update = |kind: u8, emoji: &str| {
            let mut payload = j(&format!(
                r#"{{"d":{{"settings":{{"type":{kind},"proto":"{}"}},"partial":true}}}}"#,
                proto(&[emoji])
            ));
            let mut extra = Vec::new();
            plugin.on_event(
                &mut Rec::default(),
                Event::Dispatch {
                    name: "USER_SETTINGS_PROTO_UPDATE",
                    payload: &mut payload,
                    extra: &mut extra,
                },
            )
        };
        // Another settings type is not read.
        assert_eq!(update(1, "\u{1F9EB}"), Verdict::Pass);
        assert!(!shared.is_favourite("\u{1F9EB}"));
        assert_eq!(update(2, "\u{1F9EB}"), Verdict::Pass);
        assert!(shared.is_favourite("\u{1F9EB}") && !shared.is_favourite("\u{1F9EA}"));
    }

    #[test]
    fn a_failed_or_broken_answer_changes_nothing() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let shared = favourites::shared();
        response(
            "GET",
            ROUTE,
            200,
            &format!(r#"{{"settings":"{}"}}"#, proto(&["\u{1F9EC}"])),
        );
        response(
            "GET",
            ROUTE,
            500,
            &format!(r#"{{"settings":"{}"}}"#, proto(&["\u{1F9ED}"])),
        );
        response("GET", ROUTE, 200, r#"{"settings":"!!!"}"#);
        response("GET", ROUTE, 200, r#"{"message":"nope"}"#);
        assert!(shared.is_favourite("\u{1F9EC}") && !shared.is_favourite("\u{1F9ED}"));
    }
}
