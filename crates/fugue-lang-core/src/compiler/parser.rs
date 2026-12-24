//! Recursive-descent parser for the core source grammar.

use crate::compiler::ast::{
    ActionStmt, Arg, AssetDecl, BinaryOp, Binding, BindingKind, ClockDecl, Connection, ConstDecl,
    ConstructField, DeployStmt, EnumDecl, EnumVariant, ExpandDecl, Expr, FunctionDecl,
    FunctionParam, HandlerDecl, HandlerStmt, ImportDecl, Item, Literal, LocalBinding, MatchArm,
    ModuleDecl, ModuleMember, ModuleParam, ModulePortDirection, NodeDecl, Pattern, Program,
    RecordDecl, RecordField, StructureDecl, TestBody, TestDecl, TestStmt, TypeExpr, UnaryOp,
    UnsupportedDecl, UseDecl, UseName,
};
use crate::compiler::lexer::{Token, TokenKind, lex};
use crate::compiler::source::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub code: &'static str,
    pub span: Span,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, PartialEq)]
pub struct ParseOutput {
    pub program: Program,
    pub errors: Vec<ParseError>,
}

pub fn parse(source: &str) -> Result<Program, ParseError> {
    let tokens = lex(source).map_err(|error| ParseError {
        code: "E_LEX",
        span: error.span,
        message: error.message,
    })?;
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program_recovering();
    parser.errors.sort_by(|left, right| {
        (left.span.start, left.span.end).cmp(&(right.span.start, right.span.end))
    });
    if let Some(error) = parser.errors.into_iter().next() {
        Err(error)
    } else {
        Ok(program)
    }
}

