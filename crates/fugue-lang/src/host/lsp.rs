//! Minimal Language Server Protocol frontend for Fugue.
//!
//! The server supports the editor features the compiler can answer today:
//! full-document synchronization, compiler diagnostics and whole-document
//! formatting. It uses `tower-lsp-server` for the protocol and runs over stdio.

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::Mutex;

use fugue_lang_core::compiler::ast::{BindingKind, Item};
use fugue_lang_core::compiler::{
    CompileDiagnostic, PackageRegistry, Span, compile_file_with_packages, format_source,
    parse_with_recovery,
};
use fugue_lang_core::ir::Severity;
use fugue_lang_core::sdk::Registry;
use tower_lsp_server::jsonrpc::Result as LspResult;
use tower_lsp_server::ls_types::{
    CompletionItem, CompletionItemKind, CompletionOptions, CompletionParams, CompletionResponse,
    Diagnostic, DiagnosticSeverity, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, DocumentFormattingParams, DocumentSymbol,
    DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, GotoDefinitionResponse,
    Hover, HoverContents, HoverParams, HoverProviderCapability, InitializeParams, InitializeResult,
    Location, MarkupContent, MarkupKind, MessageType, NumberOrString, OneOf, Position, Range,
    ServerCapabilities, ServerInfo, SymbolKind, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextDocumentSyncSaveOptions, TextEdit, Uri,
};
use tower_lsp_server::{Client, LanguageServer, LspService, Server};

