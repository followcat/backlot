//! Self-contained fake `hc` core socket server for `server_*` tests.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use hc_proto::codec::{Reader, Writer};
use hc_proto::doc::{DocGetParams, DocGetResult, DocSetParams, DocSetResult};
use hc_proto::events::SubscribeResult;
use hc_proto::exec::ExecParams;
use hc_proto::file::{FileReadParams, FileReadResult, FileResult, FileWriteParams};
use hc_proto::frame::{CONTROL_CHANNEL, Frame, Kind};
use hc_proto::hello::{CoreInfo, HelloParams, HelloResult};
use hc_proto::jsonrpc::{
    ErrResponse, Id, OkResponse, Request, Response, RpcError, Version, error_kind,
};
use hc_proto::machine::{MachineListResult, MachineView};
use hc_proto::method;
use hc_proto::terminal::{ListResult, ReadParams, ReadResult, RunParams, Terminal, TerminalParams};
use serde_json::Value;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// One core call the fake recorded, method and params as the stage sent them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Call {
    pub method: String,
    pub params: Value,
}

pub(crate) type ExecHook =
    Arc<dyn Fn(&ExecParams) -> Option<Result<hc_proto::exec::ExecResult, RpcError>> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct ExecErrorScript {
    pub on: Option<String>,
    pub argv_prefix: Option<Vec<String>>,
    pub line: Option<String>,
    pub require_input: bool,
    pub kind: String,
    pub message: String,
    pub once: bool,
}

#[derive(Default)]
struct State {
    core_id: String,
    terminals: Vec<Terminal>,
    next_id: u32,
    docs: BTreeMap<String, (u64, Value)>,
    kills: Vec<String>,
    rms: Vec<String>,
    runs: Vec<RunParams>,
    /// Every `terminal.read` / `send` / `keys` / `label` / `run`, in
    /// order, so a test asserts the method and its params.
    calls: Vec<Call>,
    /// Scripted `machine.exec` answers, matched by `(on, argv prefix)` or
    /// by a `sh -c` line. A call with no match answers exit 0 and empty
    /// output, so a test scripts only what it inspects.
    exec_table: Vec<ExecScript>,
    /// Scripted RPC errors for `machine.exec` (checked before `exec_table`).
    exec_errors: Vec<ExecErrorScript>,
    /// Optional dynamic handler for `machine.exec` (tested filesystem remotes).
    exec_hook: Option<ExecHook>,
    /// Every recorded `machine.exec`, in order.
    execs: Vec<ExecParams>,
    /// Scripted `file.read` answers, matched by `(on, path)`. A call with
    /// no match answers an empty file, so a test scripts only what it
    /// inspects.
    file_reads: Vec<FileReadScript>,
    /// Every recorded `file.read`, in order.
    reads: Vec<FileReadParams>,
    /// Every recorded `file.write`, in order — with the decoded bytes, so a
    /// test asserts what was written and on which machine.
    writes: Vec<FileWriteRecord>,
    /// A scripted `doc.get` error message: while set, every `doc.get` answers
    /// this `unavailable` error (a down machine).
    doc_get_error: Option<String>,
    /// Configured machine views returned by `terminal.list` and `machine.list`.
    machines: BTreeMap<String, MachineView>,
    /// Offline machines whose terminals are omitted from `terminal.list`.
    hidden_offline_machines: BTreeSet<String>,
    /// Scripted `terminal.read` screen texts keyed by terminal id/name.
    read_scripts: BTreeMap<String, String>,
    /// Scripted `terminal.send` faults (`unavailable`, optionally landing first).
    send_faults: Vec<SendFault>,
    /// Recorded `terminal.send` `(terminal, text)` payloads that reached the core.
    sends: Vec<(String, String)>,
}

#[derive(Clone)]
struct SendFault {
    target: String,
    land_before_error: bool,
    once: bool,
}

/// One scripted `file.read` answer: matched by machine and exact path.
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct FileReadScript {
    /// `on` the call must carry, or `None` for any machine.
    pub on: Option<String>,
    /// The exact path the call must name.
    pub path: String,
    /// The text the answer carries.
    pub text: String,
    /// Total lines the answer claims (defaults to a count from `text`).
    pub lines: Option<u64>,
    /// Answer a `not_found` RPC error instead — a missing file.
    pub missing: bool,
}

