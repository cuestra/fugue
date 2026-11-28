//! Minimal Language Server Protocol frontend for Fugue.
//!
//! The server supports the editor features the compiler can answer today:
//! full-document synchronization, compiler diagnostics and whole-document
//! formatting. It uses `tower-lsp-server` for the protocol and runs over stdio.

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::Mutex;

use fugue_compiler::{
    CompileDiagnostic, PackageRegistry, compile_file_with_packages, format_source,
};
use fugue_ir::Severity;
use fugue_sdk::Registry;
use tower_lsp_server::jsonrpc::Result as LspResult;
use tower_lsp_server::ls_types::{
    Diagnostic, DiagnosticSeverity, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, DocumentFormattingParams,
    InitializeParams, InitializeResult, MessageType, NumberOrString, OneOf, Position, Range,
    ServerCapabilities, ServerInfo, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextDocumentSyncSaveOptions, TextEdit, Uri,
};
use tower_lsp_server::{Client, LanguageServer, LspService, Server};

use super::builtin_registry;
use crate::packages::{self, PackageOptions};

#[derive(Clone, Debug)]
struct Document {
    text: String,
    version: i32,
}

struct Backend {
    client: Client,
    documents: Mutex<HashMap<Uri, Document>>,
    registry: Registry,
    package_options: PackageOptions,
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut package_options = PackageOptions::default();
    let mut registry_name = None;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--help" | "-h" => {
                print_help();
                return Ok(ExitCode::SUCCESS);
            }
            "--registry" => {
                index += 1;
                let name = args
                    .get(index)
                    .ok_or_else(|| "`--registry` needs a name such as `demo`".to_owned())?;
                if name != "demo" {
                    return Err(format!(
                        "unknown registry `{name}`; the built-in registry is `demo`"
                    ));
                }
                registry_name = Some(name.clone());
            }
            "--package" => {
                index += 1;
                let spec = args
                    .get(index)
                    .ok_or_else(|| "`--package` needs NAME=FILE".to_owned())?;
                if !spec.contains('=') {
                    return Err(format!("package `{spec}` must be NAME=FILE"));
                }
                package_options.specs.push(spec.clone());
            }
            "--package-root" => {
                index += 1;
                package_options.roots.push(
                    args.get(index)
                        .ok_or_else(|| "`--package-root` needs a directory".to_owned())?
                        .clone(),
                );
            }
            "--lockfile" => {
                index += 1;
                package_options.lockfile = Some(
                    args.get(index)
                        .ok_or_else(|| "`--lockfile` needs a path".to_owned())?
                        .clone(),
                );
            }
            "--locked" => package_options.locked = true,
            other => return Err(format!("unknown lsp option `{other}`")),
        }
        index += 1;
    }

    let registry = builtin_registry(registry_name.as_deref());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start lsp runtime: {error}"))?;
    runtime.block_on(async move {
        let (service, socket) = LspService::new(move |client| Backend {
            client,
            documents: Mutex::new(HashMap::new()),
            registry,
            package_options,
        });
        Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
            .serve(service)
            .await;
    });
    Ok(ExitCode::SUCCESS)
}

