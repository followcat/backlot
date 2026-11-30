//! B4 slice 3: the synchronous side of `machine.exec`.
//!
//! The stage's git seam is a plain `FnMut(&[&str], &str)`, but the core
//! client is async over the stage's current-thread runtime. A `block_on`
//! inside an async tick would panic ("cannot start a runtime from within
//! a runtime"), so the bridge runs every `machine.exec` on one dedicated
//! background thread with its own current-thread runtime. The git caller
//! sends a job and waits on a channel; the worker answers once.

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use hc_proto::client::Client;
use hc_proto::exec::{ExecParams, ExecResult};

use crate::remote_git::ExecError;

struct Job {
    client: Client,
    params: ExecParams,
    reply: Sender<Result<ExecResult, ExecError>>,
}

/// The one worker thread that runs `machine.exec` for sync callers.
fn worker() -> &'static Sender<Job> {
    static WORKER: OnceLock<Sender<Job>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
        std::thread::Builder::new()
            .name("backlot-machine-exec".into())
            .spawn(move || run_worker(rx))
            .expect("spawn the machine.exec worker");
        tx
    })
}

fn run_worker(rx: Receiver<Job>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("machine.exec worker runtime");
    // A job's result is sent back on its own channel; if the caller is
    // gone (a cancelled git step), the send is simply dropped.
    while let Ok(job) = rx.recv() {
        let out = rt.block_on(async move {
            job.client
                .machine_exec(job.params)
                .await
                .map_err(ExecError::from)
        });
        let _ = job.reply.send(out);
    }
}

/// Run `params` on `client` and wait for the answer — the sync half of
/// [`Client::machine_exec`], safe to call from an async tick and from a
/// plain test thread alike.
pub(crate) fn run(client: &Client, params: ExecParams) -> Result<ExecResult, ExecError> {
    let (reply, answer) = channel();
    // A panic inside the worker would drop `reply` and then `answer`
    // yields an error, so the caller never hangs.
    worker()
        .send(Job {
            client: client.clone(),
            params,
            reply,
        })
        .map_err(|_| ExecError::Closed)?;
    answer.recv().map_err(|_| ExecError::Closed)?
}

/// A blocking bridge over one `Client`, for a git runner built outside a
/// stage run (a test, or a CLI path that holds only a client). It runs on
/// the same worker thread as the rest.
pub(crate) fn bridge_for(client: Client) -> crate::remote_git::ExecBridge {
    std::sync::Arc::new(move |params: ExecParams| run(&client, params))
}
