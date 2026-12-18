//! Translate's button in the message hover bar (task P.96): the Translate icon (the client's own
//! `Language` icon, 文A) between the client's reply, forward and edit buttons and its "more" one, as
//! Vencord's Translate puts it in the message popover. A click translates the message exactly
//! like the "Translate" entry of the message menu and the button at the row's bottom right do: it
//! delivers the Translate plugin's `translate` menu action for (channel, message).
//!
//! **Where.** The client builds the bar with one small function per button,
//! `button(chain, shown, ctx) -> chain` (`phoecord_sigs::locate::hover_bar`): `chain` is the `Div`
//! the bar is built in, `shown` points at a bool that says whether the bar has the button for
//! this message. The "more" button is the last; a detour on its builder pushes PhoeCord's button
//! onto the chain first and then lets the client's builder add its own, so Translate sits just left
//! of "…". Nothing of the client's is changed, replaced or moved: it is one more child on the
//! bar's `Div`, made with the same element functions as the chat bar's icons
//! ([`super::chat_bar`]) and the media buttons ([`super::media_buttons`]), whose click goes through
//! [`crate::hooks::click::route`].
//!
//! **Which message.** The bar is built inside the message row's render: the row hook
//! ([`super::row_ui`]) says which message that is ([`header_nodes::rendering`]). The channel is
//! the one Translate's plugin learnt the message in
//! (`phoecord_plugins::translate::shared_translations`), else the one of the last row drawn. A
//! bar built outside a row render, or for a message whose channel is not known, gets no button.
//!
//! **Safe to leave alone.** The detour only pushes a child; with the plugin off, without the
//! element functions, with the flag false, with no message, or when the chain does not look like a
//! `Div` ([`Builders::describe_div`]), the client's builder runs as if nothing was hooked. A panic
//! switches this hook off alone ([`Breaker`]). The first calls log what they saw (the chain, the
//! message, whether the button was pushed): `hover button:` lines in `loader.log`.
//!
//! Not run on Phoenix yet (2.5.1): the live check wants a Stable 2.0.101652 with Translate on,
//! hovering a message.

use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Child, Click, Hover, intern};
use crate::hooks::guard::{Breaker, LogFn};
use crate::hooks::hover_card::{self, Tip};
use crate::hooks::style::{Align, Direction, Hsla, Justify, Length, Style};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Id in the loader log, and the name of this hook's own breaker.
pub const ID: &str = "hover_button";

/// The click keys of the buttons: past the other surfaces' bases.
pub const HOVER_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (16 << 20);

/// How many messages' buttons are kept at once; an older one's key then means a newer message.
pub const SLOTS: usize = 512;

/// The client's icon of the button: 文A.
pub const ICON: &str = "icons/Language.svg";

/// What stands in for the icon where the client cannot draw it.
pub const ICON_TEXT: &str = "\u{6587}A";

/// The side of the button, in pixels, and of its icon.
const SIDE: f32 = 28.0;
const ICON_SIZE: f32 = 20.0;

/// The client's own icons' grey on the dark theme.
const ICON_GREY: u32 = 0x00b5_bac1;

/// How dim the button is until the pointer is over it.
const DIM: f32 = 0.8;

/// The tooltip's width.
const TIP_WIDTH: f32 = 84.0;

/// How many calls the log tells about (the rest are only counted).
const LOGGED: usize = 8;

/// Why a bar gets no button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// The client's flag says the bar has no "more" button for this message.
    NotShown,
    /// No message row is rendering on this thread.
    NoMessage,
    /// Nothing tells which channel the message is in.
    NoChannel,
}

impl Skip {
    pub const fn why(self) -> &'static str {
        match self {
            Skip::NotShown => "the bar has no more button for this message",
            Skip::NoMessage => "no message row is rendering",
            Skip::NoChannel => "the message's channel is not known",
        }
    }
}

