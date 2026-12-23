//! Language-server smoke tests over stdio.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    fn start() -> Self {
        Self::start_with(&[])
    }

    fn start_with(extra: &[String]) -> Self {
        let mut args = vec!["lsp".to_owned(), "--stdio".to_owned()];
        args.extend(extra.iter().cloned());
        let mut child = Command::new(env!("CARGO_BIN_EXE_fugue"))
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start fugue lsp");
        let stdin = child.stdin.take().expect("lsp stdin");
        let stdout = BufReader::new(child.stdout.take().expect("lsp stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, message: &Value) {
        let body = serde_json::to_vec(message).unwrap();
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        self.stdin.write_all(&body).unwrap();
        self.stdin.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut content_length = None;
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "lsp closed");
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("Content-Length")
            {
                content_length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; content_length.expect("Content-Length")];
        self.stdout.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn until(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.receive();
            if predicate(&message) {
                return message;
            }
        }
    }

    fn close(mut self) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "shutdown",
            "params": null
        }));
        let _ = self.until(|message| message.get("id") == Some(&json!(99)));
        self.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
        self.child.wait().unwrap();
    }
}

#[test]
fn lsp_publishes_diagnostics_and_formats_a_document() {
    let mut server = Server::start();
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"capabilities": {}}
    }));
    let initialized = server.until(|message| message.get("id") == Some(&json!(1)));
    assert_eq!(
        initialized.pointer("/result/capabilities/documentFormattingProvider"),
        Some(&json!(true))
    );
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));

    let uri = "file:///tmp/fugue-lsp-test.fugue";
    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "fugue",
                "version": 1,
                "text": "signal x: Signal<F64> = 0.0;\nlet y = missing.op(x);\n"
            }
        }
    }));
    let diagnostics = server
        .until(|message| message.get("method") == Some(&json!("textDocument/publishDiagnostics")));
    assert_eq!(
        diagnostics.pointer("/params/uri"),
        Some(&json!(uri)),
        "{diagnostics}"
    );
    assert_eq!(
        diagnostics.pointer("/params/diagnostics/0/severity"),
        Some(&json!(1)),
        "{diagnostics}"
    );
    assert_eq!(
        diagnostics.pointer("/params/diagnostics/0/code"),
        Some(&json!("E_UNKNOWN_OPERATOR")),
        "{diagnostics}"
    );
    assert_eq!(
        diagnostics.pointer("/params/diagnostics/0/range/start/line"),
        Some(&json!(1)),
        "{diagnostics}"
    );

    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didChange",
        "params": {
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{
                "text": "node foh;\nsignal x:Signal<F64> = 0.0;\n"
            }]
        }
    }));
    let _ = server.until(|message| {
        message.get("method") == Some(&json!("textDocument/publishDiagnostics"))
            && message.pointer("/params/version") == Some(&json!(2))
    });

    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/formatting",
        "params": {
            "textDocument": {"uri": uri},
            "options": {"tabSize": 4, "insertSpaces": true}
        }
    }));
    let formatted = server.until(|message| message.get("id") == Some(&json!(2)));
    assert_eq!(
        formatted.pointer("/result/0/newText"),
        Some(&json!("node foh;\nsignal x: Signal<F64> = 0.0;\n")),
        "{formatted}"
    );

    server.close();
}

#[test]
fn lsp_provides_completion_hover_definition_and_symbols() {
    let mut server = Server::start();
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"capabilities": {}}
    }));
    let initialized = server.until(|message| message.get("id") == Some(&json!(1)));
    assert_eq!(
        initialized.pointer("/result/capabilities/completionProvider"),
        Some(&json!({"triggerCharacters": [".", ":" ]}))
    );
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));

    let uri = "file:///tmp/fugue-lsp-intelligence.fugue";
    let valid = "node foh;\nsignal x: Signal<F64> = 0.0;\nlet y = demo.clamp(x);\n";
    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "fugue",
                "version": 1,
                "text": valid
            }
        }
    }));

    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/hover",
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": 2, "character": 12}
        }
    }));
    let hover = server.until(|message| message.get("id") == Some(&json!(2)));
    let hover_text = hover
        .pointer("/result/contents/value")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(hover_text.contains("demo.clamp"), "{hover}");
    assert!(hover_text.contains("pure"), "{hover}");

    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "textDocument/definition",
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": 2, "character": 19}
        }
    }));
    let definition = server.until(|message| message.get("id") == Some(&json!(3)));
    assert_eq!(
        definition.pointer("/result/range/start/line"),
        Some(&json!(1)),
        "{definition}"
    );

    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "textDocument/documentSymbol",
        "params": {"textDocument": {"uri": uri}}
    }));
    let symbols = server.until(|message| message.get("id") == Some(&json!(4)));
    let names = symbols
        .pointer("/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|symbol| symbol.get("name").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(names.contains(&"foh"), "{symbols}");
    assert!(names.contains(&"x"), "{symbols}");
    assert!(names.contains(&"y"), "{symbols}");

    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didChange",
        "params": {
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{"text": "node foh;\nsignal x: Signal<F64> = 0.0;\ndemo."}]
        }
    }));
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "textDocument/completion",
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": 2, "character": 5}
        }
    }));
    let completion = server.until(|message| message.get("id") == Some(&json!(5)));
    let labels = completion
        .pointer("/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("label").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(labels.contains(&"clamp"), "{completion}");

    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didChange",
        "params": {
            "textDocument": {"uri": uri, "version": 3},
            "contentChanges": [{"text": "import std;\nstd::"}]
        }
    }));
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "textDocument/completion",
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": 1, "character": 5}
        }
    }));
    let completion = server.until(|message| message.get("id") == Some(&json!(6)));
    let labels = completion
        .pointer("/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("label").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(labels.contains(&"Constant"), "{completion}");
    assert!(labels.contains(&"Identity"), "{completion}");

    server.close();
}