use super::registry_for;
use crate::host::packages::{self, PackageOptions, PackageReport};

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
            // `--stdio` is the conventional LSP transport flag. This server
            // always uses stdio, so accept it as a no-op for editor clients.
            "--stdio" => {}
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

    let registry = registry_for(registry_name.as_deref());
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
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".to_owned(), ":".to_owned()]),
                    ..CompletionOptions::default()
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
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
        if let Some(text) = params.text
            && let Some(document) = self
                .documents
                .lock()
                .unwrap()
                .get_mut(&params.text_document.uri)
        {
            document.text = text;
        }
        self.publish(params.text_document.uri).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.documents.lock().unwrap().remove(&uri);
        self.client.publish_diagnostics(uri, Vec::new(), None).await;
    }

    async fn completion(&self, params: CompletionParams) -> LspResult<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        let document = {
            let documents = self.documents.lock().unwrap();
            documents.get(&uri).cloned()
        };
        let Some(document) = document else {
            return Ok(Some(CompletionResponse::Array(Vec::new())));
        };
        let offset = offset_for_position(&document.text, position);
        let mut items = Vec::new();
        let prefix = path_prefix(&document.text, offset);
        if let Some((package, partial)) = prefix.rsplit_once("::") {
            if let Some(report) = self.package_report(&uri) {
                for summary in report
                    .packages
                    .iter()
                    .filter(|summary| summary.name == package)
                {
                    for module in &summary.modules {
                        if module.starts_with(partial) {
                            items.push(CompletionItem {
                                label: module.clone(),
                                kind: Some(CompletionItemKind::MODULE),
                                detail: Some(format!(
                                    "{}::{} ({})",
                                    summary.name, module, summary.version
                                )),
                                ..CompletionItem::default()
                            });
                        }
                    }
                }
            }
        } else if let Some((owner, partial)) = prefix.rsplit_once('.') {
            for (kind, version) in self.registry.entries() {
                if let Some(suffix) = kind.strip_prefix(&format!("{owner}."))
                    && suffix.starts_with(partial)
                {
                    let detail =
                        self.registry
                            .resolve(&kind, Some(&version))
                            .ok()
                            .map(|descriptor| {
                                if descriptor.summary.is_empty() {
                                    format!("{kind}@{version}")
                                } else {
                                    format!("{kind}@{version}: {}", descriptor.summary)
                                }
                            });
                    items.push(CompletionItem {
                        label: suffix.to_owned(),
                        kind: Some(CompletionItemKind::FUNCTION),
                        detail,
                        ..CompletionItem::default()
                    });
                }
            }
        } else {
            for keyword in [
                "advance",
                "asset",
                "assert",
                "capability",
                "clock",
                "deploy",
                "do",
                "edge",
                "else",
                "emit",
                "event",
                "expand",
                "if",
                "import",
                "input",
                "let",
                "module",
                "node",
                "on",
                "output",
                "place",
                "record",
                "return",
                "signal",
                "state",
                "test",
                "true",
                "false",
                "use",
                "using",
            ] {
                if keyword.starts_with(prefix) {
                    items.push(CompletionItem {
                        label: keyword.to_owned(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        ..CompletionItem::default()
                    });
                }
            }
            if let Some(report) = self.package_report(&uri) {
                for summary in &report.packages {
                    if summary.name.starts_with(prefix) {
                        items.push(CompletionItem {
                            label: summary.name.clone(),
                            kind: Some(CompletionItemKind::MODULE),
                            detail: Some(format!("package {}", summary.version)),
                            ..CompletionItem::default()
                        });
                    }
                }
            }
            for (kind, version) in self.registry.entries() {
                if kind.starts_with(prefix) {
                    let detail = self
                        .registry
                        .resolve(&kind, Some(&version))
                        .ok()
                        .map(|descriptor| descriptor.summary.clone());
                    items.push(CompletionItem {
                        label: kind,
                        kind: Some(CompletionItemKind::FUNCTION),
                        detail,
                        ..CompletionItem::default()
                    });
                }
            }
        }
        Ok(Some(CompletionResponse::Array(items)))
    }

    async fn hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let document = {
            let documents = self.documents.lock().unwrap();
            documents.get(&uri).cloned()
        };
        let Some(document) = document else {
            return Ok(None);
        };
        let Some((path, range)) = path_and_range(&document.text, position) else {
            return Ok(None);
        };
        let path = path.trim_end_matches(['.', ':']);
        if let Ok(descriptor) = self.registry.resolve(path, None) {
            let mut value = format!(
                "**{}@{}** ({})

",
                descriptor.kind,
                descriptor.version,
                execution_label(&descriptor.execution)
            );
            if !descriptor.summary.is_empty() {
                value.push_str(&descriptor.summary);
                value.push_str("\n\n");
            }
            let ports = descriptor
                .ports
                .iter()
                .map(|port| {
                    format!(
                        "- {} {}: `{}`",
                        format!("{:?}", port.direction).to_lowercase(),
                        port.name,
                        port.schema
                    )
                })
                .collect::<Vec<_>>();
            if !ports.is_empty() {
                value.push_str(&ports.join("\n"));
                value.push_str("\n\n");
            }
            for action in &descriptor.actions {
                let parameters = action
                    .parameters
                    .iter()
                    .map(|parameter| format!("{}: {}", parameter.name, parameter.schema))
                    .collect::<Vec<_>>()
                    .join(", ");
                value.push_str(&format!(
                    "- action {}({parameters}) → `{}`\n",
                    action.name, action.label
                ));
            }
            return Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value,
                }),
                range: Some(range),
            }));
        }
        if let Some(report) = self.package_report(&uri) {
            let (package_name, module_name) = path
                .rsplit_once("::")
                .map_or((path, None), |(package, module)| (package, Some(module)));
            if let Some(summary) = report
                .packages
                .iter()
                .find(|summary| summary.name == package_name)
            {
                let mut value = format!("**{} {}**\n\n", summary.name, summary.version);
                value.push_str(&format!("source: `{}`\n\n", summary.source));
                if let Some(module) = module_name
                    && summary.modules.iter().any(|candidate| candidate == module)
                {
                    value.push_str(&format!("module `{module}`\n\n"));
                }
                if !summary.modules.is_empty() {
                    value.push_str(&format!("modules: {}\n\n", summary.modules.join(", ")));
                }
                if !summary.dependencies.is_empty() {
                    value.push_str(&format!(
                        "dependencies: {}\n",
                        summary.dependencies.join(", ")
                    ));
                }
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value,
                    }),
                    range: Some(range),
                }));
            }
        }
        if let Some(span) = find_declaration(&document.text, path) {
            let declaration_range = range_for_span(&document.text, span);
            let line = document
                .text
                .lines()
                .nth(declaration_range.start.line as usize)
                .unwrap_or("")
                .trim();
            return Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: format!("**{path}**\n\n```fugue\n{line}\n```"),
                }),
                range: Some(declaration_range),
            }));
        }
        Ok(None)
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let document = {
            let documents = self.documents.lock().unwrap();
            documents.get(&uri).cloned()
        };
        let Some(document) = document else {
            return Ok(None);
        };
        let Some((path, _)) = path_and_range(&document.text, position) else {
            return Ok(None);
        };
        if path.contains("::") || path.contains('.') {
            return Ok(None);
        }
        let Some(span) = find_declaration(&document.text, &path) else {
            return Ok(None);
        };
        Ok(Some(GotoDefinitionResponse::Scalar(Location {
            uri,
            range: range_for_span(&document.text, span),
        })))
    }

    #[allow(deprecated)]
    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> LspResult<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri;
        let document = {
            let documents = self.documents.lock().unwrap();
            documents.get(&uri).cloned()
        };
        let Some(document) = document else {
            return Ok(Some(DocumentSymbolResponse::Nested(Vec::new())));
        };
        let Ok(parsed) = parse_with_recovery(&document.text) else {
            return Ok(Some(DocumentSymbolResponse::Nested(Vec::new())));
        };
        let mut symbols = Vec::new();
        for item in parsed.program.items {
            let (name, kind, span) = match item {
                Item::Asset(asset) => (asset.name, SymbolKind::FILE, asset.span),
                Item::Clock(clock) => (clock.name, SymbolKind::EVENT, clock.span),
                Item::Node(node) => (node.name, SymbolKind::NAMESPACE, node.span),
                Item::Binding(binding) => {
                    let kind = match binding.kind {
                        BindingKind::Let => SymbolKind::VARIABLE,
                        BindingKind::Signal => SymbolKind::VARIABLE,
                        BindingKind::Event => SymbolKind::EVENT,
                    };
                    (binding.name, kind, binding.span)
                }
                Item::Record(record) => (record.name, SymbolKind::STRUCT, record.span),
                Item::Const(constant) => (constant.name, SymbolKind::CONSTANT, constant.span),
                Item::Structure(structure) => (structure.name, SymbolKind::OBJECT, structure.span),
                Item::Module(module) => (module.name, SymbolKind::MODULE, module.span),
                _ => continue,
            };
            let range = range_for_span(&document.text, span);
            symbols.push(DocumentSymbol {
                name,
                detail: None,
                kind,
                tags: None,
                deprecated: None,
                range,
                selection_range: range,
                children: None,
            });
        }
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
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
    fn package_report(&self, uri: &Uri) -> Option<PackageReport> {
        let file = uri_to_path(uri);
        packages::report(&file, &self.package_options).ok()
    }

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
            .map(|diagnostic| diagnostic_for(&file, &document.text, diagnostic))
            .collect();
        if let Some(graph) = &output.graph {
            let asset_root = super::asset_root_for(&file, None);
            diagnostics.extend(
                crate::host::validators::validate(&packages, graph, &output.assets, &asset_root)
                    .into_iter()
                    .map(|diagnostic| {
                        let (range, suffix) = range_for_source_location(
                            &file,
                            &document.text,
                            diagnostic.location.as_ref(),
                        );
                        Diagnostic {
                            range,
                            severity: Some(DiagnosticSeverity::ERROR),
                            code: Some(NumberOrString::String(diagnostic.code)),
                            source: Some("fugue".to_owned()),
                            message: format!("{}{suffix}", diagnostic.message),
                            ..Diagnostic::default()
                        }
                    }),
            );
        }
        if let Some(error) = package_error {
            let (range, suffix) =
                range_for_source_location(&file, &document.text, error.location.as_ref());
            let message = if let Some(file) = error.file.as_deref().filter(|_| suffix.is_empty()) {
                format!("cannot load packages: {} [at {file}]", error.message)
            } else {
                format!("cannot load packages: {}{suffix}", error.message)
            };
            diagnostics.insert(
                0,
                Diagnostic {
                    range,
                    severity: Some(DiagnosticSeverity::ERROR),
                    code: Some(NumberOrString::String(error.code.to_owned())),
                    source: Some("fugue".to_owned()),
                    message,
                    ..Diagnostic::default()
                },
            );
        }
        self.client
            .publish_diagnostics(uri, diagnostics, Some(document.version))
            .await;
    }
}

