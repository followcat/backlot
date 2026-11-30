//! B4 slice 4: the synchronous side of `file.read` / `file.write`.
//!
//! The stage's role-file seam (`MachineDriver::write_file` and friends)
//! is synchronous, but the core client is async over the stage's
//! current-thread runtime. A `block_on` inside an async tick would panic
//! ("cannot start a runtime from within a runtime"), and blocking the
//! tick thread on a reply the runtime itself must pump would deadlock.
//! So, exactly as `machine.exec` (slice 3) does, every `file.*` call is
//! run on the one dedicated worker thread with its own current-thread
//! runtime. The synchronous caller sends a job and waits on a channel;
//! the tick that issues a role's file writes does so from inside
//! `spawn_blocking`, so the runtime thread stays free to pump the wire.

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use hc_proto::client::Client;
use hc_proto::exec::{ExecParams, ExecResult};
use hc_proto::file::{FileReadParams, FileReadResult, FileResult, FileWriteParams};

use crate::remote_git::ExecError;

/// One thing to run on the worker: a `machine.exec`, a `file.read` or a
/// `file.write`, each with the answer it yields.
pub(crate) enum Job {
    Exec(ExecParams, Sender<Result<ExecResult, ExecError>>),
    Read(FileReadParams, Sender<Result<FileReadResult, ExecError>>),
    Write(FileWriteParams, Sender<Result<FileResult, ExecError>>),
}

/// A worker job plus the client it runs on.
type Work = (Client, Job);

/// The one worker thread that runs `machine.exec` and `file.*` for sync
/// callers, over its own client.
fn worker() -> &'static Sender<Work> {
    static WORKER: OnceLock<Sender<Work>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx): (Sender<Work>, Receiver<Work>) = channel();
        std::thread::Builder::new()
            .name("backlot-machine-exec".into())
            .spawn(move || run_worker(rx))
            .expect("spawn the machine.exec worker");
        tx
    })
}

fn run_worker(rx: Receiver<Work>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("machine.exec worker runtime");
    // A job's result is sent back on its own channel; if the caller is
    // gone (a cancelled git step), the send is simply dropped.
    while let Ok((client, job)) = rx.recv() {
        match job {
            Job::Exec(params, reply) => {
                let out = rt.block_on(async move {
                    client.machine_exec(params).await.map_err(ExecError::from)
                });
                let _ = reply.send(out);
            }
            Job::Read(params, reply) => {
                let out =
                    rt.block_on(
                        async move { client.file_read(params).await.map_err(ExecError::from) },
                    );
                let _ = reply.send(out);
            }
            Job::Write(params, reply) => {
                let out =
                    rt.block_on(
                        async move { client.file_write(params).await.map_err(ExecError::from) },
                    );
                let _ = reply.send(out);
            }
        }
    }
}

/// Send one job on `client` and wait for its answer. A worker panic drops
/// the reply sender, so the caller never hangs.
fn dispatch<T>(
    client: &Client,
    job: Job,
    answer: Receiver<Result<T, ExecError>>,
) -> Result<T, ExecError> {
    worker()
        .send((client.clone(), job))
        .map_err(|_| ExecError::Closed)?;
    answer.recv().map_err(|_| ExecError::Closed)?
}

/// Run `params` on `client` and wait for the answer — the sync half of
/// [`Client::machine_exec`], safe to call from an async tick and from a
/// plain test thread alike.
pub(crate) fn run(client: &Client, params: ExecParams) -> Result<ExecResult, ExecError> {
    let (reply, answer) = channel();
    dispatch(client, Job::Exec(params, reply), answer)
}

/// [`Client::file_read`], synchronously.
pub(crate) fn read(client: &Client, params: FileReadParams) -> Result<FileReadResult, ExecError> {
    let (reply, answer) = channel();
    dispatch(client, Job::Read(params, reply), answer)
}

/// [`Client::file_write`], synchronously.
pub(crate) fn write(client: &Client, params: FileWriteParams) -> Result<FileResult, ExecError> {
    let (reply, answer) = channel();
    dispatch(client, Job::Write(params, reply), answer)
}

/// A blocking bridge over one `Client` for `machine.exec`, for a git
/// runner built outside a stage run (a test, or a CLI path that holds
/// only a client). It runs on the same worker thread as the rest.
pub(crate) fn bridge_for(client: Client) -> crate::remote_git::ExecBridge {
    std::sync::Arc::new(move |params: ExecParams| run(&client, params))
}

/// The blocking `file.*` bridge the stage's remote driver uses: one
/// closure running a [`FileRequest`] on the worker.
pub(crate) fn file_bridge_for(client: Client) -> crate::remote_git::FileBridge {
    std::sync::Arc::new(
        move |request: crate::remote_git::FileRequest| match request {
            crate::remote_git::FileRequest::Read(params) => {
                read(&client, params).map(crate::remote_git::FileAnswer::Read)
            }
            crate::remote_git::FileRequest::Write(params) => {
                write(&client, params).map(crate::remote_git::FileAnswer::Write)
            }
        },
    )
}