/// Parse everything that can be recognized and collect top-level errors.
///
/// A lexical error still returns `Err`, because there is no useful token
/// stream. Syntax errors in declarations are recorded and parsing resumes at
/// the next top-level statement, semicolon or balanced block.
pub fn parse_with_recovery(source: &str) -> Result<ParseOutput, ParseError> {
    let tokens = lex(source).map_err(|error| ParseError {
        code: "E_LEX",
        span: error.span,
        message: error.message,
    })?;
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program_recovering();
    parser.errors.sort_by(|left, right| {
        (left.span.start, left.span.end).cmp(&(right.span.start, right.span.end))
    });
    Ok(ParseOutput {
        program,
        errors: parser.errors,
    })
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
    errors: Vec<ParseError>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            position: 0,
            errors: Vec::new(),
        }
    }

    fn parse_program_recovering(&mut self) -> Program {
        let mut items = Vec::new();
        while !self.at_eof() {
            match self.parse_item() {
                Ok(item) => items.push(item),
                Err(error) => {
                    self.push_error(error);
                    self.recover();
                }
            }
        }
        Program { items }
    }

    fn push_error(&mut self, error: ParseError) {
        if !self.errors.iter().any(|existing| {
            existing.code == error.code
                && existing.span == error.span
                && existing.message == error.message
        }) {
            self.errors.push(error);
        }
    }

    fn is_ident_in(&self, names: &[&str]) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(value) if names.iter().any(|name| name == value))
    }

    /// Skip a malformed construct inside a block until the next statement
    /// boundary. The current token is always left at a boundary when it is
    /// already one (so the enclosing loop can parse it), and at least one
    /// token is consumed otherwise.
    fn recover_in_block(&mut self, statement_starters: &[&str], stop_at_comma: bool) {
        let start = self.position;
        while !self.at_eof() {
            if self.at_punct(&TokenKind::Semicolon) {
                self.position += 1;
                return;
            }
            if stop_at_comma && self.at_punct(&TokenKind::Comma) {
                self.position += 1;
                return;
            }
            if self.at_punct(&TokenKind::LBrace) {
                let _ = self.skip_block();
                return;
            }
            if self.at_punct(&TokenKind::RBrace) {
                return;
            }
            if self.is_ident_in(statement_starters) {
                return;
            }
            self.position += 1;
        }
        if self.position == start && !self.at_eof() {
            self.position += 1;
        }
    }

    fn parse_item(&mut self) -> Result<Item, ParseError> {
        let placement = self.optional_placement();
        if self.eat_ident("import") {
            Ok(Item::Import(self.parse_import()?))
        } else if self.eat_ident("use") {
            Ok(Item::Use(self.parse_use()?))
        } else if self.eat_ident("asset") {
            Ok(Item::Asset(self.parse_asset()?))
        } else if self.eat_ident("clock") {
            Ok(Item::Clock(self.parse_clock()?))
        } else if self.eat_ident("node") {
            Ok(Item::Node(self.parse_node()?))
        } else if self.eat_ident("record") {
            Ok(Item::Record(self.parse_record()?))
        } else if self.eat_ident("enum") {
            Ok(Item::Enum(self.parse_enum()?))
        } else if self.eat_ident("const") {
            Ok(Item::Const(self.parse_const()?))
        } else if self.eat_ident("structure") {
            Ok(Item::Structure(self.parse_structure()?))
        } else if self.eat_ident("let") {
            Ok(Item::Binding(self.parse_binding(
                placement,
                BindingKind::Let,
                "let",
            )?))
        } else if self.eat_ident("signal") {
            Ok(Item::Binding(self.parse_binding(
                placement,
                BindingKind::Signal,
                "signal",
            )?))
        } else if self.eat_ident("event") {
            Ok(Item::Binding(self.parse_binding(
                placement,
                BindingKind::Event,
                "event",
            )?))
        } else if self.eat_ident("deploy") {
            Ok(Item::Deploy(self.parse_deploy()?))
        } else if self.eat_ident("on") {
            Ok(Item::Handler(self.parse_handler()?))
        } else if self.eat_ident("sequence") {
            Err(self
                .error_here("`sequence` syntax was removed; use a `time::Sequence` constructor"))
        } else if self.eat_ident("module") {
            Ok(Item::Module(self.parse_module()?))
        } else if self.eat_ident("fn") {
            Ok(Item::Function(self.parse_function()?))
        } else if self.eat_ident("test") {
            Ok(Item::Test(self.parse_test()?))
        } else if self.eat_ident("scene") {
            let keyword = match &self.previous().kind {
                TokenKind::Ident(value) => value.clone(),
                _ => "scene".to_owned(),
            };
            let span = self.previous_span();
            if !matches!(self.peek().kind, TokenKind::LBrace) {
                let _name = self.expect_ident()?;
            }
            self.skip_block()?;
            Ok(Item::Unsupported(UnsupportedDecl { keyword, span }))
        } else {
            let target = self.parse_expr()?;
            self.expect_arrow()?;
            let source = self.parse_expr()?;
            let span = target.span().join(source.span());
            self.expect_semicolon()?;
            Ok(Item::Connection(Connection {
                placement,
                target,
                source,
                span,
            }))
        }
    }

    fn recover(&mut self) {
        while !self.at_eof() {
            if self.eat_punct(TokenKind::Semicolon) {
                return;
            }
            if self.at_punct(&TokenKind::LBrace) {
                let _ = self.skip_block();
                return;
            }
            if self.at_punct(&TokenKind::RBrace) {
                self.position += 1;
                return;
            }
            self.position += 1;
        }
    }

    fn parse_function(&mut self) -> Result<FunctionDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::LParen)?;
        let mut params = Vec::new();
        if !self.eat_punct(TokenKind::RParen) {
            loop {
                let param_start = self.peek().span;
                let param_name = self.expect_ident()?;
                self.expect_punct(TokenKind::Colon)?;
                let ty = self.parse_type()?;
                params.push(FunctionParam {
                    name: param_name,
                    ty,
                    span: param_start.join(self.previous_span()),
                });
                if self.eat_punct(TokenKind::Comma) {
                    continue;
                }
                self.expect_punct(TokenKind::RParen)?;
                break;
            }
        }
        self.expect_punct(TokenKind::RArrow)?;
        let return_type = self.parse_type()?;
        let body = self.parse_function_block()?;
        Ok(FunctionDecl {
            name,
            params,
            return_type,
            body,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_test(&mut self) -> Result<TestDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_string()?;
        let body = if self.eat_ident("using") {
            let context_span = self.peek().span;
            let context = self.expect_ident()?;
            if context != "virtual" {
                return Err(ParseError {
                    code: "E_PARSE",
                    span: context_span,
                    message: format!(
                        "unknown test context `{context}`; only `using virtual` is supported"
                    ),
                });
            }
            TestBody::Virtual(self.parse_virtual_test_block()?)
        } else {
            TestBody::Pure(self.parse_function_block()?)
        };
        Ok(TestDecl {
            name,
            body,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_virtual_test_block(&mut self) -> Result<Vec<TestStmt>, ParseError> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut statements = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated test block"));
                break;
            }
            match self.parse_virtual_test_stmt() {
                Ok(statement) => statements.push(statement),
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(&["emit", "advance", "assert"], false);
                }
            }
        }
        Ok(statements)
    }

    fn parse_virtual_test_stmt(&mut self) -> Result<TestStmt, ParseError> {
        let start = self.peek().span;
        if self.eat_ident("emit") {
            let mut segments = vec![self.expect_ident()?];
            while self.eat_punct(TokenKind::Dot) {
                segments.push(self.expect_ident()?);
            }
            let value = if self.eat_punct(TokenKind::Eq) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            let end = self.expect_semicolon()?;
            return Ok(TestStmt::Emit {
                name: segments.join("."),
                value,
                span: start.join(end),
            });
        }
        if self.eat_ident("advance") {
            let duration = self.parse_expr()?;
            let end = self.expect_semicolon()?;
            return Ok(TestStmt::Advance {
                duration,
                span: start.join(end),
            });
        }
        if self.eat_ident("assert") {
            if self.eat_ident("no") {
                if !self.eat_ident("effects") {
                    return Err(self.error_here("expected `effects` after `assert no`"));
                }
                if !self.eat_ident("during") {
                    return Err(self.error_here("expected `during` after `assert no effects`"));
                }
                let duration = self.parse_expr()?;
                let end = self.expect_semicolon()?;
                return Ok(TestStmt::AssertNoEffectsDuring {
                    duration,
                    span: start.join(end),
                });
            }
            if self.eat_ident("effects") {
                if self.eat_ident("count") {
                    let comparison = if self.eat_punct(TokenKind::EqEq) {
                        BinaryOp::Eq
                    } else if self.eat_punct(TokenKind::BangEq) {
                        BinaryOp::Ne
                    } else if self.eat_punct(TokenKind::Lt) {
                        BinaryOp::Lt
                    } else if self.eat_punct(TokenKind::Le) {
                        BinaryOp::Le
                    } else if self.eat_punct(TokenKind::Gt) {
                        BinaryOp::Gt
                    } else if self.eat_punct(TokenKind::Ge) {
                        BinaryOp::Ge
                    } else {
                        return Err(
                            self.error_here("expected a comparison after `assert effects count`")
                        );
                    };
                    let expected = self.parse_expr()?;
                    let end = self.expect_semicolon()?;
                    return Ok(TestStmt::AssertEffectsCount {
                        comparison,
                        expected,
                        span: start.join(end),
                    });
                }
                if self.eat_ident("order") {
                    self.expect_punct(TokenKind::EqEq)?;
                    self.expect_punct(TokenKind::LBracket)?;
                    let mut labels = Vec::new();
                    if !self.eat_punct(TokenKind::RBracket) {
                        loop {
                            labels.push(self.expect_string()?);
                            if self.eat_punct(TokenKind::Comma) {
                                if self.eat_punct(TokenKind::RBracket) {
                                    break;
                                }
                                continue;
                            }
                            self.expect_punct(TokenKind::RBracket)?;
                            break;
                        }
                    }
                    let end = self.expect_semicolon()?;
                    return Ok(TestStmt::AssertEffectsOrder {
                        labels,
                        span: start.join(end),
                    });
                }
                return Err(self.error_here("expected `count` or `order` after `assert effects`"));
            }
            if self.eat_ident("eventually") {
                if !self.eat_ident("within") {
                    return Err(self.error_here("expected `within` after `assert eventually`"));
                }
                let duration = self.parse_expr()?;
                let condition = self.parse_expr()?;
                let end = self.expect_semicolon()?;
                return Ok(TestStmt::AssertEventuallyWithin {
                    duration,
                    condition,
                    span: start.join(end),
                });
            }
            if self.eat_ident("always") {
                if !self.eat_ident("for") {
                    return Err(self.error_here("expected `for` after `assert always`"));
                }
                let duration = self.parse_expr()?;
                let condition = self.parse_expr()?;
                let end = self.expect_semicolon()?;
                return Ok(TestStmt::AssertAlwaysFor {
                    duration,
                    condition,
                    span: start.join(end),
                });
            }
            let condition = self.parse_expr()?;
            let end = self.expect_semicolon()?;
            return Ok(TestStmt::Assert {
                condition,
                span: start.join(end),
            });
        }
        Err(self.error_here("expected `emit`, `advance`, or `assert` in a virtual test block"))
    }

    fn parse_function_block(&mut self) -> Result<Expr, ParseError> {
        self.expect_punct(TokenKind::LBrace)?;
        let start = self.previous_span();
        let mut bindings = Vec::new();
        let mut had_error = false;
        while self.eat_ident("let") {
            let binding_start = self.previous_span();
            let parsed = (|| -> Result<LocalBinding, ParseError> {
                let binding_name = self.expect_ident()?;
                let ty = if self.eat_punct(TokenKind::Colon) {
                    Some(self.parse_type()?)
                } else {
                    None
                };
                self.expect_punct(TokenKind::Eq)?;
                let value = self.parse_expr()?;
                let end = self.expect_semicolon()?;
                Ok(LocalBinding {
                    name: binding_name,
                    ty,
                    value,
                    span: binding_start.join(end),
                })
            })();
            match parsed {
                Ok(binding) => bindings.push(binding),
                Err(error) => {
                    had_error = true;
                    self.push_error(error);
                    self.recover_in_block(&["let"], false);
                }
            }
        }
        let result = if self.at_punct(&TokenKind::RBrace) || self.at_eof() {
            if !had_error {
                had_error = true;
                self.push_error(self.error_here("expected expression"));
            }
            Expr::Tuple {
                values: Vec::new(),
                span: self.peek().span,
            }
        } else {
            match self.parse_expr() {
                Ok(expr) => expr,
                Err(error) => {
                    had_error = true;
                    self.push_error(error);
                    self.recover_in_block(&[], false);
                    Expr::Tuple {
                        values: Vec::new(),
                        span: self.peek().span,
                    }
                }
            }
        };
        if !self.eat_punct(TokenKind::RBrace) {
            if !self.at_eof() {
                had_error = true;
                self.push_error(self.error_here("expected `}`"));
            } else if !had_error {
                had_error = true;
                self.push_error(self.error_here("unterminated function block"));
            }
            self.recover_in_block(&[], false);
            let _ = self.eat_punct(TokenKind::RBrace);
        }
        let _ = had_error;
        Ok(Expr::Block {
            bindings,
            result: Box::new(result),
            span: start.join(self.previous_span()),
        })
    }

    fn parse_if(&mut self, start: Span) -> Result<Expr, ParseError> {
        let condition = self.parse_expr()?;
        let then_branch = self.parse_function_block()?;
        if !self.eat_ident("else") {
            return Err(self.error_here("`if` expressions need an `else` branch"));
        }
        let else_branch = if self.eat_ident("if") {
            let else_start = self.previous_span();
            self.parse_if(else_start)?
        } else {
            self.parse_function_block()?
        };
        Ok(Expr::If {
            condition: Box::new(condition),
            then_branch: Box::new(then_branch),
            else_branch: Box::new(else_branch),
            span: start.join(self.previous_span()),
        })
    }

    fn parse_match_pattern(&mut self) -> Result<Pattern, ParseError> {
        if self.eat_ident("_") {
            return Ok(Pattern::Wildcard);
        }
        let start = self.peek().span;
        let negative = self.eat_punct(TokenKind::Minus);
        if negative
            && !matches!(
                self.peek().kind,
                TokenKind::Number { .. } | TokenKind::Ident(_)
            )
        {
            return Err(self.error_here("expected number or identifier after `-` in match pattern"));
        }
        let parsed = match &self.peek().kind {
            TokenKind::Number { value, raw, unit } => {
                let mut value = *value;
                let mut raw = raw.clone();
                let unit = unit.clone();
                let span = self.peek().span;
                self.position += 1;
                let literal = if unit.is_none() && !raw.contains('.') {
                    if negative {
                        raw.insert(0, '-');
                    }
                    match raw.parse::<i64>() {
                        Ok(value) => Literal::Integer(value),
                        Err(_) => {
                            return Err(ParseError {
                                code: "E_PARSE",
                                span,
                                message: format!("integer literal `{raw}` is out of range"),
                            });
                        }
                    }
                } else {
                    if negative {
                        value = -value;
                    }
                    Literal::Number { value, unit }
                };
                return Ok(Pattern::Literal {
                    value: literal,
                    span: start.join(span),
                });
            }
            TokenKind::String(value) if !negative => {
                let value = value.clone();
                let span = self.peek().span;
                self.position += 1;
                return Ok(Pattern::Literal {
                    value: Literal::String(value),
                    span: start.join(span),
                });
            }
            TokenKind::Ident(name) if !negative && (name == "true" || name == "false") => {
                let value = name == "true";
                let span = self.peek().span;
                self.position += 1;
                return Ok(Pattern::Literal {
                    value: Literal::Bool(value),
                    span: start.join(span),
                });
            }
            _ if negative => {
                return Err(
                    self.error_here("expected number or identifier after `-` in match pattern")
                );
            }
            _ => {
                let pstart = self.peek().span;
                let mut path = vec![self.expect_ident()?];
                while self.eat_punct(TokenKind::ColonColon) || self.eat_punct(TokenKind::Dot) {
                    path.push(self.expect_ident()?);
                }
                let mut fields = Vec::new();
                if self.eat_punct(TokenKind::LBrace) {
                    while !self.eat_punct(TokenKind::RBrace) {
                        if self.at_eof() {
                            return Err(self.error_here("unterminated match pattern"));
                        }
                        let field = self.expect_ident()?;
                        if self.eat_punct(TokenKind::Colon) {
                            return Err(self.error_here("pattern field aliases are not supported; bind the field name directly"));
                        }
                        fields.push(field);
                        if self.eat_punct(TokenKind::Comma) {
                            continue;
                        }
                        self.expect_punct(TokenKind::RBrace)?;
                        break;
                    }
                }
                Pattern::Variant {
                    path,
                    fields,
                    span: pstart.join(self.previous_span()),
                }
            }
        };
        Ok(parsed)
    }

    fn parse_match(&mut self, start: Span) -> Result<Expr, ParseError> {
        let scrutinee = self.parse_expr()?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut arms = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated match expression"));
                break;
            }
            let arm_start = self.peek().span;
            let parsed = (|| -> Result<MatchArm, ParseError> {
                let pattern = self.parse_match_pattern()?;
                self.expect_punct(TokenKind::FatArrow)?;
                let body = self.parse_expr()?;
                let span = arm_start.join(body.span());
                Ok(MatchArm {
                    pattern,
                    body,
                    span,
                })
            })();
            match parsed {
                Ok(arm) => {
                    arms.push(arm);
                    if self.eat_punct(TokenKind::Comma) {
                        continue;
                    }
                    if self.eat_punct(TokenKind::RBrace) {
                        break;
                    }
                    self.push_error(self.error_here("expected `,` or `}` after match arm"));
                    self.recover_in_block(&[], true);
                }
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(&[], true);
                }
            }
        }
        Ok(Expr::Match {
            scrutinee: Box::new(scrutinee),
            arms,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_module(&mut self) -> Result<ModuleDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        let mut params = Vec::new();
        if self.eat_punct(TokenKind::LParen) && !self.eat_punct(TokenKind::RParen) {
            loop {
                let param_start = self.peek().span;
                let param_name = self.expect_ident()?;
                self.expect_punct(TokenKind::Colon)?;
                let ty = self.parse_type()?;
                params.push(ModuleParam {
                    name: param_name,
                    ty,
                    span: param_start.join(self.previous_span()),
                });
                if self.eat_punct(TokenKind::Comma) {
                    continue;
                }
                self.expect_punct(TokenKind::RParen)?;
                break;
            }
        }
        self.expect_punct(TokenKind::LBrace)?;
        let mut members = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated module block"));
                break;
            }
            match self.parse_module_member() {
                Ok(member) => members.push(member),
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(
                        &[
                            "input",
                            "output",
                            "state",
                            "expand",
                            "let",
                            "signal",
                            "event",
                            "on",
                            "deploy",
                            "asset",
                            "module",
                            "record",
                            "enum",
                            "structure",
                            "fn",
                            "import",
                            "use",
                        ],
                        false,
                    );
                }
            }
        }
        Ok(ModuleDecl {
            name,
            params,
            members,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_module_member(&mut self) -> Result<ModuleMember, ParseError> {
        let member_start = self.peek().span;
        let direction = if self.eat_ident("input") {
            Some(ModulePortDirection::Input)
        } else if self.eat_ident("output") {
            Some(ModulePortDirection::Output)
        } else {
            None
        };
        if let Some(direction) = direction {
            let port_name = self.expect_ident()?;
            self.expect_punct(TokenKind::Colon)?;
            let ty = self.parse_type()?;
            let capability = if self.eat_ident("capability") {
                Some(self.expect_string()?)
            } else {
                None
            };
            let end = self.expect_semicolon()?;
            return Ok(ModuleMember::Port {
                direction,
                name: port_name,
                ty,
                capability,
                span: member_start.join(end),
            });
        }
        if self.eat_ident("state") {
            let state_name = self.expect_ident()?;
            self.expect_punct(TokenKind::Colon)?;
            let ty = self.parse_type()?;
            self.expect_punct(TokenKind::Eq)?;
            let expr = self.parse_expr()?;
            let end = self.expect_semicolon()?;
            return Ok(ModuleMember::State {
                name: state_name,
                ty,
                expr,
                span: member_start.join(end),
            });
        }
        if self.eat_ident("expand") {
            return Ok(ModuleMember::Expand(self.parse_expand()?));
        }
        Ok(ModuleMember::Item(self.parse_item()?))
    }

    fn parse_expand(&mut self) -> Result<ExpandDecl, ParseError> {
        let start = self.previous_span();
        let (index, item) = if self.eat_punct(TokenKind::LParen) {
            let index = self.expect_ident()?;
            self.expect_punct(TokenKind::Comma)?;
            let item = self.expect_ident()?;
            self.expect_punct(TokenKind::RParen)?;
            (Some(index), item)
        } else {
            (None, self.expect_ident()?)
        };
        if !self.eat_ident("in") {
            return Err(self.error_here("expected `in` after expand binding"));
        }
        let list = self.parse_expr()?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut body = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated expand block"));
                break;
            }
            match self.parse_module_member() {
                Ok(member) => body.push(member),
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(
                        &[
                            "input",
                            "output",
                            "state",
                            "expand",
                            "let",
                            "signal",
                            "event",
                            "on",
                            "deploy",
                            "asset",
                            "module",
                            "record",
                            "enum",
                            "structure",
                            "fn",
                            "import",
                            "use",
                        ],
                        false,
                    );
                }
            }
        }
        Ok(ExpandDecl {
            index,
            item,
            list,
            body,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_enum(&mut self) -> Result<EnumDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut variants = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                return Err(self.error_here("unterminated enum block"));
            }
            let variant_start = self.peek().span;
            let variant_name = self.expect_ident()?;
            let mut fields = Vec::new();
            if self.eat_punct(TokenKind::LBrace) {
                while !self.eat_punct(TokenKind::RBrace) {
                    if self.at_eof() {
                        return Err(self.error_here("unterminated enum variant"));
                    }
                    let field_start = self.peek().span;
                    let field_name = self.expect_ident()?;
                    self.expect_punct(TokenKind::Colon)?;
                    let ty = self.parse_type()?;
                    let end = self.expect_semicolon()?;
                    fields.push(RecordField {
                        name: field_name,
                        ty,
                        default: None,
                        span: field_start.join(end),
                    });
                }
            }
            variants.push(EnumVariant {
                name: variant_name,
                fields,
                span: variant_start.join(self.previous_span()),
            });
            if self.eat_punct(TokenKind::Comma) {
                continue;
            }
            self.expect_punct(TokenKind::RBrace)?;
            break;
        }
        Ok(EnumDecl {
            name,
            variants,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_record(&mut self) -> Result<RecordDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut fields = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                return Err(self.error_here("unterminated record block"));
            }
            let field_start = self.peek().span;
            let field_name = self.expect_ident()?;
            self.expect_punct(TokenKind::Colon)?;
            let ty = self.parse_type()?;
            let default = if self.eat_punct(TokenKind::Eq) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            let end = self.expect_semicolon()?;
            fields.push(RecordField {
                name: field_name,
                ty,
                default,
                span: field_start.join(end),
            });
        }
        Ok(RecordDecl {
            name,
            fields,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_const(&mut self) -> Result<ConstDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        self.expect_punct(TokenKind::Eq)?;
        let expr = self.parse_expr()?;
        let end = self.expect_semicolon()?;
        Ok(ConstDecl {
            name,
            ty,
            expr,
            span: start.join(end),
        })
    }

    fn parse_structure(&mut self) -> Result<StructureDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        self.expect_punct(TokenKind::Eq)?;
        let expr = self.parse_expr()?;
        let end = self.expect_semicolon()?;
        Ok(StructureDecl {
            name,
            ty,
            expr,
            span: start.join(end),
        })
    }

    fn parse_handler(&mut self) -> Result<HandlerDecl, ParseError> {
        let start = self.previous_span();
        let event_start = self.peek().span;
        let mut segments = vec![self.expect_ident()?];
        while self.eat_punct(TokenKind::ColonColon) || self.eat_punct(TokenKind::Dot) {
            segments.push(self.expect_ident()?);
        }
        let event = Expr::Path {
            qualified: segments.len() > 1,
            segments,
            span: event_start.join(self.previous_span()),
        };
        let payload = if self.eat_punct(TokenKind::LParen) {
            let name = self.expect_ident()?;
            self.expect_punct(TokenKind::RParen)?;
            Some(name)
        } else {
            None
        };
        self.expect_punct(TokenKind::LBrace)?;
        let mut bindings = Vec::new();
        let mut statements = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated handler block"));
                break;
            }
            if self.eat_ident("let") {
                let binding_start = self.previous_span();
                let parsed = (|| -> Result<LocalBinding, ParseError> {
                    let binding_name = self.expect_ident()?;
                    let ty = if self.eat_punct(TokenKind::Colon) {
                        Some(self.parse_type()?)
                    } else {
                        None
                    };
                    self.expect_punct(TokenKind::Eq)?;
                    let value = self.parse_expr()?;
                    let end = self.expect_semicolon()?;
                    Ok(LocalBinding {
                        name: binding_name,
                        ty,
                        value,
                        span: binding_start.join(end),
                    })
                })();
                match parsed {
                    Ok(binding) => bindings.push(binding),
                    Err(error) => {
                        self.push_error(error);
                        self.recover_in_block(&["let", "if"], false);
                    }
                }
                continue;
            }
            match self.parse_handler_stmt() {
                Ok(statement) => statements.push(statement),
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(&["if", "let"], false);
                }
            }
        }
        let actions = statements
            .iter()
            .filter_map(|statement| match statement {
                HandlerStmt::Action(action) => Some(action.clone()),
                HandlerStmt::If { .. } => None,
            })
            .collect();
        Ok(HandlerDecl {
            event,
            payload,
            bindings,
            actions,
            statements,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_handler_stmt(&mut self) -> Result<HandlerStmt, ParseError> {
        if self.eat_ident("if") {
            let start = self.previous_span();
            let condition = self.parse_expr()?;
            let then_branch = self.parse_handler_block()?;
            let else_branch = if self.eat_ident("else") {
                if self.eat_ident("if") {
                    let nested_start = self.previous_span();
                    let nested_condition = self.parse_expr()?;
                    let nested_then = self.parse_handler_block()?;
                    let nested_else = if self.eat_ident("else") {
                        self.parse_handler_block()?
                    } else {
                        Vec::new()
                    };
                    vec![HandlerStmt::If {
                        condition: nested_condition,
                        then_branch: nested_then,
                        else_branch: nested_else,
                        span: nested_start.join(self.previous_span()),
                    }]
                } else {
                    self.parse_handler_block()?
                }
            } else {
                Vec::new()
            };
            return Ok(HandlerStmt::If {
                condition,
                then_branch,
                else_branch,
                span: start.join(self.previous_span()),
            });
        }
        let stmt_start = self.peek().span;
        self.eat_ident("do");
        let expr = self.parse_expr()?;
        let end = self.expect_semicolon()?;
        Ok(HandlerStmt::Action(ActionStmt {
            expr,
            span: stmt_start.join(end),
        }))
    }

    fn parse_handler_block(&mut self) -> Result<Vec<HandlerStmt>, ParseError> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut statements = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated handler block"));
                break;
            }
            if self.is_ident_in(&["let"]) {
                self.push_error(
                    self.error_here("`let` bindings are only supported at the top of a handler"),
                );
                self.recover_in_block(&["if"], false);
                continue;
            }
            match self.parse_handler_stmt() {
                Ok(statement) => statements.push(statement),
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(&["if"], false);
                }
            }
        }
        Ok(statements)
    }

    fn parse_import(&mut self) -> Result<ImportDecl, ParseError> {
        let start = self.previous_span();
        let mut path = vec![self.expect_ident()?];
        while self.at_punct(&TokenKind::ColonColon)
            && !matches!(
                self.tokens.get(self.position + 1).map(|token| &token.kind),
                Some(TokenKind::LBrace)
            )
        {
            self.position += 1;
            path.push(self.expect_ident()?);
        }
        let mut names = Vec::new();
        if self.eat_punct(TokenKind::ColonColon) {
            self.expect_punct(TokenKind::LBrace)?;
            if !self.eat_punct(TokenKind::RBrace) {
                loop {
                    names.push(self.expect_ident()?);
                    if self.eat_punct(TokenKind::Comma) {
                        continue;
                    }
                    self.expect_punct(TokenKind::RBrace)?;
                    break;
                }
            }
        }
        let end = self.expect_semicolon()?;
        Ok(ImportDecl {
            path,
            names,
            span: start.join(end),
        })
    }

    fn parse_use(&mut self) -> Result<UseDecl, ParseError> {
        let start = self.previous_span();
        let mut path = vec![self.expect_ident()?];
        while self.at_punct(&TokenKind::ColonColon)
            && !matches!(
                self.tokens.get(self.position + 1).map(|token| &token.kind),
                Some(TokenKind::LBrace) | Some(TokenKind::Star)
            )
        {
            self.position += 1;
            path.push(self.expect_ident()?);
        }
        let mut alias = None;
        let mut names = Vec::new();
        let mut glob = false;
        if self.eat_punct(TokenKind::ColonColon) {
            if self.eat_punct(TokenKind::Star) {
                glob = true;
            } else {
                self.expect_punct(TokenKind::LBrace)?;
                while !self.eat_punct(TokenKind::RBrace) {
                    let item_start = self.peek().span;
                    let name = self.expect_ident()?;
                    let item_alias = if self.eat_ident("as") {
                        Some(self.expect_ident()?)
                    } else {
                        None
                    };
                    names.push(UseName {
                        name,
                        alias: item_alias,
                        span: item_start.join(self.previous_span()),
                    });
                    if self.eat_punct(TokenKind::Comma) {
                        if self.eat_punct(TokenKind::RBrace) {
                            break;
                        }
                        continue;
                    }
                    self.expect_punct(TokenKind::RBrace)?;
                    break;
                }
            }
        } else if self.eat_ident("as") {
            alias = Some(self.expect_ident()?);
        }
        let end = self.expect_semicolon()?;
        Ok(UseDecl {
            path,
            alias,
            names,
            glob,
            span: start.join(end),
        })
    }

    fn parse_asset(&mut self) -> Result<AssetDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        self.expect_punct(TokenKind::Eq)?;
        let path = self.expect_string()?;
        let end = self.expect_semicolon()?;
        Ok(AssetDecl {
            name,
            ty,
            path,
            span: start.join(end),
        })
    }

    fn parse_clock(&mut self) -> Result<ClockDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        self.expect_punct(TokenKind::Eq)?;
        let expr = self.parse_expr()?;
        let end = self.expect_semicolon()?;
        Ok(ClockDecl {
            name,
            expr,
            span: start.join(end),
        })
    }

    fn parse_node(&mut self) -> Result<NodeDecl, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        let end = self.expect_semicolon()?;
        Ok(NodeDecl {
            name,
            span: start.join(end),
        })
    }

    fn parse_binding(
        &mut self,
        placement: Option<String>,
        kind: BindingKind,
        _keyword: &str,
    ) -> Result<Binding, ParseError> {
        let start = self.previous_span();
        let name = self.expect_ident()?;
        let ty = if self.eat_punct(TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect_punct(TokenKind::Eq)?;
        let expr = self.parse_expr()?;
        let capability = if self.eat_ident("capability") {
            Some(self.expect_string()?)
        } else {
            None
        };
        let end = self.expect_semicolon()?;
        Ok(Binding {
            placement,
            kind,
            name,
            ty,
            expr,
            capability,
            span: start.join(end),
        })
    }

    fn parse_deploy(&mut self) -> Result<Vec<DeployStmt>, ParseError> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut statements = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                return Err(self.error_here("unterminated deploy block"));
            }
            let start = self.peek().span;
            if self.eat_ident("place") {
                let mut target = vec![self.expect_ident()?];
                while self.eat_punct(TokenKind::Dot) {
                    target.push(self.expect_ident()?);
                }
                if !self.eat_ident("on") {
                    return Err(self.error_here("expected `on` in place statement"));
                }
                let node = self.expect_ident()?;
                let end = self.expect_semicolon()?;
                statements.push(DeployStmt::Place {
                    target,
                    node,
                    span: start.join(end),
                });
            } else if self.eat_ident("edge") {
                let target = self.parse_expr()?;
                self.expect_arrow()?;
                let source = self.parse_expr()?;
                let mut properties = Vec::new();
                if self.eat_punct(TokenKind::LBrace) {
                    while !self.eat_punct(TokenKind::RBrace) {
                        let name = self.expect_ident()?;
                        self.expect_punct(TokenKind::Colon)?;
                        let value = self.parse_expr()?;
                        self.expect_semicolon()?;
                        properties.push((name, value));
                    }
                }
                self.eat_punct(TokenKind::Semicolon);
                let end = self.previous_span();
                statements.push(DeployStmt::Edge {
                    target,
                    source,
                    properties,
                    span: start.join(end),
                });
            } else if self.eat_ident("bind") || self.eat_ident("observe") {
                let keyword = match &self.previous().kind {
                    TokenKind::Ident(value) => value.clone(),
                    _ => "bind".to_owned(),
                };
                self.skip_to_semicolon_or_block()?;
                statements.push(DeployStmt::Unsupported {
                    keyword,
                    span: start.join(self.previous_span()),
                });
            } else {
                return Err(self.error_here("unknown deploy statement"));
            }
        }
        Ok(statements)
    }

    fn parse_type(&mut self) -> Result<TypeExpr, ParseError> {
        let start = self.peek().span;
        let mut path = vec![self.expect_ident()?];
        while self.eat_punct(TokenKind::ColonColon) {
            path.push(self.expect_ident()?);
        }
        let mut args = Vec::new();
        if self.eat_punct(TokenKind::Lt) && !self.eat_punct(TokenKind::Gt) {
            loop {
                args.push(self.parse_type()?);
                if self.eat_punct(TokenKind::Comma) {
                    continue;
                }
                self.expect_punct(TokenKind::Gt)?;
                break;
            }
        }
        let end = self.previous_span();
        Ok(TypeExpr::Path {
            path,
            args,
            span: start.join(end),
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        self.parse_pipeline()
    }

    fn parse_pipeline(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_or()?;
        while self.eat_punct(TokenKind::Pipe) {
            let right = self.parse_or()?;
            let span = expr.span().join(right.span());
            expr = Expr::Binary {
                op: BinaryOp::Pipe,
                left: Box::new(expr),
                right: Box::new(right),
                span,
            };
        }
        Ok(expr)
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        self.parse_binary(Self::parse_and, &[(TokenKind::OrOr, BinaryOp::Or)])
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        self.parse_binary(Self::parse_equality, &[(TokenKind::AndAnd, BinaryOp::And)])
    }

    fn parse_equality(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_comparison()?;
        if let Some(op) = self.take_binary(&[
            (TokenKind::EqEq, BinaryOp::Eq),
            (TokenKind::BangEq, BinaryOp::Ne),
        ]) {
            let right = self.parse_comparison()?;
            let span = expr.span().join(right.span());
            expr = Expr::Binary {
                op,
                left: Box::new(expr),
                right: Box::new(right),
                span,
            };
            if self.at_punct(&TokenKind::EqEq) || self.at_punct(&TokenKind::BangEq) {
                return Err(self.error_here("equality operators do not chain"));
            }
        }
        Ok(expr)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_additive()?;
        if let Some(op) = self.take_binary(&[
            (TokenKind::Lt, BinaryOp::Lt),
            (TokenKind::Le, BinaryOp::Le),
            (TokenKind::Gt, BinaryOp::Gt),
            (TokenKind::Ge, BinaryOp::Ge),
        ]) {
            let right = self.parse_additive()?;
            let span = expr.span().join(right.span());
            expr = Expr::Binary {
                op,
                left: Box::new(expr),
                right: Box::new(right),
                span,
            };
            if self.at_punct(&TokenKind::Lt)
                || self.at_punct(&TokenKind::Le)
                || self.at_punct(&TokenKind::Gt)
                || self.at_punct(&TokenKind::Ge)
            {
                return Err(self.error_here("comparison operators do not chain"));
            }
        }
        Ok(expr)
    }

    fn take_binary(&mut self, operators: &[(TokenKind, BinaryOp)]) -> Option<BinaryOp> {
        let op = operators
            .iter()
            .find(|(token, _)| self.at_punct(token))
            .map(|(_, op)| *op)?;
        self.position += 1;
        Some(op)
    }

    fn parse_additive(&mut self) -> Result<Expr, ParseError> {
        self.parse_binary(
            Self::parse_multiplicative,
            &[
                (TokenKind::Plus, BinaryOp::Add),
                (TokenKind::Minus, BinaryOp::Sub),
            ],
        )
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ParseError> {
        self.parse_binary(
            Self::parse_unary,
            &[
                (TokenKind::Star, BinaryOp::Mul),
                (TokenKind::Slash, BinaryOp::Div),
            ],
        )
    }

    fn parse_binary(
        &mut self,
        next: fn(&mut Self) -> Result<Expr, ParseError>,
        operators: &[(TokenKind, BinaryOp)],
    ) -> Result<Expr, ParseError> {
        let mut expr = next(self)?;
        while let Some((_, op)) = operators.iter().find(|(token, _)| self.at_punct(token)) {
            self.position += 1;
            let right = next(self)?;
            let span = expr.span().join(right.span());
            expr = Expr::Binary {
                op: *op,
                left: Box::new(expr),
                right: Box::new(right),
                span,
            };
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        if self.eat_punct(TokenKind::Minus) {
            let start = self.previous_span();
            let value = self.parse_unary()?;
            let span = start.join(value.span());
            return Ok(Expr::Unary {
                op: UnaryOp::Neg,
                value: Box::new(value),
                span,
            });
        }
        if self.eat_punct(TokenKind::Bang) {
            let start = self.previous_span();
            let value = self.parse_unary()?;
            let span = start.join(value.span());
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                value: Box::new(value),
                span,
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_primary()?;
        while self.eat_punct(TokenKind::LParen) {
            let mut args = Vec::new();
            if !self.eat_punct(TokenKind::RParen) {
                loop {
                    let arg_start = self.peek().span;
                    let name = if let TokenKind::Ident(name) = &self.peek().kind {
                        let name = name.clone();
                        if matches!(
                            self.tokens.get(self.position + 1).map(|t| &t.kind),
                            Some(TokenKind::Colon)
                        ) {
                            self.position += 2;
                            Some(name)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let value = self.parse_expr()?;
                    let span = arg_start.join(value.span());
                    args.push(Arg { name, value, span });
                    if self.eat_punct(TokenKind::Comma) {
                        continue;
                    }
                    self.expect_punct(TokenKind::RParen)?;
                    break;
                }
            }
            let span = expr.span().join(self.previous_span());
            expr = Expr::Call {
                callee: Box::new(expr),
                args,
                span,
            };
        }
        Ok(expr)
    }

    fn parse_action_block(&mut self, start: Span) -> Result<Expr, ParseError> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut statements = Vec::new();
        while !self.eat_punct(TokenKind::RBrace) {
            if self.at_eof() {
                self.push_error(self.error_here("unterminated action block"));
                break;
            }
            let stmt_start = self.peek().span;
            let parsed = (|| -> Result<ActionStmt, ParseError> {
                self.eat_ident("do");
                let expr = self.parse_expr()?;
                let end = self.expect_semicolon()?;
                Ok(ActionStmt {
                    expr,
                    span: stmt_start.join(end),
                })
            })();
            match parsed {
                Ok(statement) => statements.push(statement),
                Err(error) => {
                    self.push_error(error);
                    self.recover_in_block(&["do"], false);
                }
            }
        }
        Ok(Expr::Action {
            statements,
            span: start.join(self.previous_span()),
        })
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let start = self.peek().span;
        match &self.peek().kind {
            TokenKind::Number {
                value, raw, unit, ..
            } => {
                let value = *value;
                let raw = raw.clone();
                let unit = unit.clone();
                let span = self.peek().span;
                self.position += 1;
                let literal = if unit.is_none() && !raw.contains('.') {
                    match raw.parse::<i64>() {
                        Ok(value) => Literal::Integer(value),
                        Err(_) => {
                            return Err(ParseError {
                                code: "E_PARSE",
                                span,
                                message: format!("integer literal `{raw}` is out of range"),
                            });
                        }
                    }
                } else {
                    Literal::Number { value, unit }
                };
                Ok(Expr::Literal {
                    value: literal,
                    span,
                })
            }
            TokenKind::String(value) => {
                let value = value.clone();
                let span = self.peek().span;
                self.position += 1;
                Ok(Expr::Literal {
                    value: Literal::String(value),
                    span,
                })
            }
            TokenKind::Ident(name) if name == "if" => {
                self.position += 1;
                self.parse_if(start)
            }
            TokenKind::Ident(name) if name == "match" => {
                self.position += 1;
                self.parse_match(start)
            }
            TokenKind::Ident(name) if name == "true" || name == "false" => {
                let value = name == "true";
                let span = self.peek().span;
                self.position += 1;
                Ok(Expr::Literal {
                    value: Literal::Bool(value),
                    span,
                })
            }
            TokenKind::FatArrow
                if matches!(
                    self.tokens.get(self.position + 1).map(|token| &token.kind),
                    Some(TokenKind::LBrace)
                ) =>
            {
                self.position += 1;
                self.parse_action_block(start)
            }
            TokenKind::Ident(_) => {
                let mut segments = vec![self.expect_ident()?];
                let mut package_qualified = false;
                while self.eat_punct(TokenKind::Dot) || self.eat_punct(TokenKind::ColonColon) {
                    if self.previous().kind == TokenKind::ColonColon {
                        package_qualified = true;
                    }
                    segments.push(self.expect_ident()?);
                }
                let construct_angle = package_qualified
                    || segments
                        .first()
                        .and_then(|segment| segment.chars().next())
                        .is_some_and(|character| character.is_ascii_uppercase());
                if construct_angle && self.eat_punct(TokenKind::LBrace) {
                    let mut fields = Vec::new();
                    while !self.eat_punct(TokenKind::RBrace) {
                        if self.at_eof() {
                            self.push_error(self.error_here("unterminated constructor"));
                            break;
                        }
                        let field_start = self.peek().span;
                        let parsed = (|| -> Result<ConstructField, ParseError> {
                            let name = self.expect_ident()?;
                            self.expect_punct(TokenKind::Colon)?;
                            let value = self.parse_expr()?;
                            let end = self.expect_semicolon()?;
                            Ok(ConstructField {
                                name,
                                value,
                                span: field_start.join(end),
                            })
                        })();
                        match parsed {
                            Ok(field) => fields.push(field),
                            Err(error) => {
                                self.push_error(error);
                                self.recover_in_block(&[], false);
                            }
                        }
                    }
                    Ok(Expr::Construct {
                        path: segments,
                        fields,
                        span: start.join(self.previous_span()),
                    })
                } else {
                    let span = start.join(self.previous_span());
                    Ok(Expr::Path {
                        segments,
                        qualified: package_qualified,
                        span,
                    })
                }
            }
            TokenKind::LBracket => {
                self.position += 1;
                let mut values = Vec::new();
                if !self.eat_punct(TokenKind::RBracket) {
                    loop {
                        values.push(self.parse_expr()?);
                        if self.eat_punct(TokenKind::Comma) {
                            if self.eat_punct(TokenKind::RBracket) {
                                break;
                            }
                            continue;
                        }
                        self.expect_punct(TokenKind::RBracket)?;
                        break;
                    }
                }
                Ok(Expr::List {
                    values,
                    span: start.join(self.previous_span()),
                })
            }
            TokenKind::LParen => {
                self.position += 1;
                let first = self.parse_expr()?;
                if self.eat_punct(TokenKind::Comma) {
                    let mut values = vec![first];
                    loop {
                        values.push(self.parse_expr()?);
                        if self.eat_punct(TokenKind::Comma) {
                            continue;
                        }
                        self.expect_punct(TokenKind::RParen)?;
                        break;
                    }
                    let span = start.join(self.previous_span());
                    Ok(Expr::Tuple { values, span })
                } else {
                    self.expect_punct(TokenKind::RParen)?;
                    Ok(first)
                }
            }
            _ => Err(self.error_here("expected expression")),
        }
    }

    fn optional_placement(&mut self) -> Option<String> {
        if self.eat_punct(TokenKind::At) {
            self.expect_ident().ok()
        } else {
            None
        }
    }

    fn skip_block(&mut self) -> Result<(), ParseError> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut depth = 1usize;
        while depth > 0 {
            match self.peek().kind {
                TokenKind::LBrace => {
                    depth += 1;
                    self.position += 1;
                }
                TokenKind::RBrace => {
                    depth -= 1;
                    self.position += 1;
                }
                TokenKind::Eof => return Err(self.error_here("unterminated block")),
                _ => self.position += 1,
            }
        }
        Ok(())
    }

    fn skip_to_semicolon_or_block(&mut self) -> Result<(), ParseError> {
        while !self.at_eof() {
            if self.eat_punct(TokenKind::Semicolon) {
                return Ok(());
            }
            if self.at_punct(&TokenKind::LBrace) {
                return self.skip_block();
            }
            self.position += 1;
        }
        Err(self.error_here("unterminated statement"))
    }

    fn expect_arrow(&mut self) -> Result<(), ParseError> {
        self.expect_punct(TokenKind::Arrow)
    }

    fn expect_semicolon(&mut self) -> Result<Span, ParseError> {
        if self.eat_punct(TokenKind::Semicolon) {
            Ok(self.previous_span())
        } else {
            Err(self.error_here("expected `;`"))
        }
    }

    fn expect_ident(&mut self) -> Result<String, ParseError> {
        match &self.peek().kind {
            TokenKind::Ident(value) => {
                let value = value.clone();
                self.position += 1;
                Ok(value)
            }
            _ => Err(self.error_here("expected identifier")),
        }
    }

    fn expect_string(&mut self) -> Result<String, ParseError> {
        match &self.peek().kind {
            TokenKind::String(value) => {
                let value = value.clone();
                self.position += 1;
                Ok(value)
            }
            _ => Err(self.error_here("expected string")),
        }
    }

    fn expect_punct(&mut self, expected: TokenKind) -> Result<(), ParseError> {
        if self.eat_punct(expected) {
            Ok(())
        } else {
            Err(self.error_here("unexpected token"))
        }
    }

    fn eat_ident(&mut self, expected: &str) -> bool {
        if matches!(&self.peek().kind, TokenKind::Ident(value) if value == expected) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn eat_punct(&mut self, expected: TokenKind) -> bool {
        if self.at_punct(&expected) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn at_punct(&self, expected: &TokenKind) -> bool {
        same_variant(&self.peek().kind, expected)
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.position]
    }

    fn previous(&self) -> &Token {
        &self.tokens[self.position.saturating_sub(1)]
    }

    fn previous_span(&self) -> Span {
        self.previous().span
    }

    fn error_here(&self, message: impl Into<String>) -> ParseError {
        ParseError {
            code: "E_PARSE",
            span: self.peek().span,
            message: message.into(),
        }
    }
}

fn same_variant(left: &TokenKind, right: &TokenKind) -> bool {
    std::mem::discriminant(left) == std::mem::discriminant(right)
}
