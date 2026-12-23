//! Minimal authenticated HTTP UI bridge for `fugue run --serve-ui`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fugue_lang_core::ir::{Endpoint, Graph, Value};
use fugue_lang_library::ui::{HeadlessUi, Panel, UiCommand};
use serde_json::{Map, Value as JsonValue, json};

use crate::host::session::SimulationSession;

pub struct UiBridge {
    pub ui: HeadlessUi,
    pub grants: Vec<String>,
    pending: std::collections::VecDeque<UiCommand>,
}

pub struct UiRuntime {
    pub bridge: Arc<Mutex<UiBridge>>,
    pub panel: Panel,
}

pub fn start(
    panel: Panel,
    revision: u64,
    grants: Vec<String>,
    bind: &str,
) -> Result<(UiRuntime, SocketAddr, String), String> {
    let listener = TcpListener::bind(bind)
        .map_err(|error| format!("cannot bind UI server at `{bind}`: {error}"))?;
    let addr = listener
        .local_addr()
        .map_err(|error| format!("cannot read UI server address: {error}"))?;
    let token = format!(
        "{:x}{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0),
        std::process::id()
    );
    let bridge = Arc::new(Mutex::new(UiBridge {
        ui: HeadlessUi::mount(panel.clone(), revision),
        grants,
        pending: std::collections::VecDeque::new(),
    }));
    let runtime = UiRuntime {
        bridge: bridge.clone(),
        panel: panel.clone(),
    };
    let server_token = token.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = handle_connection(&mut stream, &panel, &bridge, &server_token);
        }
    });
    Ok((runtime, addr, token))
}

pub fn refresh(session: &SimulationSession, runtime: &UiRuntime) {
    let mut values = BTreeMap::new();
    for row in &runtime.panel.rows {
        for column in &row.columns {
            for widget in &column.widgets {
                if widget.value.is_empty() {
                    continue;
                }
                let Some((operator, port)) = widget.value.rsplit_once('.') else {
                    continue;
                };
                if let Some(value) = session.committed(&Endpoint::new(operator, port)) {
                    values.insert(widget.value.clone(), value.clone());
                }
            }
        }
    }
    if let Ok(mut bridge) = runtime.bridge.lock() {
        bridge
            .ui
            .apply_snapshot(session.commits().len() as u64, values);
    }
}

pub fn drain(
    session: &mut SimulationSession,
    graph: &Graph,
    runtime: &UiRuntime,
) -> Result<(), String> {
    let commands = runtime
        .bridge
        .lock()
        .map_err(|_| "UI state lock poisoned".to_owned())?
        .pending
        .drain(..)
        .collect::<Vec<_>>();
    for command in commands {
        let widget = runtime
            .panel
            .rows
            .iter()
            .flat_map(|row| &row.columns)
            .flat_map(|column| &column.widgets)
            .find(|widget| widget.id == command.widget_id);
        let Some(widget) = widget else {
            continue;
        };
        let endpoint = graph.inputs.iter().find(|endpoint| {
            endpoint.to_string() == widget.command || endpoint.operator.as_str() == widget.command
        });
        let Some(endpoint) = endpoint else {
            eprintln!(
                "fugue ui: command `{}` has no matching graph input `{}`",
                command.command_id, widget.command
            );
            continue;
        };
        if let Err(error) = session.inject_input_endpoint(endpoint, command.payload.clone()) {
            eprintln!(
                "fugue ui: command `{}` rejected by runtime: {error}",
                command.command_id
            );
            continue;
        }
        if let Ok(mut bridge) = runtime.bridge.lock() {
            bridge.ui.mark_executed(&command.command_id);
            bridge.ui.confirm_command(&command.command_id);
        }
    }
    Ok(())
}