#[test]
fn lsp_runs_package_declared_house_validator() {
    use std::path::PathBuf;

    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let library = repo.join("lib").to_string_lossy().into_owned();
    let house = repo
        .join("examples/house-rules")
        .to_string_lossy()
        .into_owned();
    let mut server = Server::start_with(&[
        "--package-root".to_owned(),
        library,
        "--package".to_owned(),
        format!("house={house}"),
    ]);
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"capabilities": {}}
    }));
    let _ = server.until(|message| message.get("id") == Some(&json!(1)));
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));

    let uri = "file:///tmp/fugue-lsp-house-rule.fugue";
    let text = include_str!("../../../examples/house-rule.fugue");
    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "fugue",
                "version": 1,
                "text": text
            }
        }
    }));
    let diagnostics = server
        .until(|message| message.get("method") == Some(&json!("textDocument/publishDiagnostics")));
    let codes = diagnostics
        .pointer("/params/diagnostics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|diagnostic| diagnostic.get("code").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(codes.contains(&"E_HOUSE_PANEL_TITLE"), "{diagnostics}");
    let house = diagnostics
        .pointer("/params/diagnostics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|diagnostic| diagnostic["code"] == "E_HOUSE_PANEL_TITLE")
        .expect("house rule diagnostic");
    assert_eq!(
        house.pointer("/range/start/line"),
        Some(&json!(10)),
        "{diagnostics}"
    );
    assert_eq!(
        house.pointer("/range/start/character"),
        Some(&json!(0)),
        "{diagnostics}"
    );
    server.close();
}

#[test]
fn lsp_publishes_multiple_recovered_errors_and_keeps_symbols() {
    let mut server = Server::start();
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"capabilities": {}}
    }));
    let _ = server.until(|message| message.get("id") == Some(&json!(1)));
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));

    let uri = "file:///tmp/fugue-lsp-recovery.fugue";
    let text = "module Room {\n    input broken: ;\n    input good: Signal<F64>;\n}\nsignal outside: Signal<F64> = ;\nsignal after: Signal<F64> = 0.0;\n";
    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "fugue",
                "version": 1,
                "text": text
            }
        }
    }));
    let diagnostics = server
        .until(|message| message.get("method") == Some(&json!("textDocument/publishDiagnostics")));
    let errors = diagnostics
        .pointer("/params/diagnostics")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(errors.len() >= 2, "{diagnostics}");
    assert!(
        errors
            .iter()
            .all(|diagnostic| diagnostic["code"] == "E_PARSE")
    );
    let lines = errors
        .iter()
        .filter_map(|diagnostic| {
            diagnostic
                .pointer("/range/start/line")
                .and_then(Value::as_u64)
        })
        .collect::<Vec<_>>();
    assert!(lines.contains(&1), "{diagnostics}");
    assert!(lines.contains(&4), "{diagnostics}");

    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/documentSymbol",
        "params": {"textDocument": {"uri": uri}}
    }));
    let symbols = server.until(|message| message.get("id") == Some(&json!(2)));
    let names = symbols
        .pointer("/result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|symbol| symbol.get("name").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(names.contains(&"Room"), "{symbols}");
    assert!(names.contains(&"after"), "{symbols}");
    server.close();
}

#[test]
fn lsp_reports_package_manifest_failures_as_contextual_diagnostics() {
    let root = std::env::temp_dir().join(format!("fugue-lsp-badmanifest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("fugue.toml"), "[package\nname = \"bad\"\n").unwrap();
    let mut server =
        Server::start_with(&["--package".to_owned(), format!("bad={}", root.display())]);
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"capabilities": {}}
    }));
    let _ = server.until(|message| message.get("id") == Some(&json!(1)));
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    let uri = "file:///tmp/fugue-lsp-package-error.fugue";
    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "fugue",
                "version": 1,
                "text": "signal x: Signal<F64> = 0.0;\n"
            }
        }
    }));
    let diagnostics = server
        .until(|message| message.get("method") == Some(&json!("textDocument/publishDiagnostics")));
    let _ = std::fs::remove_dir_all(&root);
    let error = diagnostics
        .pointer("/params/diagnostics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|diagnostic| diagnostic["code"] == "E_PACKAGE")
        .expect("package diagnostic");
    assert!(
        error["message"].as_str().unwrap().contains("fugue.toml"),
        "{diagnostics}"
    );
    server.close();
}
