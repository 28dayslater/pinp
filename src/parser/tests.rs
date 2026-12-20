// SPDX-License-Identifier: MIT-0

use super::*;
use crate::diagnostic::DiagnosticCode;
use crate::lexer::Span;
use indoc::indoc;

fn parse_ok(src: &str) -> ProgramAst<'_> {
    parse(src).unwrap()
}

/// Parse (expecting failure), returning the kind of error. Tests assert on the kind rather than
/// the whole error so a span change is not a change to every expectation.
fn parse_error(src: &str) -> ParseErrorKind {
    match parse(src) {
        Err(error) => error.kind,
        Ok(_) => panic!("Source should not parse."),
    }
}

fn func<'ast>(ast: &'ast ProgramAst, index: usize) -> &'ast FuncDef {
    match &ast.top_level[index] {
        TopLevel::Func(func_def) => func_def,
        other => panic!("Top-level element {index} is not a function: {other:?}."),
    }
}

// ExprId of the last top-level statement's expression.
fn root(ast: &ProgramAst) -> ExprId {
    match ast.top_level.last().unwrap() {
        TopLevel::Stmt(Stmt::Expr(expr_id)) => *expr_id,
        TopLevel::Stmt(Stmt::Assign { values, .. }) => *values.last().unwrap(),
        other => panic!("Program does not end in an expression: {other:?}."),
    }
}

// --- expression structure ------------------------------------------------------------

#[test]
fn precedence_mul_over_add() {
    let ast = parse_ok("2 + 3 * 4");
    let Node::Bin {
        op: BinOp::Add,
        lhs,
        rhs,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected an Add node at the root.");
    };
    assert_eq!(*ast.node(lhs), Node::Int(2));
    assert!(matches!(ast.node(rhs), Node::Bin { op: BinOp::Mul, .. }));
}

// --- ranges, for, membership ---------------------------------------------------------

#[test]
fn plain_range_is_inclusive_with_no_step() {
    let ast = parse_ok("1..10");
    let Node::Range {
        start,
        stop,
        step,
        kind,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected a Range node at the root.");
    };
    assert_eq!(kind, RangeKind::Inclusive);
    assert_eq!(*ast.node(start), Node::Int(1));
    assert_eq!(*ast.node(stop), Node::Int(10));
    assert!(step.is_none());
}

#[test]
fn range_operator_selects_the_kind() {
    for (src, expected) in [
        ("1..<10", RangeKind::UpExclusive),
        ("5..>1", RangeKind::DownExclusive),
    ] {
        let ast = parse_ok(src);
        let Node::Range { kind, .. } = *ast.node(root(&ast)) else {
            panic!("Expected a Range node for `{src}`.");
        };
        assert_eq!(kind, expected);
    }
}

#[test]
fn range_carries_a_step() {
    let ast = parse_ok("1..10:2");
    let Node::Range { step, .. } = *ast.node(root(&ast)) else {
        panic!("Expected a Range node.");
    };
    assert_eq!(*ast.node(step.expect("a step")), Node::Int(2));
}

#[test]
fn range_bounds_bind_below_arithmetic() {
    // `1+1..2*2` is `(1+1)..(2*2)`: additive/multiplicative bind tighter than `..`.
    let ast = parse_ok("1+1..2*2");
    let Node::Range { start, stop, .. } = *ast.node(root(&ast)) else {
        panic!("Expected a Range node at the root.");
    };
    assert!(matches!(ast.node(start), Node::Bin { op: BinOp::Add, .. }));
    assert!(matches!(ast.node(stop), Node::Bin { op: BinOp::Mul, .. }));
}

#[test]
fn range_sits_in_a_multi_assignment_value_slot() {
    // No comma form survives, so the middle value is one `Range` and the arity is 3.
    let ast = parse_ok("a, r, b = 1, 2..8:2, 3");
    let TopLevel::Stmt(Stmt::Assign { values, .. }) = ast.top_level.last().unwrap() else {
        panic!("Expected an assignment.");
    };
    assert_eq!(values.len(), 3);
    assert!(matches!(ast.node(values[1]), Node::Range { .. }));
}

