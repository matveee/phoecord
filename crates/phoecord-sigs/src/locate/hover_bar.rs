//! The message hover bar's button builders (P.96), where Translate's button goes: the small row of
//! icon buttons over a message (react, edit, reply, forward, more) that Phoenix shows when the
//! pointer is over it. Read on Stable 2.0.101652 (offline):
//!
//! - **a button's builder** is a small function `button(chain, shown, ctx) -> chain`: `chain` is
//!   the `Div` the bar is being built in (the builder pushes its button as a child and returns the
//!   same `Div`), `shown` points at a bool saying whether the bar has that button for this
//!   message (a builder returns the chain untouched when it is false), `ctx` is the bar's shared
//!   context. Each builder names its button with a string of the bar's element ids, `hover-bar-more`
//!   for the "more" button and `hover-bar-reply` for the reply one;
//! - **the bar builder** calls the builders one after the other (`chain = button(chain, ..)`),
//!   so the one function that calls both the reply and the more builder is the bar.
//!
//! The "more" builder is the last one in the row; a button pushed onto the chain right before
//! it (by a detour on it) sits beside the client's own, just left of "...".
//!
//! All addresses are image addresses; [`crate::targets::Targets`] turns them into RVAs.

use crate::{Found, index::Index};

/// The "more" button's element id, loaded by its builder only.
const MORE: &[u8] = b"hover-bar-more";
/// The reply button's element id, loaded by its builder only.
const REPLY: &[u8] = b"hover-bar-reply";

/// The biggest a button's builder is: they are a few dozen instructions (`0x113` bytes on
/// Stable 2.0.101652).
const BUILDER_SIZE: usize = 0x400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HoverBar {
    /// The "more" button's builder, `button(chain, shown, ctx) -> chain`, three pointer-sized
    /// arguments.
    pub more: usize,
    /// The reply button's builder, of the same shape.
    pub reply: usize,
    /// The function that calls both: the bar.
    pub bar: usize,
}

/// The hover bar's "more" builder, with the reply builder and the bar that calls them both.
pub fn hover_bar(ix: &Index<'_>) -> Found<HoverBar> {
    let more = ix
        .literal(MORE)
        .one("the hover bar's more button builder (hover-bar-more)")?;
    let reply = ix
        .literal(REPLY)
        .one("the hover bar's reply button builder (hover-bar-reply)")?;
    for (name, func) in [("more", &more), ("reply", &reply)] {
        if func.size() > BUILDER_SIZE {
            return Err(format!(
                "the hover bar's {name} builder {:#x} is {:#x} bytes, not a button builder",
                func.start,
                func.size()
            ));
        }
    }
    let mut bars = more
        .callers()
        .iter()
        .filter(|bar| bar.calls().contains(&reply.start))
        .map(|bar| bar.start)
        .collect::<Vec<_>>();
    bars.sort_unstable();
    bars.dedup();
    let bar = crate::one(
        "the function that calls the hover bar's more and reply builders",
        &bars,
    )?;
    Ok(HoverBar {
        more: more.start,
        reply: reply.start,
        bar,
    })
}
