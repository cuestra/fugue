//! Text frontend for Fugue.
//!
//! The parser and AST deliberately keep source spans and keep member/call
//! structure unresolved until the module registry is available. The v1
//! compiler lowers the control-graph subset described in docs/MILESTONE_6.md;
//! valid but unsupported constructs produce stable diagnostics.

pub mod ast;
pub mod lexer;
pub mod parser;
pub mod source;

pub use lexer::{Token, TokenKind, lex};
pub use parser::{ParseError, parse};
pub use source::{Location, SourceMap, Span};
