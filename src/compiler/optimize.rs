//! Small, semantics-preserving optimizations applied before code generation.

use crate::compiler::ast::{Expr, Stmt, StmtKind, Top};

/// Folds constants and removes unreachable statements throughout a program.
pub(crate) fn optimize_program(program: &mut [Top]) {
    for top in program.iter_mut() {
        match top {
            Top::Fun(function) => {
                optimize_stmts(&mut function.body);
                for param in &mut function.params {
                    if let Some(default) = &mut param.default {
                        *default = fold_expr(default.clone());
                    }
                }
            }
            Top::Stmt(statement) => optimize_stmt(statement),
            Top::Class(class) => {
                if let Some(constructor) = &mut class.constructor {
                    optimize_stmts(&mut constructor.body);
                }
                for method in &mut class.methods {
                    optimize_stmts(&mut method.body);
                }
                for field in &mut class.fields {
                    if let Some(default) = &mut field.default {
                        *default = fold_expr(default.clone());
                    }
                }
            }
            Top::Struct(_) | Top::Interface(_) | Top::Trait(_) | Top::Mixin(_) => {}
            Top::Enum(_) | Top::Union(_) | Top::TypeAlias(_) => {}
            Top::Import { .. } => {}
            Top::Test(test) => optimize_stmts(&mut test.body),
        }
    }
}

fn optimize_stmts(statements: &mut Vec<Stmt>) {
    let mut optimized = Vec::with_capacity(statements.len());
    let mut terminated = false;
    for statement in statements.drain(..) {
        if terminated {
            continue;
        }
        let mut statement = statement;
        optimize_stmt(&mut statement);
        let is_terminal = matches!(statement.kind, StmtKind::Return(_));
        optimized.push(statement);
        if is_terminal {
            terminated = true;
        }
    }
    *statements = optimized;
}

fn optimize_stmt(statement: &mut Stmt) {
    match &mut statement.kind {
        StmtKind::Decl(decl) => {
            decl.value = fold_expr(decl.value.clone());
        }
        StmtKind::MultiDecl(decls) => {
            for decl in decls {
                decl.value = fold_expr(decl.value.clone());
            }
        }
        StmtKind::Assign(_, _, value) => {
            *value = fold_expr(value.clone());
        }
        StmtKind::AssignMember(_, _, _, value) => {
            *value = fold_expr(value.clone());
        }
        StmtKind::AssignIndex(_, index, _, value) => {
            *index = Box::new(fold_expr(*index.clone()));
            *value = fold_expr(value.clone());
        }
        StmtKind::Expr(expr) => {
            *expr = fold_expr(expr.clone());
        }
        StmtKind::Block(statements) => optimize_stmts(statements),
        StmtKind::If(condition, then_branch, else_branch) => {
            *condition = fold_expr(condition.clone());
            optimize_stmts(then_branch);
            optimize_stmts(else_branch);
            if let Expr::Bool(value) = condition {
                if *value {
                    *statement = Stmt {
                        line: statement.line,
                        column: statement.column,
                        kind: StmtKind::Block(std::mem::take(then_branch)),
                    };
                } else {
                    *statement = Stmt {
                        line: statement.line,
                        column: statement.column,
                        kind: StmtKind::Block(std::mem::take(else_branch)),
                    };
                }
            }
        }
        StmtKind::While(condition, body) => {
            *condition = fold_expr(condition.clone());
            optimize_stmts(body);
        }
        StmtKind::For {
            start,
            stop,
            step,
            body,
            ..
        } => {
            *start = fold_expr(start.clone());
            *stop = fold_expr(stop.clone());
            *step = fold_expr(step.clone());
            optimize_stmts(body);
        }
        StmtKind::Return(Some(value)) => {
            *value = fold_expr(value.clone());
        }
        StmtKind::Defer(inner) => optimize_stmt(inner),
        StmtKind::Return(None) => {}
    }
}

