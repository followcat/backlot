//! Scripted remote-core socket for the `--remote` CLI tests: no ssh,
//! no real machine, only the framed hello and terminal slice the helper uses.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use hc_proto::codec::{Reader, Writer};
use hc_proto::frame::{CONTROL_CHANNEL, Frame, Kind};
use hc_proto::jsonrpc::{ErrResponse, Id, OkResponse, Request, Response, RpcError, Version};
use hc_proto::method;
use hc_proto::terminal::{ListParams, RunParams, TerminalParams};
use serde_json::{Value, json};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

#[derive(Clone)]
struct RunReply {
    output: String,
    exit_code: i32,
    ended: bool,
    error: bool,
}

#[derive(Default)]
struct State {
    core_id: String,
    next_id: u32,
    replies: VecDeque<RunReply>,
    runs: Vec<RunParams>,
    terminals: BTreeMap<String, (RunParams, String, Option<i32>)>,
    kills: Vec<String>,
    rms: Vec<String>,
}

/// A Unix-socket core whose `terminal.run` answers are scripted by the test.
pub(crate) struct RemoteCore {
    pub(crate) socket: PathBuf,
    state: Arc<Mutex<State>>,
    shutdown: broadcast::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl RemoteCore {
    pub(crate) fn spawn(socket: PathBuf, core_id: &str) -> Self {
        let _ = std::fs::remove_file(&socket);
        if let Some(parent) = socket.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let state = Arc::new(Mutex::new(State {
            core_id: core_id.into(),
            next_id: 1,
            ..State::default()
        }));
        let (shutdown, _) = broadcast::channel(4);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread_state = Arc::clone(&state);
        // Subscribe before the thread starts: a test that never connects
        // can drop the core right after `spawn` returns, and a shutdown
        // sent before the thread subscribed would be lost, leaving
        // `Drop`'s join waiting on `accept` forever.
        let mut shutdown_rx = shutdown.subscribe();
        let sock = socket.clone();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("remote test core runtime");
            rt.block_on(async move {
                let listener = UnixListener::bind(&sock).expect("bind remote test core");
                let _ = ready_tx.send(());
                loop {
                    tokio::select! {
                        _ = shutdown_rx.recv() => break,
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else { break };
                            tokio::spawn(serve(stream, Arc::clone(&thread_state)));
                        }
                    }
                }
            });
        });
        ready_rx.recv().expect("remote test core bound");
        Self {
            socket,
            state,
            shutdown,
            thread: Some(thread),
        }
    }

    /// The next waited `terminal.run` exits with this output and code.
    pub(crate) fn script_run(&self, output: &str, exit_code: i32) {
        self.state.lock().unwrap().replies.push_back(RunReply {
            output: output.into(),
            exit_code,
            ended: true,
            error: false,
        });
    }

    /// The next `terminal.run` starts a terminal but answers with an
    /// error, as a failed post-start result read can.
    pub(crate) fn script_error(&self) {
        self.state.lock().unwrap().replies.push_back(RunReply {
            output: String::new(),
            exit_code: 0,
            ended: true,
            error: true,
        });
    }

    /// The next waited `terminal.run` reaches its wait timeout with the
    /// program still live.
    pub(crate) fn script_timeout(&self) {
        self.state.lock().unwrap().replies.push_back(RunReply {
            output: String::new(),
            exit_code: 0,
            ended: false,
            error: false,
        });
    }

    pub(crate) fn runs(&self) -> Vec<RunParams> {
        self.state.lock().unwrap().runs.clone()
    }

    pub(crate) fn kills(&self) -> Vec<String> {
        self.state.lock().unwrap().kills.clone()
    }

    pub(crate) fn rms(&self) -> Vec<String> {
        self.state.lock().unwrap().rms.clone()
    }
}

