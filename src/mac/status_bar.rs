//! 창 아래 상태 표시줄: 왼쪽은 vi 모드·명령줄·알림, 오른쪽은 커서 위치.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSColor, NSFont, NSTextField, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};

/// 상태 표시줄 높이 (포인트).
pub const HEIGHT: f64 = 20.0;
const PAD: f64 = 8.0;
const RIGHT_WIDTH: f64 = 220.0;

pub struct StatusBar {
    pub view: Retained<NSView>,
    left: Retained<NSTextField>,
    right: Retained<NSTextField>,
}

impl StatusBar {
    pub fn new(mtm: MainThreadMarker, width: f64) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, HEIGHT));
        let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMaxYMargin,
        );
        let font = NSFont::userFixedPitchFontOfSize(11.0);
        let label = |x: f64, w: f64, mask: NSAutoresizingMaskOptions| {
            let field = NSTextField::labelWithString(ns_string!(""), mtm);
            field.setFrame(NSRect::new(
                NSPoint::new(x, 2.0),
                NSSize::new(w, HEIGHT - 4.0),
            ));
            field.setAutoresizingMask(mask);
            if let Some(font) = &font {
                field.setFont(Some(font));
            }
            field.setTextColor(Some(&NSColor::secondaryLabelColor()));
            view.addSubview(&field);
            field
        };
        let left = label(
            PAD,
            (width - RIGHT_WIDTH - 2.0 * PAD).max(10.0),
            NSAutoresizingMaskOptions::ViewWidthSizable,
        );
        let right = label(
            width - RIGHT_WIDTH - PAD,
            RIGHT_WIDTH,
            NSAutoresizingMaskOptions::ViewMinXMargin,
        );
        right.setAlignment(objc2_app_kit::NSTextAlignment::Right);
        Self { view, left, right }
    }

    /// 왼쪽 글. `error`면 빨간색.
    pub fn set_left(&self, text: &str, error: bool) {
        let color = if error {
            NSColor::systemRedColor()
        } else {
            NSColor::secondaryLabelColor()
        };
        self.left.setTextColor(Some(&color));
        self.left.setStringValue(&NSString::from_str(text));
    }

    pub fn set_right(&self, text: &str) {
        self.right.setStringValue(&NSString::from_str(text));
    }
}
