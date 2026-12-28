use super::{parts_text, state, Version};
use crate::agent::{Agent, Conversation, Role, Thread};
use anyhow::Result;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::{collections::VecDeque, convert::Infallible, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{watch, Mutex},
    task::{AbortHandle, JoinHandle},
};

pub struct Hosted {
    pub url: String,
    server: JoinHandle<std::io::Result<()>>,
    stop: watch::Sender<bool>,
}
impl Hosted {
    pub async fn wait(&mut self) -> Result<()> {
        (&mut self.server).await??;
        Ok(())
    }
}
impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.server.abort();
    }
}

struct Record {
    version: Version,
    task: watch::Sender<Value>,
    conversation: Conversation,
    abort: Option<AbortHandle>,
}
impl Drop for Record {
    fn drop(&mut self) {
        if let Some(job) = self.abort.take() {
            job.abort()
        }
    }
}
type Tasks = Arc<Mutex<VecDeque<Record>>>;
struct App {
    name: String,
    description: String,
    host: String,
    token: Option<String>,
    agent: Arc<dyn Agent>,
    tasks: Tasks,
    stop: watch::Receiver<bool>,
}

pub async fn serve(
    name: String,
    description: String,
    agent: Arc<dyn Agent>,
    port: u16,
    token: Option<String>,
) -> Result<Hosted> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let host = listener.local_addr()?.to_string();
    let url = format!("http://{host}/");
    let (stop, rx) = watch::channel(false);
    let app = Arc::new(App {
        name,
        description,
        host,
        token,
        agent,
        tasks: Arc::default(),
        stop: rx,
    });
    let router = Router::new()
        .route("/.well-known/agent-card.json", get(card))
        .route("/", post(rpc))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .with_state(app);
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    Ok(Hosted { url, server, stop })
}

impl App {
    fn check(&self, h: &HeaderMap, auth: bool) -> Result<Version, StatusCode> {
        if h.contains_key(header::ORIGIN)
            || h.get(header::HOST).and_then(|s| s.to_str().ok()) != Some(&self.host)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if auth {
            if let Some(token) = &self.token {
                if h.get(header::AUTHORIZATION)
                    .and_then(|s| s.to_str().ok())
                    .and_then(|s| s.strip_prefix("Bearer "))
                    != Some(token)
                {
                    return Err(StatusCode::UNAUTHORIZED);
                }
            }
        }
        match h.get("a2a-version").map(|s| s.to_str().unwrap_or_default()) {
            None | Some("0.3" | "0.3.0") => Ok(Version::V03),
            Some("1.0" | "1.0.0") => Ok(Version::V1),
            _ => Err(StatusCode::BAD_REQUEST),
        }
    }
}

async fn card(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    let v = match app.check(&h, false) {
        Ok(v) => v,
        Err(code) => return code.into_response(),
    };
    let url = format!("http://{}/", app.host);
    let mut card = json!({
        "name":app.name,"description":app.description,"version":crate::VERSION,
        "capabilities":{"streaming":true},
        "defaultInputModes":["text/plain"],"defaultOutputModes":["text/plain"],
        "skills":[{"id":"chat","name":"Chat","description":app.description,"tags":["chat","text"]}]
    });
    if v == Version::V03 {
        card["url"] = json!(url);
        card["protocolVersion"] = json!("0.3.0");
        card["preferredTransport"] = json!("JSONRPC");
    } else {
        card["supportedInterfaces"] =
            json!([{"protocolBinding":"JSONRPC","protocolVersion":"1.0","url":url}]);
    }
    if app.token.is_some() {
        if v == Version::V03 {
            card["securitySchemes"] = json!({"bearer":{"type":"http","scheme":"bearer"}});
            card["security"] = json!([{"bearer":[]}]);
        } else {
            card["securitySchemes"] =
                json!({"bearer":{"httpAuthSecurityScheme":{"scheme":"bearer"}}});
            card["securityRequirements"] = json!([{"schemes":{"bearer":{"list":[]}}}]);
        }
    }
    ([(header::VARY, "A2A-Version")], Json(card)).into_response()
}

