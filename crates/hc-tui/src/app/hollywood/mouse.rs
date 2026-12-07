//! The layer's mouse dispatch: a click on the collapsed strip
//! expands it; in the expanded panel a row click selects and acts
//! like Enter, a card's Apply/Cancel/Show hits run that action, the
//! input line opens for editing, the scrollbar grabs and the wheel
//! scrolls. A press outside the expanded panel collapses it (A10.1)
//! and keeps routing to whatever is under the layer.

use ratatui::layout::Position;

use super::App;
use crate::app::input::{MouseButton, MouseEventKind, MouseInput};
use crate::app::mouse::ChromeDrag;
use crate::hollywood::LayerMode;

fn contains(rect: ratatui::layout::Rect, point: (u16, u16)) -> bool {
    rect.contains(Position {
        x: point.0,
        y: point.1,
    })
}

impl App {
    /// A press outside the expanded Call Sheet collapses it back to
    /// the pill (S5 §2, A10.1) — the press itself keeps routing, so
    /// a click on a pane focuses it and hands the keys back. An open
    /// "Show me" view swallows the press itself instead.
    pub(crate) fn hollywood_outside_press(&mut self, kind: MouseEventKind) {
        if self.hollywood.expanded()
            && matches!(kind, MouseEventKind::Down(_))
            && self.hollywood.view.is_none()
        {
            self.call_sheet_return = None;
            self.hollywood_collapse();
        }
    }

