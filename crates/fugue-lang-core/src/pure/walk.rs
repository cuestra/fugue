//! Pure expression walking helpers shared by checker and runtime.

use std::collections::BTreeSet;

use crate::ir::pure::{PureCallTarget, PureExpr, PureKind};

/// Collect package function keys referenced by a checked expression.
pub fn function_dependencies(expr: &PureExpr) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk_dependencies(expr, &mut out);
    out
}

fn walk_dependencies(expr: &PureExpr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        PureKind::Const(_) | PureKind::Var(_) => {}
        PureKind::Field(base, _) => walk_dependencies(base, out),
        PureKind::Call { target, args } => {
            if let PureCallTarget::Function(key) = target {
                out.insert(key.clone());
            }
            for arg in args {
                walk_dependencies(arg, out);
            }
        }
        PureKind::Unary { value, .. } => walk_dependencies(value, out),
        PureKind::Binary { left, right, .. } => {
            walk_dependencies(left, out);
            walk_dependencies(right, out);
        }
        PureKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            walk_dependencies(condition, out);
            walk_dependencies(then_branch, out);
            walk_dependencies(else_branch, out);
        }
        PureKind::Block { bindings, result } => {
            for (_, value) in bindings {
                walk_dependencies(value, out);
            }
            walk_dependencies(result, out);
        }
        PureKind::List(values) => {
            for value in values {
                walk_dependencies(value, out);
            }
        }
        PureKind::Record { fields } => {
            for (_, value) in fields {
                walk_dependencies(value, out);
            }
        }
        PureKind::Match { scrutinee, arms } => {
            walk_dependencies(scrutinee, out);
            for arm in arms {
                walk_dependencies(&arm.body, out);
            }
        }
        PureKind::Enum { fields, .. } => {
            for (_, value) in fields {
                walk_dependencies(value, out);
            }
        }
    }
}