type Fault = (i32, &'static str);
const BAD: Fault = (-32602, "Invalid parameters");
const MISSING: Fault = (-32001, "Task not found");
const BUSY: Fault = (-32000, "Agent busy. Try again later");
fn error(id: &Value, (code, message): Fault) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})).into_response()
}
fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

async fn rpc(State(app): State<Arc<App>>, h: HeaderMap, body: Bytes) -> Response {
    let v = app.check(&h, true);
    if let Err(status) = v {
        if status != StatusCode::BAD_REQUEST {
            return status.into_response();
        }
    }
    if !h
        .get(header::CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .is_some_and(|s| s.split(';').next() == Some("application/json"))
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        return error(&Value::Null, (-32700, "Parse error"));
    };
    let id = &req["id"];
    if req["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) || !req["method"].is_string()
    {
        return error(&Value::Null, (-32600, "Invalid request"));
    }
    let Ok(v) = v else {
        return error(id, (-32009, "Protocol version not supported"));
    };
    let method = req["method"].as_str().unwrap_or_default();
    dispatch(&app, v, id, method, &req["params"])
        .await
        .unwrap_or_else(|e| error(id, e))
}

async fn dispatch(
    app: &Arc<App>,
    v: Version,
    id: &Value,
    method: &str,
    p: &Value,
) -> Result<Response, Fault> {
    let history = match p.get("historyLength") {
        None => None,
        Some(n) => Some(n.as_u64().ok_or(BAD)? as usize),
    };
    let streaming = method == v.select("message/stream", "SendStreamingMessage");
    let mut output = if method == v.select("message/send", "SendMessage") || streaming {
        let key = v.select("blocking", "returnImmediately");
        let flag = match p["configuration"].get(key) {
            None => false,
            Some(val) => val.as_bool().ok_or(BAD)?,
        };
        let blocking = if v == Version::V1 { !flag } else { flag };
        let (first, mut updates) = start(app, v, &p["message"]).await?;
        if streaming {
            return Ok(stream(v, id.clone(), first, updates));
        }
        let result = if blocking {
            updates
                .wait_for(|value| state(value) != "working")
                .await
                .map_err(|_| (-32603, "Agent stopped"))?
                .clone()
        } else {
            first
        };
        let result = trim_history(result, history);
        if v == Version::V1 {
            json!({"task":result})
        } else {
            result
        }
    } else if v == Version::V1 && method == "ListTasks" {
        let size = p
            .get("pageSize")
            .map_or(Some(50), Value::as_u64)
            .filter(|s| (1..=100).contains(s))
            .ok_or(BAD)? as usize;
        let offset = match p.get("pageToken").and_then(Value::as_str) {
            None | Some("") => 0,
            Some(s) => s.parse::<usize>().map_err(|_| BAD)?,
        };
        let records = app.tasks.lock().await;
        let matches = records
            .iter()
            .rev()
            .filter(|r| {
                r.version == v
                    && p.get("contextId")
                        .is_none_or(|c| *c == r.task.borrow()["contextId"])
                    && p.get("status")
                        .is_none_or(|s| *s == r.task.borrow()["status"]["state"])
            })
            .collect::<Vec<_>>();
        let total = matches.len();
        let tasks = matches
            .into_iter()
            .skip(offset)
            .take(size)
            .map(|r| {
                let mut task = trim_history(r.task.borrow().clone(), history.or(Some(0)));
                if p["includeArtifacts"] != true {
                    task.as_object_mut().unwrap().remove("artifacts");
                }
                task
            })
            .collect::<Vec<_>>();
        let next = if offset.saturating_add(size) < total {
            (offset + size).to_string()
        } else {
            String::new()
        };
        json!({"tasks":tasks,"totalSize":total,"pageSize":size,"nextPageToken":next})
    } else if [
        v.select("tasks/get", "GetTask"),
        v.select("tasks/cancel", "CancelTask"),
        v.select("tasks/resubscribe", "SubscribeToTask"),
    ]
    .contains(&method)
    {
        let task_id = p["id"].as_str().ok_or(BAD)?;
        let mut tasks = app.tasks.lock().await;
        let record = tasks
            .iter_mut()
            .find(|r| r.version == v && r.task.borrow()["id"] == task_id)
            .ok_or(MISSING)?;
        let mut snapshot = record.task.borrow().clone();
        let active = state(&snapshot) == "working";
        if method == v.select("tasks/cancel", "CancelTask") {
            if !active && state(&snapshot) != "input-required" {
                return Err((-32002, "Task is not cancelable"));
            }
            if let Some(job) = record.abort.take() {
                job.abort();
            }
            snapshot["status"] = json!({"state":v.state("canceled")});
            record.task.send_replace(snapshot.clone());
        } else if method == v.select("tasks/resubscribe", "SubscribeToTask") {
            if !active {
                return Err((-32004, "Task is not running"));
            }
            return Ok(stream(v, id.clone(), snapshot, record.task.subscribe()));
        }
        trim_history(snapshot, history)
    } else {
        return Err((-32601, "Method not found"));
    };
    Ok(Json(ok(id, output.take())).into_response())
}

fn trim_history(mut task: Value, length: Option<usize>) -> Value {
    if let (Some(n), Some(messages)) = (length, task["history"].as_array_mut()) {
        messages.drain(..messages.len().saturating_sub(n));
    }
    task
}

async fn start(
    app: &Arc<App>,
    v: Version,
    message: &Value,
) -> Result<(Value, watch::Receiver<Value>), Fault> {
    let text = parts_text(message);
    let message_id = message["messageId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .ok_or(BAD)?;
    if text.trim().is_empty()
        || message["role"] != v.select("user", "ROLE_USER")
        || !message["parts"].as_array().is_some_and(|parts| {
            parts.iter().all(|part| {
                part["text"].is_string() && (v == Version::V1 || part["kind"] == "text")
            })
        })
    {
        return Err((-32005, "Expected a user message with text parts"));
    }
    for key in ["contextId", "taskId"] {
        if message
            .get(key)
            .is_some_and(|id| id.as_str().is_none_or(|s| s.is_empty() || s.len() > 256))
        {
            return Err(BAD);
        }
    }
    let mut records = app.tasks.lock().await;
    // A repeated messageId may be a retry after a lost HTTP response.
    for r in records.iter().filter(|r| r.version == v) {
        let current = r.task.borrow();
        if let Some(previous) = current["history"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["messageId"] == message_id)
        {
            if previous != message {
                return Err(BAD);
            }
            return Ok((current.clone(), r.task.subscribe()));
        }
    }
    if records.iter().filter(|r| r.abort.is_some()).count() >= 8 {
        return Err(BUSY);
    }
    let mut conv = Conversation::default();
    let mut history = Vec::<Value>::new();
    let (id, ctx, continuation) = if let Some(task_id) = message["taskId"].as_str() {
        let idx = records
            .iter()
            .position(|r| r.version == v && r.task.borrow()["id"] == task_id)
            .ok_or(MISSING)?;
        let current = records[idx].task.borrow().clone();
        if state(&current) != "input-required"
            || message
                .get("contextId")
                .is_some_and(|c| *c != current["contextId"])
        {
            return Err(BAD);
        }
        conv = records[idx].conversation.clone();
        history = current["history"].as_array().cloned().unwrap_or_default();
        (
            task_id.to_owned(),
            current["contextId"].as_str().unwrap().to_owned(),
            Some(idx),
        )
    } else {
        let ctx = message["contextId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(crate::id);
        if let Some(r) = records
            .iter()
            .rev()
            .find(|r| r.version == v && r.task.borrow()["contextId"] == ctx)
        {
            if matches!(
                state(&r.task.borrow()).as_str(),
                "working" | "input-required"
            ) {
                return Err(BAD);
            }
            conv = r.conversation.clone();
        }
        (crate::id(), ctx, None)
    };
    let before = conv.clone();
    conv.push(Role::User, text);
    conv.check_size().map_err(|_| BAD)?;
    // A rejected turn must not consume a pending task or evict another record.
    if let Some(idx) = continuation {
        records.remove(idx);
    } else if records.len() >= 64 {
        let idx = records
            .iter()
            .position(|r| r.abort.is_none() && state(&r.task.borrow()) != "input-required")
            .ok_or(BUSY)?;
        records.remove(idx);
    }
    history.push(message.clone());
    let mut task =
        json!({"id":id,"contextId":ctx,"status":{"state":v.state("working")},"history":history});
    if v == Version::V03 {
        task["kind"] = json!("task");
    }
    let (tx, rx) = watch::channel(task.clone());
    let tasks = Arc::downgrade(&app.tasks);
    let agent = app.agent.clone();
    let mut stop = app.stop.clone();
    let job = tokio::spawn(async move {
        let result = tokio::select! {
            _=stop.changed()=>return,
            r=tokio::time::timeout(Duration::from_secs(180),agent.respond(&conv))=>r,
        };
        let Some(tasks) = tasks.upgrade() else {
            return;
        };
        let mut records = tasks.lock().await;
        let Some(record) = records.iter_mut().find(|r| r.task.borrow()["id"] == id) else {
            return;
        };
        if record.abort.take().is_none() {
            return;
        }
        let mut final_task = record.task.borrow().clone();
        let thread = Thread {
            task_id: Some(id),
            context_id: Some(ctx),
        };
        match result {
            Ok(Ok(answer)) => {
                if let Some(usage) = answer.usage {
                    final_task["metadata"] = json!({"harnessUsage":usage});
                }
                let response = v.message(&answer.text, false, &thread);
                final_task["history"]
                    .as_array_mut()
                    .unwrap()
                    .push(response.clone());
                if answer.needs_input {
                    final_task["status"] =
                        json!({"state":v.state("input-required"),"message":response});
                } else {
                    final_task["status"] = json!({"state":v.state("completed")});
                    final_task["artifacts"] = json!([{"artifactId":crate::id(),"name":"answer","parts":[v.part(&answer.text)]}]);
                }
                conv.push(Role::Assistant, answer.text);
                conv.remote = answer.remote;
                record.conversation = conv;
            }
            _ => {
                // Never forward provider diagnostics, paths or credentials to clients.
                final_task["status"] = json!({"state":v.state("failed"),
                    "message":v.message("Agent failed or timed out. Check the serving provider.",false,&thread)});
            }
        }
        record.task.send_replace(final_task);
    });
    records.push_back(Record {
        version: v,
        task: tx,
        conversation: before,
        abort: Some(job.abort_handle()),
    });
    Ok((task, rx))
}

fn stream(v: Version, id: Value, first: Value, mut updates: watch::Receiver<Value>) -> Response {
    let events = async_stream::stream! {
        let active=state(&first)=="working";
        let initial=if v==Version::V1{json!({"task":first})}else{first};
        yield Ok::<_,Infallible>(Event::default().data(ok(&id,initial).to_string()));
        if active && updates.changed().await.is_ok(){
            let task=updates.borrow_and_update().clone();
            for artifact in task["artifacts"].as_array().into_iter().flatten(){
                let mut event=json!({"taskId":task["id"],"contextId":task["contextId"],"artifact":artifact,"append":false,"lastChunk":true});
                if v==Version::V03 {event["kind"]=json!("artifact-update");}else{event=json!({"artifactUpdate":event});}
                yield Ok(Event::default().data(ok(&id,event).to_string()));
            }
            let mut status=json!({"taskId":task["id"],"contextId":task["contextId"],"status":task["status"]});
            if v==Version::V03 {status["kind"]=json!("status-update");status["final"]=json!(true);}
            else{status=json!({"statusUpdate":status});}
            yield Ok(Event::default().data(ok(&id,status).to_string()));
        }
    };
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}
