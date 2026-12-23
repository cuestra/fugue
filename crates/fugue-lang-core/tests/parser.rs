//! Lexer and parser tests for the v1 source subset.

use fugue_lang_core::compiler::ast::{
    BinaryOp, BindingKind, Expr, Item, ModuleMember, TestBody, TestStmt,
};
use fugue_lang_core::compiler::lexer::TokenKind;
use fugue_lang_core::compiler::{lex, parse, parse_with_recovery};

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

#[test]
fn pure_and_virtual_test_declarations_parse() {
    let source = r#"
test "still pure" { 1 + 1 == 2 }

test "timed" using virtual {
    emit start;
    emit level = 0.5;
    advance 2s;
    assert clamped == 0.5;
    assert effects count == 1;
    assert effects count >= 1;
    assert effects order == ["demo.command",];
    assert no effects during 500ms;
    assert eventually within 2s clamped == 0.5;
    assert always for 500ms clamped <= 1.0;
}
"#;
    let program = parse(source).unwrap();
    let tests = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Test(test) => Some(test),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(tests.len(), 2);
    assert!(matches!(tests[0].body, TestBody::Pure(_)));
    let TestBody::Virtual(statements) = &tests[1].body else {
        panic!("expected virtual test body");
    };
    assert_eq!(statements.len(), 10, "{statements:?}");
    assert!(matches!(
        &statements[0],
        TestStmt::Emit { name, value: None, .. } if name == "start"
    ));
    assert!(matches!(
        &statements[1],
        TestStmt::Emit { name, value: Some(_), .. } if name == "level"
    ));
    assert!(matches!(&statements[2], TestStmt::Advance { .. }));
    assert!(matches!(&statements[3], TestStmt::Assert { .. }));
    assert!(matches!(
        &statements[4],
        TestStmt::AssertEffectsCount {
            comparison: BinaryOp::Eq,
            ..
        }
    ));
    assert!(matches!(
        &statements[5],
        TestStmt::AssertEffectsCount {
            comparison: BinaryOp::Ge,
            ..
        }
    ));
    assert!(matches!(
        &statements[6],
        TestStmt::AssertEffectsOrder { labels, .. } if labels == &["demo.command"]
    ));
    assert!(matches!(
        &statements[7],
        TestStmt::AssertNoEffectsDuring { .. }
    ));
    assert!(matches!(
        &statements[8],
        TestStmt::AssertEventuallyWithin { .. }
    ));
    assert!(matches!(&statements[9], TestStmt::AssertAlwaysFor { .. }));

    let error = parse("test \"wrong context\" using mock { }").unwrap_err();
    assert!(error.message.contains("using virtual"), "{}", error.message);
    let error = parse("test \"bad statement\" using virtual { nope; }").unwrap_err();
    assert!(error.message.contains("emit"), "{}", error.message);
    let error =
        parse("test \"bad temporal\" using virtual { assert eventually 2s x == 1; }").unwrap_err();
    assert!(error.message.contains("within"), "{}", error.message);
    let error =
        parse("test \"bad always\" using virtual { assert always 2s x == 1; }").unwrap_err();
    assert!(error.message.contains("for"), "{}", error.message);
}

#[test]
fn parser_recovers_within_modules_and_preserves_siblings() {
    let source = r#"
module Room {
    input broken: ;
    input good: Signal<F64>;
    state bad: F64 = ;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;
}
signal outside: Signal<F64> = 0.0;
"#;
    let parsed = parse_with_recovery(source).unwrap();
    assert!(parsed.errors.len() >= 2, "{:?}", parsed.errors);
    assert!(
        parsed
            .errors
            .iter()
            .all(|error| error.span.start < error.span.end)
    );
    let mut starts = parsed
        .errors
        .iter()
        .map(|error| error.span.start)
        .collect::<Vec<_>>();
    starts.sort();
    starts.dedup();
    assert_eq!(starts.len(), parsed.errors.len());

    let module = parsed
        .program
        .items
        .iter()
        .find_map(|item| match item {
            Item::Module(module) if module.name == "Room" => Some(module),
            _ => None,
        })
        .expect("module survives recovery");
    assert!(
        module.members.iter().any(
            |member| matches!(member, crate::ModuleMember::Port { name, .. } if name == "good")
        ),
        "{:?}",
        module.members
    );
    assert!(
        module.members.iter().any(
            |member| matches!(member, crate::ModuleMember::State { name, .. } if name == "count")
        ),
        "{:?}",
        module.members
    );
    assert!(
        parsed
            .program
            .items
            .iter()
            .any(|item| matches!(item, Item::Binding(binding) if binding.name == "outside")),
        "{:?}",
        parsed.program.items
    );
    assert!(parse(source).is_err());
}

#[test]
fn parser_recovers_within_function_test_handler_and_expression_blocks() {
    let source = r#"
fn check(flag: Bool) -> Bool {
    let good = 1;
    let broken = ;
    let more = 2;
    true
}

test "broken" using virtual {
    emit start;
    advance ;
    assert level == 1.0;
    assert effects count == 1;
}

on go {
    let x = ;
    let okay = true;
    do ;
    okay;
}

record Boxed { value: F64; other: F64; }
let boxed = Boxed {
    value: ;
    other: 1.0;
};
"#;
    let parsed = parse_with_recovery(source).unwrap();
    assert!(parsed.errors.len() >= 5, "{:?}", parsed.errors);
    let mut starts = parsed
        .errors
        .iter()
        .map(|error| error.span.start)
        .collect::<Vec<_>>();
    starts.sort();
    starts.dedup();
    assert_eq!(starts.len(), parsed.errors.len(), "{:?}", parsed.errors);
    assert!(
        parsed
            .program
            .items
            .iter()
            .any(|item| matches!(item, Item::Function(function) if function.name == "check")),
        "{:?}",
        parsed.program.items
    );
    assert!(
        parsed
            .program
            .items
            .iter()
            .any(|item| matches!(item, Item::Test(test) if test.name == "broken")),
        "{:?}",
        parsed.program.items
    );
    let handler = parsed
        .program
        .items
        .iter()
        .find_map(|item| match item {
            Item::Handler(handler) => Some(handler),
            _ => None,
        })
        .expect("handler survives recovery");
    assert!(!handler.statements.is_empty(), "{:?}", handler.statements);
    assert!(
        parsed
            .program
            .items
            .iter()
            .any(|item| matches!(item, Item::Binding(binding) if binding.name == "boxed")),
        "{:?}",
        parsed.program.items
    );
}

#[test]
fn parser_recovers_inside_match_arms() {
    let source = r#"
fn pick(flag: Bool) -> String {
    match flag {
        true => ;
        false => "no"
    }
}
"#;
    let parsed = parse_with_recovery(source).unwrap();
    assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
    let Item::Function(function) = &parsed.program.items[0] else {
        panic!("expected function");
    };
    assert!(matches!(function.name.as_str(), "pick"));
}
