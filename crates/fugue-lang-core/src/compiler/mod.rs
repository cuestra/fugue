//! Text frontend for Fugue.
//!
//! The parser and AST deliberately keep source spans and keep member/call
//! structure unresolved until the module registry is available. The v1
//! compiler lowers the control-graph subset described in docs/MILESTONE_6.md;
//! valid but unsupported constructs produce stable diagnostics.

pub mod ast;
#[allow(clippy::module_inception)]
pub mod compiler;
pub mod formatter;
pub mod lexer;
pub mod parser;
pub mod pure;
pub mod source;

pub use compiler::{
    CompileDiagnostic, CompileOutput, CompiledAsset, CompiledModule, PackageRegistry,
    ScheduledAction, ValidatorDeclaration, compile, compile_file, compile_file_with_packages,
    compile_with_packages,
};
pub use formatter::format_source;
pub use lexer::{Token, TokenKind, lex};
pub use parser::{ParseError, ParseOutput, parse, parse_with_recovery};
pub use source::{Location, SourceMap, Span};
