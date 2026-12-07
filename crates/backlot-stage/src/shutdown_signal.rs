//! Async `SIGTERM`/`SIGINT` receiver for clean `backlot server run` lease expiry.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
tokio::task_local! {
    static TEST_SHUTDOWN: std::cell::RefCell<Option<ShutdownSignal>>;
}

/// Scope a deterministic mock `ShutdownSignal` for one async test without touching OS signals.
#[cfg(test)]
pub(crate) async fn with_test_shutdown<F, Fut, T>(sig: ShutdownSignal, make: F) -> T
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    TEST_SHUTDOWN
        .scope(std::cell::RefCell::new(Some(sig)), make())
        .await
}

/// Wait for `shutdown` if active, otherwise pend forever (when running stage without server lock).
pub(crate) async fn wait_shutdown(shutdown: Option<&mut ShutdownSignal>) {
    match shutdown {
        Some(sig) => sig.wait().await,
        None => std::future::pending::<()>().await,
    }
}

/// Cloneable trigger handle for deterministic unit tests.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ShutdownHandle {
    triggered: Arc<AtomicBool>,
    #[cfg(unix)]
    tx_wake: Arc<std::os::unix::net::UnixStream>,
    #[cfg(not(unix))]
    notify: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl ShutdownHandle {
    pub(crate) fn trigger(&self) {
        self.triggered.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            use std::io::Write;
            let mut w: &std::os::unix::net::UnixStream = &self.tx_wake;
            let _ = w.write_all(b"x");
        }
        #[cfg(not(unix))]
        self.notify.notify_waiters();
    }
}

/// Async signal receiver waking `daemon` cleanly on `SIGTERM` / `SIGINT` (or test handle).
pub(crate) struct ShutdownSignal {
    triggered: Arc<AtomicBool>,
    #[cfg(unix)]
    rx: tokio::net::UnixStream,
    #[cfg(all(unix, test))]
    tx_wake: std::os::unix::net::UnixStream,
    #[cfg(unix)]
    sig_ids: Vec<signal_hook::SigId>,
    #[cfg(not(unix))]
    notify: Arc<tokio::sync::Notify>,
}

impl ShutdownSignal {
    /// Install OS `SIGTERM` + `SIGINT` handlers (or consume a test-scoped mock if active).
    pub(crate) fn for_daemon() -> std::io::Result<Self> {
        #[cfg(test)]
        if let Some(sig) = TEST_SHUTDOWN
            .try_with(|cell| cell.borrow_mut().take())
            .ok()
            .flatten()
        {
            return Ok(sig);
        }
        Self::new(true)
    }

    #[cfg(test)]
    pub(crate) fn mock() -> std::io::Result<Self> {
        Self::new(false)
    }

    fn new(install_os: bool) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use signal_hook::consts::signal::{SIGINT, SIGTERM};
            use signal_hook::low_level::pipe;
            use std::os::unix::net::UnixStream;
            let (rx_std, tx_std) = UnixStream::pair()?;
            rx_std.set_nonblocking(true)?;
            tx_std.set_nonblocking(true)?;
            let rx = tokio::net::UnixStream::from_std(rx_std)?;
            let mut sig_ids = Vec::new();
            if install_os {
                let mut register = || -> std::io::Result<()> {
                    for sig in [SIGTERM, SIGINT] {
                        sig_ids.push(pipe::register(sig, tx_std.try_clone()?)?);
                    }
                    Ok(())
                };
                if let Err(err) = register() {
                    for id in sig_ids.drain(..) {
                        signal_hook::low_level::unregister(id);
                    }
                    return Err(err);
                }
            }
            let _keep = &tx_std;
            Ok(Self {
                triggered: Arc::new(AtomicBool::new(false)),
                rx,
                #[cfg(test)]
                tx_wake: tx_std,
                sig_ids,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = install_os;
            Ok(Self {
                triggered: Arc::new(AtomicBool::new(false)),
                notify: Arc::new(tokio::sync::Notify::new()),
            })
        }
    }

    #[cfg(test)]
    pub(crate) fn handle(&self) -> ShutdownHandle {
        ShutdownHandle {
            triggered: Arc::clone(&self.triggered),
            #[cfg(unix)]
            tx_wake: Arc::new(self.tx_wake.try_clone().expect("clone wake")),
            #[cfg(not(unix))]
            notify: Arc::clone(&self.notify),
        }
    }

    pub(crate) fn is_triggered(&self) -> bool {
        if self.triggered.load(Ordering::SeqCst) {
            return true;
        }
        #[cfg(unix)]
        {
            let mut buf = [0u8; 32];
            if matches!(self.rx.try_read(&mut buf), Ok(n) if n > 0) {
                self.triggered.store(true, Ordering::SeqCst);
                return true;
            }
        }
        false
    }

    pub(crate) async fn wait(&mut self) {
        #[cfg(unix)]
        loop {
            if self.triggered.load(Ordering::SeqCst) {
                return;
            }
            let mut buf = [0u8; 32];
            match self.rx.try_read(&mut buf) {
                Ok(1..) => {
                    self.triggered.store(true, Ordering::SeqCst);
                    return;
                }
                Ok(0) => std::future::pending::<()>().await,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if self.rx.readable().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => std::future::pending::<()>().await,
            }
        }
        #[cfg(not(unix))]
        while !self.is_triggered() {
            self.notify.notified().await;
        }
    }
}

#[cfg(unix)]
impl Drop for ShutdownSignal {
    fn drop(&mut self) {
        for id in self.sig_ids.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}
