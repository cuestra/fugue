//! Lexer and parser tests for the v1 source subset.

use fugue_compiler::ast::{BinaryOp, BindingKind, Expr, Item};
use fugue_compiler::lexer::TokenKind;
use fugue_compiler::{lex, parse};

#[test]
fn the_lexer_tracks_units_strings_comments_and_arrows() {
    let source = r#"
// comment
clock show = monotonic(period: 200ms);
signal x: Signal<F64> = -12.5;
audio.output("main") <- x |> test.mul2;
"#;
    let tokens = lex(source).unwrap();
    assert!(tokens.iter().any(|token| matches!(
        token.kind,
        TokenKind::Number { value: 200.0, unit: Some(ref unit), .. } if unit == "ms"
    )));
    assert!(tokens.iter().any(|token| matches!(
        token.kind,
        TokenKind::String(ref value) if value == "main"
    )));
    assert!(tokens.iter().any(|token| token.kind == TokenKind::Arrow));
    assert!(tokens.iter().any(|token| token.kind == TokenKind::Pipe));
    assert!(tokens.iter().any(|token| matches!(
        token.kind,
        TokenKind::Ident(ref value) if value == "Signal"
    )));
}

#[test]
fn declarations_bindings_connections_and_deploy_parse() {
    let source = r#"
import audio::{player, gain};
node A;
node B;
clock show = monotonic(period: 20ms);
signal x: Signal<F64> = 0.0;
@A let a = test.mul2(x);
@B let b = test.inc1(x);
A.a <- a.out;
deploy {
    place a on A;
    edge b.x <- a.out { consistency: latest; timeout: 500ms; }
}
"#;
    let program = parse(source).unwrap();
    assert!(
        program
            .items
            .iter()
            .any(|item| matches!(item, Item::Import(_)))
    );
    assert!(
        program
            .items
            .iter()
            .any(|item| matches!(item, Item::Node(_)))
    );
    assert!(
        program
            .items
            .iter()
            .any(|item| matches!(item, Item::Clock(_)))
    );
    let bindings: Vec<_> = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Binding(binding) => Some(binding),
            _ => None,
        })
        .collect();
    assert_eq!(bindings.len(), 3);
    assert_eq!(bindings[0].kind, BindingKind::Signal);
    assert_eq!(bindings[1].placement.as_deref(), Some("A"));
    assert_eq!(bindings[2].placement.as_deref(), Some("B"));
    assert!(
        program
            .items
            .iter()
            .any(|item| matches!(item, Item::Deploy(statements) if statements.len() == 2))
    );
}

#[test]
fn pipelines_are_left_associative_and_connections_are_not_expressions() {
    let program = parse("out <- x |> f |> g;\n").unwrap();
    let expr = match &program.items[0] {
        Item::Connection(connection) => &connection.source,
        other => panic!("expected a connection, got {other:?}"),
    };
    let Expr::Binary {
        op: BinaryOp::Pipe,
        left,
        ..
    } = expr
    else {
        panic!("expected pipeline");
    };
    assert!(matches!(
        left.as_ref(),
        Expr::Binary {
            op: BinaryOp::Pipe,
            ..
        }
    ));
}

#[test]
fn malformed_input_reports_a_span() {
    let error = parse("let x = ;").unwrap_err();
    assert!(error.span.start > 0);
    assert!(error.message.contains("expression"));
}
