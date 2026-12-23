//! A small span-preserving lexer for the LANGUAGE_SPEC core profile.

use crate::compiler::source::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Number {
        value: f64,
        raw: String,
        unit: Option<String>,
    },
    String(String),
    At,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semicolon,
    Dot,
    ColonColon,
    Arrow,
    FatArrow,
    RArrow,
    Pipe,
    Eq,
    Plus,
    Minus,
    Star,
    Slash,
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    BangEq,
    AndAnd,
    OrOr,
    Bang,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LexError {
    pub span: Span,
    pub message: String,
}

pub fn lex(source: &str) -> Result<Vec<Token>, LexError> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        let start = index;
        let kind = match byte {
            b'@' => {
                index += 1;
                TokenKind::At
            }
            b'{' => {
                index += 1;
                TokenKind::LBrace
            }
            b'}' => {
                index += 1;
                TokenKind::RBrace
            }
            b'(' => {
                index += 1;
                TokenKind::LParen
            }
            b')' => {
                index += 1;
                TokenKind::RParen
            }
            b'[' => {
                index += 1;
                TokenKind::LBracket
            }
            b']' => {
                index += 1;
                TokenKind::RBracket
            }
            b',' => {
                index += 1;
                TokenKind::Comma
            }
            b':' => {
                if bytes.get(index + 1) == Some(&b':') {
                    index += 2;
                    TokenKind::ColonColon
                } else {
                    index += 1;
                    TokenKind::Colon
                }
            }
            b';' => {
                index += 1;
                TokenKind::Semicolon
            }
            b'.' => {
                index += 1;
                TokenKind::Dot
            }
            b'+' => {
                index += 1;
                TokenKind::Plus
            }
            b'-' => {
                if bytes.get(index + 1) == Some(&b'>') {
                    index += 2;
                    TokenKind::RArrow
                } else {
                    index += 1;
                    TokenKind::Minus
                }
            }
            b'*' => {
                index += 1;
                TokenKind::Star
            }
            b'/' => {
                index += 1;
                TokenKind::Slash
            }
            b'<' => {
                if bytes.get(index + 1) == Some(&b'-') {
                    index += 2;
                    TokenKind::Arrow
                } else if bytes.get(index + 1) == Some(&b'=') {
                    index += 2;
                    TokenKind::Le
                } else {
                    index += 1;
                    TokenKind::Lt
                }
            }
            b'>' => {
                if bytes.get(index + 1) == Some(&b'=') {
                    index += 2;
                    TokenKind::Ge
                } else {
                    index += 1;
                    TokenKind::Gt
                }
            }
            b'=' => {
                if bytes.get(index + 1) == Some(&b'=') {
                    index += 2;
                    TokenKind::EqEq
                } else if bytes.get(index + 1) == Some(&b'>') {
                    index += 2;
                    TokenKind::FatArrow
                } else {
                    index += 1;
                    TokenKind::Eq
                }
            }
            b'!' => {
                if bytes.get(index + 1) == Some(&b'=') {
                    index += 2;
                    TokenKind::BangEq
                } else {
                    index += 1;
                    TokenKind::Bang
                }
            }
            b'&' if bytes.get(index + 1) == Some(&b'&') => {
                index += 2;
                TokenKind::AndAnd
            }
            b'|' => {
                if bytes.get(index + 1) == Some(&b'>') {
                    index += 2;
                    TokenKind::Pipe
                } else if bytes.get(index + 1) == Some(&b'|') {
                    index += 2;
                    TokenKind::OrOr
                } else {
                    return Err(LexError {
                        span: Span::new(index, index + 1),
                        message: "expected `|>` or `||`".to_owned(),
                    });
                }
            }
            b'"' => {
                index += 1;
                let mut value = String::new();
                let mut closed = false;
                while index < bytes.len() {
                    match bytes[index] {
                        b'"' => {
                            index += 1;
                            closed = true;
                            break;
                        }
                        b'\\' => {
                            index += 1;
                            let escaped = *bytes.get(index).ok_or_else(|| LexError {
                                span: Span::new(start, index),
                                message: "unterminated escape".to_owned(),
                            })?;
                            value.push(match escaped {
                                b'n' => '\n',
                                b't' => '\t',
                                b'r' => '\r',
                                b'"' => '"',
                                b'\\' => '\\',
                                other => other as char,
                            });
                            index += 1;
                        }
                        byte if byte.is_ascii() => {
                            value.push(byte as char);
                            index += 1;
                        }
                        _ => {
                            let Some(character) = source[index..].chars().next() else {
                                return Err(LexError {
                                    span: Span::new(index, index + 1),
                                    message: "invalid UTF-8 in string".to_owned(),
                                });
                            };
                            value.push(character);
                            index += character.len_utf8();
                        }
                    }
                }
                if !closed {
                    return Err(LexError {
                        span: Span::new(start, index),
                        message: "unterminated string".to_owned(),
                    });
                }
                TokenKind::String(value)
            }
            byte if byte.is_ascii_digit() => {
                index += 1;
                while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.')
                {
                    index += 1;
                }
                let raw = source[start..index].to_owned();
                let value = raw.parse::<f64>().map_err(|_| LexError {
                    span: Span::new(start, index),
                    message: format!("invalid number `{raw}`"),
                })?;
                let unit_start = index;
                while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
                    index += 1;
                }
                let unit = (index > unit_start).then(|| source[unit_start..index].to_owned());
                TokenKind::Number { value, raw, unit }
            }
            byte if byte.is_ascii_alphabetic() || byte == b'_' => {
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                {
                    index += 1;
                }
                TokenKind::Ident(source[start..index].to_owned())
            }
            other => {
                return Err(LexError {
                    span: Span::new(index, index + 1),
                    message: format!("unexpected character `{}`", other as char),
                });
            }
        };
        tokens.push(Token {
            kind,
            span: Span::new(start, index),
        });
    }
    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(source.len(), source.len()),
    });
    Ok(tokens)
}