impl LanguageServer for Backend {
    async fn initialize(&self, _params: InitializeParams) -> LspResult<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                        ..TextDocumentSyncOptions::default()
                    },
                )),
                document_formatting_provider: Some(OneOf::Left(true)),
                ..ServerCapabilities::default()
            },
            server_info: Some(ServerInfo {
                name: "fugue-lsp".to_owned(),
                version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            }),
            offset_encoding: None,
        })
    }

    async fn initialized(&self, _params: tower_lsp_server::ls_types::InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "fugue language server ready")
            .await;
    }

    async fn shutdown(&self) -> LspResult<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let document = params.text_document;
        let uri = document.uri;
        self.documents.lock().unwrap().insert(
            uri.clone(),
            Document {
                text: document.text,
                version: document.version,
            },
        );
        self.publish(uri).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let Some(change) = params.content_changes.into_iter().last() else {
            return;
        };
        let uri = params.text_document.uri;
        self.documents.lock().unwrap().insert(
            uri.clone(),
            Document {
                text: change.text,
                version: params.text_document.version,
            },
        );
        self.publish(uri).await;
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        if let Some(text) = params.text {
            if let Some(document) = self
                .documents
                .lock()
                .unwrap()
                .get_mut(&params.text_document.uri)
            {
                document.text = text;
            }
        }
        self.publish(params.text_document.uri).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.documents.lock().unwrap().remove(&uri);
        self.client.publish_diagnostics(uri, Vec::new(), None).await;
    }

    async fn formatting(
        &self,
        params: DocumentFormattingParams,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        let uri = params.text_document.uri;
        let document = {
            let documents = self.documents.lock().unwrap();
            documents.get(&uri).cloned()
        };
        let Some(document) = document else {
            return Ok(Some(Vec::new()));
        };
        match format_source(&document.text) {
            Ok(formatted) if formatted != document.text => Ok(Some(vec![TextEdit {
                range: Range::new(
                    Position::new(0, 0),
                    position(&document.text, document.text.len()),
                ),
                new_text: formatted,
            }])),
            Ok(_) | Err(_) => Ok(Some(Vec::new())),
        }
    }
}

impl Backend {
    async fn publish(&self, uri: Uri) {
        let document = {
            let documents = self.documents.lock().unwrap();
            documents.get(&uri).cloned()
        };
        let Some(document) = document else {
            return;
        };
        let file = uri_to_path(&uri);
        let (packages, package_error) = match packages::load(&file, &self.package_options) {
            Ok(packages) => (packages, None),
            Err(error) => (PackageRegistry::stdlib(), Some(error)),
        };
        let output =
            compile_file_with_packages("fugue", &file, &document.text, &self.registry, &packages);
        let mut diagnostics: Vec<Diagnostic> = output
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic_for(&document.text, diagnostic))
            .collect();
        if let Some(error) = package_error {
            diagnostics.insert(
                0,
                Diagnostic {
                    range: Range::new(Position::new(0, 0), Position::new(0, 0)),
                    severity: Some(DiagnosticSeverity::ERROR),
                    code: Some(NumberOrString::String("E_PACKAGE".to_owned())),
                    source: Some("fugue".to_owned()),
                    message: format!("cannot load packages: {error}"),
                    ..Diagnostic::default()
                },
            );
        }
        self.client
            .publish_diagnostics(uri, diagnostics, Some(document.version))
            .await;
    }
}

fn diagnostic_for(text: &str, diagnostic: &CompileDiagnostic) -> Diagnostic {
    let (start, end) = diagnostic
        .span
        .map_or((0, 0), |span| (span.start, span.end));
    Diagnostic {
        range: Range::new(position(text, start), position(text, end)),
        severity: Some(match diagnostic.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
            Severity::Info => DiagnosticSeverity::INFORMATION,
        }),
        code: Some(NumberOrString::String(diagnostic.code.to_owned())),
        source: Some("fugue".to_owned()),
        message: diagnostic.message.clone(),
        ..Diagnostic::default()
    }
}

fn position(text: &str, offset: usize) -> Position {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (index, character) in before.char_indices() {
        if character == '\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let character = text[line_start..offset].encode_utf16().count() as u32;
    Position::new(line, character)
}

fn uri_to_path(uri: &Uri) -> String {
    if uri.scheme().as_str() == "file"
        && let Some(path) = uri.to_file_path()
    {
        return path.to_string_lossy().into_owned();
    }
    "<untitled>".to_owned()
}

fn print_help() {
    println!(
        "fugue lsp [--registry demo] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked]\n\
         \n\
         Run the Fugue language server over stdio.\n\
         The server provides diagnostics and whole-document formatting."
    );
}