/// One recorded `file.write`: the machine, path and decoded body.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FileWriteRecord {
    pub on: Option<String>,
    pub path: String,
    pub body: Vec<u8>,
}

/// One scripted `machine.exec` answer: matched by machine, argv prefix and
/// (for the state-dir probe) a shell line.
#[derive(Clone)]
pub(crate) struct ExecScript {
    /// `on` the call must carry, or `None` for any machine.
    pub on: Option<String>,
    /// The argv prefix the call's argv must start with, `None` for any.
    pub argv_prefix: Option<Vec<String>>,
    /// The shell line the call must carry, `None` for any.
    pub line: Option<String>,
    /// Stdout of the answer (not base64; encoded on the way out).
    pub stdout: String,
    /// Stderr of the answer.
    pub stderr: String,
    /// The exit code.
    pub code: i32,
    /// Answer `timed_out: true`.
    pub timed_out: bool,
    /// Answer `truncated: true`.
    pub truncated: bool,
    /// Answer only once: the first matching call consumes it, so a test can
    /// script a sequence of answers for the same prefix in insertion order.
    pub once: bool,
}

/// Fake `hc` core running on a dedicated OS thread with a Unix socket.
pub(crate) struct FakeHcCore {
    pub(crate) socket: PathBuf,
    state: Arc<Mutex<State>>,
    shutdown: broadcast::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl FakeHcCore {
    pub(crate) fn spawn(socket: PathBuf, core_id: &str) -> Self {
        let socket = short_socket(socket);
        let _ = std::fs::remove_file(&socket);
        if let Some(parent) = socket.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let state = Arc::new(Mutex::new(State {
            core_id: core_id.to_string(),
            next_id: 1,
            ..State::default()
        }));
        // The accept loop's receiver exists before the thread starts: a
        // receiver subscribed after `ready` could miss a shutdown sent by a
        // test that finishes first, and `Drop` would then join forever.
        let (shutdown, mut sd_rx) = broadcast::channel(4);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let sock_clone = socket.clone();
        let state_clone = state.clone();
        let sd_clone = shutdown.clone();
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("fake core runtime");
            rt.block_on(async move {
                let listener = UnixListener::bind(&sock_clone).expect("bind fake hc socket");
                let _ = ready_tx.send(());
                loop {
                    tokio::select! {
                        _ = sd_rx.recv() => break,
                        res = listener.accept() => {
                            let Ok((stream, _)) = res else { break };
                            tokio::spawn(serve_conn(stream, state_clone.clone(), sd_clone.subscribe()));
                        }
                    }
                }
            });
        });
        ready_rx.recv().expect("fake core bound");
        Self {
            socket,
            state,
            shutdown,
            thread: Some(handle),
        }
    }

    pub(crate) fn add_terminal(
        &self,
        name: Option<&str>,
        labels: &[(&str, &str)],
        argv: &[&str],
        state: &str,
    ) -> Terminal {
        self.add_terminal_on(None, name, labels, argv, state)
    }

    #[allow(dead_code)]
    pub(crate) fn add_terminal_on(
        &self,
        on: Option<&str>,
        name: Option<&str>,
        labels: &[(&str, &str)],
        argv: &[&str],
        state: &str,
    ) -> Terminal {
        let mut st = self.state.lock().unwrap();
        let addr = match on {
            Some(machine) => format!("{machine}/t{}", st.next_id),
            None => format!("t{}", st.next_id),
        };
        st.next_id += 1;
        let label_map = labels
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        let argv_vec = argv.iter().map(|s| (*s).to_string()).collect();
        let term = mk_terminal(&addr, name, label_map, argv_vec, state);
        st.terminals.push(term.clone());
        term
    }

    #[allow(dead_code)]
    pub(crate) fn set_machine_state(&self, name: &str, state: &str, why: Option<&str>) {
        let mut st = self.state.lock().unwrap();
        st.machines.insert(
            name.to_string(),
            MachineView {
                name: name.to_string(),
                target: format!("ssh://{name}"),
                id: format!("id-{name}"),
                host: name.to_string(),
                hostname: None,
                version: "0.1.25".to_string(),
                state: state.to_string(),
                session: None,
                since_ms: None,
                temporary: false,
                via: false,
                why: why.map(str::to_string),
            },
        );
        if state == "connected" {
            st.hidden_offline_machines.remove(name);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_machine_down(&self, name: &str, omit_terminals: bool) {
        self.set_machine_state(name, "unreachable", Some("line down"));
        if omit_terminals {
            self.state
                .lock()
                .unwrap()
                .hidden_offline_machines
                .insert(name.to_string());
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_machine_up(&self, name: &str) {
        self.set_machine_state(name, "connected", None);
    }

    #[allow(dead_code)]
    pub(crate) fn script_terminal_read(&self, id: &str, text: &str) {
        self.state
            .lock()
            .unwrap()
            .read_scripts
            .insert(id.to_string(), text.to_string());
    }

    #[allow(dead_code)]
    pub(crate) fn script_send_fault(&self, target: &str, land_before_error: bool, once: bool) {
        self.state.lock().unwrap().send_faults.push(SendFault {
            target: target.to_string(),
            land_before_error,
            once,
        });
    }

    #[allow(dead_code)]
    pub(crate) fn sends(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().sends.clone()
    }

    pub(crate) fn terminals(&self) -> Vec<Terminal> {
        self.state.lock().unwrap().terminals.clone()
    }

    pub(crate) fn killed(&self) -> Vec<String> {
        self.state.lock().unwrap().kills.clone()
    }

    pub(crate) fn rms(&self) -> Vec<String> {
        self.state.lock().unwrap().rms.clone()
    }

    pub(crate) fn ran(&self) -> Vec<RunParams> {
        self.state.lock().unwrap().runs.clone()
    }

    /// Every recorded core call, in order — the method and its params.
    #[allow(dead_code)]
    pub(crate) fn calls(&self) -> Vec<Call> {
        self.state.lock().unwrap().calls.clone()
    }

    /// The recorded calls for one method, in order.
    pub(crate) fn calls_to(&self, method: &str) -> Vec<Call> {
        self.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    /// Script one `machine.exec` answer. Later scripts are matched in
    /// insertion order; a call with no match answers exit 0, empty.
    pub(crate) fn script_exec(&self, script: ExecScript) {
        self.state.lock().unwrap().exec_table.push(script);
    }

    #[allow(dead_code)]
    pub(crate) fn script_replace_exec(&self, script: ExecScript) {
        let mut st = self.state.lock().unwrap();
        st.exec_table.retain(|s| {
            !(s.on == script.on && s.argv_prefix == script.argv_prefix && s.line == script.line)
        });
        st.exec_table.push(script);
    }

    /// Script one `file.read` answer.
    pub(crate) fn script_file_read(&self, script: FileReadScript) {
        self.state.lock().unwrap().file_reads.push(script);
    }

    /// Script the state-dir probe: any `sh -c` line answers `state_dir`
    /// and exit 0.
    pub(crate) fn script_state_dir(&self, state_dir: &str) {
        self.script_exec(ExecScript {
            on: None,
            argv_prefix: None,
            line: Some(crate::workareas::state_dir_sh().to_string()),
            stdout: state_dir.to_string(),
            stderr: String::new(),
            code: 0,
            timed_out: false,
            truncated: false,
            once: false,
        });
    }

    /// Script the shared `<state>/backlot/remote/bin/backlot --version` answer
    /// to match this build's `version_text()`, plus the `state_dir` probe.
    pub(crate) fn script_backlot_match(&self, state_dir: &str) {
        self.script_state_dir(state_dir);
        self.script_backlot_match_bin(crate::workareas::machine_bin_path(state_dir.trim()));
    }

    /// Script `<machine base>/../bin/backlot --version` to match this build's `version_text()`.
    pub(crate) fn script_backlot_match_for_base(&self, base: &str) {
        self.script_backlot_match_bin(crate::workareas::machine_bin_for_base(base));
    }

    fn script_backlot_match_bin(&self, bin: String) {
        self.script_replace_exec(ExecScript {
            on: None,
            argv_prefix: Some(vec![bin, "--version".into()]),
            line: None,
            stdout: format!("{}\n", crate::version::version_text()),
            stderr: String::new(),
            code: 0,
            timed_out: false,
            truncated: false,
            once: false,
        });
    }

    /// Script an RPC error answer for `machine.exec` (for example `spawn_failed`,
    /// `invalid_params` on `input`, or `unavailable` for a down machine).
    pub(crate) fn script_exec_error(&self, script: ExecErrorScript) {
        self.state.lock().unwrap().exec_errors.push(script);
    }

    /// Install a dynamic `machine.exec` handler used after `exec_errors`.
    pub(crate) fn set_exec_handler(&self, handler: ExecHook) {
        self.state.lock().unwrap().exec_hook = Some(handler);
    }

    /// Every recorded `machine.exec`, in order.
    pub(crate) fn execs(&self) -> Vec<ExecParams> {
        self.state.lock().unwrap().execs.clone()
    }

    /// Every recorded `file.read`, in order.
    pub(crate) fn reads(&self) -> Vec<FileReadParams> {
        self.state.lock().unwrap().reads.clone()
    }

    /// Every recorded `file.write`, in order, with the decoded body.
    pub(crate) fn writes(&self) -> Vec<FileWriteRecord> {
        self.state.lock().unwrap().writes.clone()
    }

    /// The recorded writes whose path ends with `suffix`.
    pub(crate) fn writes_ending(&self, suffix: &str) -> Vec<FileWriteRecord> {
        self.writes()
            .into_iter()
            .filter(|w| w.path.ends_with(suffix))
            .collect()
    }

    /// Make every `doc.get` answer an `unavailable` error — a down machine.
    pub(crate) fn script_doc_get_error(&self, message: &str) {
        self.state.lock().unwrap().doc_get_error = Some(message.to_string());
    }

    /// A document stored under `name` (one fake core serves the hub and the
    /// machine, so `on` does not split the store).
    pub(crate) fn doc_named(&self, name: &str) -> Option<(u64, Value)> {
        self.state.lock().unwrap().docs.get(name).cloned()
    }

    /// Store a document under `name` directly, as the role's own core or the
    /// hub would after an append.
    pub(crate) fn set_doc_named(&self, name: &str, value: Value) -> u64 {
        let mut st = self.state.lock().unwrap();
        let next = st.docs.get(name).map(|(v, _)| *v + 1).unwrap_or(1);
        st.docs.insert(name.to_string(), (next, value));
        next
    }
}

/// The fake's answer for one `machine.exec`: encode the scripted stdout
/// and stderr, or a clean empty success when nothing matched.
fn exec_answer(st: &mut State, params: &ExecParams) -> Result<Value, RpcError> {
    st.execs.push(params.clone());
    if let Some(i) = st.exec_errors.iter().position(|e| {
        e.on.as_deref()
            .is_none_or(|on| params.on.as_deref() == Some(on))
            && e.line
                .as_deref()
                .is_none_or(|line| params.line.as_deref() == Some(line))
            && e.argv_prefix.as_ref().is_none_or(|prefix| {
                params.argv.len() >= prefix.len() && params.argv[..prefix.len()] == prefix[..]
            })
            && (!e.require_input || params.input.is_some())
    }) {
        let e = if st.exec_errors[i].once {
            st.exec_errors.remove(i)
        } else {
            st.exec_errors[i].clone()
        };
        return Err(RpcError::new(-32000, &e.kind, e.message, ""));
    }
    if let Some(hook) = st.exec_hook.as_ref().cloned()
        && let Some(out) = hook(params)
    {
        return out.map(|res| serde_json::to_value(res).expect("json serialize"));
    }
    let matched = st.exec_table.iter().position(|s| {
        s.on.as_deref()
            .is_none_or(|on| params.on.as_deref() == Some(on))
            && s.line
                .as_deref()
                .is_none_or(|line| params.line.as_deref() == Some(line))
            && s.argv_prefix.as_ref().is_none_or(|prefix| {
                params.argv.len() >= prefix.len() && params.argv[..prefix.len()] == prefix[..]
            })
    });
    // A `once` script is consumed, so a sequence of answers for one prefix
    // is delivered in insertion order.
    let script = matched.map(|i| {
        if st.exec_table[i].once {
            st.exec_table.remove(i)
        } else {
            st.exec_table[i].clone()
        }
    });
    let (stdout, stderr, code, timed_out, truncated) = match script {
        Some(s) => (s.stdout, s.stderr, s.code, s.timed_out, s.truncated),
        None => (String::new(), String::new(), 0, false, false),
    };
    Ok(serde_json::json!({
        "stdout": hc_proto::base64::encode(stdout.as_bytes()),
        "stderr": hc_proto::base64::encode(stderr.as_bytes()),
        "code": code,
        "signal": serde_json::Value::Null,
        "timed_out": timed_out,
        "truncated": truncated,
        "ms": 1,
    }))
}

/// The fake's answer for one `file.read`: the scripted text for `(on,
/// path)`, an empty file when nothing matched, or a `not_found` error.
fn file_read_answer(st: &mut State, params: &FileReadParams) -> Result<Value, RpcError> {
    st.reads.push(params.clone());
    let matched = st.file_reads.iter().find(|s| {
        s.on.as_deref()
            .is_none_or(|on| params.on.as_deref() == Some(on))
            && s.path == params.path
    });
    match matched {
        Some(s) if s.missing => Err(RpcError::new(
            -32000,
            error_kind::NOT_FOUND,
            "no such file",
            "",
        )),
        Some(s) => {
            let lines = s
                .lines
                .unwrap_or_else(|| s.text.lines().count().max(1) as u64);
            Ok(serde_json::to_value(FileReadResult {
                text: s.text.clone(),
                first: 1,
                last: lines,
                lines,
            })
            .expect("json serialize"))
        }
        None => Ok(serde_json::to_value(FileReadResult {
            text: String::new(),
            first: 0,
            last: 0,
            lines: 0,
        })
        .expect("json serialize")),
    }
}

/// A Unix socket path short enough to bind everywhere. macOS caps
/// `sun_path` at 104 bytes and its temp dir alone is ~49, so a test dir
/// name plus a pid and counter can cross it. A path that is too long is
/// swapped for a short unique one in the temp dir; callers read the bound
/// path back from [`FakeHcCore::socket`], and `Drop` removes it.
fn short_socket(socket: PathBuf) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // A client resolving this socket through `HC_SOCKET` also checks the
    // longest holder path derived from it (`<socket>.holder.<id>.sock`),
    // so keep the socket only when that one fits too.
    let holder = socket.with_extension("holder.sock");
    let longest = holder.as_os_str().len() + 1 + hc_proto::endpoint::HOLDER_ID;
    if socket.as_os_str().len() < 100 && longest <= hc_proto::endpoint::MAX_SOCKET_PATH {
        return socket;
    }
    std::env::temp_dir().join(format!(
        "bfc-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

impl Drop for FakeHcCore {
    fn drop(&mut self) {
        let _ = self.shutdown.send(());
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn mk_terminal(
    addr: &str,
    name: Option<&str>,
    labels: BTreeMap<String, String>,
    argv: Vec<String>,
    state: &str,
) -> Terminal {
    let mut v = serde_json::json!({
        "address": addr,
        "name": name,
        "labels": labels,
        "argv": argv,
        "cwd": "/tmp",
        "state": state,
        "pid": 4242,
        "created_ms": 1_700_000_000_000u64,
        "screen": "exact",
        "cols": 80,
        "rows": 24,
    });
    if state == "finished" {
        v["reason"] = serde_json::json!("killed");
    }
    serde_json::from_value(v).expect("terminal json")
}

async fn serve_conn(
    stream: UnixStream,
    state: Arc<Mutex<State>>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let (r, w) = stream.into_split();
    let mut reader = Reader::new(r);
    let mut writer = Writer::new(w);

    let Ok(Some(first)) = reader.read_line().await else {
        return;
    };
    let Ok(req) = serde_json::from_slice::<Request>(&first) else {
        return;
    };
    if req.method != method::HELLO {
        return;
    }
    let params: HelloParams = req
        .params
        .clone()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let framed = params.framed;
    let core_id = state.lock().unwrap().core_id.clone();
    let hello = HelloResult {
        generation: hc_proto::PROTOCOL_GENERATION,
        version: "0.1.25".to_string(),
        core: CoreInfo {
            id: core_id,
            name: "host-a".to_string(),
            hostname: Some("host-a".to_string()),
        },
        framed,
        methods: [
            method::HELLO,
            method::TERMINAL_LIST,
            method::TERMINAL_GET,
            method::TERMINAL_RUN,
            method::TERMINAL_KILL,
            method::TERMINAL_RM,
            method::TERMINAL_READ,
            "terminal.send",
            "terminal.keys",
            "terminal.label",
            method::MACHINE_EXEC,
            method::FILE_READ,
            method::FILE_WRITE,
            method::DOC_GET,
            method::DOC_SET,
            method::MACHINE_LIST,
            method::EVENTS_SUBSCRIBE,
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        features: Vec::new(),
    };
    let resp = ok_response(req.id, serde_json::to_value(hello).unwrap());
    if writer
        .write_line(&serde_json::to_vec(&resp).unwrap())
        .await
        .is_err()
    {
        return;
    }

    if !framed {
        loop {
            tokio::select! {
                _ = shutdown.recv() => break,
                line = reader.read_line() => {
                    let Ok(Some(bytes)) = line else { break };
                    let Ok(req) = serde_json::from_slice::<Request>(&bytes) else { break };
                    let resp = handle_request(&req, &state);
                    if writer.write_line(&serde_json::to_vec(&resp).unwrap()).await.is_err() {
                        break;
                    }
                    if req.method == method::EVENTS_SUBSCRIBE {
                        let _ = shutdown.recv().await;
                        break;
                    }
                }
            }
        }
        return;
    }

    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            frame = reader.read_frame() => {
                let Ok(Some(f)) = frame else { break };
                if f.channel != CONTROL_CHANNEL || f.kind != Kind::Data {
                    continue;
                }
                let Ok(req) = serde_json::from_slice::<Request>(&f.payload) else { continue };
                let resp = handle_request(&req, &state);
                let out = Frame::data(CONTROL_CHANNEL, serde_json::to_vec(&resp).unwrap());
                if writer.write_frame(&out).await.is_err() {
                    break;
                }
            }
        }
    }
}

fn handle_request(req: &Request, state: &Arc<Mutex<State>>) -> Response {
    match dispatch_request(req, state) {
        Ok(result) => Response::Ok(OkResponse {
            jsonrpc: Version,
            id: req.id.clone(),
            result,
        }),
        Err(error) => Response::Err(ErrResponse {
            jsonrpc: Version,
            id: Some(req.id.clone()),
            error,
        }),
    }
}

fn dispatch_request(req: &Request, state: &Arc<Mutex<State>>) -> Result<Value, RpcError> {
    let mut st = state.lock().unwrap();
    let params = req.params.clone().unwrap_or(Value::Null);
    let val =
        match req.method.as_str() {
            method::TERMINAL_LIST => {
                let terminals: Vec<Terminal> = st
                    .terminals
                    .iter()
                    .filter(|t| {
                        terminal_machine(&st.terminals, &t.address)
                            .is_none_or(|m| !st.hidden_offline_machines.contains(m.as_str()))
                    })
                    .cloned()
                    .collect();
                serde_json::to_value(ListResult {
                    terminals,
                    hidden_finished: 0,
                    machines: st.machines.values().cloned().collect(),
                })
            }
            method::MACHINE_LIST => serde_json::to_value(MachineListResult {
                machines: st.machines.values().cloned().collect(),
            }),
            method::TERMINAL_GET => {
                let p: TerminalParams = parse_params(req)?;
                let machine = terminal_machine(&st.terminals, &p.terminal);
                check_machine_up(&st, machine.as_deref())?;
                let t = find_term(&mut st.terminals, &p.terminal)?;
                serde_json::to_value(t)
            }
            method::TERMINAL_RUN => {
                let p: RunParams = parse_params(req)?;
                check_machine_up(&st, p.on.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                if let Some(name) = &p.name
                    && st
                        .terminals
                        .iter()
                        .any(|t| t.state != "finished" && t.name.as_deref() == Some(name))
                {
                    return Err(RpcError::new(
                        -32000,
                        error_kind::CONFLICT,
                        "duplicate name",
                        "",
                    ));
                }
                let addr = match &p.on {
                    Some(machine) => format!("{machine}/t{}", st.next_id),
                    None => format!("t{}", st.next_id),
                };
                st.next_id += 1;
                let term = mk_terminal(
                    &addr,
                    p.name.as_deref(),
                    p.labels.clone(),
                    p.argv.clone(),
                    "live",
                );
                st.runs.push(p);
                st.terminals.push(term.clone());
                serde_json::to_value(term)
            }
            method::TERMINAL_KILL => {
                let p: TerminalParams = parse_params(req)?;
                let machine = terminal_machine(&st.terminals, &p.terminal);
                check_machine_up(&st, machine.as_deref())?;
                st.kills.push(p.terminal.clone());
                let t = find_term(&mut st.terminals, &p.terminal)?;
                t.state = "finished".to_string();
                t.reason = Some("killed".to_string());
                serde_json::to_value(t.clone())
            }
            method::TERMINAL_RM => {
                let p: TerminalParams = parse_params(req)?;
                let machine = terminal_machine(&st.terminals, &p.terminal);
                check_machine_up(&st, machine.as_deref())?;
                st.rms.push(p.terminal.clone());
                st.terminals
                    .retain(|t| t.address != p.terminal && t.name.as_deref() != Some(&p.terminal));
                Ok(Value::Object(Default::default()))
            }
            method::TERMINAL_READ => {
                let p: ReadParams = parse_params(req)?;
                let machine = terminal_machine(&st.terminals, &p.terminal);
                check_machine_up(&st, machine.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                serde_json::to_value(ReadResult {
                    text: read_text(&st.terminals, &st.read_scripts, &p.terminal),
                    complete: true,
                    how: "screen".into(),
                    why: None,
                })
            }
            "terminal.send" => {
                let terminal = params
                    .get("terminal")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let text = params
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let machine = terminal_machine(&st.terminals, &terminal);
                check_machine_up(&st, machine.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                if let Some(i) = st.send_faults.iter().position(|f| {
                    f.target == terminal || machine.as_deref() == Some(f.target.as_str())
                }) {
                    let fault = if st.send_faults[i].once {
                        st.send_faults.remove(i)
                    } else {
                        st.send_faults[i].clone()
                    };
                    if fault.land_before_error {
                        st.sends.push((terminal, text));
                    }
                    return Err(RpcError::new(
                        -32000,
                        error_kind::UNAVAILABLE,
                        "line dropped during send",
                        "",
                    ));
                }
                st.sends.push((terminal, text));
                Ok(Value::Object(Default::default()))
            }
            "terminal.keys" | "terminal.label" => {
                let terminal = params
                    .get("terminal")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let machine = terminal_machine(&st.terminals, terminal);
                check_machine_up(&st, machine.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                Ok(Value::Object(Default::default()))
            }
            method::DOC_GET => {
                let p: DocGetParams = parse_params(req)?;
                check_machine_up(&st, p.on.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                if let Some(msg) = &st.doc_get_error {
                    return Err(RpcError::new(
                        -32000,
                        error_kind::UNAVAILABLE,
                        msg.clone(),
                        "",
                    ));
                }
                let key = doc_key(&p.on, &p.name);
                let (version, value) = st.docs.get(&key).cloned().unwrap_or((0, Value::Null));
                serde_json::to_value(DocGetResult { value, version })
            }
            method::DOC_SET => {
                let p: DocSetParams = parse_params(req)?;
                check_machine_up(&st, p.on.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                let key = doc_key(&p.on, &p.name);
                let cur = st.docs.get(&key).map(|(v, _)| *v).unwrap_or(0);
                if p.version != cur {
                    return Err(RpcError::new(
                        -32000,
                        error_kind::CONFLICT,
                        "version mismatch",
                        "",
                    ));
                }
                let next = cur + 1;
                st.docs.insert(key, (next, p.value));
                serde_json::to_value(DocSetResult { version: next })
            }
            method::EVENTS_SUBSCRIBE => serde_json::to_value(SubscribeResult {
                seq: 0,
                terminals: st.terminals.clone(),
                channel: None,
            }),
            method::MACHINE_EXEC => {
                let p: ExecParams = parse_params(req)?;
                check_machine_up(&st, p.on.as_deref())?;
                return exec_answer(&mut st, &p);
            }
            method::FILE_READ => {
                let p: FileReadParams = parse_params(req)?;
                check_machine_up(&st, p.on.as_deref())?;
                return file_read_answer(&mut st, &p);
            }
            method::FILE_WRITE => {
                let p: FileWriteParams = parse_params(req)?;
                check_machine_up(&st, p.on.as_deref())?;
                st.calls.push(Call {
                    method: req.method.clone(),
                    params: params.clone(),
                });
                let body = hc_proto::base64::decode(&p.data).unwrap_or_default();
                st.writes.push(FileWriteRecord {
                    on: p.on.clone(),
                    path: p.path.clone(),
                    body,
                });
                serde_json::to_value(FileResult {
                    path: p.path,
                    bytes: 0,
                })
            }
            other => {
                return Err(RpcError::new(-32601, error_kind::UNKNOWN_METHOD, other, ""));
            }
        };
    Ok(val.expect("json serialize"))
}

/// A document's storage key. One fake core is both the hub and the machine,
/// so `doc.get{on: "host-b", name}` and the role's own local
/// `doc.set{name}` reach the **same** store — exactly what the hub's
/// `doc.get{on}` does when it routes to the machine's core. The `on` is
/// still recorded in `calls`, so a test asserts which side asked.
fn doc_key(_on: &Option<String>, name: &str) -> String {
    name.to_string()
}

fn find_term<'a>(terms: &'a mut [Terminal], id: &str) -> Result<&'a mut Terminal, RpcError> {
    terms
        .iter_mut()
        .find(|t| t.address == id || t.name.as_deref() == Some(id))
        .ok_or_else(|| RpcError::new(-32000, error_kind::NOT_FOUND, "missing", ""))
}

fn terminal_machine(terms: &[Terminal], id: &str) -> Option<String> {
    if let Some((machine, _)) = id.split_once('/') {
        return Some(machine.to_string());
    }
    terms
        .iter()
        .find(|t| t.address == id || t.name.as_deref() == Some(id))
        .and_then(|t| t.address.split_once('/'))
        .map(|(m, _)| m.to_string())
}

fn check_machine_up(st: &State, on: Option<&str>) -> Result<(), RpcError> {
    let Some(machine) = on else {
        return Ok(());
    };
    if let Some(mv) = st.machines.get(machine)
        && mv.state != "connected"
    {
        return Err(RpcError::new(
            -32000,
            error_kind::UNAVAILABLE,
            format!("machine {machine} is {}", mv.state),
            "",
        ));
    }
    Ok(())
}

/// The screen text a fake `terminal.read` answers: a scripted override
/// when set, or a fixed line naming the address, so a test can tell
/// local and machine reads apart.
fn read_text(terms: &[Terminal], scripts: &BTreeMap<String, String>, address: &str) -> String {
    if let Some(text) = scripts.get(address) {
        return text.clone();
    }
    match terms
        .iter()
        .find(|t| t.address == address || t.name.as_deref() == Some(address))
    {
        Some(t) => scripts
            .get(&t.address)
            .cloned()
            .or_else(|| t.name.as_deref().and_then(|n| scripts.get(n)).cloned())
            .unwrap_or_else(|| format!("screen of {}", t.address)),
        None => String::new(),
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(req: &Request) -> Result<T, RpcError> {
    serde_json::from_value(req.params.clone().unwrap_or(Value::Null))
        .map_err(|e| RpcError::new(-32602, error_kind::INVALID_PARAMS, e.to_string(), ""))
}

fn ok_response(id: Id, result: Value) -> Response {
    Response::Ok(OkResponse {
        jsonrpc: Version,
        id,
        result,
    })
}

pub(crate) fn base_env(root: &Path) -> BTreeMap<String, String> {
    let p = |sub: &str| root.join(sub).to_string_lossy().into_owned();
    BTreeMap::from([
        ("HOME".into(), p("home")),
        ("XDG_STATE_HOME".into(), p("xdg-state")),
        ("XDG_CONFIG_HOME".into(), p("xdg-config")),
        ("XDG_RUNTIME_DIR".into(), p("xdg-run")),
    ])
}
