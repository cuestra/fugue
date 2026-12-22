//! Lexer and parser tests for the v1 source subset.

use fugue_compiler::ast::{BinaryOp, BindingKind, Expr, Item, ModuleMember};
use fugue_compiler::lexer::TokenKind;
use fugue_compiler::{lex, parse, parse_with_recovery};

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

#[test]
fn the_language_spec_opening_example_parses() {
    let source = r#"
import audio::{player, gain, output};
import osc;
asset thunder: Audio = "assets/thunder.wav";
clock show = ptp(domain: 0);
node foh;
node stage;

@stage event go: Event<Unit> = osc.trigger("/go");
@foh let p = player(thunder);
@foh signal level: Signal<Decibels> = constant(-12dB);
@foh output("main") <- p.audio |> gain(level);
on go { p.play(at: show.now() + 200ms); }
"#;
    let program = parse(source).unwrap();
    assert_eq!(program.items.len(), 11);
    assert!(
        matches!(program.items.last(), Some(Item::Handler(handler)) if handler.actions.len() == 1)
    );
}

#[test]
fn expand_declarations_parse_inside_modules() {
    let source = r#"
module Sequence(steps: List<Step>) {
    expand (index, step) in steps {
        event tick: Event<Unit> = time::after(step.at);
        on tick {
            step.action;
        }
    }
}
"#;
    let program = parse(source).unwrap();
    let Item::Module(module) = &program.items[0] else {
        panic!("expected module");
    };
    assert!(matches!(
        module.members.as_slice(),
        [ModuleMember::Expand(expand)] if expand.index.as_deref() == Some("index") && expand.item == "step"
    ));
}

#[test]
fn top_level_errors_are_recovered_without_dropping_later_items() {
    let parsed = parse_with_recovery("let x = ;\nlet y = ;\nnode A;\n").unwrap();
    assert_eq!(parsed.errors.len(), 2, "{:?}", parsed.errors);
    assert!(matches!(parsed.program.items.as_slice(), [Item::Node(_)]));
}

#[test]
fn lexical_errors_have_their_own_code() {
    let error = parse("let x = 1 & 2;").unwrap_err();
    assert_eq!(error.code, "E_LEX");
    assert!(error.span.start >= 8);
}

#[test]
fn pure_function_declarations_parse_conditionals_and_local_bindings() {
    let source = r#"
record EntryPreset { production: String; }
fn matches_production(preset: EntryPreset, id: String, version: String) -> Bool {
    preset.production == id
}
fn choose(flag: Bool) -> String {
    let chosen = if flag { "yes" } else { "no" };
    chosen
}
"#;
    let program = parse(source).unwrap();
    let functions = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Function(function) => Some(function),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(functions.len(), 2);
    assert_eq!(functions[0].name, "matches_production");
    assert_eq!(functions[0].params.len(), 3);
    assert_eq!(functions[0].params[2].name, "version");
    assert!(matches!(functions[0].body, Expr::Block { .. }));
    let Expr::Block {
        bindings, result, ..
    } = &functions[1].body
    else {
        panic!("expected function body block");
    };
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].name, "chosen");
    assert!(matches!(**result, Expr::Path { .. }));
}