    /// The layer's mouse dispatch — called only when the press is
    /// inside `hollywood_hits.area` (or the wheel anywhere over it).
    pub(crate) fn hollywood_mouse(&mut self, mouse: MouseInput) {
        // The open "Show me" view owns the pointer until it closes.
        if self.hollywood.view.is_some() {
            self.hollywood_view_mouse(&mouse);
            return;
        }
        let point = (mouse.col, mouse.row);
        match self.hollywood.mode {
            LayerMode::Collapsed => {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    self.hollywood_toggle();
                }
            }
            LayerMode::Expanded => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if contains(self.hollywood_hits.input, point) {
                        self.hollywood_select(crate::hollywood::Target::Input);
                        self.hollywood.editing = true;
                        return;
                    }
                    // A press on another row takes Compose out of the moment, even
                    // when it hits blank chrome and selects nothing. The compose row's
                    // own margins still belong to that line.
                    if point.1 != self.hollywood_hits.input.y {
                        self.hollywood.clear_reply();
                    }
                    if contains(self.hollywood_hits.scrollbar, point)
                        && let Some(metrics) = self.hollywood_hits.metrics
                    {
                        match crate::chrome::scroll::scrollbar_thumb_grab_offset(
                            metrics,
                            self.hollywood_hits.scrollbar,
                            point.1,
                        ) {
                            Some(grab) => {
                                self.chrome_drag = Some(ChromeDrag::HollywoodScrollbar {
                                    grab_row_offset: grab,
                                });
                            }
                            None => {
                                let offset = crate::chrome::scroll::scrollbar_offset_from_row(
                                    metrics,
                                    self.hollywood_hits.scrollbar,
                                    point.1,
                                );
                                self.hollywood_scroll_to(
                                    metrics.max_offset_from_bottom.saturating_sub(offset),
                                );
                            }
                        }
                        return;
                    }
                    // A chip is its own target (S5 §2): the click
                    // selects its row (and that chip index) and runs the
                    // chip's key — `↵` chips run the row's Enter.
                    let chip = self
                        .hollywood_hits
                        .chips
                        .iter()
                        .find(|(rect, _, _)| contains(*rect, point))
                        .map(|(rect, target, key)| {
                            let idx = self
                                .hollywood_hits
                                .chips
                                .iter()
                                .filter(|(_, t, _)| t == target)
                                .position(|(r, _, _)| *r == *rect);
                            (target.clone(), *key, idx)
                        });
                    if let Some((target, key, idx)) = chip {
                        self.hollywood_select(target);
                        if idx.is_some() {
                            self.hollywood.chip_index = idx;
                        }
                        if key == '\r' {
                            self.hollywood_activate();
                        } else {
                            self.hollywood_row_key(crossterm::event::KeyCode::Char(key));
                        }
                        return;
                    }
                    // A click in the 1-cell gap between two chips
                    // selects the row instead of falling through to
                    // `hollywood_activate()`.
                    let zone = self
                        .hollywood_hits
                        .chips_zones
                        .iter()
                        .find(|(rect, _)| contains(*rect, point))
                        .map(|(_, target)| target.clone());
                    if let Some(target) = zone {
                        self.hollywood_select(target);
                        return;
                    }
                    // `STUDIOS N` header/label -> focuses/expands the STUDIOS zone.
                    if contains(self.hollywood_hits.studios_label, point) {
                        let _ = self.hollywood_focus_studios();
                        return;
                    }
                    // Strip/frame scroll carets `‹` and `›` step one chip/frame.
                    if contains(self.hollywood_hits.scroll_left, point) {
                        self.hollywood_frame_scroll(-1);
                        return;
                    }
                    if contains(self.hollywood_hits.scroll_right, point) {
                        self.hollywood_frame_scroll(1);
                        return;
                    }
                    // Clicking a waiting row or talk line selects it (focus
                    // follows); actions run via the item's action chips or
                    // keyboard shortcuts. Clicking a studio chip/frame opens
                    // that studio and collapses; `[+ new]` opens the wizard.
                    let hit = self
                        .hollywood_hits
                        .rows
                        .iter()
                        .find(|(rect, _)| contains(*rect, point))
                        .map(|(_, target)| target.clone());
                    match hit {
                        Some(crate::hollywood::Target::NewStudio) => self.hollywood_new_studio(),
                        Some(
                            target @ (crate::hollywood::Target::Studio(_)
                            | crate::hollywood::Target::Setup
                            | crate::hollywood::Target::Title),
                        ) => {
                            self.hollywood_select(target);
                            self.hollywood_activate();
                        }
                        Some(target) => {
                            let band = self.hollywood_nav_band();
                            self.hollywood_select(target.clone());
                            if let Some(index) = band.iter().position(|t| t == &target) {
                                self.hollywood_reveal_card(&band, index);
                            }
                        }
                        None => {}
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    // The title row opens the current studio's menu
                    // (S5 §2); a row's right-click selects it and
                    // opens its menu there (S3 §1).
                    if contains(self.hollywood_hits.title, point) {
                        if let Some(key) = self
                            .studio
                            .current
                            .clone()
                            .or_else(|| self.hit_map.studio_key.clone())
                        {
                            self.studio_header_menu(&key, point);
                        }
                        return;
                    }
                    let hit = self
                        .hollywood_hits
                        .rows
                        .iter()
                        .find(|(rect, _)| contains(*rect, point))
                        .map(|(_, target)| target.clone());
                    if let Some(target) = hit {
                        self.hollywood_select(target.clone());
                        self.hollywood_menu(&target, point);
                    }
                }
                MouseEventKind::ScrollUp => {
                    if self.hollywood_over_frames(point) {
                        self.hollywood_frame_scroll(-1);
                    } else {
                        self.hollywood_scroll_to(self.hollywood.scroll.saturating_sub(1));
                    }
                }
                MouseEventKind::ScrollDown => {
                    if self.hollywood_over_frames(point) {
                        self.hollywood_frame_scroll(1);
                    } else {
                        self.hollywood_scroll_to(self.hollywood.scroll.saturating_add(1));
                    }
                }
                _ => {}
            },
            LayerMode::Hidden => {}
        }
    }

    /// The point sits on the frames' block — the wheel scrolls it
    /// sideways there and the cards vertically.
    fn hollywood_over_frames(&self, point: (u16, u16)) -> bool {
        let rect = self.hollywood_frames_hit();
        !rect.is_empty() && contains(rect, point)
    }

    /// The wheel's / caret's sideways step over the frames or studio chip strip.
    fn hollywood_frame_scroll(&mut self, delta: isize) {
        let (visible, _) = self.hollywood_frame_window();
        if self.hollywood_hits.strip {
            // The strip scrolls the pinned general chip together with the
            // studios; `[+ new]` stays fixed outside the window.
            let total = self
                .hollywood_frames()
                .iter()
                .filter(|t| {
                    matches!(
                        t,
                        crate::hollywood::Target::HollywoodFrame
                            | crate::hollywood::Target::Studio(_)
                    )
                })
                .count();
            let max = total.saturating_sub(visible);
            let next =
                (self.hollywood.frame_scroll as isize + delta).clamp(0, max as isize) as usize;
            let machines = self.panel_summaries();
            let frames = crate::hollywood::frames(&machines);
            let status = self.hollywood_status();
            let (waits, _) = crate::hollywood::band_rows_with_echoes(
                &machines,
                &status,
                self.has_hollywood_cfg,
                &self.hollywood.reply_echoes,
            );
            let band_rect = self.hollywood_band_rect();
            let next_scroll = crate::hollywood::strip_normalize_scroll(
                band_rect.width,
                &frames,
                &waits,
                &status,
                self.hollywood.active_studio.as_ref(),
                Some(crate::project::LOCAL_LABEL),
                crate::panel::data::spans_machines(&machines),
                next,
                &self.shell.palette,
            );
            drop(status);
            self.hollywood.frame_scroll = next_scroll;
        } else {
            // Expanded frames pin the general frame statically; only the
            // studio/new frames after it use `frame_scroll` (1-based past `0`).
            let total = self.hollywood_frames().len().saturating_sub(1);
            let max = total.saturating_sub(visible) + 1;
            let next = if self.hollywood.frame_scroll == 0 && delta > 0 {
                2.min(max)
            } else {
                (self.hollywood.frame_scroll as isize + delta).clamp(0, max as isize) as usize
            };
            self.hollywood.frame_scroll = next;
        }
    }

    /// The scrollbar grab continues — drag math mirrors the panel's.
    pub(crate) fn hollywood_drag_scrollbar(&mut self, row: u16, grab_row_offset: u16) {
        if let Some(metrics) = self.hollywood_hits.metrics {
            let offset = crate::chrome::scroll::scrollbar_offset_from_drag_row(
                metrics,
                self.hollywood_hits.scrollbar,
                row,
                grab_row_offset,
            );
            self.hollywood_scroll_to(metrics.max_offset_from_bottom.saturating_sub(offset));
        }
    }
}
