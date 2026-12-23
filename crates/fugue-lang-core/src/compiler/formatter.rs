//! Canonical source formatting.
//!
//! The formatter is token-based rather than AST-based so it can preserve
//! comments and the original spelling of strings and numeric literals. The
//! parser is still run first: invalid syntax is rejected instead of being
//! reflowed into something different.
//!
//! The style is deliberately small and stable: four-space indentation, one
//! statement or field per line, inline parentheses and import lists, and
//! multi-line lists and blocks. Blank lines are preserved at most once.

use crate::compiler::lexer::{Token, TokenKind, lex};
use crate::compiler::parser::{ParseError, parse};

/// Format one source file. Comments are preserved; parse errors are returned
/// without producing output.
pub fn format_source(source: &str) -> Result<String, ParseError> {
    parse(source)?;
    let tokens = lex(source).map_err(|error| ParseError {
        code: "E_LEX",
        span: error.span,
        message: error.message,
    })?;
    let mut formatter = Formatter::new(source);
    let mut previous_end = 0;
    for (index, token) in tokens.iter().enumerate() {
        let gap = &source[previous_end..token.span.start];
        formatter.emit_trivia(&trivia(gap, index > 0));
        if token.kind == TokenKind::Eof {
            break;
        }
        formatter.before(
            token,
            tokens.get(index.wrapping_sub(1)).filter(|_| index > 0),
        );
        formatter.token(
            token,
            tokens.get(index.wrapping_sub(1)).filter(|_| index > 0),
        );
        previous_end = token.span.end;
    }
    Ok(formatter.finish())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
    Block,
    InlineBrace,
    List,
    Paren,
}

struct Comment {
    text: String,
    trailing: bool,
    blank_before: bool,
}

struct Trivia {
    comments: Vec<Comment>,
    blank_before_token: bool,
}

fn trivia(gap: &str, has_previous: bool) -> Trivia {
    let bytes = gap.as_bytes();
    let mut index = 0;
    let mut newlines = 0usize;
    let mut comments = Vec::new();
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => {
                newlines += 1;
                index += 1;
            }
            b'\r' | b' ' | b'\t' => index += 1,
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                let start = index;
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
                comments.push(Comment {
                    text: gap[start..index].to_owned(),
                    trailing: has_previous && newlines == 0 && comments.is_empty(),
                    blank_before: newlines >= 2,
                });
                newlines = 0;
            }
            _ => index += 1,
        }
    }
    Trivia {
        comments,
        blank_before_token: newlines >= 2,
    }
}

struct Formatter<'a> {
    source: &'a str,
    writer: Writer,
    contexts: Vec<Context>,
    generic_depth: usize,
    after_block_close: bool,
    last_was_unary: bool,
}

