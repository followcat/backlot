//! Dedicated OS thread driving `events.subscribe` and reconnect backoff on
//! its own Tokio current-thread runtime so synchronous work in the main
//! daemon loop never stalls socket reads and triggers the core's write timeout.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use hc_proto::client::CallError;
use hc_proto::subscribe::{SubscribeError, Subscription};
use tokio::sync::{Notify, mpsc};

use crate::cli::Fail;

/// Default poll cadence for the daemon loop (`TICK`).
pub(crate) const TICK: Duration = Duration::from_secs(1);
/// Initial reconnect backoff after an `events.subscribe` stream drop.
pub(crate) const SUB_BACKOFF_INITIAL: Duration = Duration::from_secs(1);
/// Maximum reconnect backoff between `events.subscribe` retries.
pub(crate) const SUB_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Log one `stagelog` line if one daemon step takes longer than this.
pub(crate) const SLOW_STEP_LOG_THRESHOLD: Duration = Duration::from_secs(10);

const MODE_CONNECTING: u8 = 0;
const MODE_LIVE: u8 = 1;
const MODE_POLLING: u8 = 2;
const MODE_UNSUPPORTED: u8 = 3;

/// Timing parameters for the daemon poll cadence and subscription thread.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SubTiming {
    pub tick: Duration,
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    pub slow_step_threshold: Duration,
}

impl Default for SubTiming {
    fn default() -> Self {
        Self {
            tick: TICK,
            backoff_initial: SUB_BACKOFF_INITIAL,
            backoff_max: SUB_BACKOFF_MAX,
            slow_step_threshold: SLOW_STEP_LOG_THRESHOLD,
        }
    }
}

/// Coalesced wakeup flags shared safely between the `backlot-events` thread and
/// the daemon main loop across runtimes.
pub(crate) struct WakeFlags {
    changed: AtomicBool,
    req_wake: AtomicBool,
    notify: Notify,
}

impl WakeFlags {
    pub(crate) fn new() -> Self {
        Self {
            changed: AtomicBool::new(false),
            req_wake: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    pub(crate) fn record(&self, is_req: bool) {
        if is_req {
            self.req_wake.store(true, Ordering::Release);
        }
        self.changed.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub(crate) fn take_req_wake(&self) -> bool {
        self.req_wake.swap(false, Ordering::AcqRel)
    }

    pub(crate) async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.changed.swap(false, Ordering::AcqRel) {
                return;
            }
            notified.await;
        }
    }
}

/// Stream lifecycle transition sent from the `backlot-events` thread to the
/// daemon loop so the daemon logs once per transition on its own runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SubEvent {
    Live,
    Unavailable(String),
    Lost(String),
    Resubscribed,
    Unsupported,
}

/// Handle owning the `backlot-events` OS thread; dropping it signals stop and
/// joins the thread cleanly so it never outlives the daemon.
pub(crate) struct SubHandle {
    pub(crate) wake: Arc<WakeFlags>,
    pub(crate) events_rx: mpsc::UnboundedReceiver<SubEvent>,
    mode: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SubHandle {
    /// `true` when the subscription is not currently streaming live events
    /// (backing off to resubscribe or `Unsupported`) and the daemon relies on polling.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn is_polling_only(&self) -> bool {
        self.mode.load(Ordering::Acquire) != MODE_LIVE
    }
}

impl Drop for SubHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.stop_notify.notify_one();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) fn next_backoff_delay(current: Duration, max: Duration) -> Duration {
    current.saturating_mul(2).min(max)
}

fn is_sub_unsupported(err: &SubscribeError) -> bool {
    matches!(err, SubscribeError::Call(CallError::Unsupported { .. }))
}

async fn wait_stop(stop: &AtomicBool, notify: &Notify) {
    loop {
        let notified = notify.notified();
        if stop.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }
}

async fn reader_worker<F, Fut>(
    timing: SubTiming,
    mut connect_sub: F,
    wake: Arc<WakeFlags>,
    mode: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
    events_tx: mpsc::UnboundedSender<SubEvent>,
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Subscription, SubscribeError>>,
{
    let mut current = match connect_sub().await {
        Ok(sub) => {
            mode.store(MODE_LIVE, Ordering::Release);
            let _ = events_tx.send(SubEvent::Live);
            Some(sub)
        }
        Err(err) if is_sub_unsupported(&err) => {
            mode.store(MODE_UNSUPPORTED, Ordering::Release);
            let _ = events_tx.send(SubEvent::Unsupported);
            return;
        }
        Err(err) => {
            mode.store(MODE_POLLING, Ordering::Release);
            let _ = events_tx.send(SubEvent::Unavailable(err.to_string()));
            None
        }
    };

    while !stop.load(Ordering::Acquire) {
        if let Some(mut sub) = current.take() {
            loop {
                match sub.recv().await {
                    Ok(notif) => {
                        let is_req = crate::doc_req::is_req_wake_event(&notif);
                        wake.record(is_req);
                    }
                    Err(err) => {
                        if !stop.load(Ordering::Acquire) {
                            mode.store(MODE_POLLING, Ordering::Release);
                            let _ = events_tx.send(SubEvent::Lost(err.to_string()));
                        }
                        break;
                    }
                }
            }
        } else {
            let mut delay = timing.backoff_initial;
            loop {
                tokio::time::sleep(delay).await;
                if stop.load(Ordering::Acquire) {
                    return;
                }
                match connect_sub().await {
                    Ok(new_sub) => {
                        mode.store(MODE_LIVE, Ordering::Release);
                        let _ = events_tx.send(SubEvent::Resubscribed);
                        current = Some(new_sub);
                        break;
                    }
                    Err(err) if is_sub_unsupported(&err) => {
                        mode.store(MODE_UNSUPPORTED, Ordering::Release);
                        let _ = events_tx.send(SubEvent::Unsupported);
                        return;
                    }
                    Err(_) => {
                        delay = next_backoff_delay(delay, timing.backoff_max);
                    }
                }
            }
        }
    }
}

/// Spawn the dedicated `backlot-events` thread with its own current-thread
/// Tokio runtime so event reads and reconnects run even while main steps block.
pub(crate) fn spawn_sub_thread<F, Fut>(timing: SubTiming, connect_sub: F) -> Result<SubHandle, Fail>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = Result<Subscription, SubscribeError>> + 'static,
{
    let wake = Arc::new(WakeFlags::new());
    let mode = Arc::new(AtomicU8::new(MODE_CONNECTING));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_notify = Arc::new(Notify::new());
    let (events_tx, events_rx) = mpsc::unbounded_channel();

    let wake_t = wake.clone();
    let mode_t = mode.clone();
    let stop_t = stop.clone();
    let stop_notify_t = stop_notify.clone();

    let thread = std::thread::Builder::new()
        .name("backlot-events".to_owned())
        .spawn(move || {
            if stop_t.load(Ordering::Acquire) {
                return;
            }
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    mode_t.store(MODE_POLLING, Ordering::Release);
                    let _ = events_tx.send(SubEvent::Unavailable(format!(
                        "cannot start event reader runtime: {err}"
                    )));
                    return;
                }
            };
            rt.block_on(async move {
                tokio::select! {
                    biased;
                    _ = wait_stop(&stop_t, &stop_notify_t) => {}
                    _ = reader_worker(timing, connect_sub, wake_t, mode_t, stop_t.clone(), events_tx) => {}
                }
            });
        })
        .map_err(|e| Fail::refused(format!("cannot spawn backlot-events thread: {e}")))?;

    Ok(SubHandle {
        wake,
        events_rx,
        mode,
        stop,
        stop_notify,
        thread: Some(thread),
    })
}