/// Folds a constant expression into a literal when possible.
pub(crate) fn fold_expr(expr: Expr) -> Expr {
    match expr {
        Expr::Unary(op, value) => {
            let value = fold_expr(*value);
            match (op.as_str(), &value) {
                ("-", Expr::Int(n)) => Expr::Int(-*n),
                ("-", Expr::Float(n)) => Expr::Float(-*n),
                ("!", Expr::Bool(value)) => Expr::Bool(!*value),
                _ => Expr::Unary(op, Box::new(value)),
            }
        }
        Expr::Bin(left, op, right) => {
            let left = fold_expr(*left);
            let right = fold_expr(*right);
            if let Some(folded) = fold_binary(&left, &op, &right) {
                return folded;
            }
            Expr::Bin(Box::new(left), op, Box::new(right))
        }
        Expr::Cast(inner, ty) => Expr::Cast(Box::new(fold_expr(*inner)), ty),
        Expr::Call(name, args) => {
            Expr::Call(name, args.into_iter().map(fold_expr).collect())
        }
        Expr::CallValue(callee, args) => Expr::CallValue(
            Box::new(fold_expr(*callee)),
            args.into_iter().map(fold_expr).collect(),
        ),
        Expr::New(name, args) => {
            Expr::New(name, args.into_iter().map(fold_expr).collect())
        }
        Expr::NewTyped(name, type_args, args) => Expr::NewTyped(
            name,
            type_args,
            args.into_iter().map(fold_expr).collect(),
        ),
        Expr::Member(base, name) => Expr::Member(Box::new(fold_expr(*base)), name),
        Expr::SafeMember(base, name) => {
            Expr::SafeMember(Box::new(fold_expr(*base)), name)
        }
        Expr::MethodCall(base, name, args) => Expr::MethodCall(
            Box::new(fold_expr(*base)),
            name,
            args.into_iter().map(fold_expr).collect(),
        ),
        Expr::Index(base, index) => {
            Expr::Index(Box::new(fold_expr(*base)), Box::new(fold_expr(*index)))
        }
        Expr::Table(entries) => Expr::Table(
            entries
                .into_iter()
                .map(|(key, value)| (key, fold_expr(value)))
                .collect(),
        ),
        Expr::List(elements) => Expr::List(
            elements
                .into_iter()
                .map(|element| match element {
                    crate::compiler::ast::ListElement::Value(value) => {
                        crate::compiler::ast::ListElement::Value(fold_expr(value))
                    }
                    other => other,
                })
                .collect(),
        ),
        Expr::Tuple(values) => {
            Expr::Tuple(values.into_iter().map(fold_expr).collect())
        }
        Expr::Coalesce(left, right) => Expr::Coalesce(
            Box::new(fold_expr(*left)),
            Box::new(fold_expr(*right)),
        ),
        Expr::Unwrap(value) => Expr::Unwrap(Box::new(fold_expr(*value))),
        Expr::InstanceOf(value, name) => {
            Expr::InstanceOf(Box::new(fold_expr(*value)), name)
        }
        Expr::Match(match_expr) => Expr::Match(Box::new(crate::compiler::ast::MatchExpr {
            subject: fold_expr(match_expr.subject),
            arms: match_expr
                .arms
                .into_iter()
                .map(|arm| crate::compiler::ast::MatchArm {
                    pattern: arm.pattern,
                    body: fold_expr(arm.body),
                })
                .collect(),
        })),
        Expr::Spread(value) => Expr::Spread(Box::new(fold_expr(*value))),
        Expr::Await(value) => Expr::Await(Box::new(fold_expr(*value))),
        Expr::Comptime(value) => Expr::Comptime(Box::new(fold_expr(*value))),
        Expr::Lambda(function) => {
            let mut function = *function;
            optimize_stmts(&mut function.body);
            Expr::Lambda(Box::new(function))
        }
        other => other,
    }
}

fn fold_binary(left: &Expr, op: &str, right: &Expr) -> Option<Expr> {
    match (left, op, right) {
        (Expr::Int(a), "+", Expr::Int(b)) => Some(Expr::Int(a + b)),
        (Expr::Int(a), "-", Expr::Int(b)) => Some(Expr::Int(a - b)),
        (Expr::Int(a), "*", Expr::Int(b)) => Some(Expr::Int(a * b)),
        (Expr::Int(a), "/", Expr::Int(b)) if *b != 0 => Some(Expr::Int(a / b)),
        (Expr::Int(a), "%", Expr::Int(b)) if *b != 0 => Some(Expr::Int(a % b)),
        (Expr::Float(a), "+", Expr::Float(b)) => Some(Expr::Float(a + b)),
        (Expr::Float(a), "-", Expr::Float(b)) => Some(Expr::Float(a - b)),
        (Expr::Float(a), "*", Expr::Float(b)) => Some(Expr::Float(a * b)),
        (Expr::Float(a), "/", Expr::Float(b)) => Some(Expr::Float(a / b)),
        (Expr::Bool(a), "&&", Expr::Bool(b)) => Some(Expr::Bool(*a && *b)),
        (Expr::Bool(a), "||", Expr::Bool(b)) => Some(Expr::Bool(*a || *b)),
        (Expr::Str(a), "+", Expr::Str(b)) | (Expr::Str(a), ",", Expr::Str(b)) => {
            Some(Expr::Str(a.clone() + b))
        }
        (Expr::Int(a), "==", Expr::Int(b)) => Some(Expr::Bool(a == b)),
        (Expr::Int(a), "!=", Expr::Int(b)) => Some(Expr::Bool(a != b)),
        (Expr::Int(a), "<", Expr::Int(b)) => Some(Expr::Bool(a < b)),
        (Expr::Int(a), ">", Expr::Int(b)) => Some(Expr::Bool(a > b)),
        (Expr::Int(a), "<=", Expr::Int(b)) => Some(Expr::Bool(a <= b)),
        (Expr::Int(a), ">=", Expr::Int(b)) => Some(Expr::Bool(a >= b)),
        (Expr::Str(a), "==", Expr::Str(b)) => Some(Expr::Bool(a == b)),
        (Expr::Str(a), "!=", Expr::Str(b)) => Some(Expr::Bool(a != b)),
        (Expr::Bool(a), "==", Expr::Bool(b)) => Some(Expr::Bool(a == b)),
        (Expr::Bool(a), "!=", Expr::Bool(b)) => Some(Expr::Bool(a != b)),
        _ => None,
    }
}
