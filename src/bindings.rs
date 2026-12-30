//! Global shortcuts and modifier badges share this single table.
//! Cmd and Ctrl are intentionally distinct: Ctrl+O/I traverse Vim history.
use crate::preview::Action;
use oxiview::desktop::{KeyCode as Key, KeyModifiers};

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Command,
    Control,
    Opt,
}
use Hold::*;

fn held(m: KeyModifiers) -> Option<Hold> {
    match (m.meta, m.control, m.alt) {
        (true, false, false) => Some(Command),
        (false, true, false) => Some(Control),
        (false, false, true) => Some(Opt),
        _ => None,
    }
}

struct Binding {
    hold: Hold,
    code: Key,
    shift: bool,
    action: Action,
    cap: &'static str,
}
macro_rules! bind {
    ($mod:ident,$key:ident,$a:expr,$label:literal) => {
        Binding {
            hold: $mod,
            code: Key::$key,
            shift: false,
            action: $a,
            cap: $label,
        }
    };
    ($mod:ident,shift $key:ident,$a:expr,$label:literal) => {
        Binding {
            hold: $mod,
            code: Key::$key,
            shift: true,
            action: $a,
            cap: concat!("⇧", $label),
        }
    };
}
use Action::*;
const KEYS: &[Binding] = &[
    bind!(Command, Digit1, Read, "1"),
    bind!(Command, Digit2, Write, "2"),
    bind!(Command, Digit3, Split, "3"),
    bind!(Control, Digit1, Read, "1"),
    bind!(Control, Digit2, Write, "2"),
    bind!(Control, Digit3, Split, "3"),
    bind!(Command, KeyO, Open, "O"),
    bind!(Command, KeyF, Find, "F"),
    bind!(Command, KeyL, Jump, "L"),
    bind!(Command, KeyE, External, "E"),
    bind!(Command, KeyB, Sidebar, "B"),
    bind!(Command, KeyK, Menu, "K"),
    bind!(Command, KeyS, Save, "S"),
    bind!(Control, KeyS, Save, "S"),
    bind!(Command,shift KeyS,Skin,"S"),
    bind!(Control,shift KeyS,Skin,"S"),
    bind!(Command,shift KeyV,VimToggle,"V"),
    bind!(Command, KeyP, FilePicker, "P"),
    bind!(Command,shift KeyF,Grep,"F"),
    bind!(Command,shift KeyB,Buffers,"B"),
    bind!(Command,shift BracketLeft,BufferPrev,"["),
    bind!(Command,shift BracketRight,BufferNext,"]"),
    bind!(Command, KeyZ, Undo, "Z"),
    bind!(Command,shift KeyZ,Redo,"Z"),
    bind!(Command, Equal, Zoom(1), "="),
    bind!(Command,shift Equal,Zoom(1),"+"),
    bind!(Command, Minus, Zoom(-1), "−"),
    bind!(Command, Digit0, Zoom(0), "0"),
    bind!(Command, BracketLeft, Page(-1), "["),
    bind!(Command, BracketRight, Page(1), "]"),
    bind!(Control, KeyO, Back, "O"),
    bind!(Control, KeyI, Forward, "I"),
    bind!(Control, KeyF, Page(1), "F"),
    bind!(Control, KeyB, Page(-1), "B"),
    bind!(Control, Tab, BufferNext, "Tab"),
    bind!(Control,shift Tab,BufferPrev,"Tab"),
    bind!(Opt, KeyO, Open, "O"),
    bind!(Opt, KeyF, Find, "F"),
    bind!(Opt, KeyE, External, "E"),
    bind!(Opt, KeyB, Sidebar, "B"),
    bind!(Opt, KeyK, Menu, "K"),
    bind!(Opt, KeyS, Skin, "S"),
    bind!(Opt, KeyT, Theme, "T"),
    bind!(Opt, KeyV, VimToggle, "V"),
    bind!(Opt, KeyG, Grid, "G"),
    bind!(Opt, KeyP, Focus, "P"),
    bind!(Opt, KeyR, Reference, "R"),
    bind!(Opt, KeyN, Continue, "N"),
    bind!(Opt, KeyA, Analyze, "A"),
    bind!(Opt, Enter, Accept, "↵"),
    bind!(Opt, KeyX, Reject, "X"),
    bind!(Opt, KeyY, Retry, "Y"),
    bind!(Opt, BracketLeft, RefStep(-1), "["),
    bind!(Opt, BracketRight, RefStep(1), "]"),
    bind!(Opt, KeyL, Jump, "L"),
    bind!(Opt, Slash, Help, "/"),
    bind!(Opt, Escape, Cancel, "Esc"),
    bind!(Opt, Digit1, Nav(0), "1"),
    bind!(Opt, Digit2, Nav(1), "2"),
    bind!(Opt, Digit3, Nav(2), "3"),
    bind!(Opt, Digit4, Nav(3), "4"),
    bind!(Opt, Digit5, Nav(4), "5"),
    bind!(Opt, Digit6, Nav(5), "6"),
    bind!(Opt, Digit7, Nav(6), "7"),
    bind!(Opt, Digit8, Nav(7), "8"),
    bind!(Opt, Digit9, Nav(8), "9"),
];

pub fn action(key: Key, m: KeyModifiers) -> Option<Action> {
    let modifier = held(m)?;
    KEYS.iter()
        .find(|b| b.hold == modifier && b.code == key && b.shift == m.shift)
        .map(|b| b.action)
}
pub fn hint(a: Action, m: KeyModifiers) -> Option<&'static str> {
    let modifier = held(m)?;
    let b = KEYS
        .iter()
        .find(|b| b.action == a && b.hold == modifier && (!m.shift || b.shift))?;
    if m.shift {
        Some(b.cap.trim_start_matches('⇧'))
    } else {
        Some(b.cap)
    }
}

#[test]
fn badges_match_unique_dispatch_bindings() {
    for b in KEYS {
        let m = KeyModifiers {
            meta: b.hold == Command,
            control: b.hold == Control,
            alt: b.hold == Opt,
            shift: b.shift,
        };
        assert_eq!(
            KEYS.iter()
                .filter(|v| v.code == b.code && v.hold == b.hold && v.shift == b.shift)
                .count(),
            1
        );
        assert!(action(b.code, m) == Some(b.action));
        assert!(hint(b.action, m).is_some())
    }
}
