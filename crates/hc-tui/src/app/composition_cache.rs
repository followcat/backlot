//! Sparse composition caches for animated studio chrome. A panel or
//! Hollywood frame is laid out once per spinner phase into a scratch
//! buffer; later animation-only frames copy only the cells that frame
//! actually painted. Invalidation follows fingerprints of the published
//! view and chrome state, so unchanged snapshots keep the cache warm.

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;

#[cfg(test)]
static COMPOSITION_CACHE_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// Test-only stale-render guard: a cache hit composes the same frame
/// freshly and compares the sparse cells before reusing them.
#[cfg(test)]
static STALE_RENDER_GUARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(test)]
pub(crate) fn set_composition_cache_enabled(enabled: bool) {
    COMPOSITION_CACHE_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn set_stale_render_guard(enabled: bool) {
    STALE_RENDER_GUARD.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
fn stale_render_guard_enabled() -> bool {
    STALE_RENDER_GUARD.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn composition_cache_enabled() -> bool {
    #[cfg(test)]
    {
        COMPOSITION_CACHE_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// The working glyph cycle in `studio::glyphs`.
pub(crate) const SPIN_PHASES: usize = 10;

/// The inputs the sparse cell indices depend on. `inputs` fingerprints
/// the published view and the chrome's own UI state; unlike the old
/// scheduler revision, pane output and pane-only input never change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompositionKey {
    pub inputs: u64,
    /// Wall-clock bucket for displayed age/elapsed text. The caller
    /// chooses a one-second bucket while freshly published sub-minute
    /// ages may be visible, then the coarsest correct one-minute bucket.
    pub time_bucket: u64,
    pub buffer: Rect,
    pub area: Rect,
}

struct CachedComposition<R> {
    cells: Vec<(u32, Cell)>,
    render: R,
}

/// Ten spinner-phase caches sharing one invalidation key.
pub(crate) struct CompositionCache<R> {
    key: Option<CompositionKey>,
    frames: Vec<Option<CachedComposition<R>>>,
}

impl<R> Default for CompositionCache<R> {
    fn default() -> Self {
        Self {
            key: None,
            frames: (0..SPIN_PHASES).map(|_| None).collect(),
        }
    }
}

fn copy_cells(buf: &mut Buffer, cells: &[(u32, Cell)]) {
    for &(index, ref cell) in cells {
        let index = index as usize;
        if index < buf.content.len() {
            // `clone_from` reuses the destination cell's symbol storage;
            // assigning a fresh clone allocates again for every glyph.
            buf.content[index].clone_from(cell);
        }
    }
}

impl<R: Clone> CompositionCache<R> {
    /// Render through the cache. The boolean is `true` when an existing
    /// sparse frame was reused and `false` when `render` composed it.
    pub(crate) fn render(
        &mut self,
        key: CompositionKey,
        spin: usize,
        buf: &mut Buffer,
        render: impl Fn(&mut Buffer) -> R,
    ) -> (R, bool) {
        if self.key != Some(key) {
            self.key = Some(key);
            for frame in &mut self.frames {
                *frame = None;
            }
        }
        let phase = spin % SPIN_PHASES;
        if let Some(cached) = &self.frames[phase] {
            copy_cells(buf, &cached.cells);
            #[cfg(test)]
            if stale_render_guard_enabled() {
                let mut scratch = Buffer::empty(buf.area);
                render(&mut scratch);
                let fresh: Vec<(u32, Cell)> = scratch
                    .content
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| **cell != Cell::EMPTY)
                    .map(|(index, cell)| (index as u32, cell.clone()))
                    .collect();
                assert_eq!(
                    fresh, cached.cells,
                    "stale composition cache hit for key {key:?} phase {phase}"
                );
            }
            return (cached.render.clone(), true);
        }

        let mut scratch = Buffer::empty(buf.area);
        let rendered = render(&mut scratch);
        let cells: Vec<(u32, Cell)> = scratch
            .content
            .iter()
            .enumerate()
            .filter(|(_, cell)| **cell != Cell::EMPTY)
            .map(|(index, cell)| (index as u32, cell.clone()))
            .collect();
        copy_cells(buf, &cells);
        self.frames[phase] = Some(CachedComposition {
            cells,
            render: rendered.clone(),
        });
        (rendered, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_matching_phase_copies_without_composing() {
        let mut cache = CompositionCache::<u8>::default();
        let area = Rect::new(0, 0, 3, 1);
        let key = CompositionKey {
            inputs: 1,
            time_bucket: 0,
            buffer: area,
            area,
        };
        let mut buf = Buffer::empty(area);
        let composed = std::cell::Cell::new(0);
        let (_, hit) = cache.render(key, 0, &mut buf, |scratch| {
            composed.set(composed.get() + 1);
            scratch[(1, 0)].set_symbol("x");
            7
        });
        assert!(!hit);
        buf = Buffer::empty(area);
        let (value, hit) = cache.render(key, 10, &mut buf, |scratch| {
            composed.set(composed.get() + 1);
            scratch[(1, 0)].set_symbol("x");
            9
        });
        assert!(hit);
        assert_eq!(value, 7);
        assert_eq!(buf[(1, 0)].symbol(), "x");
    }

    #[test]
    fn new_inputs_invalidate() {
        let mut cache = CompositionCache::<u8>::default();
        let area = Rect::new(0, 0, 2, 1);
        let first = CompositionKey {
            inputs: 1,
            time_bucket: 0,
            buffer: area,
            area,
        };
        let second = CompositionKey { inputs: 2, ..first };
        let mut buf = Buffer::empty(area);
        cache.render(first, 0, &mut buf, |scratch| {
            scratch[(0, 0)].set_symbol("a");
            1
        });
        let (_, hit) = cache.render(second, 0, &mut buf, |scratch| {
            scratch[(0, 0)].set_symbol("b");
            2
        });
        assert!(!hit);
        assert_eq!(buf[(0, 0)].symbol(), "b");
    }
}