impl<'a> Formatter<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            writer: Writer::default(),
            contexts: Vec::new(),
            generic_depth: 0,
            after_block_close: false,
            last_was_unary: false,
        }
    }

    fn emit_trivia(&mut self, trivia: &Trivia) {
        for comment in &trivia.comments {
            if comment.trailing && !self.writer.line.trim().is_empty() {
                self.writer.space();
                self.writer.write(&comment.text);
                self.writer.newline();
            } else {
                if comment.blank_before {
                    self.writer.blank_line();
                }
                self.writer.write(&comment.text);
                self.writer.newline();
            }
        }
        if trivia.blank_before_token {
            self.writer.blank_line();
        }
    }

    fn before(&mut self, token: &Token, previous: Option<&Token>) {
        if self.after_block_close {
            if !matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::Comma
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::RBrace
                    | TokenKind::Dot
                    | TokenKind::ColonColon
            ) {
                self.writer.newline();
            }
            self.after_block_close = false;
        }
        if self.last_was_unary {
            self.last_was_unary = false;
            return;
        }
        match &token.kind {
            TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Colon
            | TokenKind::Dot
            | TokenKind::ColonColon
            | TokenKind::RBrace
            | TokenKind::At => {}
            TokenKind::LBrace => {}
            TokenKind::LParen | TokenKind::LBracket => {
                if needs_space_before_open(previous) {
                    self.writer.space();
                }
            }
            TokenKind::Minus if unary_context(previous) => {}
            TokenKind::Bang => {
                if previous.is_some_and(
                    |token| matches!(&token.kind, TokenKind::Ident(name) if name == "if"),
                ) {
                    self.writer.space();
                }
            }
            TokenKind::Lt if is_generic_open(previous) => {}
            TokenKind::Gt if self.generic_depth > 0 => {}
            TokenKind::Star if is_glob(previous) => {}
            _ => {
                if needs_space_between(previous, token) {
                    self.writer.space();
                }
            }
        }
    }

    fn token(&mut self, token: &Token, previous: Option<&Token>) {
        let text = &self.source[token.span.start..token.span.end];
        match &token.kind {
            TokenKind::LBrace => {
                if is_inline_brace(previous) {
                    self.writer.write(text);
                    self.contexts.push(Context::InlineBrace);
                } else {
                    if !self.writer.line.is_empty() {
                        self.writer.space();
                    }
                    self.writer.write(text);
                    self.writer.newline();
                    self.writer.indent += 1;
                    self.contexts.push(Context::Block);
                }
            }
            TokenKind::RBrace => match self.contexts.pop() {
                Some(Context::Block) => {
                    self.writer.newline();
                    self.writer.indent = self.writer.indent.saturating_sub(1);
                    self.writer.write(text);
                    self.after_block_close = true;
                }
                _ => self.writer.write(text),
            },
            TokenKind::LParen => {
                self.writer.write(text);
                self.contexts.push(Context::Paren);
            }
            TokenKind::RParen => {
                self.contexts.pop();
                self.writer.write(text);
            }
            TokenKind::LBracket => {
                self.writer.write(text);
                self.writer.newline();
                self.writer.indent += 1;
                self.contexts.push(Context::List);
            }
            TokenKind::RBracket => {
                self.contexts.pop();
                self.writer.newline();
                self.writer.indent = self.writer.indent.saturating_sub(1);
                self.writer.write(text);
            }
            TokenKind::Comma => {
                self.writer.write(",");
                if self.contexts.last() == Some(&Context::List) {
                    self.writer.newline();
                } else {
                    self.writer.space();
                }
            }
            TokenKind::Semicolon => {
                self.writer.write(";");
                self.writer.newline();
            }
            TokenKind::Colon => {
                self.writer.write(":");
                self.writer.space();
            }
            TokenKind::Dot | TokenKind::ColonColon => self.writer.write(text),
            TokenKind::At => self.writer.write(text),
            TokenKind::Eq
            | TokenKind::Arrow
            | TokenKind::FatArrow
            | TokenKind::RArrow
            | TokenKind::Pipe
            | TokenKind::Plus
            | TokenKind::Slash
            | TokenKind::Le
            | TokenKind::Ge
            | TokenKind::EqEq
            | TokenKind::BangEq
            | TokenKind::AndAnd
            | TokenKind::OrOr => {
                self.writer.write(text);
                self.writer.space();
            }
            TokenKind::Minus => {
                if unary_context(previous) {
                    self.writer.write(text);
                    self.last_was_unary = true;
                } else {
                    self.writer.write(text);
                    self.writer.space();
                }
            }
            TokenKind::Bang => {
                self.writer.write(text);
                self.last_was_unary = true;
            }
            TokenKind::Lt => {
                if is_generic_open(previous) {
                    self.writer.write(text);
                    self.generic_depth += 1;
                } else {
                    self.writer.write(text);
                    self.writer.space();
                }
            }
            TokenKind::Gt => {
                if self.generic_depth > 0 {
                    self.writer.write(text);
                    self.generic_depth -= 1;
                } else {
                    self.writer.write(text);
                    self.writer.space();
                }
            }
            TokenKind::Star if is_glob(previous) => self.writer.write(text),
            TokenKind::Star => {
                self.writer.write(text);
                self.writer.space();
            }
            TokenKind::Ident(_) | TokenKind::Number { .. } | TokenKind::String(_) => {
                self.writer.write(text);
            }
            TokenKind::Eof => {}
        }
    }

    fn finish(self) -> String {
        self.writer.finish()
    }
}

