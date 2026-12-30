//! Right-to-left layout.
//!
//! Freya lays every row out left to right and has no RTL mode, so a screen that reads
//! right to left mirrors itself: the children of a row go in the other order, and the
//! padding that was on the right moves to the left. Text direction, text alignment and
//! the font are handled app-wide in `i18n` and `theme`; this module is only for the
//! boxes.

use freya::prelude::{Alignment, Element, Gaps};

use crate::i18n;

/// The children of a row, in the order the current language reads them.
pub fn row(children: Vec<Element>) -> Vec<Element> {
    if i18n::rtl() {
        let mut children = children;
        children.reverse();
        children
    } else {
        children
    }
}

/// Padding, with the left and right sides swapped when the language reads right to left.
pub fn gaps(top: f32, right: f32, bottom: f32, left: f32) -> Gaps {
    if i18n::rtl() {
        Gaps::new(top, left, bottom, right)
    } else {
        Gaps::new(top, right, bottom, left)
    }
}

/// A horizontal offset that leads in the direction the language reads.
pub fn lead(offset: f32) -> f32 {
    if i18n::rtl() { -offset } else { offset }
}

/// The edge a row starts from: left in English, right in Arabic.
pub fn align_lead() -> Alignment {
    if i18n::rtl() {
        Alignment::End
    } else {
        Alignment::Start
    }
}

/// The edge a row ends on: right in English, left in Arabic.
pub fn align_trail() -> Alignment {
    if i18n::rtl() {
        Alignment::Start
    } else {
        Alignment::End
    }
}
