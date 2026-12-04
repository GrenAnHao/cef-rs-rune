//! Mapping from CEF cursor kinds to [`rune::Cursor`].

use cef_rs_core::contracts::BrowserCursor;
use rune::Cursor;

/// Maps a [`BrowserCursor`] to the matching [`rune::Cursor`].
#[must_use]
pub fn rune_cursor_for(cursor: BrowserCursor) -> Cursor {
    match cursor {
        BrowserCursor::Arrow | BrowserCursor::ContextualMenu | BrowserCursor::CustomUnsupported => {
            Cursor::Default
        }
        BrowserCursor::IBeam | BrowserCursor::IBeamVertical => Cursor::Text,
        BrowserCursor::Crosshair => Cursor::Crosshair,
        BrowserCursor::ClosedHand => Cursor::Grabbing,
        BrowserCursor::OpenHand => Cursor::Grab,
        BrowserCursor::PointingHand => Cursor::Pointer,
        BrowserCursor::ResizeLeft => Cursor::ResizeW,
        BrowserCursor::ResizeRight => Cursor::ResizeE,
        BrowserCursor::ResizeLeftRight => Cursor::ResizeEw,
        BrowserCursor::ResizeUp => Cursor::ResizeN,
        BrowserCursor::ResizeDown => Cursor::ResizeS,
        BrowserCursor::ResizeUpDown => Cursor::ResizeNs,
        BrowserCursor::ResizeUpLeftDownRight => Cursor::ResizeNwse,
        BrowserCursor::ResizeUpRightDownLeft => Cursor::ResizeNesw,
        BrowserCursor::ResizeColumn => Cursor::ResizeColumn,
        BrowserCursor::ResizeRow => Cursor::ResizeRow,
        BrowserCursor::OperationNotAllowed => Cursor::NotAllowed,
        BrowserCursor::DragLink => Cursor::Alias,
        BrowserCursor::DragCopy => Cursor::Copy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_browser_cursor_variant() {
        let all = [
            (BrowserCursor::Arrow, Cursor::Default),
            (BrowserCursor::IBeam, Cursor::Text),
            (BrowserCursor::Crosshair, Cursor::Crosshair),
            (BrowserCursor::ClosedHand, Cursor::Grabbing),
            (BrowserCursor::OpenHand, Cursor::Grab),
            (BrowserCursor::PointingHand, Cursor::Pointer),
            (BrowserCursor::ResizeLeft, Cursor::ResizeW),
            (BrowserCursor::ResizeRight, Cursor::ResizeE),
            (BrowserCursor::ResizeLeftRight, Cursor::ResizeEw),
            (BrowserCursor::ResizeUp, Cursor::ResizeN),
            (BrowserCursor::ResizeDown, Cursor::ResizeS),
            (BrowserCursor::ResizeUpDown, Cursor::ResizeNs),
            (BrowserCursor::ResizeUpLeftDownRight, Cursor::ResizeNwse),
            (BrowserCursor::ResizeUpRightDownLeft, Cursor::ResizeNesw),
            (BrowserCursor::ResizeColumn, Cursor::ResizeColumn),
            (BrowserCursor::ResizeRow, Cursor::ResizeRow),
            (BrowserCursor::IBeamVertical, Cursor::Text),
            (BrowserCursor::OperationNotAllowed, Cursor::NotAllowed),
            (BrowserCursor::DragLink, Cursor::Alias),
            (BrowserCursor::DragCopy, Cursor::Copy),
            (BrowserCursor::ContextualMenu, Cursor::Default),
            (BrowserCursor::CustomUnsupported, Cursor::Default),
        ];
        assert_eq!(all.len(), 22);
        for (cef, expected) in all {
            assert_eq!(rune_cursor_for(cef), expected, "variant {cef:?}");
        }
    }
}