fn unary_context(previous: Option<&Token>) -> bool {
    previous.is_none_or(|token| {
        matches!(
            token.kind,
            TokenKind::Eq
                | TokenKind::Arrow
                | TokenKind::FatArrow
                | TokenKind::RArrow
                | TokenKind::Pipe
                | TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::Star
                | TokenKind::Slash
                | TokenKind::Lt
                | TokenKind::Le
                | TokenKind::Gt
                | TokenKind::Ge
                | TokenKind::EqEq
                | TokenKind::BangEq
                | TokenKind::AndAnd
                | TokenKind::OrOr
                | TokenKind::Bang
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::Comma
                | TokenKind::Colon
                | TokenKind::Semicolon
        )
    })
}

fn is_glob(previous: Option<&Token>) -> bool {
    previous.is_some_and(|token| token.kind == TokenKind::ColonColon)
}

fn is_inline_brace(previous: Option<&Token>) -> bool {
    previous.is_some_and(|token| token.kind == TokenKind::ColonColon)
}

fn is_generic_open(previous: Option<&Token>) -> bool {
    previous.is_some_and(|token| {
        matches!(
            &token.kind,
            TokenKind::Ident(name)
                if matches!(
                    name.as_str(),
                    "Signal"
                        | "Event"
                        | "Option"
                        | "Result"
                        | "Stream"
                        | "Asset"
                        | "Instant"
                        | "Source"
                        | "Sink"
                        | "List"
                        | "Map"
                )
        )
    })
}

fn needs_space_before_open(previous: Option<&Token>) -> bool {
    previous.is_some_and(|token| {
        matches!(
            token.kind,
            TokenKind::Eq
                | TokenKind::Arrow
                | TokenKind::FatArrow
                | TokenKind::RArrow
                | TokenKind::Pipe
                | TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::Star
                | TokenKind::Slash
                | TokenKind::Lt
                | TokenKind::Le
                | TokenKind::Gt
                | TokenKind::Ge
                | TokenKind::EqEq
                | TokenKind::BangEq
                | TokenKind::AndAnd
                | TokenKind::OrOr
                | TokenKind::Bang
                | TokenKind::Comma
                | TokenKind::Colon
                | TokenKind::Semicolon
                | TokenKind::LBrace
        )
    })
}

fn needs_space_between(previous: Option<&Token>, token: &Token) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    if matches!(
        previous.kind,
        TokenKind::At
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::LBrace
            | TokenKind::Dot
            | TokenKind::ColonColon
            | TokenKind::Lt
    ) {
        return false;
    }
    if matches!(
        token.kind,
        TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Colon
            | TokenKind::Dot
            | TokenKind::ColonColon
            | TokenKind::RBrace
    ) {
        return false;
    }
    true
}

#[derive(Default)]
struct Writer {
    out: String,
    line: String,
    indent: usize,
}

impl Writer {
    fn write(&mut self, text: &str) {
        if self.line.is_empty() {
            for _ in 0..self.indent {
                self.line.push_str("    ");
            }
        }
        self.line.push_str(text);
    }

    fn space(&mut self) {
        if !self.line.is_empty() && !self.line.ends_with(' ') {
            self.line.push(' ');
        }
    }

    fn newline(&mut self) {
        while self.line.ends_with(' ') {
            self.line.pop();
        }
        if !self.line.is_empty() {
            self.out.push_str(&self.line);
            self.out.push('\n');
            self.line.clear();
        }
    }

    fn blank_line(&mut self) {
        self.newline();
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    fn finish(mut self) -> String {
        self.newline();
        while self.out.ends_with("\n\n") {
            self.out.pop();
        }
        self.out
    }
}
