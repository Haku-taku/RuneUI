//! Localised shortcut labels: `ui-core` keeps the chord, this layer names its keys.

use ui_core::{Key, KeyChord, Modifiers};
use ui_i18n::Msg;

use crate::cx::Cx;
use crate::messages::Messages;

/// A short readable form, e.g. `Ctrl + Shift + K`.
pub fn shortcut_label(chord: &KeyChord, cx: &Cx<'_, '_>) -> String {
    shortcut_label_in(cx.messages(), chord)
}

/// The same, for a caller that has the messages but no build context.
pub fn shortcut_label_in(messages: &dyn Messages, chord: &KeyChord) -> String {
    let mut out = modifiers_label_in(messages, chord.mods);
    out.push_str(&key_label_in(messages, chord.key));
    out
}

/// The held modifiers, ready to be followed by a key: `Ctrl + Shift + `.
pub fn modifiers_label(mods: Modifiers, cx: &Cx<'_, '_>) -> String {
    modifiers_label_in(cx.messages(), mods)
}

fn modifiers_label_in(messages: &dyn Messages, mods: Modifiers) -> String {
    let mut out = String::new();
    for (held, msg) in [
        (mods.ctrl, Msg::WIDGETS_SHORTCUT_CTRL),
        (mods.alt, Msg::WIDGETS_SHORTCUT_ALT),
        (mods.shift, Msg::WIDGETS_SHORTCUT_SHIFT),
        (mods.logo, Msg::WIDGETS_SHORTCUT_SUPER),
    ] {
        if held {
            out.push_str(&messages.text(msg));
            out.push_str(&messages.text(Msg::WIDGETS_SHORTCUT_SEPARATOR));
        }
    }
    out
}

fn key_label_in(messages: &dyn Messages, key: Key) -> String {
    match key {
        Key::Escape => messages.text(Msg::WIDGETS_SHORTCUT_ESCAPE).to_string(),
        Key::Enter => messages.text(Msg::WIDGETS_SHORTCUT_ENTER).to_string(),
        Key::Space => messages.text(Msg::WIDGETS_SHORTCUT_SPACE).to_string(),
        Key::Tab => messages.text(Msg::WIDGETS_SHORTCUT_TAB).to_string(),
        Key::Backspace => messages.text(Msg::WIDGETS_SHORTCUT_BACKSPACE).to_string(),
        Key::Delete => messages.text(Msg::WIDGETS_SHORTCUT_DELETE).to_string(),
        Key::Insert => messages.text(Msg::WIDGETS_SHORTCUT_INSERT).to_string(),
        Key::Home => messages.text(Msg::WIDGETS_SHORTCUT_HOME).to_string(),
        Key::End => messages.text(Msg::WIDGETS_SHORTCUT_END).to_string(),
        Key::PageUp => messages.text(Msg::WIDGETS_SHORTCUT_PAGE_UP).to_string(),
        Key::PageDown => messages.text(Msg::WIDGETS_SHORTCUT_PAGE_DOWN).to_string(),
        Key::Left => messages.text(Msg::WIDGETS_SHORTCUT_LEFT).to_string(),
        Key::Right => messages.text(Msg::WIDGETS_SHORTCUT_RIGHT).to_string(),
        Key::Up => messages.text(Msg::WIDGETS_SHORTCUT_UP).to_string(),
        Key::Down => messages.text(Msg::WIDGETS_SHORTCUT_DOWN).to_string(),
        // A keyboard legend, not UI copy: no locale spells these differently.
        Key::Print => "Print".to_string(),
        Key::Menu => "Menu".to_string(),
        Key::Function(n) => format!("F{n}"),
        // Letters are data, not UI copy: the chord keeps the character the user typed.
        Key::Char(c) => c.to_uppercase().to_string(),
    }
}