fn diagnostic_for(file: &str, text: &str, diagnostic: &CompileDiagnostic) -> Diagnostic {
    let (range, suffix) = if let Some(location) = &diagnostic.location {
        range_for_source_location(file, text, Some(location))
    } else {
        let (start, end) = diagnostic
            .span
            .map_or((0, 0), |span| (span.start, span.end));
        (
            Range::new(position(text, start), position(text, end)),
            String::new(),
        )
    };
    Diagnostic {
        range,
        severity: Some(match diagnostic.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
            Severity::Info => DiagnosticSeverity::INFORMATION,
        }),
        code: Some(NumberOrString::String(diagnostic.code.to_owned())),
        source: Some("fugue".to_owned()),
        message: format!("{}{suffix}", diagnostic.message),
        ..Diagnostic::default()
    }
}

fn range_for_source_location(
    current_file: &str,
    text: &str,
    location: Option<&fugue_lang_core::ir::SourceSpan>,
) -> (Range, String) {
    let Some(location) = location else {
        return (
            Range::new(Position::new(0, 0), Position::new(0, 0)),
            String::new(),
        );
    };
    if location.file == current_file {
        return (range_for_location(text, location), String::new());
    }
    (
        Range::new(Position::new(0, 0), Position::new(0, 0)),
        format!(
            " [at {}:{}:{}]",
            location.file, location.line, location.column
        ),
    )
}