fn handle_connection(
    stream: &mut TcpStream,
    panel: &Panel,
    bridge: &Arc<Mutex<UiBridge>>,
    token: &str,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let (method, target, body) = match read_request(stream) {
        Ok(request) => request,
        Err(message) => {
            return write_response(stream, 400, "text/plain", message.as_bytes());
        }
    };
    let path = target.split('?').next().unwrap_or("");
    let supplied = token_from_target(&target);
    if supplied != Some(token) {
        return write_response(stream, 401, "text/plain", b"unauthorized");
    }
    match (method.as_str(), path) {
        ("GET", "/") => {
            let html = fugue_lang_library::ui_web::render_live_html(panel, token);
            write_response(stream, 200, "text/html; charset=utf-8", html.as_bytes())
        }
        ("GET", "/api/snapshot") => {
            let bridge = bridge
                .lock()
                .map_err(|_| std::io::Error::other("UI state lock poisoned"))?;
            let mut values = Map::new();
            for (binding, value) in bridge.ui.values() {
                values.insert(binding.clone(), value_json(value));
            }
            let snapshot = json!({
                "panel": panel.id,
                "revision": bridge.ui.revision,
                "sequence": bridge.ui.sequence,
                "values": values
            });
            write_response(
                stream,
                200,
                "application/json",
                snapshot.to_string().as_bytes(),
            )
        }
        ("POST", "/api/command") => handle_command(stream, panel, bridge, &body),
        _ => write_response(stream, 404, "text/plain", b"not found"),
    }
}

fn handle_command(
    stream: &mut TcpStream,
    panel: &Panel,
    bridge: &Arc<Mutex<UiBridge>>,
    body: &[u8],
) -> std::io::Result<()> {
    let request: JsonValue = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(error) => {
            return write_response(
                stream,
                400,
                "application/json",
                json!({"status":"rejected","message":error.to_string()})
                    .to_string()
                    .as_bytes(),
            );
        }
    };
    let Some(widget_id) = request.get("widget_id").and_then(JsonValue::as_str) else {
        return write_response(
            stream,
            400,
            "application/json",
            br#"{"status":"rejected","message":"missing widget_id"}"#,
        );
    };
    let command_id = request
        .get("command_id")
        .and_then(JsonValue::as_str)
        .unwrap_or("command")
        .to_owned();
    let capability = request
        .get("capability")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_owned();
    let payload = request
        .get("payload")
        .map(json_to_value)
        .unwrap_or(Value::Unit);
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or(0);
    let mut locked = bridge
        .lock()
        .map_err(|_| std::io::Error::other("UI state lock poisoned"))?;
    let command = UiCommand::new(
        panel.id.clone(),
        widget_id,
        command_id,
        locked.ui.revision,
        capability,
        payload,
        now_ns,
        now_ns.saturating_add(5_000_000_000),
    );
    let grants = locked.grants.clone();
    let outcome = locked.ui.submit_command(&command, &grants, now_ns);
    let accepted = matches!(
        outcome.status,
        fugue_lang_library::ui::CommandStatus::Accepted
    );
    if accepted {
        locked.pending.push_back(command);
    }
    let response = json!({
        "status": if accepted { "accepted" } else { "rejected" },
        "command_id": outcome.command_id,
        "message": outcome.message
    });
    write_response(
        stream,
        200,
        "application/json",
        response.to_string().as_bytes(),
    )
}

fn token_from_target(target: &str) -> Option<&str> {
    target
        .split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
}

fn read_request(stream: &mut TcpStream) -> Result<(String, String, Vec<u8>), String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let read = stream
            .read(&mut chunk)
            .map_err(|error| format!("cannot read request: {error}"))?;
        if read == 0 {
            return Err("incomplete request".to_owned());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > 64 * 1024 {
            return Err("request headers too large".to_owned());
        }
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let headers = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let request_line = headers
        .lines()
        .next()
        .ok_or_else(|| "missing request line".to_owned())?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("").to_owned();
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buffer.len() < header_end + content_length {
        let read = stream
            .read(&mut chunk)
            .map_err(|error| format!("cannot read request body: {error}"))?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let body = buffer
        .get(header_end..header_end.saturating_add(content_length))
        .unwrap_or_default()
        .to_vec();
    Ok((method, target, body))
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Internal Server Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn value_json(value: &Value) -> JsonValue {
    match value {
        Value::Unit => JsonValue::Null,
        Value::Bool(value) => json!(value),
        Value::I64(value) => json!(value),
        Value::F64(value) => json!(value),
        Value::String(value) => json!(value),
        Value::Duration(value) => json!(value.as_nanos()),
    }
}

fn json_to_value(value: &JsonValue) -> Value {
    match value {
        JsonValue::Null => Value::Unit,
        JsonValue::Bool(value) => Value::Bool(*value),
        JsonValue::Number(value) => value.as_f64().map(Value::F64).unwrap_or(Value::Unit),
        JsonValue::String(value) => Value::String(value.clone()),
        _ => Value::Unit,
    }
}