impl Drop for RemoteCore {
    fn drop(&mut self) {
        let _ = self.shutdown.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

async fn serve(stream: UnixStream, state: Arc<Mutex<State>>) {
    let (read, write) = stream.into_split();
    let mut reader = Reader::new(read);
    let mut writer = Writer::new(write);
    let Ok(Some(first)) = reader.read_line().await else {
        return;
    };
    let Ok(hello_req) = serde_json::from_slice::<Request>(&first) else {
        return;
    };
    if hello_req.method != method::HELLO {
        return;
    }
    let core_id = state.lock().unwrap().core_id.clone();
    let hello = json!({
        "generation": hc_proto::PROTOCOL_GENERATION,
        "version": "0.1.25",
        "core": {"id": core_id, "name": "host-b", "hostname": "host-b"},
        "framed": true,
        "methods": [
            method::HELLO,
            method::TERMINAL_RUN,
            method::TERMINAL_LIST,
            method::TERMINAL_GET,
            method::TERMINAL_KILL,
            method::TERMINAL_RM
        ],
        "features": []
    });
    let response = ok_response(hello_req.id, hello);
    if writer
        .write_line(&serde_json::to_vec(&response).unwrap())
        .await
        .is_err()
    {
        return;
    }
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != CONTROL_CHANNEL || frame.kind != Kind::Data {
            continue;
        }
        let Ok(req) = serde_json::from_slice::<Request>(&frame.payload) else {
            continue;
        };
        let response = handle(&req, &state);
        let out = Frame::data(CONTROL_CHANNEL, serde_json::to_vec(&response).unwrap());
        if writer.write_frame(&out).await.is_err() {
            break;
        }
    }
}

fn handle(req: &Request, state: &Arc<Mutex<State>>) -> Response {
    match dispatch(req, state) {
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

fn dispatch(req: &Request, state: &Arc<Mutex<State>>) -> Result<Value, RpcError> {
    let mut st = state.lock().unwrap();
    match req.method.as_str() {
        method::TERMINAL_RUN => {
            let params: RunParams = parse_params(req)?;
            let address = format!("t{}", st.next_id);
            st.next_id += 1;
            st.runs.push(params.clone());
            let reply = st.replies.pop_front().unwrap_or(RunReply {
                output: String::new(),
                exit_code: 0,
                ended: true,
                error: false,
            });
            let state = if reply.ended { "finished" } else { "live" }.to_string();
            let exit_code = reply.ended.then_some(reply.exit_code);
            st.terminals
                .insert(address.clone(), (params.clone(), state.clone(), exit_code));
            if reply.error {
                return Err(RpcError::new(
                    -32000,
                    "unavailable",
                    "terminal result read failed",
                    "",
                ));
            }
            let mut result = terminal_json(&address, &params, &state, exit_code);
            if params.wait {
                // A real core removes an `rm` terminal as soon as the
                // program exits, before the wait can read its screen.
                let output = if params.rm {
                    String::new()
                } else {
                    reply.output
                };
                result["output"] = json!(output);
                result["wait"] = json!({
                    "terminal": address,
                    "ended": reply.ended,
                    "reason": if reply.ended { "exit" } else { "timeout" },
                    "turn": 0,
                    "exit_code": reply.ended.then_some(reply.exit_code)
                });
            }
            Ok(result)
        }
        method::TERMINAL_LIST => {
            let params: ListParams = parse_params(req)?;
            let mut terminals = Vec::new();
            let mut hidden_finished = 0;
            for (address, (run, state, exit_code)) in &st.terminals {
                let matches = params
                    .labels
                    .iter()
                    .all(|(key, value)| run.labels.get(key) == Some(value));
                if !matches {
                    continue;
                }
                if !params.all && state == "finished" {
                    hidden_finished += 1;
                    continue;
                }
                terminals.push(terminal_json(address, run, state, *exit_code));
            }
            Ok(json!({
                "terminals": terminals,
                "hidden_finished": hidden_finished,
                "machines": []
            }))
        }
        method::TERMINAL_GET => {
            let params: TerminalParams = parse_params(req)?;
            let Some((run, state, exit_code)) = st.terminals.get(&params.terminal) else {
                return Err(RpcError::new(-32000, "not_found", "no terminal", ""));
            };
            Ok(terminal_json(&params.terminal, run, state, *exit_code))
        }
        method::TERMINAL_KILL => {
            let params: TerminalParams = parse_params(req)?;
            st.kills.push(params.terminal.clone());
            let Some(terminal) = st.terminals.get_mut(&params.terminal) else {
                return Err(RpcError::new(-32000, "not_found", "no terminal", ""));
            };
            terminal.1 = "finished".into();
            terminal.2 = Some(-15);
            Ok(terminal_json(
                &params.terminal,
                &terminal.0,
                &terminal.1,
                terminal.2,
            ))
        }
        method::TERMINAL_RM => {
            let params: TerminalParams = parse_params(req)?;
            st.rms.push(params.terminal.clone());
            st.terminals.remove(&params.terminal);
            Ok(json!({}))
        }
        other => Err(RpcError::new(-32601, "unknown_method", other, "")),
    }
}

fn terminal_json(address: &str, params: &RunParams, state: &str, exit_code: Option<i32>) -> Value {
    json!({
        "address": address,
        "name": params.name,
        "labels": params.labels,
        "argv": params.argv,
        "cwd": "/home/user",
        "state": state,
        "pid": 4242,
        "exit_code": exit_code,
        "reason": if state == "finished" { "exited" } else { "running" },
        "created_ms": 1_700_000_000_000u64,
        "screen": "exact",
        "cols": 80,
        "rows": 24
    })
}

fn parse_params<T: serde::de::DeserializeOwned>(req: &Request) -> Result<T, RpcError> {
    serde_json::from_value(req.params.clone().unwrap_or(Value::Null))
        .map_err(|e| RpcError::new(-32602, "invalid_params", e.to_string(), ""))
}

fn ok_response(id: Id, result: Value) -> Response {
    Response::Ok(OkResponse {
        jsonrpc: Version,
        id,
        result,
    })
}