#[test]
fn for_in_is_a_statement() {
    let ast = parse_ok(indoc! {"
            for idx in 1..5
                idx
        "});
    let TopLevel::Stmt(Stmt::For {
        source: range,
        body,
        ..
    }) = &ast.top_level[0]
    else {
        panic!("Expected a for statement.");
    };
    assert!(matches!(ast.node(*range), Node::Range { .. }));
    assert!(body.result.is_some());
}

#[test]
fn for_array_two_binders() {
    let ast = parse_ok(indoc! {"
        for idx, val in arr
            val
    "});
    let TopLevel::Stmt(Stmt::ForArray {
        binders, source, ..
    }) = &ast.top_level[0]
    else {
        panic!("Expected ForArray.");
    };
    assert_eq!(binders.len(), 2);
    assert_eq!(ast.names[binders[0].value()], "idx");
    assert_eq!(ast.names[binders[1].value()], "val");
    assert!(matches!(ast.node(*source), Node::Var(_)));
}

#[test]
fn for_array_three_binders() {
    let ast = parse_ok(indoc! {"
        for row, col, val in matrix
            val
    "});
    let TopLevel::Stmt(Stmt::ForArray { binders, .. }) = &ast.top_level[0] else {
        panic!("Expected ForArray.");
    };
    assert_eq!(binders.len(), 3);
    assert_eq!(ast.names[binders[0].value()], "row");
    assert_eq!(ast.names[binders[1].value()], "col");
    assert_eq!(ast.names[binders[2].value()], "val");
}

#[test]
fn for_single_binder_still_gives_stmt_for() {
    let ast = parse_ok(indoc! {"
        for val in arr
            val
    "});
    assert!(matches!(
        &ast.top_level[0],
        TopLevel::Stmt(Stmt::For { .. })
    ));
}

#[test]
fn for_four_binders_is_parse_error() {
    let src = indoc! {"
        for a, b, c, d in arr
            a
    "};
    assert!(matches!(parse_error(src), ParseErrorKind::Unexpected(_)));
}

#[test]
fn for_array_scalar_source_parses() {
    // Parser does not validate that the source is an array — that is sema's job.
    let ast = parse_ok(indoc! {"
        for idx, val in 42
            val
    "});
    assert!(matches!(
        &ast.top_level[0],
        TopLevel::Stmt(Stmt::ForArray { .. })
    ));
}

#[test]
fn for_array_expression_source_parses() {
    // Source can be any expression (a call, indexing, …).
    let ast = parse_ok(indoc! {"
        for idx, val in f(x)
            val
    "});
    let TopLevel::Stmt(Stmt::ForArray { source, .. }) = &ast.top_level[0] else {
        panic!("Expected ForArray.");
    };
    assert!(matches!(ast.node(*source), Node::Call { .. }));
}

#[test]
fn for_missing_first_binder_is_parse_error() {
    // `for , val in arr` — comma before any identifier.
    let src = indoc! {"
        for , val in arr
            val
    "};
    assert!(matches!(parse_error(src), ParseErrorKind::Unexpected(_)));
}

#[test]
fn for_trailing_binder_comma_is_parse_error() {
    // `for idx, in arr` — trailing comma, no second identifier.
    let src = indoc! {"
        for idx, in arr
            val
    "};
    assert!(matches!(parse_error(src), ParseErrorKind::Unexpected(_)));
}

#[test]
fn for_non_identifier_binder_is_parse_error() {
    // `for idx, 42 in arr` — a literal is not a valid binder name.
    let src = indoc! {"
        for idx, 42 in arr
            val
    "};
    assert!(matches!(parse_error(src), ParseErrorKind::Unexpected(_)));
}

#[test]
fn indexed_assign2d_full_extent_row_parses() {
    // `m[:, 1] = 99` is syntactically valid; sema enforces that slice-targets must be scalar.
    let ast = parse_ok("m[:, 1] = 99");
    let TopLevel::Stmt(Stmt::IndexedAssign2D { row, .. }) = ast.top_level.last().unwrap() else {
        panic!("Expected IndexedAssign2D.");
    };
    assert_eq!(*ast.node(*row), Node::FullExtent);
}

#[test]
fn indexed_assign2d_compound_add_eq_parses() {
    // `m[0, 1] += 5` → IndexedAssign2D { compound_op: Some(Add), value: Int(5) }.
    let ast = parse_ok("m[0, 1] += 5");
    let TopLevel::Stmt(Stmt::IndexedAssign2D {
        target,
        target_span,
        row,
        col,
        value,
        compound_op,
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign2D.");
    };
    assert!(matches!(target, Place::Local(_)));
    assert_eq!(target_span.text("m[0, 1] += 5"), "m");
    assert_eq!(*ast.node(*row), Node::Int(0));
    assert_eq!(*ast.node(*col), Node::Int(1));
    assert_eq!(*compound_op, Some(BinOp::Add));
    assert_eq!(*ast.node(*value), Node::Int(5));
}

#[test]
fn membership_is_an_expression() {
    let ast = parse_ok("x in 1..9");
    let Node::Membership { value, range } = *ast.node(root(&ast)) else {
        panic!("Expected a Membership node at the root.");
    };
    assert!(matches!(ast.node(value), Node::Var(_)));
    assert!(matches!(ast.node(range), Node::Range { .. }));
}

#[test]
fn power_is_right_assoc() {
    let ast = parse_ok("2 ^ 2 ^ 3");
    let Node::Bin {
        op: BinOp::Pow,
        lhs,
        rhs,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected a Pow node at the root.");
    };
    assert_eq!(*ast.node(lhs), Node::Int(2));
    assert!(matches!(ast.node(rhs), Node::Bin { op: BinOp::Pow, .. }));
}

#[test]
fn unary_minus_binds_below_power() {
    let ast = parse_ok("-2 ^ 2");
    let Node::Unary {
        op: UnOp::Neg,
        operand,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected a unary Neg node at the root.");
    };
    assert!(matches!(
        ast.node(operand),
        Node::Bin { op: BinOp::Pow, .. }
    ));
}

#[test]
fn paren_grouping() {
    let ast = parse_ok("(2 + 3) * 4");
    let Node::Bin {
        op: BinOp::Mul,
        lhs,
        ..
    } = *ast.node(root(&ast))
    else {
        panic!("Expected a Mul node at the root.");
    };
    assert!(matches!(ast.node(lhs), Node::Bin { op: BinOp::Add, .. }));
}

#[test]
fn grouped_int_literal_value() {
    let ast = parse_ok("12_000_321");
    assert_eq!(*ast.node(root(&ast)), Node::Int(12_000_321));
}

#[test]
fn compound_assign_desugars_to_read_and_op() {
    // `b += 1` becomes `b = (b + 1)`: a single-target Assign whose value is a Bin reading `b`.
    let ast = parse_ok(indoc! {"
            b = 1
            b += 1
        "});
    let TopLevel::Stmt(Stmt::Assign {
        target_lists,
        values,
        ..
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected a desugared local assignment.");
    };
    assert_eq!(target_lists.len(), 1);
    assert!(matches!(target_lists[0].as_slice(), [Place::Local(_)]));
    let Node::Bin {
        op: BinOp::Add,
        lhs,
        ..
    } = *ast.node(values[0])
    else {
        panic!("Expected the value to be an Add.");
    };
    assert!(matches!(ast.node(lhs), Node::Var(_)));
}

// --- multiple-target assignment ------------------------------------------------------

fn last_assign<'a>(ast: &'a ProgramAst) -> (&'a Vec<Vec<Place>>, &'a Vec<ExprId>) {
    let TopLevel::Stmt(Stmt::Assign {
        target_lists,
        values,
        ..
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected an assignment statement.");
    };
    (target_lists, values)
}

#[test]
fn parallel_assignment_shape() {
    let ast = parse_ok("a, b = 1, 2");
    let (target_lists, values) = last_assign(&ast);
    assert_eq!(target_lists.len(), 1);
    assert_eq!(target_lists[0].len(), 2);
    assert_eq!(values.len(), 2);
}

#[test]
fn chained_assignment_shape() {
    let ast = parse_ok("a = b = c = 0");
    let (target_lists, values) = last_assign(&ast);
    assert_eq!(target_lists.len(), 3); // a, b, c each their own group
    assert!(target_lists.iter().all(|group| group.len() == 1));
    assert_eq!(values.len(), 1);
}

#[test]
fn combined_parallel_and_chained_shape() {
    let ast = parse_ok("a, b = c, d = 1, 2");
    let (target_lists, values) = last_assign(&ast);
    assert_eq!(target_lists.len(), 2);
    assert!(target_lists.iter().all(|group| group.len() == 2));
    assert_eq!(values.len(), 2);
}

#[test]
fn single_assignment_is_degenerate_multi() {
    let ast = parse_ok("a = 1");
    let (target_lists, values) = last_assign(&ast);
    assert_eq!(target_lists.len(), 1);
    assert_eq!(target_lists[0].len(), 1);
    assert_eq!(values.len(), 1);
}

#[test]
fn arity_mismatch_is_error() {
    assert!(matches!(
        parse_error("a, b = 1"),
        ParseErrorKind::Unexpected(_)
    ));
    assert!(matches!(
        parse_error("a, b = c = 1, 2"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn non_place_target_is_error() {
    assert!(matches!(
        parse_error("1 = 2"),
        ParseErrorKind::Unexpected(_)
    ));
    assert!(matches!(
        parse_error("a + b = 1"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn compound_assign_in_multi_target_is_error() {
    // Compound assignment is single-target only; `a, b += 1, 2` is rejected.
    assert!(matches!(
        parse_error("a, b += 1, 2"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn bare_comma_list_without_assignment_is_error() {
    assert!(matches!(parse_error("a, b"), ParseErrorKind::Unexpected(_)));
}

// --- multiple-target assignment: line continuation -----------------------------------

#[test]
fn rhs_continuation_aligned_parses() {
    // `1` is at column 8; the continued `2` aligns under it.
    let ast = parse_ok(indoc! {"
            a, b = 1,
                   2
        "});
    let (_, values) = last_assign(&ast);
    assert_eq!(values.len(), 2);
}

#[test]
fn lhs_continuation_aligned_parses() {
    // The LHS wraps via a trailing comma; the continuation is at the same indent.
    let ast = parse_ok(indoc! {"
            a,
            b = 1, 2
        "});
    let (target_lists, _) = last_assign(&ast);
    assert_eq!(target_lists[0].len(), 2);
}

#[test]
fn continuation_inside_function_body_parses() {
    // The RHS continuation is indented past the body, exercising the pending-dedent path.
    let ast = parse_ok(indoc! {"
            f(): int is
                a, b = 1,
                       2
                a + b
        "});
    let Stmt::Assign { values, .. } = &func(&ast, 0).body.stmts[0] else {
        panic!("Expected an assignment in the body.");
    };
    assert_eq!(values.len(), 2);
}

#[test]
fn misaligned_continuation_is_error() {
    // `2` does not align to `1`'s column (8).
    let src = indoc! {"
            a, b = 1,
              2
        "};
    assert!(matches!(parse_error(src), ParseErrorKind::Layout(_)));
}

#[test]
fn comma_starting_a_line_is_error() {
    let src = indoc! {"
            a, b
            , c = 1, 2, 3
        "};
    assert!(matches!(parse_error(src), ParseErrorKind::Layout(_)));
}

#[test]
fn trailing_comma_without_continuation_is_error() {
    let src = indoc! {"
            a, b = 1, 2,
        "};
    assert!(matches!(parse_error(src), ParseErrorKind::Layout(_)));
}

// --- bool literals, logical & comparison operators -----------------------------------

#[test]
fn bool_literals() {
    let true_ast = parse_ok("true");
    assert_eq!(*true_ast.node(root(&true_ast)), Node::Bool(true));
    let false_ast = parse_ok("false");
    assert_eq!(*false_ast.node(root(&false_ast)), Node::Bool(false));
}

#[test]
fn logical_precedence_and_xor_or() {
    // `and` (30) > `xor` (25) > `or` (20): `a and b or a xor b` = `(a and b) or (a xor b)`.
    let ast = parse_ok("a and b or a xor b");
    let Node::Bin {
        op: BinOp::Or,
        lhs,
        rhs,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected an Or at the root.");
    };
    assert!(matches!(ast.node(lhs), Node::Bin { op: BinOp::And, .. }));
    assert!(matches!(ast.node(rhs), Node::Bin { op: BinOp::Xor, .. }));
}

#[test]
fn not_is_unary_tight() {
    // C precedence: `not` binds tighter than every infix op, so `not a == b` = `(not a) == b`.
    let ast = parse_ok("not a == b");
    let Node::Bin {
        op: BinOp::Eq, lhs, ..
    } = *ast.node(root(&ast))
    else {
        panic!("Expected an Eq at the root.");
    };
    assert!(matches!(ast.node(lhs), Node::Unary { op: UnOp::Not, .. }));
}

#[test]
fn not_chains() {
    let ast = parse_ok("not not a");
    let Node::Unary {
        op: UnOp::Not,
        operand,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected a Not at the root.");
    };
    assert!(matches!(
        ast.node(operand),
        Node::Unary { op: UnOp::Not, .. }
    ));
}

#[test]
fn comparison_binds_looser_than_arithmetic() {
    // `a + b < c` = `(a + b) < c`.
    let ast = parse_ok("a + b < c");
    let Node::Bin {
        op: BinOp::Lt, lhs, ..
    } = *ast.node(root(&ast))
    else {
        panic!("Expected a Lt at the root.");
    };
    assert!(matches!(ast.node(lhs), Node::Bin { op: BinOp::Add, .. }));
}

#[test]
fn lone_comparison_has_no_and() {
    let ast = parse_ok("a > b");
    assert!(matches!(
        ast.node(root(&ast)),
        Node::Bin { op: BinOp::Gt, .. }
    ));
}

#[test]
fn chained_comparison_desugars_with_shared_operand() {
    // `a < b < c` => `(a < b) and (b < c)`, with the middle `b` shared (same ExprId).
    let ast = parse_ok("a < b < c");
    let Node::Bin {
        op: BinOp::And,
        lhs,
        rhs,
    } = *ast.node(root(&ast))
    else {
        panic!("Expected an And at the root.");
    };
    let Node::Bin {
        op: BinOp::Lt,
        rhs: left_b,
        ..
    } = *ast.node(lhs)
    else {
        panic!("Expected the first comparison to be a Lt.");
    };
    let Node::Bin {
        op: BinOp::Lt,
        lhs: right_b,
        ..
    } = *ast.node(rhs)
    else {
        panic!("Expected the second comparison to be a Lt.");
    };
    assert_eq!(
        left_b, right_b,
        "the shared middle operand must reuse one ExprId"
    );
}

#[test]
fn monotonic_chains_parse() {
    parse_ok("a <= b < c");
    parse_ok("d >= e >= f > g");
    parse_ok("a == b == c");
}

#[test]
fn non_monotonic_chains_are_errors() {
    assert!(matches!(
        parse_error("a < b > c"),
        ParseErrorKind::Unexpected(_)
    ));
    assert!(matches!(
        parse_error("a <= b == c"),
        ParseErrorKind::Unexpected(_)
    ));
    assert!(matches!(
        parse_error("a != b != c"),
        ParseErrorKind::Unexpected(_)
    ));
}

// --- control flow: `if` expression, `while`/`loop` statements ------------------------

#[test]
fn ternary_binds_below_or() {
    // `a or b if c else d` = `(a or b) if c else d`.
    let ast = parse_ok("a or b if c else d");
    let Node::If { arms, else_block } = ast.node(root(&ast)) else {
        panic!("Expected an If at the root.");
    };
    assert_eq!(arms.len(), 1);
    let then = arms[0].body.result.unwrap();
    assert!(matches!(ast.node(then), Node::Bin { op: BinOp::Or, .. }));
    assert!(else_block.is_some());
}

#[test]
fn ternary_else_tail_is_right_associative() {
    // `a if p else b if q else c` = `a if p else (b if q else c)`.
    let ast = parse_ok("a if p else b if q else c");
    let Node::If { else_block, .. } = ast.node(root(&ast)) else {
        panic!("Expected an If at the root.");
    };
    let tail = else_block.as_ref().unwrap().result.unwrap();
    assert!(matches!(ast.node(tail), Node::If { .. }));
}

#[test]
fn wrapped_conditional_alignment() {
    // The `else` line must align to the column where the then-expression (`42`) starts.
    parse_ok(indoc! {"
            fu = 42 + 142 if a > 42
                 else 42
        "});
    let misaligned = indoc! {"
            fu = 42 + 142 if a > 42
               else 42
        "};
    assert!(matches!(parse_error(misaligned), ParseErrorKind::Layout(_)));
}

#[test]
fn block_if_shape() {
    let ast = parse_ok(indoc! {"
            if a > b
                a
            elif a == b
                b
            else
                c
        "});
    let Node::If { arms, else_block } = ast.node(root(&ast)) else {
        panic!("Expected an If at the root.");
    };
    assert_eq!(arms.len(), 2); // `if` + one `elif`
    assert!(else_block.is_some());
    assert!(arms[0].body.result.is_some());
}

#[test]
fn block_if_as_function_result() {
    let ast = parse_ok(indoc! {"
            mx(a: int, b: int): int is
                if a > b
                    a
                else
                    b
        "});
    let func_def = func(&ast, 0);
    assert!(matches!(
        ast.node(func_def.body.result.unwrap()),
        Node::If { .. }
    ));
}

#[test]
fn while_and_loop_shapes() {
    let w = parse_ok(indoc! {"
            while a > 0
                a
        "});
    assert!(matches!(w.top_level[0], TopLevel::Stmt(Stmt::While { .. })));

    let l = parse_ok(indoc! {"
            loop
                a
            while a > 0
        "});
    assert!(matches!(
        l.top_level[0],
        TopLevel::Stmt(Stmt::Loop { until: false, .. })
    ));

    let u = parse_ok(indoc! {"
            loop
                a
            until a > 0
        "});
    assert!(matches!(
        u.top_level[0],
        TopLevel::Stmt(Stmt::Loop { until: true, .. })
    ));
}

#[test]
fn body_ending_in_statement_has_no_result() {
    let ast = parse_ok(indoc! {"
            while a > 0
                b = 1
        "});
    let TopLevel::Stmt(Stmt::While { body, .. }) = &ast.top_level[0] else {
        panic!("Expected a while statement.");
    };
    assert_eq!(body.stmts.len(), 1);
    assert!(body.result.is_none());
}

#[test]
fn loop_without_trailing_condition_is_error() {
    assert!(matches!(
        parse_error(indoc! {"
                loop
                    a
                b
            "}),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn deeply_nested_input_errors_rather_than_overflowing() {
    // Thousands of nested parens would blow the stack without the depth guard; instead the
    // parser bails fast with an error well before the real stack is exhausted.
    let deep = format!("{}1{}", "(".repeat(5_000), ")".repeat(5_000));
    assert!(matches!(
        parse_error(&deep),
        ParseErrorKind::TooDeeplyNested(_)
    ));
}

#[test]
fn moderately_nested_input_still_parses() {
    // Well under the limit — ordinary (if unusual) nesting must keep working.
    let nested = format!("{}1{}", "(".repeat(50), ")".repeat(50));
    assert!(parse(&nested).is_ok());
}

#[test]
fn excessive_if_arms_are_rejected() {
    // A flat `elif` ladder past the arm cap is refused (a sanity bound, not a stack risk).
    let mut src = String::from("if a > 0\n    1\n");
    for _ in 0..300 {
        src.push_str("elif a > 0\n    1\n");
    }
    src.push_str("else\n    1\n");
    assert!(matches!(parse_error(&src), ParseErrorKind::TooManyArms(_)));
}

#[test]
fn bool_type_annotation() {
    let ast = parse_ok("f(a: bool): bool is a");
    assert_eq!(func(&ast, 0).params[0].param_type, PinpType::Bool);
    assert_eq!(func(&ast, 0).return_type, PinpType::Bool);
}

// --- function & program structure ----------------------------------------------------

#[test]
fn single_line_function() {
    let ast = parse_ok("fu(a:float, b:float, c:float): float is b^2 - 4*a*c");
    let func_def = func(&ast, 0);
    assert_eq!(ast.names[func_def.name.value()], "fu");
    assert_eq!(func_def.params.len(), 3);
    assert!(
        func_def
            .params
            .iter()
            .all(|param| param.param_type == PinpType::Float)
    );
    assert_eq!(func_def.return_type, PinpType::Float);
    assert!(func_def.body.stmts.is_empty());

    // Omitting the return type on the single-line form is an explicit, specific error —
    // it must name the missing return type, not fall back to a generic syntax message.
    let Err(err) = parse("fu(a: float) is a") else {
        panic!("Expected a missing-return-type error, but parsing succeeded.");
    };
    assert!(
        matches!(&err.kind, ParseErrorKind::Unexpected(msg) if msg.contains("return type")),
        "Expected an explicit missing-return-type error, got {err:?}."
    );
}

#[test]
fn block_function_with_local() {
    let ast = parse_ok(indoc! {"
            _fu_bar_baz_1(a:int, b:int): int is
                xx = a+b*b
                xx
        "});
    let func_def = func(&ast, 0);
    assert_eq!(func_def.params.len(), 2);
    assert_eq!(func_def.return_type, PinpType::Int);
    assert_eq!(func_def.body.stmts.len(), 1);
    assert!(matches!(func_def.body.stmts[0], Stmt::Assign { .. }));
}

#[test]
fn multiline_params_aligned() {
    // `bb` aligns under `aa` (both column 3).
    let ast = parse_ok(indoc! {"
            f(aa: float,
              bb: float): float is aa^2 + bb^2
        "});
    assert_eq!(func(&ast, 0).params.len(), 2);
}

#[test]
fn hung_first_param_indented_parses() {
    // The opening line is bare; the hung params are indented past the function line.
    let ast = parse_ok(indoc! {"
            f(
                aa: float,
                bb: float): float is aa + bb
        "});
    assert_eq!(func(&ast, 0).params.len(), 2);
}

#[test]
fn block_body_trailing_call_shape() {
    // A block body's trailing expression `b + fu(b)` is a `Bin` whose rhs is a call.
    let ast = parse_ok(indoc! {"
            fu(a: int): int is a + 2
            bar(b: int): int is
                b + fu(b)
        "});
    let bar = func(&ast, 1);
    let Node::Bin { rhs, .. } = *ast.node(bar.body.result.unwrap()) else {
        panic!("Expected the body to end in a binary expression.");
    };
    assert!(matches!(ast.node(rhs), Node::Call { .. }));
}

#[test]
fn global_compound_assign_desugars_to_global_target() {
    let ast = parse_ok(indoc! {"
            g = 10
            bump(a: int): int is
                ::g += 1
                a + ::g
        "});
    let Stmt::Assign { target_lists, .. } = &func(&ast, 1).body.stmts[0] else {
        panic!("Expected a global compound assignment.");
    };
    assert_eq!(target_lists.len(), 1);
    assert!(matches!(target_lists[0].as_slice(), [Place::Global(_)]));
}

#[test]
fn return_type_annotation_resolved() {
    let ast = parse_ok("f(a: int): float is a");
    assert_eq!(func(&ast, 0).return_type, PinpType::Float);
}

#[test]
fn program_shape_with_several_top_level() {
    let ast = parse_ok(indoc! {"
            g = 100
            sq(x: int): int is x*x
            bump(a: int): int is
                ::g += 1
                a + ::g + sq(2)
            sq(3)
        "});
    assert_eq!(ast.top_level.len(), 4);
    assert!(matches!(ast.top_level[0], TopLevel::Stmt(_)));
    assert!(matches!(ast.top_level[1], TopLevel::Func(_)));
    assert!(matches!(ast.top_level[2], TopLevel::Func(_)));
    assert!(matches!(ast.top_level[3], TopLevel::Stmt(_)));
}

// --- syntactic / structural errors ---------------------------------------------------

#[test]
fn misaligned_param_is_error() {
    // `bb` is one column past `aa`.
    let src = indoc! {"
            f(aa: int,
               bb: int): int is aa+bb
        "};
    assert!(matches!(parse_error(src), ParseErrorKind::Layout(_)));
}

#[test]
fn hung_first_param_not_indented_is_error() {
    // The opening line is bare, but the hung first param is not indented past the function line.
    let src = indoc! {"
            f(
            aa: int,
            bb: int): int is aa+bb
        "};
    assert!(matches!(parse_error(src), ParseErrorKind::Layout(_)));
}

#[test]
fn duplicate_param_is_error() {
    assert!(matches!(
        parse_error("f(a: int, a: int): int is a"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn unknown_type_name_is_error() {
    assert!(matches!(
        parse_error("f(a: blah): int is a"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn integer_literal_overflow_is_error() {
    // Lexically valid but out of i64 range, in every base — rejected, not panicked.
    assert!(matches!(
        parse_error("99999999999999999999"),
        ParseErrorKind::Unexpected(_)
    )); // decimal > i64::MAX
    assert!(matches!(
        parse_error("0xFFFF_FFFF_FFFF_FFFF_F"),
        ParseErrorKind::Unexpected(_)
    )); // 68-bit hex
    assert!(matches!(parse_error("9E99"), ParseErrorKind::Unexpected(_))); // mantissa*10^exp overflows
    let wide_binary = format!("0b{}", "1".repeat(65));
    assert!(matches!(
        parse_error(&wide_binary),
        ParseErrorKind::Unexpected(_)
    )); // 65-bit binary
}

#[test]
fn max_int_literal_is_accepted() {
    let ast = parse_ok("9223372036854775807"); // i64::MAX
    assert_eq!(*ast.node(root(&ast)), Node::Int(i64::MAX));
}

// --- array literals, comprehensions, index, member, indexed-assign -------------------

#[test]
fn array_literal_parse_shape() {
    let ast = parse_ok("[1, 2, 3]");
    let Node::ArrayLiteral { elements } = ast.node(root(&ast)) else {
        panic!("Expected ArrayLiteral.");
    };
    assert_eq!(elements.len(), 3);
    assert_eq!(*ast.node(elements[0]), Node::Int(1));
    assert_eq!(*ast.node(elements[1]), Node::Int(2));
    assert_eq!(*ast.node(elements[2]), Node::Int(3));
}

#[test]
fn single_element_array_parse_shape() {
    let ast = parse_ok("[42]");
    let Node::ArrayLiteral { elements } = ast.node(root(&ast)) else {
        panic!("Expected ArrayLiteral.");
    };
    assert_eq!(elements.len(), 1);
    assert_eq!(*ast.node(elements[0]), Node::Int(42));
}

#[test]
fn trailing_comma_in_array_literal_is_ok() {
    let ast = parse_ok("[1, 2, 3,]");
    let Node::ArrayLiteral { elements } = ast.node(root(&ast)) else {
        panic!("Expected ArrayLiteral.");
    };
    assert_eq!(elements.len(), 3);
}

#[test]
fn empty_array_literal_is_parse_error() {
    assert!(parse("[]").is_err());
}

#[test]
fn comprehension_parse_shape() {
    let ast = parse_ok("[x for x in 1..5]");
    let Node::Comprehension { var, var_type, .. } = ast.node(root(&ast)) else {
        panic!("Expected Comprehension.");
    };
    let (var, var_type) = (*var, *var_type);
    assert_eq!(ast.names[var.value()], "x");
    assert_eq!(var_type, PinpType::Int);
}

#[test]
fn comprehension_with_float_type_annotation() {
    let ast = parse_ok("[x for x:float in 1..5]");
    let Node::Comprehension { var_type, .. } = ast.node(root(&ast)) else {
        panic!("Expected Comprehension.");
    };
    assert_eq!(*var_type, PinpType::Float);
}

#[test]
fn index_parse_shape() {
    let ast = parse_ok("a[1]");
    let Node::Index { array, index } = ast.node(root(&ast)) else {
        panic!("Expected Index.");
    };
    let (array, index) = (*array, *index);
    assert!(matches!(ast.node(array), Node::Var(_)));
    assert_eq!(*ast.node(index), Node::Int(1));
}

#[test]
fn member_parse_shape() {
    let ast = parse_ok("a.len");
    let Node::Member { object, member } = ast.node(root(&ast)) else {
        panic!("Expected Member.");
    };
    let member = *member;
    assert!(matches!(ast.node(*object), Node::Var(_)));
    assert_eq!(ast.names[member.value()], "len");
}

#[test]
fn postfix_index_binds_tighter_than_unary_minus() {
    // `-a[0]` must parse as `-(a[0])`, not `(-a)[0]`.
    let ast = parse_ok("-a[0]");
    let Node::Unary {
        op: UnOp::Neg,
        operand,
    } = ast.node(root(&ast))
    else {
        panic!("Expected Unary Neg.");
    };
    assert!(matches!(ast.node(*operand), Node::Index { .. }));
}

#[test]
fn postfix_index_binds_tighter_than_exponentiation() {
    // `a^b[0]` must parse as `a^(b[0])`, not `(a^b)[0]`.
    let ast = parse_ok("a^b[0]");
    let Node::Bin {
        op: BinOp::Pow,
        lhs,
        rhs,
    } = ast.node(root(&ast))
    else {
        panic!("Expected Bin Pow.");
    };
    let (lhs, rhs) = (*lhs, *rhs);
    assert!(matches!(ast.node(lhs), Node::Var(_)));
    assert!(matches!(ast.node(rhs), Node::Index { .. }));
}

#[test]
fn chained_postfix_index_and_member() {
    // `a[0].len` parses as Member { object: Index { array: a, index: 0 }, member: len }.
    let ast = parse_ok("a[0].len");
    let Node::Member { object, member } = ast.node(root(&ast)) else {
        panic!("Expected Member.");
    };
    let member = *member;
    assert!(matches!(ast.node(*object), Node::Index { .. }));
    assert_eq!(ast.names[member.value()], "len");
}

#[test]
fn indexed_assign_parse_shape() {
    let ast = parse_ok("a[0] = 99");
    let TopLevel::Stmt(Stmt::IndexedAssign {
        target,
        target_span,
        index,
        value,
        compound_op,
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign.");
    };
    assert_eq!(*compound_op, None);
    assert!(matches!(target, Place::Local(_)));
    assert_eq!(target_span.text("a[0] = 99"), "a");
    assert_eq!(*ast.node(*index), Node::Int(0));
    assert_eq!(*ast.node(*value), Node::Int(99));
}

#[test]
fn slice_parse_shape() {
    // arr[1..3] parses as Index { array: Var(arr), index: Range(1, 3, Inclusive) }.
    let ast = parse_ok("arr[1..3]");
    let Node::Index { array, index } = ast.node(root(&ast)) else {
        panic!("Expected Index.");
    };
    let (array, index) = (*array, *index);
    assert!(matches!(ast.node(array), Node::Var(_)));
    assert!(matches!(ast.node(index), Node::Range { .. }));
}

#[test]
fn exclusive_slice_parse_shape() {
    let ast = parse_ok("arr[1..<4]");
    let Node::Index { index, .. } = ast.node(root(&ast)) else {
        panic!("Expected Index.");
    };
    let Node::Range { kind, .. } = ast.node(*index) else {
        panic!("Expected Range inside Index.");
    };
    assert_eq!(*kind, RangeKind::UpExclusive);
}

#[test]
fn slice_assign_parse_shape() {
    // arr[1..3] = 5 → IndexedAssign { index: Range(1..3), value: Int(5) }.
    let ast = parse_ok("arr[1..3] = 5");
    let TopLevel::Stmt(Stmt::IndexedAssign {
        target,
        index,
        value,
        ..
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign.");
    };
    assert!(matches!(target, Place::Local(_)));
    assert!(matches!(ast.node(*index), Node::Range { .. }));
    assert_eq!(*ast.node(*value), Node::Int(5));
}

#[test]
fn indexed_assign2d_parse_shape() {
    let ast = parse_ok("m[0, 1] = 42");
    let TopLevel::Stmt(Stmt::IndexedAssign2D {
        target,
        row,
        col,
        value,
        ..
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign2D.");
    };
    assert!(matches!(target, Place::Local(_)));
    assert_eq!(*ast.node(*row), Node::Int(0));
    assert_eq!(*ast.node(*col), Node::Int(1));
    assert_eq!(*ast.node(*value), Node::Int(42));
}

#[test]
fn indexed_assign2d_global_target() {
    let ast = parse_ok("::m[2, 3] = 99");
    let TopLevel::Stmt(Stmt::IndexedAssign2D { target, .. }) = ast.top_level.last().unwrap() else {
        panic!("Expected IndexedAssign2D.");
    };
    assert!(matches!(target, Place::Global(_)));
}

#[test]
fn indexed_assign2d_non_place_target_is_error() {
    // A matrix literal is not a valid 2D assign target.
    assert!(matches!(
        parse_error("[1, 2; 3, 4][0, 1] = 5"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn multiline_array_literal_parses() {
    // Brackets suppress newlines just like parentheses.
    let ast = parse_ok(indoc! {"
            [1,
             2,
             3]
        "});
    let Node::ArrayLiteral { elements } = ast.node(root(&ast)) else {
        panic!("Expected ArrayLiteral.");
    };
    assert_eq!(elements.len(), 3);
}

#[test]
fn range_init_as_array_literal() {
    // `[1..5]` is an ArrayLiteral with a single Range element (the range-init syntax).
    let ast = parse_ok("[1..5]");
    let Node::ArrayLiteral { elements } = ast.node(root(&ast)) else {
        panic!("Expected ArrayLiteral.");
    };
    assert_eq!(elements.len(), 1);
    assert!(matches!(ast.node(elements[0]), Node::Range { .. }));
}

// --- matrix literals ---------------------------------------------------------------

#[test]
fn matrix_literal_two_by_two() {
    let ast = parse_ok("[1, 2; 3, 4]");
    let Node::MatrixLiteral { rows } = ast.node(root(&ast)) else {
        panic!("Expected MatrixLiteral.");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[1].len(), 2);
    assert_eq!(*ast.node(rows[0][0]), Node::Int(1));
    assert_eq!(*ast.node(rows[0][1]), Node::Int(2));
    assert_eq!(*ast.node(rows[1][0]), Node::Int(3));
    assert_eq!(*ast.node(rows[1][1]), Node::Int(4));
}

#[test]
fn matrix_literal_three_rows() {
    let ast = parse_ok("[1, 2; 3, 4; 5, 6]");
    let Node::MatrixLiteral { rows } = ast.node(root(&ast)) else {
        panic!("Expected MatrixLiteral.");
    };
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.len() == 2));
}

#[test]
fn matrix_literal_single_column() {
    // A column vector (N×1) is a valid matrix literal.
    let ast = parse_ok("[1; 2; 3]");
    let Node::MatrixLiteral { rows } = ast.node(root(&ast)) else {
        panic!("Expected MatrixLiteral.");
    };
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.len() == 1));
}

#[test]
fn matrix_literal_multiline_parses() {
    let ast = parse_ok(indoc! {"
        [1, 2, 3;
         4, 5, 6]
    "});
    let Node::MatrixLiteral { rows } = ast.node(root(&ast)) else {
        panic!("Expected MatrixLiteral.");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].len(), 3);
    assert_eq!(rows[1].len(), 3);
}

#[test]
fn trailing_semicolon_is_parse_error() {
    assert!(parse("[1, 2;]").is_err());
}

#[test]
fn trailing_comma_before_semicolon_is_parse_error() {
    // `[1, 2,; 3, 4]` — a dangling `,` before a row separator is invalid.
    assert!(matches!(
        parse_error("[1, 2,; 3, 4]"),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn matrix_multiline_misaligned_row_is_layout_error() {
    // Row 2 starts at a different column than row 1.
    let src = indoc! {"
        [1, 2, 3;
           4, 5, 6]
    "};
    assert!(matches!(parse_error(src), ParseErrorKind::Layout(_)));
}

// --- 2D indexing and slicing -----------------------------------------------------------

#[test]
fn index2d_scalar_row_and_col() {
    let ast = parse_ok("m[0, 1]");
    let Node::Index2D { matrix, row, col } = *ast.node(root(&ast)) else {
        panic!("Expected Index2D.");
    };
    assert!(matches!(ast.node(matrix), Node::Var(_)));
    assert_eq!(*ast.node(row), Node::Int(0));
    assert_eq!(*ast.node(col), Node::Int(1));
}

#[test]
fn index2d_full_extent_row() {
    let ast = parse_ok("m[:, 1]");
    let Node::Index2D { row, col, .. } = *ast.node(root(&ast)) else {
        panic!("Expected Index2D.");
    };
    assert_eq!(*ast.node(row), Node::FullExtent);
    assert_eq!(*ast.node(col), Node::Int(1));
}

#[test]
fn index2d_full_extent_col() {
    let ast = parse_ok("m[0, :]");
    let Node::Index2D { row, col, .. } = *ast.node(root(&ast)) else {
        panic!("Expected Index2D.");
    };
    assert_eq!(*ast.node(row), Node::Int(0));
    assert_eq!(*ast.node(col), Node::FullExtent);
}

#[test]
fn index2d_both_full_extent() {
    let ast = parse_ok("m[:, :]");
    let Node::Index2D { row, col, .. } = *ast.node(root(&ast)) else {
        panic!("Expected Index2D.");
    };
    assert_eq!(*ast.node(row), Node::FullExtent);
    assert_eq!(*ast.node(col), Node::FullExtent);
}

#[test]
fn index2d_range_row() {
    let ast = parse_ok("m[0..2, 1]");
    let Node::Index2D { row, col, .. } = *ast.node(root(&ast)) else {
        panic!("Expected Index2D.");
    };
    assert!(matches!(ast.node(row), Node::Range { .. }));
    assert_eq!(*ast.node(col), Node::Int(1));
}

#[test]
fn index2d_does_not_break_1d_index() {
    // A plain `a[0]` must still produce a 1D `Node::Index`, not `Index2D`.
    let ast = parse_ok("a[0]");
    assert!(matches!(ast.node(root(&ast)), Node::Index { .. }));
}

#[test]
fn index2d_three_dimensions_is_parse_error() {
    assert!(parse("m[0, 1, 2]").is_err());
}

#[test]
fn index2d_missing_col_after_comma_is_parse_error() {
    assert!(parse("m[0,]").is_err());
}

#[test]
fn direct_index_on_array_literal_parses() {
    // `[10, 20][0]` is valid parser output: Index { array: ArrayLiteral(...), index: Int(0) }.
    let ast = parse_ok("[10, 20][0]");
    let Node::Index { array, index } = ast.node(root(&ast)) else {
        panic!("Expected Index.");
    };
    let (array, index) = (*array, *index);
    assert!(matches!(ast.node(array), Node::ArrayLiteral { .. }));
    assert_eq!(*ast.node(index), Node::Int(0));
}

// ---- step 20 — loose ends -------------------------------------------------------

#[test]
fn indexed_assign_1d_compound_add_eq_parses() {
    // `ary[i] += 1` → IndexedAssign { compound_op: Some(Add), value: Int(1) }.
    // The index expression appears only once — no embedded re-read of Index(ary, i).
    let ast = parse_ok("ary[i] += 1");
    let TopLevel::Stmt(Stmt::IndexedAssign {
        target,
        target_span,
        index,
        value,
        compound_op,
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign.");
    };
    assert!(matches!(target, Place::Local(_)));
    assert_eq!(target_span.text("ary[i] += 1"), "ary");
    assert!(matches!(ast.node(*index), Node::Var(_)));
    assert_eq!(*compound_op, Some(BinOp::Add));
    assert_eq!(*ast.node(*value), Node::Int(1));
}

#[test]
fn indexed_assign_1d_sub_eq_parses() {
    // `-=` uses a different compound op to cover the mapping function.
    let ast = parse_ok("ary[i] -= 1");
    let TopLevel::Stmt(Stmt::IndexedAssign { compound_op, .. }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign.");
    };
    assert_eq!(*compound_op, Some(BinOp::Sub));
}

#[test]
fn indexed_assign2d_compound_mul_eq_parses() {
    // `mat[r, c] *= 2` — verifies the 2D compound path with `*=`.
    let ast = parse_ok("mat[r, c] *= 2");
    let TopLevel::Stmt(Stmt::IndexedAssign2D {
        compound_op, value, ..
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign2D.");
    };
    assert_eq!(*compound_op, Some(BinOp::Mul));
    assert_eq!(*ast.node(*value), Node::Int(2));
}

#[test]
fn for_array_underscore_index_binder_parses() {
    // Value binder is kept; index binder discarded via `_`.
    let ast = parse_ok(indoc! {"
        for row, _, val in matrix
            val
    "});
    let TopLevel::Stmt(Stmt::ForArray { binders, .. }) = &ast.top_level[0] else {
        panic!("Expected ForArray.");
    };
    assert_eq!(binders.len(), 3);
    assert_eq!(ast.names[binders[1].value()], "_");
    assert_eq!(ast.names[binders[2].value()], "val");
}

#[test]
fn for_array_both_index_binders_underscore_parses() {
    // Both index binders discarded — duplicate `_` must not be rejected by the parser.
    let ast = parse_ok(indoc! {"
        for _, _, val in matrix
            val
    "});
    let TopLevel::Stmt(Stmt::ForArray { binders, .. }) = &ast.top_level[0] else {
        panic!("Expected ForArray.");
    };
    assert_eq!(binders.len(), 3);
    assert_eq!(ast.names[binders[0].value()], "_");
    assert_eq!(ast.names[binders[1].value()], "_");
}

// --- string & f-string literals ------------------------------------------------------

fn str_content<'ast>(ast: &'ast ProgramAst) -> &'ast str {
    match ast.node(root(ast)) {
        Node::Str(str_id) => ast.string_literal(*str_id),
        other => panic!("Expected a Str node, got {other:?}."),
    }
}

fn fstr_segments<'ast>(ast: &'ast ProgramAst) -> &'ast [FStrSegment] {
    match ast.node(root(ast)) {
        Node::FStr { segments } => segments,
        other => panic!("Expected an FStr node, got {other:?}."),
    }
}

#[test]
fn string_literal_both_quotes() {
    for src in ["'hello'", "\"hello\""] {
        assert_eq!(str_content(&parse_ok(src)), "hello");
    }
}

#[test]
fn empty_string_literal_has_empty_content() {
    assert_eq!(str_content(&parse_ok("''")), "");
}

#[test]
fn string_content_is_verbatim() {
    // Delimiters stripped; everything between is kept exactly — spaces, punctuation, a `#`.
    assert_eq!(str_content(&parse_ok("'a b, 1.  #x'")), "a b, 1.  #x");
}

#[test]
fn opposite_quote_is_content() {
    assert_eq!(str_content(&parse_ok("\"can't\"")), "can't");
}

#[test]
fn string_is_an_assignable_value() {
    let ast = parse_ok("x = 'hi'");
    let TopLevel::Stmt(Stmt::Assign { values, .. }) = ast.top_level.last().unwrap() else {
        panic!("Expected an assignment.");
    };
    assert!(matches!(ast.node(values[0]), Node::Str(_)));
}

#[test]
fn distinct_literals_get_distinct_ids() {
    let ast = parse_ok(indoc! {"
        'a'
        'bb'
    "});
    let ids: Vec<StrId> = ast
        .top_level
        .iter()
        .filter_map(|item| match item {
            TopLevel::Stmt(Stmt::Expr(expr_id)) => match ast.node(*expr_id) {
                Node::Str(str_id) => Some(*str_id),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(ast.string_literal(ids[0]), "a");
    assert_eq!(ast.string_literal(ids[1]), "bb");
}

#[test]
fn member_access_on_string_literal() {
    // `.len` postfix is reused unchanged: a Member over a Str object.
    let ast = parse_ok("'hi'.len");
    let Node::Member { object, .. } = ast.node(root(&ast)) else {
        panic!("Expected a Member node.");
    };
    assert!(matches!(ast.node(*object), Node::Str(_)));
}

#[test]
fn function_can_return_str() {
    let ast = parse_ok("greet(): str is 'hi'");
    assert_eq!(func(&ast, 0).return_type, PinpType::Str);
}

#[test]
fn bare_f_is_a_variable() {
    let ast = parse_ok("f");
    assert!(matches!(ast.node(root(&ast)), Node::Var(_)));
}

#[test]
fn fstring_literal_only() {
    let ast = parse_ok("f'hello'");
    let segments = fstr_segments(&ast);
    assert_eq!(segments.len(), 1);
    let FStrSegment::Literal(str_id) = segments[0] else {
        panic!("Expected a literal segment.");
    };
    assert_eq!(ast.string_literal(str_id), "hello");
}

#[test]
fn fstring_empty_has_no_segments() {
    assert!(fstr_segments(&parse_ok("f''")).is_empty());
}

#[test]
fn fstring_single_local_hole() {
    let ast = parse_ok("f'{x}'");
    let segments = fstr_segments(&ast);
    assert_eq!(segments.len(), 1);
    let FStrSegment::Interp(Place::Local(sym_id)) = segments[0] else {
        panic!("Expected a local interpolation.");
    };
    assert_eq!(ast.names[sym_id.value()], "x");
}

#[test]
fn fstring_global_hole() {
    let ast = parse_ok("f'{::g}'");
    let FStrSegment::Interp(Place::Global(sym_id)) = fstr_segments(&ast)[0] else {
        panic!("Expected a global interpolation.");
    };
    assert_eq!(ast.names[sym_id.value()], "g");
}

#[test]
fn fstring_hole_tolerates_whitespace() {
    // The hole text is re-lexed, so `{ x }` resolves to the same name as `{x}`.
    let ast = parse_ok("f'{ x }'");
    let FStrSegment::Interp(Place::Local(sym_id)) = fstr_segments(&ast)[0] else {
        panic!("Expected a local interpolation.");
    };
    assert_eq!(ast.names[sym_id.value()], "x");
}

#[test]
fn fstring_literals_around_holes() {
    let ast = parse_ok("f'a{x}b{y}c'");
    let segments = fstr_segments(&ast);
    assert_eq!(segments.len(), 5); // "a", x, "b", y, "c"
    let FStrSegment::Literal(mid) = segments[2] else {
        panic!("Expected a literal between the holes.");
    };
    assert_eq!(ast.string_literal(mid), "b");
}

#[test]
fn fstring_adjacent_holes_have_no_empty_literal() {
    let ast = parse_ok("f'{x}{y}'");
    let segments = fstr_segments(&ast);
    assert_eq!(segments.len(), 2);
    assert!(segments.iter().all(|s| matches!(s, FStrSegment::Interp(_))));
}

#[test]
fn fstring_empty_hole_is_error() {
    assert!(parse("f'{}'").is_err());
}

#[test]
fn fstring_unterminated_hole_is_error() {
    assert!(parse("f'{x'").is_err());
}

#[test]
fn fstring_non_name_holes_are_errors() {
    for src in ["f'{1}'", "f'{a b}'", "f'{a+b}'", "f'{::}'", "f'{_}'"] {
        assert!(parse(src).is_err(), "expected `{src}` to be rejected");
    }
}

#[test]
fn fstring_stray_close_brace_is_error() {
    assert!(parse("f'}'").is_err());
}

#[test]
fn fstring_hole_with_comment_is_error() {
    // Re-lexing the hole must not let `#` start a comment: `f'{x#note}'` would otherwise silently
    // interpolate `x` and swallow the rest of the hole.
    for src in ["f'{x#note}'", "f'{ x # note }'", "f'{#}'"] {
        assert!(parse(src).is_err(), "expected `{src}` to be rejected");
    }
}

// --- multiline literals and auto-dedent ----------------------------------------------
//
// A literal may span physical lines, and its continuation lines are auto-dedented so the literal
// can be indented to match the code around it without that indentation leaking into the value.
// The first line is exempt: it begins right after the opening quote and carries no indent of its
// own.

#[test]
fn single_line_content_is_never_dedented() {
    // With no newline there are no continuation lines, so leading spaces are content.
    assert_eq!(str_content(&parse_ok("'   padded'")), "   padded");
    assert_eq!(str_content(&parse_ok("'  a  b  '")), "  a  b  ");
}

#[test]
fn continuation_lines_lose_the_common_indent() {
    let ast = parse_ok(indoc! {"
        x = 'first
             second
             third'
        x
    "});
    let Some(TopLevel::Stmt(Stmt::Assign { values, .. })) = ast.top_level.first() else {
        panic!("Expected an assignment.");
    };
    let Node::Str(str_id) = ast.node(values[0]) else {
        panic!("Expected a Str node.");
    };
    assert_eq!(ast.string_literal(*str_id), "first\nsecond\nthird");
}

#[test]
fn the_common_indent_is_the_shallowest_continuation_line() {
    // Indentation beyond the shared prefix is content: only what every continuation line has in
    // common comes off.
    assert_eq!(
        str_content(&parse_ok("'first\n    second\n        third'")),
        "first\nsecond\n    third"
    );
    assert_eq!(
        str_content(&parse_ok("'first\n        second\n    third'")),
        "first\n    second\nthird"
    );
}

#[test]
fn the_first_line_keeps_its_own_spacing() {
    // The first line's leading spaces sit right after the opening quote and are deliberate.
    assert_eq!(
        str_content(&parse_ok("'   first\n   second'")),
        "   first\nsecond"
    );
}

#[test]
fn blank_lines_do_not_constrain_the_common_indent() {
    // An empty line and a whitespace-only line say nothing about the intended indent; without this
    // exemption a single blank line would defeat dedenting entirely.
    assert_eq!(
        str_content(&parse_ok("'first\n\n    second'")),
        "first\n\nsecond"
    );
    assert_eq!(
        str_content(&parse_ok("'first\n  \n    second'")),
        "first\n\nsecond",
        "a whitespace-only line loses its spaces rather than keeping a stray prefix"
    );
}

#[test]
fn a_trailing_newline_inside_a_literal_is_kept() {
    // The literal's own content ends where the closing quote is; an empty final line is real.
    assert_eq!(str_content(&parse_ok("'first\n    '")), "first\n");
    assert_eq!(str_content(&parse_ok("'first\n'")), "first\n");
}

#[test]
fn a_line_with_no_indent_disables_dedenting() {
    // Nothing is shared, so nothing comes off.
    assert_eq!(
        str_content(&parse_ok("'first\nsecond\n    third'")),
        "first\nsecond\n    third"
    );
}

#[test]
fn tabs_are_not_spaces_and_are_left_alone() {
    // Dedenting counts spaces only (pinp's own layout is space-based), so a tab-led continuation
    // line shares no prefix and the literal keeps every byte.
    assert_eq!(
        str_content(&parse_ok("'first\n\tsecond'")),
        "first\n\tsecond"
    );
    assert_eq!(
        str_content(&parse_ok("'first\n    \tsecond\n    \tthird'")),
        "first\n\tsecond\n\tthird",
        "the shared spaces still come off; the tabs after them stay"
    );
}

#[test]
fn crlf_inside_a_literal_is_normalised() {
    // A Windows checkout must not put stray `\r`s into string values.
    assert_eq!(
        str_content(&parse_ok("'first\r\n     second'")),
        "first\nsecond"
    );
    // And the `\r` of a CRLF pair is the only one that goes; a lone `\r` is ordinary content.
    assert_eq!(str_content(&parse_ok("'a\rb'")), "a\rb");
}

#[test]
fn a_multiline_fstring_dedents_before_splitting() {
    // Dedent applies to the whole inter-delimiter content, so a hole sitting mid-line is untouched
    // and the literal runs around it come out consistently.
    let ast = parse_ok("f'first {x}\n     second {y} tail'");
    let segments = fstr_segments(&ast);
    let literals: Vec<&str> = segments
        .iter()
        .filter_map(|segment| match segment {
            FStrSegment::Literal(str_id) => Some(ast.string_literal(*str_id)),
            FStrSegment::Interp(_) => None,
        })
        .collect();
    assert_eq!(literals, vec!["first ", "\nsecond ", " tail"]);
    assert_eq!(
        segments
            .iter()
            .filter(|segment| matches!(segment, FStrSegment::Interp(_)))
            .count(),
        2
    );
}

#[test]
fn a_hole_may_not_span_lines() {
    // A newline inside `{…}` cannot be part of a name, so the hole is not a name.
    assert!(parse("f'{a\nb}'").is_err());
}

// --- source spans --------------------------------------------------------------------
//
// Every expression node records the source text it was parsed from; a composite node covers its
// full extent (`left.start .. right.end`), not just its operator. Assignment targets take their
// span from the expression they were parsed as, so they come along for free.

#[test]
fn variable_reads_carry_their_span() {
    let src = "abc + xy";
    let ast = parse_ok(src);
    let spans: Vec<&str> = ast
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| matches!(node, Node::Var(_)))
        .map(|(index, _)| ast.spans[index].text(src))
        .collect();
    assert_eq!(spans, vec!["abc", "xy"]);
}

#[test]
fn a_global_span_covers_the_marker() {
    // `::g` is how the binding is written, so that is what a diagnostic should underline.
    let src = "g = 1\nf(): int is ::g";
    let ast = parse_ok(src);
    let span = ast
        .nodes
        .iter()
        .position(|node| matches!(node, Node::Global(_)))
        .map(|index| ast.spans[index])
        .expect("a global read");
    assert_eq!(span.text(src), "::g");
}

#[test]
fn assignment_targets_carry_spans() {
    let src = "alpha, beta = 1, 2";
    let ast = parse_ok(src);
    let TopLevel::Stmt(Stmt::Assign { target_spans, .. }) = ast.top_level.last().unwrap() else {
        panic!("Expected an assignment.");
    };
    let texts: Vec<&str> = target_spans[0].iter().map(|span| span.text(src)).collect();
    assert_eq!(texts, vec!["alpha", "beta"]);
}

#[test]
fn chained_assignment_records_a_span_per_group() {
    let src = "a = b = 1";
    let ast = parse_ok(src);
    let TopLevel::Stmt(Stmt::Assign {
        target_lists,
        target_spans,
        ..
    }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected an assignment.");
    };
    assert_eq!(target_spans.len(), target_lists.len());
    assert_eq!(target_spans[0][0].text(src), "a");
    assert_eq!(target_spans[1][0].text(src), "b");
}

#[test]
fn compound_assignment_keeps_the_target_span() {
    // `s += 1` desugars to `s = s + 1`; the name is written once, so both the target and the
    // synthetic read point at it.
    let src = "s = 1\ns += 2";
    let ast = parse_ok(src);
    let TopLevel::Stmt(Stmt::Assign { target_spans, .. }) = ast.top_level.last().unwrap() else {
        panic!("Expected an assignment.");
    };
    assert_eq!(target_spans[0][0].text(src), "s");
    assert_eq!(
        target_spans[0][0],
        Span::new(6, 7),
        "the second `s`, not the first"
    );
}

#[test]
fn a_plain_2d_element_assignment_records_its_target_span() {
    // The one indexed-assign construction path the shape tests above do not reach.
    let src = "m = [[1, 2], [3, 4]]\nm[0, 1] = 5";
    let ast = parse_ok(src);
    let TopLevel::Stmt(Stmt::IndexedAssign2D { target_span, .. }) = ast.top_level.last().unwrap()
    else {
        panic!("Expected IndexedAssign2D.");
    };
    assert_eq!(target_span.text(src), "m");
    assert_eq!(
        *target_span,
        Span::new(21, 22),
        "the second `m`, not the first"
    );
}

#[test]
fn a_function_records_the_span_of_its_name() {
    let src = "answer(): int is 42";
    let ast = parse_ok(src);
    let TopLevel::Func(func) = ast.top_level.last().unwrap() else {
        panic!("Expected a function.");
    };
    assert_eq!(func.name_span.text(src), "answer");
}

#[test]
fn every_expression_node_carries_a_span() {
    // 0015 filled the arena only for `Var`/`Global`; 0016 fills it for every node, which is what
    // lets a sema error point at the expression that failed rather than at nothing.
    let src = "41 + 1";
    let ast = parse_ok(src);
    for (index, node) in ast.nodes.iter().enumerate() {
        assert!(
            !ast.spans[index].is_unknown(),
            "node {index} ({node:?}) has no span"
        );
    }
    let literal = ast
        .nodes
        .iter()
        .position(|node| matches!(node, Node::Int(41)))
        .expect("the literal");
    assert_eq!(ast.spans[literal].text(src), "41");
}

#[test]
fn a_composite_node_covers_both_its_operands() {
    // A binary operator spans the whole expression, not just the operator: what a reader needs to
    // see is the two operands that failed to combine.
    let src = "41 + 1";
    let ast = parse_ok(src);
    let binary = ast
        .nodes
        .iter()
        .position(|node| matches!(node, Node::Bin { .. }))
        .expect("the operator");
    assert_eq!(ast.spans[binary].text(src), "41 + 1");
}

#[test]
fn a_for_loop_records_its_binder_span() {
    let src = "t = 0\nfor idx in 1..3\n    t += idx\nt";
    let ast = parse_ok(src);
    let TopLevel::Stmt(Stmt::For { var_span, .. }) = &ast.top_level[1] else {
        panic!("Expected a for loop.");
    };
    assert_eq!(var_span.text(src), "idx");
}

#[test]
fn a_multi_binder_for_records_each_binder_span() {
    let src = "m = [1, 2; 3, 4]\nt = 0\nfor row, _, value in m\n    t += value\nt";
    let ast = parse_ok(src);
    let TopLevel::Stmt(Stmt::ForArray {
        binders,
        binder_spans,
        ..
    }) = &ast.top_level[2]
    else {
        panic!("Expected a multi-binder for loop.");
    };
    assert_eq!(binder_spans.len(), binders.len());
    let texts: Vec<&str> = binder_spans.iter().map(|span| span.text(src)).collect();
    assert_eq!(texts, ["row", "_", "value"]);
}

#[test]
fn a_comprehension_records_its_variable_span_without_the_annotation() {
    for (src, expected) in [
        ("[x * 2 for x in 0..3]", "x"),
        ("[y for y: float in 0..3]", "y"),
    ] {
        let ast = parse_ok(src);
        let var_span = ast
            .nodes
            .iter()
            .find_map(|node| match node {
                Node::Comprehension { var_span, .. } => Some(*var_span),
                _ => None,
            })
            .expect("a comprehension");
        assert_eq!(var_span.text(src), expected, "in {src}");
    }
}

// --- a block construct ends its statement ------------------------------------------------

#[test]
fn consecutive_block_ifs_are_separate_statements() {
    for (src, statements) in [
        (
            indoc! {"
                if a > 0
                    b = 1
                if a > 1
                    b = 2
            "},
            2,
        ),
        (
            indoc! {"
                if a > 0
                    b = 1
                elif a < 0
                    b = 3
                if a > 1
                    b = 2
                else
                    b = 4
            "},
            2,
        ),
        (
            indoc! {"
                if a > 0
                    b = 1
                if a > 1
                    b = 2
                if a > 2
                    b = 3
            "},
            3,
        ),
    ] {
        let ast = parse_ok(src);
        assert_eq!(ast.top_level.len(), statements, "in:\n{src}");
        for item in &ast.top_level {
            let TopLevel::Stmt(Stmt::Expr(if_id)) = item else {
                panic!("Expected an if statement, got {item:?}.");
            };
            let Node::If { arms, .. } = ast.node(*if_id) else {
                panic!("Expected an if.");
            };
            assert_eq!(
                arms[0].body.stmts.len(),
                1,
                "a block if, not a ternary, in:\n{src}"
            );
        }
    }
}

#[test]
fn consecutive_block_ifs_in_a_function_body_are_separate_statements() {
    let ast = parse_ok(indoc! {"
        f(n: int): int is
            m = 0
            if n < 0
                m = 1
            if n == 0
                m = 2
            m
    "});
    let body = &func(&ast, 0).body;
    assert_eq!(body.stmts.len(), 3);
    assert!(body.result.is_some());
}

#[test]
fn a_line_after_a_block_if_starts_a_new_statement() {
    // Neither a leading `-` nor a leading `[` continues the `if` above as an operator.
    for src in [
        indoc! {"
            if a > 0
                b = 1
            -1
        "},
        indoc! {"
            if a > 0
                b = 1
            [1, 2]
        "},
        indoc! {"
            if a > 0
                b = 1
            else
                b = 2
            -1
        "},
    ] {
        let ast = parse_ok(src);
        assert_eq!(ast.top_level.len(), 2, "in:\n{src}");
    }
}

#[test]
fn a_wrapped_ternary_still_continues_onto_its_else_line() {
    let ast = parse_ok(indoc! {"
        fu = 42 + 142 if a > 42
             else 42
    "});
    assert_eq!(ast.top_level.len(), 1);
}

// --- return (0018) -----------------------------------------------------------------------

/// The statements of the first function's body, then its trailing result.
fn body_of<'ast>(ast: &'ast ProgramAst, index: usize) -> &'ast Block {
    &func(ast, index).body
}

/// Every `return` in `stmts`, at any depth, as `(value, span)`.
fn returns_in(stmts: &[Stmt]) -> Vec<(Option<ExprId>, Span)> {
    let mut found = Vec::new();
    for stmt in stmts {
        match stmt {
            Stmt::Return { value, span } => found.push((*value, *span)),
            Stmt::While { body, .. }
            | Stmt::Loop { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForArray { body, .. } => found.extend(returns_in(&body.stmts)),
            _ => {}
        }
    }
    found
}

#[test]
fn return_with_a_value_records_it_and_spans_the_whole_statement() {
    let src = indoc! {"
        f(n: int): int is
            return n + 1
    "};
    let ast = parse_ok(src);
    let body = body_of(&ast, 0);
    let [Stmt::Return { value, span }] = body.stmts.as_slice() else {
        panic!("Expected one return statement, got {:?}.", body.stmts);
    };
    assert!(matches!(
        ast.node(value.unwrap()),
        Node::Bin { op: BinOp::Add, .. }
    ));
    assert_eq!(span.text(src), "return n + 1");
    assert!(
        body.result.is_none(),
        "a return is a statement, not the result"
    );
}

#[test]
fn a_bare_return_ends_at_the_line_end_a_dedent_or_the_end_of_input() {
    let at_line_end = indoc! {"
        f() is
            return
    "};
    let at_end_of_input = at_line_end.trim_end();
    let before_a_comment = indoc! {"
        f() is
            return # done
    "};
    for src in [at_line_end, at_end_of_input, before_a_comment] {
        let ast = parse_ok(src);
        let [(value, span)] = returns_in(&body_of(&ast, 0).stmts)[..] else {
            panic!("Expected one return in {src:?}.");
        };
        assert_eq!(value, None, "a bare return in {src:?}");
        assert_eq!(span.text(src), "return", "in {src:?}");
    }
}

#[test]
fn a_bare_return_ends_at_a_dedent() {
    let ast = parse_ok(indoc! {"
        f() is
            if true
                return
            ::g = 1
    "});
    let Stmt::Expr(if_id) = body_of(&ast, 0).stmts[0] else {
        panic!("Expected an if statement.");
    };
    let Node::If { arms, .. } = ast.node(if_id) else {
        panic!("Expected an if.");
    };
    assert!(matches!(
        arms[0].body.stmts[..],
        [Stmt::Return { value: None, .. }]
    ));
    assert_eq!(
        body_of(&ast, 0).stmts.len(),
        2,
        "the assignment follows the if"
    );
}

#[test]
fn a_return_value_may_be_a_ternary() {
    let ast = parse_ok(indoc! {"
        f(c: bool): int is
            return 1 if c else 2
    "});
    let [
        Stmt::Return {
            value: Some(value), ..
        },
    ] = body_of(&ast, 0).stmts.as_slice()
    else {
        panic!("Expected a return with a value.");
    };
    assert!(matches!(ast.node(*value), Node::If { .. }));
}

#[test]
fn return_parses_inside_every_kind_of_body() {
    for src in [
        indoc! {"
            f(n: int): int is
                if n > 0
                    return 1
                elif n < 0
                    return 2
                else
                    return 3
        "},
        indoc! {"
            f(n: int): int is
                while n > 0
                    return 1
                0
        "},
        indoc! {"
            f(n: int): int is
                loop
                    return 1
                while n > 0
                0
        "},
        indoc! {"
            f(n: int): int is
                loop
                    return 1
                until n > 0
                0
        "},
        indoc! {"
            f(n: int): int is
                for i in 1..n
                    return i
                0
        "},
        indoc! {"
            f(n: int): int is
                for i, v in [1, 2]
                    return v
                0
        "},
        indoc! {"
            f(n: int): int is
                if n > 0
                    while n > 0
                        for i in 1..n
                            return i
                0
        "},
    ] {
        assert!(parse(src).is_ok(), "in:\n{src}");
    }
}

#[test]
fn return_is_found_inside_loop_bodies() {
    let ast = parse_ok(indoc! {"
        f(n: int): int is
            while n > 0
                for i in 1..n
                    return i
            0
    "});
    assert_eq!(returns_in(&body_of(&ast, 0).stmts).len(), 1);
}

#[test]
fn a_function_body_may_end_in_a_return_a_loop_or_an_assignment() {
    // Whether every path yields a value is sema's question now; the parser only records shape.
    for src in [
        indoc! {"
            f(n: int): int is
                return n
        "},
        indoc! {"
            f(n: int): int is
                while n > 0
                    return n
        "},
        indoc! {"
            f(n: int): int is
                m = n
        "},
        indoc! {"
            f(n: int) is
                ::g = n
        "},
    ] {
        let ast = parse_ok(src);
        assert!(body_of(&ast, 0).result.is_none(), "in {src:?}");
    }
}

#[test]
fn statements_after_a_return_still_parse() {
    let ast = parse_ok(indoc! {"
        f(n: int): int is
            return n
            m = n + 1
            m
    "});
    let body = body_of(&ast, 0);
    assert!(matches!(body.stmts[0], Stmt::Return { .. }));
    assert_eq!(body.stmts.len(), 2);
    assert!(body.result.is_some());
}

#[test]
fn return_at_the_top_level_parses_and_is_left_to_sema() {
    let ast = parse_ok("return 1");
    assert!(matches!(
        ast.top_level[0],
        TopLevel::Stmt(Stmt::Return { value: Some(_), .. })
    ));
}

#[test]
fn return_cannot_be_used_as_a_value() {
    for src in [
        "f(): int is return 1",
        indoc! {"
            f(): int is
                x = return 1
                x
        "},
        indoc! {"
            f(): int is
                1 + return 2
        "},
        indoc! {"
            f(): int is
                return return 1
        "},
        indoc! {"
            f(c: bool): int is
                1 if c else return 2
        "},
        indoc! {"
            f(c: bool): int is
                return 1 if c else return 2
        "},
        indoc! {"
            g(n: int): int is n
            f(): int is
                g(return 1)
        "},
        indoc! {"
            f(): int is
                (return 1)
        "},
        indoc! {"
            f(): int is
                [return 1]
        "},
        indoc! {"
            f() is
                x = -return
        "},
    ] {
        let kind = parse_error(src);
        assert_eq!(
            kind,
            ParseErrorKind::Coded(
                DiagnosticCode::ReturnAsValue,
                "Return cannot be used as a value.".into()
            ),
            "in {src:?}"
        );
        assert_eq!(kind.code(), Some(DiagnosticCode::ReturnAsValue));
    }
}

#[test]
fn return_takes_one_value() {
    assert!(matches!(
        parse_error(indoc! {"
            f(): int is
                return 1, 2
        "}),
        ParseErrorKind::Unexpected(_)
    ));
}

#[test]
fn return_is_not_an_assignment_target() {
    assert!(
        parse(indoc! {"
            f() is
                return = 1
        "})
        .is_err()
    );
}

// --- break, continue, and loop labels (0019) -----------------------------------------------

/// The loop statement `stmt`'s label, by name and source text.
fn label_of<'src>(
    ast: &ProgramAst<'src>,
    src: &'src str,
    stmt: &Stmt,
) -> Option<(&'src str, &'src str)> {
    let label = match stmt {
        Stmt::While { label, .. }
        | Stmt::Loop { label, .. }
        | Stmt::For { label, .. }
        | Stmt::ForArray { label, .. } => label,
        other => panic!("Not a loop: {other:?}."),
    };
    label.map(|label| (ast.names[label.name.value()], label.span.text(src)))
}

/// Every `break`/`continue` in `block`, at any depth, as `(keyword, label name, statement text)`.
fn loop_exits_in<'src>(
    ast: &ProgramAst<'src>,
    src: &'src str,
    block: &Block,
) -> Vec<(&'static str, Option<&'src str>, &'src str)> {
    let mut found = Vec::new();
    let in_expr = |found: &mut Vec<_>, expr_id: ExprId| {
        if let Node::If { arms, else_block } = ast.node(expr_id) {
            for arm in arms {
                found.extend(loop_exits_in(ast, src, &arm.body));
            }
            if let Some(else_block) = else_block {
                found.extend(loop_exits_in(ast, src, else_block));
            }
        }
    };
    for stmt in &block.stmts {
        match stmt {
            Stmt::Break { label, span } | Stmt::Continue { label, span } => {
                let keyword = match stmt {
                    Stmt::Break { .. } => "break",
                    _ => "continue",
                };
                let name = label.map(|label| ast.names[label.name.value()]);
                found.push((keyword, name, span.text(src)));
            }
            Stmt::While { body, .. }
            | Stmt::Loop { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForArray { body, .. } => found.extend(loop_exits_in(ast, src, body)),
            Stmt::Expr(expr_id) => in_expr(&mut found, *expr_id),
            _ => {}
        }
    }
    if let Some(result) = block.result {
        in_expr(&mut found, result);
    }
    found
}

/// The top-level statements of `ast`, in order.
fn top_statements<'ast>(ast: &'ast ProgramAst) -> Vec<&'ast Stmt> {
    ast.top_level
        .iter()
        .filter_map(|element| match element {
            TopLevel::Stmt(stmt) => Some(stmt),
            TopLevel::Func(_) => None,
        })
        .collect()
}

#[test]
fn every_loop_kind_takes_a_trailing_label() {
    for (src, name) in [
        (
            indoc! {"
                while true @spin
                    break
            "},
            "spin",
        ),
        (
            indoc! {"
                loop @retry
                    break
                until true
            "},
            "retry",
        ),
        (
            indoc! {"
                loop @again
                    break
                while false
            "},
            "again",
        ),
        (
            indoc! {"
                for i in 1..3 @rows
                    break
            "},
            "rows",
        ),
        (
            indoc! {"
                for i, v in [1, 2] @items
                    break
            "},
            "items",
        ),
        (
            indoc! {"
                for r, c, v in [1, 2; 3, 4] @cells
                    break
            "},
            "cells",
        ),
    ] {
        let ast = parse_ok(src);
        let label = label_of(&ast, src, top_statements(&ast)[0]);
        assert_eq!(label, Some((name, &*format!("@{name}"))), "in:\n{src}");
    }
}

#[test]
fn an_unlabelled_loop_has_no_label() {
    let src = indoc! {"
        for i in 1..3
            i
    "};
    let ast = parse_ok(src);
    assert_eq!(label_of(&ast, src, top_statements(&ast)[0]), None);
}

#[test]
fn a_label_ends_the_header_expression() {
    // `n @rows` — a label is no operand, so the range stops at `n`.
    let src = indoc! {"
        n = 3
        for i in 1..n @rows
            i
    "};
    let ast = parse_ok(src);
    let Stmt::For { source, .. } = top_statements(&ast)[1] else {
        panic!("Expected a for.");
    };
    assert_eq!(ast.span_of(*source).text(src), "1..n");
    for src in [
        indoc! {"
            for i in 1..<10:2 @rows
                i
        "},
        indoc! {"
            c = true
            while c and not c @spin
                c = false
        "},
        indoc! {"
            for v in [1, 2][0..1] @items
                v
        "},
        indoc! {"
            c = true
            for v in [1] if c else [2] @items
                v
        "},
    ] {
        let ast = parse_ok(src);
        let loop_stmt = *top_statements(&ast).last().unwrap();
        assert!(label_of(&ast, src, loop_stmt).is_some(), "in:\n{src}");
    }
}

#[test]
fn break_and_continue_parse_with_and_without_a_label_in_every_loop_kind() {
    let src = indoc! {"
        for i in 1..3 @outer
            while true
                break
            loop
                continue
            until true
            for j in 1..3
                if j == 2
                    break @outer
                else
                    continue @outer
            for k, v in [1]
                continue
    "};
    let ast = parse_ok(src);
    let Stmt::For { body, .. } = top_statements(&ast)[0] else {
        panic!("Expected a for.");
    };
    assert_eq!(
        loop_exits_in(&ast, src, body),
        [
            ("break", None, "break"),
            ("continue", None, "continue"),
            ("break", Some("outer"), "break @outer"),
            ("continue", Some("outer"), "continue @outer"),
            ("continue", None, "continue"),
        ]
    );
}

#[test]
fn break_and_continue_end_at_a_line_end_a_dedent_a_comment_or_the_end_of_input() {
    let at_end_of_input = indoc! {"
        while true
            break
    "}
    .trim_end();
    for src in [
        at_end_of_input,
        indoc! {"
            while true
                break # done
        "},
        indoc! {"
            while true
                if true
                    continue
                break
        "},
    ] {
        let ast = parse_ok(src);
        let Stmt::While { body, .. } = top_statements(&ast)[0] else {
            panic!("Expected a while.");
        };
        assert!(!loop_exits_in(&ast, src, body).is_empty(), "in {src:?}");
    }
}

#[test]
fn statements_after_break_or_continue_still_parse() {
    let src = indoc! {"
        while true
            break
            x = 1
            continue
            y = 2
    "};
    let ast = parse_ok(src);
    let Stmt::While { body, .. } = top_statements(&ast)[0] else {
        panic!("Expected a while.");
    };
    assert_eq!(body.stmts.len(), 4);
}

#[test]
fn break_and_continue_outside_a_loop_parse_and_are_left_to_sema() {
    for src in [
        "break",
        "continue @rows",
        indoc! {"
            f() is
                break
        "},
    ] {
        assert!(parse(src).is_ok(), "in {src:?}");
    }
}

#[test]
fn break_and_continue_cannot_be_used_as_values() {
    for (keyword, code, message) in [
        (
            "break",
            DiagnosticCode::BreakAsValue,
            "Break cannot be used as a value.",
        ),
        (
            "continue",
            DiagnosticCode::ContinueAsValue,
            "Continue cannot be used as a value.",
        ),
    ] {
        for template in [
            "f(): int is KEYWORD",
            indoc! {"
                while true
                    x = KEYWORD
            "},
            indoc! {"
                while true
                    1 + KEYWORD
            "},
            indoc! {"
                while true
                    x = 1 if true else KEYWORD
            "},
            indoc! {"
                g(n: int): int is n
                while true
                    g(KEYWORD)
            "},
            indoc! {"
                while true
                    [KEYWORD]
            "},
            indoc! {"
                while true
                    (KEYWORD @rows)
            "},
            indoc! {"
                f(): int is
                    while true
                        return KEYWORD
                    0
            "},
            indoc! {"
                while true
                    x = -KEYWORD
            "},
        ] {
            let src = template.replace("KEYWORD", keyword);
            let kind = parse_error(&src);
            assert_eq!(
                kind,
                ParseErrorKind::Coded(code, message.into()),
                "in:\n{src}"
            );
            assert_eq!(kind.code(), Some(code));
        }
    }
}

#[test]
fn break_and_continue_take_no_value_and_only_an_at_label() {
    for src in [
        indoc! {"
            while true
                break 1
        "},
        indoc! {"
            while true
                continue rows
        "},
        indoc! {"
            while true @rows
                break @rows @rows
        "},
        indoc! {"
            while true @rows
                break @rows + 1
        "},
    ] {
        assert!(parse(src).is_err(), "in:\n{src}");
    }
}

#[test]
fn a_label_stands_only_after_a_loop_header_or_break_or_continue() {
    for src in [
        // On an `if`.
        indoc! {"
            if true @branch
                1
        "},
        // After the `until` condition rather than on the `loop` line.
        indoc! {"
            loop
                break
            until true @retry
        "},
        // At the start of a statement.
        indoc! {"
            @rows
            for i in 1..3
                i
        "},
        // In an expression.
        "x = @rows",
        "x = 1 + @rows",
        // Two labels on one header.
        indoc! {"
            for i in 1..3 @rows @cols
                i
        "},
        // A plain name is not a label.
        indoc! {"
            for i in 1..3 rows
                i
        "},
        // On the line below the header.
        indoc! {"
            for i in 1..3
                @rows
        "},
        // On a function header.
        indoc! {"
            f() is @body
                1
        "},
    ] {
        assert!(parse(src).is_err(), "in:\n{src}");
    }
}

#[test]
fn break_and_continue_are_not_assignment_targets() {
    for src in [
        indoc! {"
            while true
                break = 1
        "},
        indoc! {"
            while true
                continue += 1
        "},
    ] {
        assert!(parse(src).is_err(), "in:\n{src}");
    }
}