/// Whether a bar gets the button, and for which (channel, message). The flag is the byte the
/// client's builder tests first (`1`: shown).
pub fn wanted(
    shown: Option<u8>,
    message: Option<u64>,
    channel: Option<u64>,
) -> Result<(u64, u64), Skip> {
    if shown != Some(1) {
        return Err(Skip::NotShown);
    }
    let message = message.filter(|&m| m != 0).ok_or(Skip::NoMessage)?;
    let channel = channel.filter(|&c| c != 0).ok_or(Skip::NoChannel)?;
    Ok((channel, message))
}

/// The messages the buttons are for, by click key.
struct Slots {
    ring: Vec<(u64, u64)>,
    next: usize,
    by_message: HashMap<(u64, u64), usize>,
}

impl Slots {
    fn new() -> Slots {
        Slots {
            ring: Vec::new(),
            next: 0,
            by_message: HashMap::new(),
        }
    }

    /// The slot of (channel, message), made if it is new. A full ring gives the oldest slot away.
    fn slot(&mut self, channel: u64, message: u64) -> usize {
        if let Some(&slot) = self.by_message.get(&(channel, message)) {
            return slot;
        }
        let slot = self.next;
        self.next = (self.next + 1) % SLOTS;
        if let Some(old) = self.ring.get_mut(slot) {
            self.by_message.remove(old);
            *old = (channel, message);
        } else {
            self.ring.push((channel, message));
        }
        self.by_message.insert((channel, message), slot);
        slot
    }

    fn get(&self, slot: usize) -> Option<(u64, u64)> {
        self.ring.get(slot).copied()
    }
}

/// What a click does: translates (channel, message). It runs on the UI thread, so it must hand
/// the work to another thread.
pub type Action = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// The messages and what a click does, shared by the detour and the click route.
pub struct HoverClicks {
    slots: Mutex<Slots>,
    action: Action,
}

impl HoverClicks {
    pub fn new(action: Action) -> Arc<HoverClicks> {
        Arc::new(HoverClicks {
            slots: Mutex::new(Slots::new()),
            action,
        })
    }

    fn slot(&self, channel: u64, message: u64) -> usize {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .slot(channel, message)
    }

    /// Runs the click of `slot` (a key less [`HOVER_KEYS`]).
    pub fn press(&self, slot: usize) {
        let message = self
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(slot);
        if let Some((channel, message)) = message {
            (self.action)(channel, message);
        }
    }

    /// Sends the clicks of [`HOVER_KEYS`] here; `false` when they cannot be routed.
    pub fn route(self: &Arc<Self>) -> bool {
        let clicks = self.clone();
        crate::hooks::click::route(HOVER_KEYS, move |slot, _app| clicks.press(slot))
    }
}

/// Where the channel of a message comes from.
pub trait Channels: Send + Sync + 'static {
    fn channel_of(&self, message: u64) -> Option<u64>;
}

/// Translate's own record of the messages it saw, then the row hook's last channel.
pub struct TranslateChannels;

impl Channels for TranslateChannels {
    fn channel_of(&self, message: u64) -> Option<u64> {
        phoecord_plugins::translate::shared_translations()
            .channel_of(message)
            .or_else(crate::hooks::row_ui::last_channel)
    }
}

/// The button of one message.
pub struct HoverButton<M: Memory + Send + Sync + 'static> {
    memory: M,
    builders: Builders,
    clicks: Arc<HoverClicks>,
    channels: Box<dyn Channels>,
    tip: String,
    log: LogFn,
    seen: AtomicUsize,
}

