//! Babylon studio-role peek windowing. The peeked terminal keeps its real VT
//! size; this module owns only the client-side crop offsets, geometry and
//! input, while `render` paints the movable window into one Deco frame.

mod render;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::input::{MouseEventKind, TerminalKey};
use super::{App, Instant};
use crate::popup_size::{MIN_POPUP_HEIGHT, MIN_POPUP_WIDTH};

/// The client-local window offsets of a studio peek. `y == None` is the
/// bottom anchor; scrolling up stores an explicit row offset, and reaching
/// the bottom re-arms the anchor.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct StudioPeekWindow {
    pub x: u16,
    pub y: Option<u16>,
}

/// Resolved studio peek geometry. `inner` is the visible terminal window;
/// unlike dialog chrome it has no extra padding, so a small terminal gets
/// exactly `terminal + border` cells.
#[derive(Debug, Clone, Copy)]
pub(super) struct StudioPeekGeometry {
    pub outer: Rect,
    pub border: Rect,
    pub inner: Rect,
    pub term_cols: u16,
    pub term_rows: u16,
    pub max_x: u16,
    pub max_y: u16,
}

impl StudioPeekGeometry {
    fn x_offset(self, window: StudioPeekWindow) -> u16 {
        window.x.min(self.max_x)
    }

    fn y_offset(self, window: StudioPeekWindow) -> u16 {
        window.y.unwrap_or(self.max_y).min(self.max_y)
    }
}

impl App {
    /// Whether the open peek takes the Babylon studio-peek path. Plain mode
    /// and explicit Herdr chrome keep the reference peek untouched.
    pub(super) fn studio_peek_active(&self) -> bool {
        self.peek
            .as_ref()
            .is_some_and(|peek| peek.studio_title.is_some())
            && self.shell.studio_chrome
    }

    fn studio_peek_terminal_size(&self) -> (u16, u16) {
        let Some(peek) = self.peek.as_ref() else {
            return (80, 24);
        };
        if let Some(size) = peek.pane.vt_ref().and_then(|vt| vt.size().ok()) {
            return (size.0.max(1), size.1.max(1));
        }
        self.view
            .inventory
            .get(&peek.terminal)
            .map(|term| (term.cols.max(1), term.rows.max(1)))
            .unwrap_or((80, 24))
    }

    /// Studio peek geometry: centered in the whole pane frame, sized to the
    /// observed terminal plus one border cell per side and capped with room
    /// for the outer gutter and drop shadow.
    pub(super) fn studio_peek_geometry(&self) -> Option<StudioPeekGeometry> {
        if !self.studio_peek_active() {
            return None;
        }
        let area = self.frame_area();
        let (term_cols, term_rows) = self.studio_peek_terminal_size();
        let border_w = term_cols
            .saturating_add(2)
            .min(area.width.saturating_sub(4));
        let border_h = term_rows
            .saturating_add(2)
            .min(area.height.saturating_sub(4));
        if border_w < MIN_POPUP_WIDTH || border_h < MIN_POPUP_HEIGHT {
            return None;
        }
        let gutter = u16::from(border_w + 2 <= area.width && border_h + 2 <= area.height);
        let outer_w = border_w + 2 * gutter;
        let outer_h = border_h + 2 * gutter;
        let outer = Rect::new(
            area.x + (area.width - outer_w) / 2,
            area.y + (area.height - outer_h) / 2,
            outer_w,
            outer_h,
        );
        let border = Rect::new(outer.x + gutter, outer.y + gutter, border_w, border_h);
        let inner = Rect::new(
            border.x + 1,
            border.y + 1,
            border.width.saturating_sub(2),
            border.height.saturating_sub(2),
        );
        Some(StudioPeekGeometry {
            outer,
            border,
            inner,
            term_cols,
            term_rows,
            max_x: term_cols.saturating_sub(inner.width),
            max_y: term_rows.saturating_sub(inner.height),
        })
    }

    fn scroll_studio_peek_rows(&mut self, delta: isize, page: bool) {
        let Some(geom) = self.studio_peek_geometry() else {
            return;
        };
        let Some(peek) = self.peek.as_mut() else {
            return;
        };
        let step = if page { geom.inner.height.max(1) } else { 1 };
        let current = geom.y_offset(peek.window);
        let next = if delta < 0 {
            current.saturating_sub(step)
        } else {
            current.saturating_add(step).min(geom.max_y)
        };
        peek.window.y = (next != geom.max_y).then_some(next);
    }

    fn scroll_studio_peek_cols(&mut self, delta: isize) {
        let Some(geom) = self.studio_peek_geometry() else {
            return;
        };
        if geom.max_x == 0 {
            return;
        }
        let Some(peek) = self.peek.as_mut() else {
            return;
        };
        let step = (geom.inner.width / 4).max(1);
        let current = geom.x_offset(peek.window);
        peek.window.x = if delta < 0 {
            current.saturating_sub(step)
        } else {
            current.saturating_add(step).min(geom.max_x)
        };
    }

    /// Studio peek scroll keys. Returns true when the key belonged to the
    /// window; all other keys keep their existing peek behavior.
    pub(super) fn studio_peek_scroll_key(&mut self, key: &TerminalKey) -> bool {
        if !self.studio_peek_active() || key.input.mods != hc_vt::Mods::NONE {
            return false;
        }
        match key.input.key {
            hc_vt::Key::ArrowUp => self.scroll_studio_peek_rows(-1, false),
            hc_vt::Key::ArrowDown => self.scroll_studio_peek_rows(1, false),
            hc_vt::Key::PageUp => self.scroll_studio_peek_rows(-1, true),
            hc_vt::Key::PageDown => self.scroll_studio_peek_rows(1, true),
            hc_vt::Key::Home => {
                if let Some(peek) = self.peek.as_mut() {
                    peek.window.y = Some(0);
                }
            }
            hc_vt::Key::End => {
                if let Some(peek) = self.peek.as_mut() {
                    peek.window.y = None;
                }
            }
            hc_vt::Key::ArrowLeft => self.scroll_studio_peek_cols(-1),
            hc_vt::Key::ArrowRight => self.scroll_studio_peek_cols(1),
            _ => return false,
        }
        true
    }

    /// Mouse wheel scrolling inside the studio peek's hit rect.
    pub(super) fn studio_peek_mouse(&mut self, kind: MouseEventKind, inside: bool) {
        if !inside {
            return;
        }
        match kind {
            MouseEventKind::ScrollUp => self.scroll_studio_peek_rows(-1, false),
            MouseEventKind::ScrollDown => self.scroll_studio_peek_rows(1, false),
            _ => {}
        }
    }

    /// Draw the studio peek frame and its terminal window.
    pub(super) fn draw_studio_peek(
        &mut self,
        buf: &mut Buffer,
        now: Instant,
        geom: StudioPeekGeometry,
    ) {
        render::draw_studio_peek(self, buf, now, geom);
    }
}