fn range_for_location(text: &str, location: &fugue_lang_core::ir::SourceSpan) -> Range {
    let start = position_at_line_column(text, location.line, location.column);
    let end = position_at_line_column(text, location.end_line, location.end_column);
    if (end.line, end.character) < (start.line, start.character) {
        Range::new(start, start)
    } else {
        Range::new(start, end)
    }
}

/// Convert a 1-based line and 1-based byte column to an LSP UTF-16 position.
fn position_at_line_column(text: &str, line: u32, column: u32) -> Position {
    let target_line = line.saturating_sub(1);
    let mut current_line = 0u32;
    let mut line_start = 0usize;
    for (index, character) in text.char_indices() {
        if current_line == target_line {
            break;
        }
        if character == '\n' {
            current_line += 1;
            line_start = index + 1;
        }
    }
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |index| line_start + index);
    let mut byte_offset = line_start.saturating_add(column.saturating_sub(1) as usize);
    byte_offset = byte_offset.min(line_end);
    while byte_offset > line_start && !text.is_char_boundary(byte_offset) {
        byte_offset -= 1;
    }
    let character = text[line_start..byte_offset].encode_utf16().count() as u32;
    Position::new(target_line.min(current_line), character)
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

fn path_prefix(text: &str, offset: usize) -> &str {
    let mut start = offset.min(text.len());
    while start > 0 {
        let previous = text[..start].chars().next_back();
        if previous.is_some_and(is_path_character) {
            start -= previous.unwrap().len_utf8();
        } else {
            break;
        }
    }
    &text[start..offset.min(text.len())]
}

fn path_and_range(text: &str, position: Position) -> Option<(String, Range)> {
    let offset = offset_for_position(text, position);
    let mut start = offset;
    while start > 0 {
        let previous = text[..start].chars().next_back()?;
        if is_path_character(previous) {
            start -= previous.len_utf8();
        } else {
            break;
        }
    }
    let mut end = offset;
    while end < text.len() {
        let next = text[end..].chars().next()?;
        if is_path_character(next) {
            end += next.len_utf8();
        } else {
            break;
        }
    }
    if start == end {
        return None;
    }
    Some((
        text[start..end].to_owned(),
        range_for_span(text, Span { start, end }),
    ))
}

fn is_path_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == ':' || character == '.'
}

fn offset_for_position(text: &str, position: Position) -> usize {
    let mut line = 0u32;
    let mut character = 0u32;
    for (index, current) in text.char_indices() {
        if line == position.line && character >= position.character {
            return index;
        }
        if current == '\n' {
            if line == position.line {
                return index;
            }
            line += 1;
            character = 0;
        } else {
            character += current.len_utf16() as u32;
        }
    }
    text.len()
}

fn range_for_span(text: &str, span: Span) -> Range {
    Range::new(position(text, span.start), position(text, span.end))
}

fn find_declaration(text: &str, word: &str) -> Option<Span> {
    let tokens = fugue_lang_core::compiler::lex(text).ok()?;
    for (index, token) in tokens.iter().enumerate() {
        let fugue_lang_core::compiler::TokenKind::Ident(name) = &token.kind else {
            continue;
        };
        if name != word {
            continue;
        }
        let Some(previous) = index.checked_sub(1).and_then(|index| tokens.get(index)) else {
            continue;
        };
        let fugue_lang_core::compiler::TokenKind::Ident(keyword) = &previous.kind else {
            continue;
        };
        if matches!(
            keyword.as_str(),
            "asset"
                | "clock"
                | "event"
                | "input"
                | "let"
                | "module"
                | "node"
                | "output"
                | "record"
                | "signal"
                | "state"
        ) {
            return Some(token.span);
        }
    }
    None
}

fn execution_label(execution: &fugue_lang_core::ir::ExecutionClass) -> String {
    match execution {
        fugue_lang_core::ir::ExecutionClass::Pure => "pure".to_owned(),
        fugue_lang_core::ir::ExecutionClass::Stateful { trigger } => {
            format!("stateful:{trigger:?}").to_lowercase()
        }
        fugue_lang_core::ir::ExecutionClass::Effect => "effect".to_owned(),
    }
}

fn print_help() {
    println!(
        "fugue lsp [--registry demo] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked]\n\
         \n\
         Run the Fugue language server over stdio.\n\
         The server provides diagnostics and whole-document formatting."
    );
}