impl<M: Memory + Send + Sync + 'static> HoverButton<M> {
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects); `before`
    /// may run only on the client's UI thread, from inside the "more" builder of the hover bar,
    /// during the message row's render.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        clicks: Arc<HoverClicks>,
        channels: Box<dyn Channels>,
        tip: String,
        log: LogFn,
    ) -> Self {
        HoverButton {
            memory,
            builders,
            clicks,
            channels,
            tip,
            log,
            seen: AtomicUsize::new(0),
        }
    }

    fn say(&self, line: impl FnOnce() -> String) {
        if self.seen.fetch_add(1, Ordering::Relaxed) < LOGGED {
            (self.log)(&format!("{ID}: {}", line()));
        }
    }

    /// The button as one element, for `slot`; `None` when it cannot be made.
    ///
    /// # Safety
    /// As [`HoverButton::new`]; the element is used once.
    unsafe fn element(&self, slot: usize) -> Option<Child> {
        let id = intern(&format!("phoecord-hover-translate-{slot}"))?;
        let group = intern(&format!("phoecord-hover-translate-tip-{slot}"))?;
        // SAFETY: forwarded from the caller's contract.
        let icon = unsafe { self.builders.icon(ICON, ICON_SIZE, ICON_GREY) }
            .or_else(|| intern(ICON_TEXT).map(Child::Text))?;
        let children = [icon];
        let button = Block {
            style: Style {
                flex: Some(Direction::Row),
                align: Some(Align::Center),
                justify: Some(Justify::Center),
                width: Some(Length::Px(SIDE)),
                height: Some(Length::Px(SIDE)),
                radius: Some(4.0),
                shrink: Some(0.0),
                pointer: true,
                text_color: Some(Hsla::rgb(ICON_GREY, 1.0)),
                ..Style::default()
            },
            click: Some(Click {
                id,
                key: HOVER_KEYS + slot,
            }),
            children: &children,
            hover: Hover::Lift { group: id, until: DIM },
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract.
        let built = unsafe { self.builders.block(&button) }.ok()?;
        if !built.clickable {
            return None;
        }
        // SAFETY: as above; `built.element` is used here only.
        Some(unsafe {
            hover_card::tipped(
                &self.builders,
                &self.memory,
                built.element,
                &Tip {
                    group,
                    text: &self.tip,
                    width: TIP_WIDTH,
                    top: -34.0,
                },
            )
        })
    }

    /// Pushes the button onto `chain`, the `Div` the bar is built in, when the bar gets one.
    /// Returns whether it did.
    ///
    /// # Safety
    /// As [`HoverButton::new`]; `chain` is the first and `shown` the second argument of the
    /// client's "more" builder.
    pub unsafe fn before(&self, chain: usize, shown: usize) -> bool {
        let mut flag = [0u8; 1];
        let flag = self.memory.read(shown, &mut flag).then_some(flag[0]);
        let message = crate::hooks::header_nodes::rendering();
        let channel = message.and_then(|m| self.channels.channel_of(m));
        let (channel, message) = match wanted(flag, message, channel) {
            Ok(found) => found,
            Err(Skip::NotShown) => return false,
            Err(skip) => {
                self.say(|| format!("no button ({})", skip.why()));
                return false;
            }
        };
        // SAFETY: the caller's contract: `chain` is the Div of this very build.
        if unsafe { self.builders.describe_div(&self.memory, chain) }.is_none() {
            self.say(|| format!("no button (the chain {chain:#x} does not look like a Div)"));
            return false;
        }
        let slot = self.clicks.slot(channel, message);
        // SAFETY: as above.
        let Some(child) = (unsafe { self.element(slot) }) else {
            self.say(|| "no button (the element could not be made)".into());
            return false;
        };
        // SAFETY: as above; the element is consumed by the push.
        let pushed = unsafe { self.builders.push_into(chain, child) };
        self.say(|| {
            format!(
                "message {message} in channel {channel}: {}",
                match &pushed {
                    Ok(()) => "button pushed".to_owned(),
                    Err(e) => format!("not pushed ({e:?})"),
                }
            )
        });
        pushed.is_ok()
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{Breaker, HoverButton, ID, LogFn};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `button(chain, shown, ctx) -> chain`.
    type ButtonFn = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;

    struct State {
        button: HoverButton<ProcessMemory>,
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Prepares the detour over the "more" builder at `target`; the caller installs the set.
    ///
    /// # Safety
    /// `target` must be the entry of the hover bar's "more" button builder, located by
    /// `phoecord_sigs::locate::hover_bar`; `button` must hold the client's own element functions.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        button: HoverButton<ProcessMemory>,
        log: LogFn,
    ) -> Result<(), HookError> {
        let state = State {
            button,
            log,
            breaker: Breaker::new(ID),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("already prepared".into()));
        }
        // SAFETY: forwarded from the caller's contract; `more` has the ABI of the function it
        // covers and passes every argument on unchanged.
        let hook = unsafe { set.add(target as *const (), more as ButtonFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    unsafe extern "C-unwind" fn more(chain: usize, shown: usize, ctx: usize) -> usize {
        if let Some(state) = STATE.get() {
            state.breaker.guard(
                &state.log,
                || (),
                || {
                    // SAFETY: the detour of the bar's "more" builder: the arguments are the
                    // builder's own, on the client's UI thread, inside a row's render.
                    unsafe { state.button.before(chain, shown) };
                },
            );
        }
        // SAFETY: the trampoline stored before install, called with the arguments given here.
        unsafe {
            let original: ButtonFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(chain, shown, ctx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_gets_a_button_for_a_shown_message_with_a_channel() {
        assert_eq!(wanted(Some(1), Some(7), Some(9)), Ok((9, 7)));
    }

    #[test]
    fn a_bar_without_the_flag_or_with_a_false_one_gets_none() {
        assert_eq!(wanted(None, Some(7), Some(9)), Err(Skip::NotShown));
        assert_eq!(wanted(Some(0), Some(7), Some(9)), Err(Skip::NotShown));
        assert_eq!(wanted(Some(2), Some(7), Some(9)), Err(Skip::NotShown));
    }

    #[test]
    fn a_bar_with_no_message_or_no_channel_gets_none() {
        assert_eq!(wanted(Some(1), None, Some(9)), Err(Skip::NoMessage));
        assert_eq!(wanted(Some(1), Some(0), Some(9)), Err(Skip::NoMessage));
        assert_eq!(wanted(Some(1), Some(7), None), Err(Skip::NoChannel));
        assert_eq!(wanted(Some(1), Some(7), Some(0)), Err(Skip::NoChannel));
    }

    #[test]
    fn a_message_keeps_its_slot_and_a_full_ring_gives_the_oldest_away() {
        let mut slots = Slots::new();
        let first = slots.slot(1, 100);
        assert_eq!(slots.slot(1, 100), first);
        assert_eq!(slots.get(first), Some((1, 100)));
        let second = slots.slot(1, 101);
        assert_ne!(first, second);
        for n in 0..SLOTS as u64 - 2 {
            slots.slot(2, n);
        }
        // The ring has wrapped: the next message takes the first one's slot.
        let wrapped = slots.slot(3, 1);
        assert_eq!(wrapped, first);
        assert_eq!(slots.get(first), Some((3, 1)));
        // The message that lost its slot gets a new one, and the one it took is not kept twice.
        let again = slots.slot(1, 100);
        assert_eq!(slots.get(again), Some((1, 100)));
    }

    #[test]
    fn a_click_translates_its_message_and_an_unknown_slot_does_nothing() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let clicks = HoverClicks::new(Arc::new(move |channel, message| {
            sink.lock().unwrap().push((channel, message));
        }));
        let slot = clicks.slot(5, 6);
        clicks.press(slot);
        clicks.press(SLOTS - 1);
        assert_eq!(*seen.lock().unwrap(), [(5, 6)]);
    }

    #[test]
    fn the_click_keys_are_routed_past_the_other_surfaces() {
        assert!(HOVER_KEYS >= crate::hooks::click::ROUTED_KEYS);
        assert!(HOVER_KEYS + SLOTS < crate::hooks::click::ROUTED_KEYS + (17 << 20));
    }
}
