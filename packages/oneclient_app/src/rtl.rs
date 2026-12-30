//! Right-to-left layout.
//!
//! Freya lays every row out left to right and has no RTL mode, so a screen that reads
//! right to left mirrors itself: the children of a row go in the other order, and the
//! padding that was on the right moves to the left. Text direction, text alignment and
//! the font are handled app-wide in `i18n` and `theme`; this module is only for the
//! boxes.

use freya::prelude::{Element, Gaps};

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

/// The same gaps, with the left and right sides swapped when the language reads right
/// to left.
pub fn gaps(gaps: Gaps) -> Gaps {
    if i18n::rtl() {
        Gaps::new(gaps.top, gaps.left, gaps.bottom, gaps.right)
    } else {
        gaps
    }
}

/// A horizontal offset that leads in the direction the language reads.
pub fn lead(offset: f32) -> f32 {
    if i18n::rtl() { -offset } else { offset }
}
