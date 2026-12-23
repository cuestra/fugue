//! Precedence, associativity and the non-chaining comparison rule.

use fugue_lang_core::compiler::ast::{BinaryOp, Expr, Item};
use fugue_lang_core::compiler::parse;

fn source_expression(source: &str) -> Expr {
    let program = parse(source).unwrap();
    match &program.items[0] {
        Item::Connection(connection) => connection.source.clone(),
        other => panic!("expected a connection, got {other:?}"),
    }
}

#[test]
fn multiplication_binds_tighter_than_addition() {
    let expr = source_expression("out <- a + b * c;");
    let Expr::Binary {
        op: BinaryOp::Add,
        right,
        ..
    } = expr
    else {
        panic!("expected addition");
    };
    assert!(matches!(
        *right,
        Expr::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
}

#[test]
fn equality_binds_looser_than_comparison_and_conjunction() {
    let expr = source_expression("out <- a < b && c == d;");
    let Expr::Binary {
        op: BinaryOp::And,
        left,
        right,
        ..
    } = expr
    else {
        panic!("expected conjunction");
    };
    assert!(matches!(
        *left,
        Expr::Binary {
            op: BinaryOp::Lt,
            ..
        }
    ));
    assert!(matches!(
        *right,
        Expr::Binary {
            op: BinaryOp::Eq,
            ..
        }
    ));
}

#[test]
fn pipelines_are_left_associative() {
    let expr = source_expression("out <- x |> f |> g;");
    let Expr::Binary {
        op: BinaryOp::Pipe,
        left,
        ..
    } = expr
    else {
        panic!("expected pipeline");
    };
    assert!(matches!(
        *left,
        Expr::Binary {
            op: BinaryOp::Pipe,
            ..
        }
    ));
}

#[test]
fn comparison_and_equality_do_not_chain() {
    assert!(
        parse("out <- a < b < c;")
            .unwrap_err()
            .message
            .contains("do not chain")
    );
    assert!(
        parse("out <- a == b == c;")
            .unwrap_err()
            .message
            .contains("do not chain")
    );
}

#[test]
fn connection_arrows_bind_looser_than_pipelines() {
    let program = parse("out <- x |> f |> g;").unwrap();
    let Item::Connection(connection) = &program.items[0] else {
        panic!("expected a connection");
    };
    assert!(matches!(
        connection.source,
        Expr::Binary {
            op: BinaryOp::Pipe,
            ..
        }
    ));
}
