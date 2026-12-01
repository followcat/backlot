//! The stage's stderr timeline. Every `stage:` line goes through one
//! emitter that collapses a run of consecutive identical lines into
//! `<line> ×N` when the run breaks — a steady loop reads as events,
//! and a repeated write or probe failure stays one line plus a count.
//! Semantic lines (starts, stops, refusals) are distinct, so they
//! always print.

use std::cell::RefCell;

/// Consecutive-duplicate collapse for the stage's log lines.
/// `feed` takes one logical line and answers the text to print now:
/// the new line, preceded by the run's `×N` total when one breaks.
#[derive(Default)]
pub(crate) struct LogLines {
    last: Option<String>,
    extra: u32,
}

impl LogLines {
    /// One timeline line in, what to print out.
    pub(crate) fn feed(&mut self, text: &str) -> Vec<String> {
        if self.last.as_deref() == Some(text) {
            self.extra += 1;
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.extra > 0 {
            out.push(format!(
                "{} ×{}",
                self.last.as_deref().unwrap_or_default(),
                self.extra + 1
            ));
            self.extra = 0;
        }
        out.push(text.to_string());
        self.last = Some(text.to_string());
        out
    }
}

thread_local! {
    /// The single-threaded stage's shared emitter.
    static LINES: RefCell<LogLines> = RefCell::new(LogLines::default());
    #[cfg(test)]
    static CAPTURE: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

#[cfg(test)]
struct CaptureGuard;

#[cfg(test)]
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CAPTURE.with(|c| {
            *c.borrow_mut() = None;
        });
    }
}

/// Capture every `stage_log!` call on the current thread while running `f`.
#[cfg(test)]
pub(crate) async fn capture_async<F, Fut, T>(f: F) -> (T, Vec<String>)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    CAPTURE.with(|c| {
        *c.borrow_mut() = Some(Vec::new());
    });
    let _guard = CaptureGuard;
    let out = f().await;
    let lines = CAPTURE.with(|c| c.borrow_mut().take().unwrap_or_default());
    (out, lines)
}

/// Print one `stage:` line through the shared collapse.
pub(crate) fn line(text: &str) {
    #[cfg(test)]
    CAPTURE.with(|c| {
        if let Some(buf) = c.borrow_mut().as_mut() {
            buf.push(text.to_string());
        }
    });
    LINES.with(|l| {
        for out in l.borrow_mut().feed(text) {
            eprintln!("stage: {out}");
        }
    });
}

/// `stage_log!("… {arg}")` — `eprintln!("stage: …")` through the
/// collapsing timeline.
macro_rules! stage_log {
    ($($t:tt)*) => {
        crate::stagelog::line(&format!($($t)*))
    };
}
pub(crate) use stage_log;
