// SPDX-License-Identifier: MIT-0

use super::*;
use crate::diagnostic::DiagnosticCode;
use crate::parser::{ArrayElementType, BinOp, Node, PinpType, ProgramAst, Stmt, TopLevel, parse};
use indoc::indoc;

/// Parse + analyze, returning the typed AST (panicking on any error).
fn analyzed(src: &str) -> ProgramAst<'_> {
    let mut ast = parse(src).expect("source should parse");
    analyze(&mut ast).expect("source should analyze");
    ast
}

/// Parse (expecting success) then analyze, returning the kind of semantic error. Tests assert on
/// the kind rather than the whole error so a span change is not a change to every expectation.
fn sema_error(src: &str) -> SemaErrorKind {
    let mut ast = parse(src).expect("source should parse");
    analyze(&mut ast).expect_err("analysis should fail").kind
}

/// Type of the program's final top-level expression.
fn root_type(src: &str) -> PinpType {
    let ast = analyzed(src);
    match ast.top_level.last().unwrap() {
        TopLevel::Stmt(Stmt::Expr(expr_id)) => ast.type_of(*expr_id),
        TopLevel::Stmt(Stmt::Assign { values, .. }) => ast.type_of(*values.last().unwrap()),
        other => panic!("program does not end in an expression: {other:?}"),
    }
}

// --- type inference ------------------------------------------------------------------

#[test]
fn arithmetic_type_rules() {
    assert_eq!(root_type("2 + 3"), PinpType::Int);
    assert_eq!(root_type("10 / 4"), PinpType::Float);
    assert_eq!(root_type("10 div 4"), PinpType::Int);
    assert_eq!(root_type("7 mod 3"), PinpType::Int);
    assert_eq!(root_type("2 ^ 10"), PinpType::Int);
    assert_eq!(root_type("2.0 ^ 10"), PinpType::Float);
    assert_eq!(root_type("-3.14"), PinpType::Float);
}

// --- ranges, for, membership ---------------------------------------------------------

#[test]
fn range_types_as_range() {
    assert_eq!(root_type("1..10"), PinpType::Range);
    assert_eq!(root_type("1..<10:2"), PinpType::Range);
}

#[test]
fn float_part_is_a_type_error() {
    assert!(matches!(sema_error("1.0..3"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("1..10:2.0"), SemaErrorKind::Type(_)));
}

#[test]
fn literal_ranges_are_validated() {
    for (src, message) in [
        ("1..149:-13", "The range ascends, but the step is negative."),
        ("1..>149:13", "An ascending range must use ..<."),
        ("42..<1:5", "A descending range must use ..>."),
        ("1..10:0", "Range step cannot be zero."),
    ] {
        assert_eq!(
            sema_error(src),
            SemaErrorKind::Type(message.into()),
            "for `{src}`"
        );
    }
}

#[test]
fn zero_step_is_rejected_even_with_variable_bounds() {
    // The bounds are variables, so the direction checks are deferred — but a literal zero step
    // never advances and is invalid regardless.
    assert_eq!(
        sema_error(indoc! {"
                a, b = 1, 10
                a..b:0
            "}),
        SemaErrorKind::Type("Range step cannot be zero.".into())
    );
}

#[test]
fn for_binds_an_int_loop_variable() {
    assert_eq!(
        root_type(indoc! {"
                total = 0
                for idx in 1..3
                    total += idx
                total
            "}),
        PinpType::Int
    );
}

#[test]
fn loop_variable_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
                for idx in 1..3
                    idx = 5
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_over_a_non_range_is_an_error() {
    assert!(matches!(
        sema_error(indoc! {"
                for idx in 5
                    idx
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn membership_types_as_bool() {
    assert_eq!(root_type("3 in 1..9"), PinpType::Bool);
}

#[test]
fn membership_rejects_a_non_int_value() {
    assert!(matches!(sema_error("1.5 in 1..9"), SemaErrorKind::Type(_)));
}

#[test]
fn range_is_not_a_scalar_operand() {
    // A range is not numeric: arithmetic, comparison, and unary minus on one are type errors,
    // not values that reach codegen as scalars.
    assert!(matches!(sema_error("(1..5) + 1"), SemaErrorKind::Type(_)));
    assert!(matches!(
        sema_error(indoc! {"
                r = 1..5
                r == r
            "}),
        SemaErrorKind::Type(_)
    ));
    assert!(matches!(sema_error("-(1..5)"), SemaErrorKind::Type(_)));
}

#[test]
fn int_promotes_to_float() {
    assert_eq!(
        root_type(indoc! {"
                a = 2
                2.0 * a
            "}),
        PinpType::Float
    );
}

#[test]
fn assignment_then_reference() {
    let ast = analyzed(indoc! {"
            a = 2 + 3
            a * a
        "});
    let TopLevel::Stmt(Stmt::Expr(expr_id)) = ast.top_level.last().unwrap() else {
        panic!("expected an expression statement");
    };
    assert!(matches!(
        ast.node(*expr_id),
        Node::Bin { op: BinOp::Mul, .. }
    ));
    assert_eq!(ast.type_of(*expr_id), PinpType::Int);
}

#[test]
fn reassignment_to_incompatible_type_is_error() {
    // Decision (0004): assignment is checked uniformly — re-binding to a non-assignable
    // type is an error, just like a compound assignment. `Float` is not assignable to `Int`.
    assert!(matches!(
        sema_error(indoc! {"
                a = 1
                a = 2.0
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn parallel_assignment_introduces_each_target() {
    // `a` (Int) and `b` (Float) are both defined and usable afterwards.
    assert_eq!(
        root_type(indoc! {"
                a, b = 1, 2.0
                a
            "}),
        PinpType::Int
    );
    assert_eq!(
        root_type(indoc! {"
                a, b = 1, 2.0
                b
            "}),
        PinpType::Float
    );
}

#[test]
fn chained_assignment_types_all_targets_from_value() {
    assert_eq!(
        root_type(indoc! {"
                a = b = 2.0
                a + b
            "}),
        PinpType::Float
    );
}

#[test]
fn parallel_assignment_mutates_existing_targets() {
    // Pre-existing Int `a`,`b`; a swap re-binds both (type-checked), staying Int.
    assert_eq!(
        root_type(indoc! {"
                a = 1
                b = 2
                a, b = b, a
                a
            "}),
        PinpType::Int
    );
}

#[test]
fn parallel_assignment_rejects_void_value() {
    // `noop` is void (its body is an `else`-less `if`, which is Void); binding its result fails.
    assert!(matches!(
        sema_error(indoc! {"
                noop(c: bool) is
                    if c
                        0
                a, b = 1, noop(true)
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn parallel_assignment_type_mismatch_is_error() {
    // `a` is Int; re-binding it to a Float in a parallel assignment is rejected.
    assert!(matches!(
        sema_error(indoc! {"
                a = 1
                a, b = 2.0, 3
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn parallel_assignment_to_unknown_global_is_error() {
    // A `::global` target must already exist, even in a multi-target assignment.
    assert!(matches!(
        sema_error("a, ::g = 1, 2"),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn reassignment_promotes_into_float_slot() {
    // `a` is Float; re-assigning an Int value is fine (Int promotes), and `a` stays Float.
    assert_eq!(
        root_type(indoc! {"
                a = 1.0
                a = 2
                a
            "}),
        PinpType::Float
    );
}

// --- bool, comparisons & logicals ----------------------------------------------------

#[test]
fn bool_literal_and_logicals() {
    assert_eq!(root_type("true"), PinpType::Bool);
    assert_eq!(root_type("true and false"), PinpType::Bool);
    assert_eq!(root_type("true or false xor true"), PinpType::Bool);
    assert_eq!(root_type("not true"), PinpType::Bool);
}

#[test]
fn comparisons_yield_bool() {
    assert_eq!(root_type("1 < 2"), PinpType::Bool);
    assert_eq!(root_type("1.0 >= 2"), PinpType::Bool);
    assert_eq!(root_type("true == false"), PinpType::Bool);
    assert_eq!(root_type("1 < 2 < 3"), PinpType::Bool); // chained
}

#[test]
fn bool_promotes_in_arithmetic() {
    assert_eq!(root_type("true + false"), PinpType::Int); // bool -> int
    assert_eq!(root_type("true + 1"), PinpType::Int);
    assert_eq!(root_type("true + 1.0"), PinpType::Float);
    assert_eq!(root_type("-true"), PinpType::Int); // unary minus promotes bool to int
}

#[test]
fn bool_assignable_to_numeric_slot() {
    // bool flows into an int/float return slot, but not the reverse.
    assert_eq!(
        root_type(indoc! {"
                f(a: bool): int is a
                f(true)
            "}),
        PinpType::Int
    );
    assert!(matches!(
        sema_error("f(a: int): bool is a"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn logical_on_non_bool_is_error() {
    assert!(matches!(sema_error("1 and 2"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("not 1"), SemaErrorKind::Type(_)));
}

#[test]
fn bool_function_signature() {
    assert_eq!(
        root_type(indoc! {"
                fu(a: bool, b: bool): bool is a and b or a xor b
                fu(true, false)
            "}),
        PinpType::Bool
    );
}

// --- control flow --------------------------------------------------------------------

#[test]
fn if_expression_type_is_branch_join() {
    assert_eq!(root_type("1 if true else 2"), PinpType::Int);
    assert_eq!(root_type("1 if true else 2.0"), PinpType::Float); // join(Int, Float)
    assert_eq!(root_type("true if false else false"), PinpType::Bool);
}

#[test]
fn condition_must_be_bool() {
    assert!(matches!(
        sema_error("1 if 5 else 2"),
        SemaErrorKind::Type(_)
    ));
    assert!(matches!(
        sema_error(indoc! {"
                i = 0
                while i
                    i += 1
                i
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn if_without_else_is_void_and_unusable_as_value() {
    assert!(matches!(
        sema_error(indoc! {"
                x = 0
                x = if true
                    1
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn body_local_does_not_escape() {
    // `m` is introduced inside the if-body, so it is not in scope afterwards.
    assert!(matches!(
        sema_error(indoc! {"
                if true
                    m = 1
                m
            "}),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn conditional_update_mutates_outer() {
    // `m` exists before the `if`; assigning it inside mutates that binding, so `m` stays in
    // scope (and Int) afterwards.
    assert_eq!(
        root_type(indoc! {"
                m = 5
                if true
                    m = 7
                m
            "}),
        PinpType::Int
    );
}

#[test]
fn bare_loop_counter_type_checks() {
    assert_eq!(
        root_type(indoc! {"
                i = 0
                while i < 3
                    i += 1
                i
            "}),
        PinpType::Int
    );
}

// --- error cases ---------------------------------------------------------------------

#[test]
fn float_div_is_type_error() {
    assert!(matches!(sema_error("2.0 div 1"), SemaErrorKind::Type(_)));
}

#[test]
fn unassigned_symbol_is_error() {
    assert!(matches!(
        sema_error("x + 1"),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn call_typechecks() {
    assert_eq!(
        root_type(indoc! {"
                sq(x: int): int is x*x
                sq(5)
            "}),
        PinpType::Int
    );
}

#[test]
fn call_arg_promotes_int_to_float() {
    assert_eq!(
        root_type(indoc! {"
                f(x: float): float is x
                f(3)
            "}),
        PinpType::Float
    );
}

#[test]
fn call_arity_mismatch_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                sq(x: int): int is x*x
                sq(1, 2)
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn call_arg_type_mismatch_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                sq(x: int): int is x*x
                sq(1.5)
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn a_call_may_come_before_the_definition() {
    // Was `call_before_definition_is_error` until 0022: phase 1 records every signature first.
    assert_eq!(
        root_type(indoc! {"
                x = foo(1)
                foo(x: int): int is x
                x
            "}),
        PinpType::Int
    );
}

#[test]
fn a_call_to_a_function_defined_nowhere_is_still_an_error() {
    assert!(matches!(
        sema_error(indoc! {"
                foo(1)
                bar(x: int): int is x
            "}),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn bare_name_does_not_see_global() {
    assert!(matches!(
        sema_error(indoc! {"
                g = 10
                f(a: int): int is a + g
            "}),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn compound_assign_local() {
    assert_eq!(
        root_type(indoc! {"
                f(a: int): int is
                    b = a
                    b += 1
                    b
                f(1)
            "}),
        PinpType::Int
    );
}

#[test]
fn compound_div_breaks_int_place() {
    // `b` is Int; `b /= 2` yields Float, not assignable back to Int.
    assert!(matches!(
        sema_error(indoc! {"
                f(a: int): int is
                    b = a
                    b /= 2
                    b
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn void_function_with_value_body_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                f(a: int) is
                    a + 1
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn return_float_to_int_is_error() {
    assert!(matches!(
        sema_error("f(a: float): int is a"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn void_parameter_is_error() {
    // `void` is the no-return marker, not a value type, so it cannot be a parameter.
    assert!(matches!(
        sema_error("f(a: void): int is 1"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn global_access_and_compound_assign() {
    assert_eq!(
        root_type(indoc! {"
                g = 10
                bump(a: int): int is
                    ::g += 1
                    a + ::g
                bump(5)
            "}),
        PinpType::Int
    );
}

// --- arrays: literal type inference --------------------------------------------------

#[test]
fn int_array_literal_type() {
    assert_eq!(
        root_type("[1, 2, 3]"),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn float_array_literal_type() {
    assert_eq!(
        root_type("[1.5, 2.5]"),
        PinpType::Array(ArrayElementType::Float, 2)
    );
}

#[test]
fn bool_array_literal_type() {
    assert_eq!(
        root_type("[true, false, true]"),
        PinpType::Array(ArrayElementType::Bool, 3)
    );
}

#[test]
fn int_bool_elements_join_to_int_array() {
    // bool promotes to int under the join lattice.
    assert_eq!(
        root_type("[1, true, 3]"),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn int_float_elements_join_to_float_array() {
    assert_eq!(
        root_type("[1, 2, 3.5]"),
        PinpType::Array(ArrayElementType::Float, 3)
    );
}

#[test]
fn bool_float_elements_join_to_float_array() {
    // bool → int → float: full three-way promotion in one literal.
    assert_eq!(
        root_type("[true, 2, 3.5]"),
        PinpType::Array(ArrayElementType::Float, 3)
    );
}

#[test]
fn range_element_mixed_with_scalar_is_error() {
    // A Range and an Int have no common type in the join lattice.
    assert!(matches!(sema_error("[1, 1..5]"), SemaErrorKind::Type(_)));
}

#[test]
fn single_element_array_literal_type() {
    assert_eq!(root_type("[42]"), PinpType::Array(ArrayElementType::Int, 1));
}

// --- arrays: index expression --------------------------------------------------------

#[test]
fn index_of_int_array_is_int() {
    assert_eq!(
        root_type(indoc! {"
                a = [1, 2, 3]
                a[0]
            "}),
        PinpType::Int
    );
}

#[test]
fn index_of_float_array_is_float() {
    assert_eq!(
        root_type(indoc! {"
                a = [1.5, 2.5]
                a[0]
            "}),
        PinpType::Float
    );
}

#[test]
fn index_of_bool_array_is_bool() {
    assert_eq!(
        root_type(indoc! {"
                a = [true, false]
                a[0]
            "}),
        PinpType::Bool
    );
}

#[test]
fn index_on_non_array_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                a[0]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn float_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[1.5]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index_on_int_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = 5
            a[0]
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index_on_float_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = 3.14
            a[0]
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index_on_bool_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = true
            a[0]
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn bool_index_is_error() {
    // Only Int is a valid index; Bool is rejected even though it is int_like.
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                a[true]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn double_index_on_scalar_result_is_error() {
    // a[0] is Int; indexing an Int is not valid.
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[0][1]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index_of_comprehension_result_is_element_type() {
    // The comprehension type is Array(Int, 5); indexing it yields Int.
    assert_eq!(root_type("[x for x in 1..5][2]"), PinpType::Int);
}

// --- arrays: member access -----------------------------------------------------------

#[test]
fn len_of_int_array_is_int() {
    assert_eq!(
        root_type(indoc! {"
                a = [1, 2, 3]
                a.len
            "}),
        PinpType::Int
    );
}

#[test]
fn len_of_float_array_is_int() {
    assert_eq!(
        root_type(indoc! {"
                a = [1.0, 2.0, 3.0, 4.0]
                a.len
            "}),
        PinpType::Int
    );
}

#[test]
fn member_on_int_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                a.len
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn member_on_float_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 3.14
                a.len
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn unknown_member_name_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a.foo
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn len_usable_as_range_bound() {
    // a.len is Int, so it can appear as a range bound (variable bound, runtime-evaluated).
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30]
                0..<a.len
            "}),
        PinpType::Range
    );
}

// --- arrays: comprehension -----------------------------------------------------------

#[test]
fn comprehension_int_var_type() {
    assert_eq!(
        root_type("[x for x in 1..5]"),
        PinpType::Array(ArrayElementType::Int, 5)
    );
}

#[test]
fn comprehension_float_var_type() {
    assert_eq!(
        root_type("[x for x:float in 1..3]"),
        PinpType::Array(ArrayElementType::Float, 3)
    );
}

#[test]
fn comprehension_element_expr_promotes_to_float() {
    // x is Int; x * 2.0 promotes to Float, so the resulting array is Float.
    assert_eq!(
        root_type("[x * 2.0 for x in 1..3]"),
        PinpType::Array(ArrayElementType::Float, 3)
    );
}

#[test]
fn comprehension_squared_element_stays_int() {
    assert_eq!(
        root_type("[x * x for x in 1..4]"),
        PinpType::Array(ArrayElementType::Int, 4)
    );
}

#[test]
fn comprehension_exclusive_range_count() {
    assert_eq!(
        root_type("[x for x in 0..<10]"),
        PinpType::Array(ArrayElementType::Int, 10)
    );
}

#[test]
fn comprehension_stepped_range_count() {
    assert_eq!(
        root_type("[x for x in 0..9:3]"),
        PinpType::Array(ArrayElementType::Int, 4)
    );
}

#[test]
fn comprehension_bool_var_is_error() {
    assert!(matches!(
        sema_error("[x for x:bool in 1..5]"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn comprehension_source_must_be_range() {
    assert!(matches!(
        sema_error("[x for x in 5]"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn comprehension_variable_bounds_are_rejected() {
    // Non-literal bounds make the array length unknown at compile time.
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                b = 10
                [x for x in a..b]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn comprehension_empty_up_exclusive_range_is_error() {
    let err = sema_error("[x for x in 1..<1]");
    assert!(matches!(&err, SemaErrorKind::Type(msg) if msg.contains("empty")));
}

#[test]
fn comprehension_empty_down_exclusive_range_is_error() {
    let err = sema_error("[x for x in 1..>1]");
    assert!(matches!(&err, SemaErrorKind::Type(msg) if msg.contains("empty")));
}

// A plain empty exclusive range as a `for` source is NOT a sema error — the body just never runs.
#[test]
fn empty_exclusive_range_in_for_loop_is_valid() {
    assert_eq!(
        root_type(indoc! {"
                total = 0
                for x in 1..<1
                    total += x
                total
            "}),
        PinpType::Int
    );
}

// --- arrays: range-init --------------------------------------------------------------

#[test]
fn range_init_inclusive_type() {
    assert_eq!(
        root_type("[1..5]"),
        PinpType::Array(ArrayElementType::Int, 5)
    );
}

#[test]
fn range_init_exclusive_type() {
    assert_eq!(
        root_type("[0..<4]"),
        PinpType::Array(ArrayElementType::Int, 4)
    );
}

#[test]
fn range_init_stepped_type() {
    assert_eq!(
        root_type("[0..10:2]"),
        PinpType::Array(ArrayElementType::Int, 6)
    );
}

#[test]
fn range_init_descending_inclusive_type() {
    assert_eq!(
        root_type("[5..1]"),
        PinpType::Array(ArrayElementType::Int, 5)
    );
}

#[test]
fn range_init_descending_exclusive_type() {
    assert_eq!(
        root_type("[5..>1]"),
        PinpType::Array(ArrayElementType::Int, 4)
    );
}

#[test]
fn range_init_single_element_equal_bounds() {
    // Inclusive range with start == stop yields exactly one element.
    assert_eq!(
        root_type("[3..3]"),
        PinpType::Array(ArrayElementType::Int, 1)
    );
}

#[test]
fn range_init_empty_up_exclusive_is_error() {
    let err = sema_error("[1..<1]");
    assert!(matches!(&err, SemaErrorKind::Type(msg) if msg.contains("empty")));
}

#[test]
fn range_init_empty_down_exclusive_is_error() {
    let err = sema_error("[1..>1]");
    assert!(matches!(&err, SemaErrorKind::Type(msg) if msg.contains("empty")));
}

#[test]
fn range_init_variable_bound_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                [a..10]
            "}),
        SemaErrorKind::Type(_)
    ));
}

// --- arrays: indexed assignment ------------------------------------------------------

#[test]
fn indexed_assign_int_to_float_array_promotes() {
    // Int is assignable to Float, so this must not error.
    analyzed(indoc! {"
            a = [1.0, 2.0, 3.0]
            a[0] = 5
        "});
}

#[test]
fn indexed_assign_float_to_int_array_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[0] = 1.5
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign_bool_to_int_array_is_ok() {
    // bool promotes to int.
    analyzed(indoc! {"
            a = [1, 2, 3]
            a[0] = true
        "});
}

#[test]
fn indexed_assign_to_non_array_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                a[0] = 1
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign_float_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[1.5] = 99
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign_bool_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[true] = 99
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign_to_undeclared_name_is_unknown_symbol() {
    assert!(matches!(
        sema_error("a[0] = 1"),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn indexed_assign_range_value_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[0] = 1..5
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn array_cannot_be_passed_as_scalar_argument() {
    // Functions accept only scalar types; an Array is not assignable to Int.
    assert!(matches!(
        sema_error(indoc! {"
                sq(x: int): int is x * x
                a = [1, 2, 3]
                sq(a)
            "}),
        SemaErrorKind::Type(_)
    ));
}

// --- slices: access ------------------------------------------------------------------

#[test]
fn slice_of_int_array_type() {
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[1..3]
            "}),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn slice_of_float_array_type() {
    assert_eq!(
        root_type(indoc! {"
                a = [1.5, 2.5, 3.5, 4.5]
                a[0..1]
            "}),
        PinpType::Array(ArrayElementType::Float, 2)
    );
}

#[test]
fn slice_of_bool_array_type() {
    assert_eq!(
        root_type(indoc! {"
                a = [true, false, true, false]
                a[0..2]
            "}),
        PinpType::Array(ArrayElementType::Bool, 3)
    );
}

#[test]
fn exclusive_slice_type() {
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[1..<4]
            "}),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn single_element_slice_type() {
    // Inclusive range with start == stop is a one-element slice.
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30]
                a[1..1]
            "}),
        PinpType::Array(ArrayElementType::Int, 1)
    );
}

#[test]
fn slice_spanning_whole_array() {
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30]
                a[0..2]
            "}),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn slice_stop_at_last_valid_index_is_ok() {
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[2..4]
            "}),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn slice_stop_equals_len_inclusive_is_error() {
    // Inclusive stop == len is out of bounds (valid indices are 0..len-1).
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                a[0..3]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn exclusive_slice_stop_equals_len_is_ok() {
    // Exclusive stop == len is valid: up to but not including index len.
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30]
                a[0..<3]
            "}),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn exclusive_slice_stop_exceeds_len_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                a[0..<4]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_negative_start_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                a[-1..1]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_with_step_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[0..4:2]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_with_variable_start_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                n = 1
                a[n..2]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_with_variable_stop_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                n = 2
                a[0..n]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_descending_operator_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[4..>1]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_empty_exclusive_equal_bounds_is_error() {
    // 1..<1 is an empty slice (0 elements) — rejected.
    assert!(matches!(
        sema_error(indoc! {"
                a = [10, 20, 30]
                a[1..<1]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_on_int_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                a[0..1]
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_result_is_indexable() {
    // A slice is an Array; indexing it yields the element type.
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[1..3][0]
            "}),
        PinpType::Int
    );
}

#[test]
fn slice_result_has_len() {
    assert_eq!(
        root_type(indoc! {"
                a = [10, 20, 30, 40, 50]
                a[1..3].len
            "}),
        PinpType::Int
    );
}

// --- slices: assign ------------------------------------------------------------------

#[test]
fn slice_assign_scalar_to_int_array_is_ok() {
    analyzed(indoc! {"
            a = [1, 2, 3, 4, 5]
            a[1..3] = 0
        "});
}

#[test]
fn slice_assign_bool_to_int_array_is_ok() {
    analyzed(indoc! {"
            a = [1, 2, 3, 4, 5]
            a[1..3] = true
        "});
}

#[test]
fn slice_assign_int_to_float_array_promotes() {
    analyzed(indoc! {"
            a = [1.0, 2.0, 3.0, 4.0, 5.0]
            a[1..3] = 0
        "});
}

#[test]
fn slice_assign_float_to_int_array_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3, 4, 5]
                a[1..3] = 1.5
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_assign_with_step_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3, 4, 5]
                a[0..4:2] = 0
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_assign_oob_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                a[0..3] = 0
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_assign_variable_bounds_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3]
                n = 2
                a[0..n] = 0
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_assign_to_non_array_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = 5
                a[0..1] = 0
            "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn slice_assign_negative_start_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
                a = [1, 2, 3, 4, 5]
                a[-1..2] = 0
            "}),
        SemaErrorKind::Type(_)
    ));
}

// --- Matrix type integration (Step 6) -----------------------------------------------
// `join` and `assignable` already operate on `PinpType`'s derived `PartialEq`.
// These tests verify the Matrix cases without requiring MatrixLiteral sema (step 7).

#[test]
fn join_identical_matrix_types() {
    let matrix = PinpType::Matrix(ArrayElementType::Int, 2, 3);
    assert_eq!(join(matrix, matrix), Some(matrix));
}

#[test]
fn join_different_shape_matrices_is_none() {
    let m1 = PinpType::Matrix(ArrayElementType::Int, 2, 2);
    let m2 = PinpType::Matrix(ArrayElementType::Int, 2, 3);
    assert_eq!(join(m1, m2), None);
}

#[test]
fn join_different_element_type_matrices_is_none() {
    // No promotion across element types for matrices — they are distinct types.
    let m_int = PinpType::Matrix(ArrayElementType::Int, 2, 2);
    let m_float = PinpType::Matrix(ArrayElementType::Float, 2, 2);
    assert_eq!(join(m_int, m_float), None);
}

#[test]
fn join_matrix_with_scalar_is_none() {
    let matrix = PinpType::Matrix(ArrayElementType::Int, 2, 2);
    assert_eq!(join(matrix, PinpType::Int), None);
    assert_eq!(join(PinpType::Int, matrix), None);
}

#[test]
fn assignable_same_matrix() {
    let matrix = PinpType::Matrix(ArrayElementType::Float, 3, 3);
    assert!(assignable(matrix, matrix));
}

#[test]
fn assignable_different_shape_matrix_is_false() {
    let m1 = PinpType::Matrix(ArrayElementType::Int, 2, 2);
    let m2 = PinpType::Matrix(ArrayElementType::Int, 3, 3);
    assert!(!assignable(m1, m2));
}

#[test]
fn assignable_matrix_to_scalar_is_false() {
    let matrix = PinpType::Matrix(ArrayElementType::Int, 2, 2);
    assert!(!assignable(matrix, PinpType::Int));
    assert!(!assignable(PinpType::Int, matrix));
    assert!(!assignable(matrix, PinpType::Float));
}

// --- 2D indexing and slicing (Step 8) -----------------------------------------------

// Sets up a 3×4 Int matrix `m` then appends `expr` as the final expression.
fn with_matrix(expr: &str) -> String {
    format!("m = [1, 2, 3, 4; 5, 6, 7, 8; 9, 10, 11, 12]\n{expr}")
}

#[test]
fn index2d_scalar_both_yields_scalar() {
    assert_eq!(root_type(&with_matrix("m[0, 1]")), PinpType::Int);
}

#[test]
fn index2d_float_matrix_yields_float_scalar() {
    assert_eq!(
        root_type(indoc! {"
            m = [1.0, 2.0; 3.0, 4.0]
            m[0, 1]
        "}),
        PinpType::Float
    );
}

#[test]
fn index2d_scalar_row_range_col_yields_array() {
    // m[0..1, 0] — inclusive row slice (2 rows), scalar col → Array(Int, 2)
    assert_eq!(
        root_type(&with_matrix("m[0..1, 0]")),
        PinpType::Array(ArrayElementType::Int, 2)
    );
}

#[test]
fn index2d_scalar_row_range_col_exclusive_yields_array() {
    // m[0..<2, 0] — exclusive row slice (2 rows) → Array(Int, 2)
    assert_eq!(
        root_type(&with_matrix("m[0..<2, 0]")),
        PinpType::Array(ArrayElementType::Int, 2)
    );
}

#[test]
fn index2d_scalar_row_range_col_yields_correct_length() {
    // m[0, 1..3] — row 0, cols 1-3 inclusive (3 elements) → Array(Int, 3)
    assert_eq!(
        root_type(&with_matrix("m[0, 1..3]")),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn index2d_both_range_yields_matrix() {
    // m[0..1, 0..2] — 2 rows × 3 cols → Matrix(Int, 2, 3)
    assert_eq!(
        root_type(&with_matrix("m[0..1, 0..2]")),
        PinpType::Matrix(ArrayElementType::Int, 2, 3)
    );
}

#[test]
fn index2d_full_extent_row_yields_array() {
    // m[:, 0] — all 3 rows, col 0 → Array(Int, 3)
    assert_eq!(
        root_type(&with_matrix("m[:, 0]")),
        PinpType::Array(ArrayElementType::Int, 3)
    );
}

#[test]
fn index2d_full_extent_col_yields_array() {
    // m[0, :] — row 0, all 4 cols → Array(Int, 4)
    assert_eq!(
        root_type(&with_matrix("m[0, :]")),
        PinpType::Array(ArrayElementType::Int, 4)
    );
}

#[test]
fn index2d_both_full_extent_yields_matrix() {
    // m[:, :] — all rows × all cols → Matrix(Int, 3, 4)
    assert_eq!(
        root_type(&with_matrix("m[:, :]")),
        PinpType::Matrix(ArrayElementType::Int, 3, 4)
    );
}

#[test]
fn double_index_on_matrix_scalar_result_is_error() {
    // m[0, 1][0] — result of scalar index is Int, not indexable.
    assert!(matches!(
        sema_error(&with_matrix("m[0, 1][0]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_on_1d_array_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            a[0, 1]
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_row_slice_out_of_bounds_is_error() {
    // m[0..3, 0] — inclusive stop=3 on rows=3 → out of bounds
    assert!(matches!(
        sema_error(&with_matrix("m[0..3, 0]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_col_slice_out_of_bounds_is_error() {
    // m[0, 0..4] — inclusive stop=4 on cols=4 → out of bounds
    assert!(matches!(
        sema_error(&with_matrix("m[0, 0..4]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_variable_slice_bound_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2, 3, 4; 5, 6, 7, 8; 9, 10, 11, 12]
            n = 2
            m[0, n..3]
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_stepped_slice_is_error() {
    assert!(matches!(
        sema_error(&with_matrix("m[0, 0..2:1]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_descending_slice_is_error() {
    assert!(matches!(
        sema_error(&with_matrix("m[0, 2..>0]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_negative_slice_start_is_error() {
    assert!(matches!(
        sema_error(&with_matrix("m[-1..1, 0]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn full_extent_outside_index2d_is_error() {
    // `arr[:]` — FullExtent in a 1D index context is invalid.
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            a[:]
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_empty_exclusive_row_slice_is_error() {
    // m[0..<0, 0] — equal bounds with `..<` produce an empty slice; must be rejected.
    assert!(matches!(
        sema_error(&with_matrix("m[0..<0, 0]")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_empty_exclusive_col_slice_is_error() {
    // m[0, 1..<1] — same rule applied to the column dimension.
    assert!(matches!(
        sema_error(&with_matrix("m[0, 1..<1]")),
        SemaErrorKind::Type(_)
    ));
}

// --- Matrix literal sema (Step 7) ---------------------------------------------------

#[test]
fn matrix_literal_int_type() {
    assert_eq!(
        root_type("[1, 2; 3, 4]"),
        PinpType::Matrix(ArrayElementType::Int, 2, 2)
    );
}

#[test]
fn matrix_literal_float_type() {
    assert_eq!(
        root_type("[1.0, 2.0; 3.0, 4.0]"),
        PinpType::Matrix(ArrayElementType::Float, 2, 2)
    );
}

#[test]
fn matrix_literal_bool_type() {
    assert_eq!(
        root_type("[true, false; false, true]"),
        PinpType::Matrix(ArrayElementType::Bool, 2, 2)
    );
}

#[test]
fn matrix_literal_column_vector() {
    assert_eq!(
        root_type("[1; 2; 3]"),
        PinpType::Matrix(ArrayElementType::Int, 3, 1)
    );
}

#[test]
fn matrix_literal_rectangular() {
    assert_eq!(
        root_type("[1, 2, 3; 4, 5, 6]"),
        PinpType::Matrix(ArrayElementType::Int, 2, 3)
    );
}

#[test]
fn matrix_literal_int_float_promotes_to_float() {
    assert_eq!(
        root_type("[1, 2; 3, 4.0]"),
        PinpType::Matrix(ArrayElementType::Float, 2, 2)
    );
}

#[test]
fn matrix_literal_bool_int_promotes_to_int() {
    assert_eq!(
        root_type("[true, false; 0, 1]"),
        PinpType::Matrix(ArrayElementType::Int, 2, 2)
    );
}

#[test]
fn matrix_literal_jagged_rows_is_error() {
    assert!(matches!(
        sema_error("[1, 2; 3, 4, 5]"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn matrix_literal_short_row_is_error() {
    assert!(matches!(sema_error("[1, 2; 3]"), SemaErrorKind::Type(_)));
}

#[test]
fn matrix_literal_inconsistent_element_types_is_error() {
    // Range is not joinable with Int — the common type cannot be determined.
    assert!(matches!(
        sema_error("[1, 2; 3, 1..5]"),
        SemaErrorKind::Type(_)
    ));
}

// --- Built-in members on Matrix (Step 9) --------------------------------------------

#[test]
fn ndim_of_1d_array_is_int() {
    assert_eq!(
        root_type(indoc! {"
            a = [1, 2, 3]
            a.ndim
        "}),
        PinpType::Int
    );
}

#[test]
fn ndim_of_2d_matrix_is_int() {
    assert_eq!(root_type(&with_matrix("m.ndim")), PinpType::Int);
}

#[test]
fn ndim_on_scalar_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            a = 5
            a.ndim
        "}),
        SemaErrorKind::Type("`.ndim` is not defined on Int.".into())
    );
}

#[test]
fn rows_of_matrix_is_int() {
    assert_eq!(root_type(&with_matrix("m.rows")), PinpType::Int);
}

#[test]
fn cols_of_matrix_is_int() {
    assert_eq!(root_type(&with_matrix("m.cols")), PinpType::Int);
}

#[test]
fn rows_on_1d_array_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            a.rows
        "}),
        SemaErrorKind::Type(".rows is not defined for a 1D array. Use .len.".into())
    );
}

#[test]
fn cols_on_1d_array_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            a.cols
        "}),
        SemaErrorKind::Type(".cols is not defined for a 1D array. Use .len.".into())
    );
}

#[test]
fn len_of_matrix_is_int() {
    // .len on a 3x4 matrix is valid and returns Int.
    assert_eq!(root_type(&with_matrix("m.len")), PinpType::Int);
}

#[test]
fn unknown_member_on_matrix_is_error() {
    assert!(matches!(
        sema_error(&with_matrix("m.foo")),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn rows_on_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = 5
            a.rows
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn cols_on_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = 5
            a.cols
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn ndim_on_range_is_error() {
    assert!(matches!(sema_error("(1..5).ndim"), SemaErrorKind::Type(_)));
}

// --- identity() built-in (Step 10) --------------------------------------------------

#[test]
fn identity_int_yields_square_int_matrix() {
    assert_eq!(
        root_type("identity(3, int)"),
        PinpType::Matrix(ArrayElementType::Int, 3, 3)
    );
}

#[test]
fn identity_float_yields_square_float_matrix() {
    assert_eq!(
        root_type("identity(3, float)"),
        PinpType::Matrix(ArrayElementType::Float, 3, 3)
    );
}

#[test]
fn identity_size_2_is_minimum_valid() {
    assert_eq!(
        root_type("identity(2, int)"),
        PinpType::Matrix(ArrayElementType::Int, 2, 2)
    );
}

#[test]
fn identity_result_has_member_access() {
    // .rows/.cols on the result type work because it is a Matrix.
    assert_eq!(root_type("identity(3, int).rows"), PinpType::Int);
    assert_eq!(root_type("identity(4, float).cols"), PinpType::Int);
}

#[test]
fn identity_size_1_is_error() {
    assert_eq!(
        sema_error("identity(1, int)"),
        SemaErrorKind::Type("identity() size must be a literal integer >= 2.".into())
    );
}

#[test]
fn identity_size_0_is_error() {
    assert_eq!(
        sema_error("identity(0, int)"),
        SemaErrorKind::Type("identity() size must be a literal integer >= 2.".into())
    );
}

#[test]
fn identity_bool_element_type_is_error() {
    assert_eq!(
        sema_error("identity(3, bool)"),
        SemaErrorKind::Type("identity() does not support bool element type.".into())
    );
}

#[test]
fn identity_unknown_type_name_is_error() {
    assert_eq!(
        sema_error("identity(3, complex)"),
        SemaErrorKind::Type("identity() type must be int or float.".into())
    );
}

#[test]
fn identity_non_var_type_arg_is_error() {
    // Second arg must be a type-name identifier, not a literal.
    assert_eq!(
        sema_error("identity(3, 5)"),
        SemaErrorKind::Type("identity() type must be int or float.".into())
    );
}

#[test]
fn identity_wrong_arg_count_one_is_error() {
    assert_eq!(
        sema_error("identity(3)"),
        SemaErrorKind::Type("identity() takes exactly 2 arguments.".into())
    );
}

#[test]
fn identity_wrong_arg_count_zero_is_error() {
    assert_eq!(
        sema_error("identity()"),
        SemaErrorKind::Type("identity() takes exactly 2 arguments.".into())
    );
}

#[test]
fn identity_wrong_arg_count_three_is_error() {
    assert_eq!(
        sema_error("identity(3, int, 1)"),
        SemaErrorKind::Type("identity() takes exactly 2 arguments.".into())
    );
}

#[test]
fn identity_variable_size_is_error() {
    // First arg must be a literal — a variable is not accepted.
    assert_eq!(
        sema_error(indoc! {"
            n = 4
            identity(n, int)
        "}),
        SemaErrorKind::Type("identity() size must be a literal integer >= 2.".into())
    );
}

#[test]
fn identity_assignable_to_matrix_slot() {
    // Result is assignable; re-binding a Matrix slot works when shapes match.
    analyzed(indoc! {"
        m = identity(3, int)
        m = identity(3, int)
    "});
}

#[test]
fn identity_user_defined_conflicts_with_builtin_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            identity(n: int): int is
                n * 2
            identity(3, int)
        "}),
        SemaErrorKind::Type(
            "Cannot define a function named `identity`: conflicts with a built-in.".into()
        )
    );
}

// --- ForArray and extended For (Step 11) --------------------------------------------

// -- Extended Stmt::For (1-binder, array/matrix source) --

#[test]
fn for_range_with_array_len_bound_and_indexed_assign() {
    // `idx` is a range loop variable (Int, read-only). Using it as an index into `ary`
    // is a READ, not an assignment to `idx`, so the loop-var guard must not fire.
    // Note: compound `ary[idx] += 1` is a parse error until step-20 loose ends; use `=`.
    analyzed(indoc! {"
        ary = [1, 2, 3]
        for idx in 0..ary.len
            ary[idx] = ary[idx] + 1
    "});
}

#[test]
fn for_over_1d_int_array_binds_int() {
    analyzed(indoc! {"
        a = [1, 2, 3]
        total = 0
        for val in a
            total += val
    "});
}

#[test]
fn for_over_2d_int_matrix_binds_int() {
    analyzed(indoc! {"
        m = [1, 2; 3, 4]
        total = 0
        for val in m
            total += val
    "});
}

#[test]
fn for_over_float_array_binds_float() {
    analyzed(indoc! {"
        a = [1.0, 2.0, 3.0]
        total = 0.0
        for val in a
            total += val
    "});
}

#[test]
fn for_over_bool_array_binds_bool() {
    analyzed(indoc! {"
        a = [true, false, true]
        for val in a
            val
    "});
}

#[test]
fn for_over_range_still_works_after_extension() {
    analyzed(indoc! {"
        total = 0
        for idx in 1..3
            total += idx
    "});
}

#[test]
fn for_over_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            for val in 42
                val
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_over_bool_scalar_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            for val in true
                val
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_loop_var_on_1d_array_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            for val in a
                val = 5
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_loop_var_on_2d_matrix_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for val in m
                val = 5
        "}),
        SemaErrorKind::Type(_)
    ));
}

// -- Stmt::ForArray (2 binders, 1D) --

#[test]
fn for_array_2_binders_on_int_array() {
    // idx is Int, val is Int — both usable in the body.
    analyzed(indoc! {"
        a = [10, 20, 30]
        total = 0
        for idx, val in a
            total += val + idx
    "});
}

#[test]
fn for_array_2_binders_on_float_array() {
    analyzed(indoc! {"
        a = [1.0, 2.0, 3.0]
        total = 0.0
        for idx, val in a
            total += val
    "});
}

#[test]
fn for_array_2_binders_index_is_int() {
    // idx is Int: using it as a range bound is valid.
    analyzed(indoc! {"
        a = [10, 20, 30]
        for idx, val in a
            0..idx
    "});
}

#[test]
fn for_array_2_binders_on_matrix_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for idx, val in m
                val
        "}),
        SemaErrorKind::Type("Binder count does not match array rank.".into())
    );
}

#[test]
fn for_array_2_binders_on_range_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            for idx, val in 1..5
                val
        "}),
        SemaErrorKind::Type("Binder count does not match array rank.".into())
    );
}

#[test]
fn for_array_index_binder_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            for idx, val in a
                idx = 0
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_array_value_binder_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            for idx, val in a
                val = 0
        "}),
        SemaErrorKind::Type(_)
    ));
}

// -- Stmt::ForArray (3 binders, 2D) --

#[test]
fn for_array_3_binders_on_int_matrix() {
    analyzed(indoc! {"
        m = [1, 2; 3, 4]
        total = 0
        for row, col, val in m
            total += val + row + col
    "});
}

#[test]
fn for_array_3_binders_on_float_matrix() {
    analyzed(indoc! {"
        m = [1.0, 2.0; 3.0, 4.0]
        total = 0.0
        for row, col, val in m
            total += val
    "});
}

#[test]
fn for_array_3_binders_on_1d_array_is_error() {
    assert_eq!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            for row, col, val in a
                val
        "}),
        SemaErrorKind::Type("Binder count does not match array rank.".into())
    );
}

#[test]
fn for_array_row_binder_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for row, col, val in m
                row = 0
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_array_col_binder_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for row, col, val in m
                col = 0
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn for_array_3_binders_value_is_read_only() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for row, col, val in m
                val = 0
        "}),
        SemaErrorKind::Type(_)
    ));
}

// -- Stmt::IndexedAssign2D --

#[test]
fn indexed_assign2d_int_value_to_int_matrix() {
    analyzed(indoc! {"
        m = [1, 2; 3, 4]
        m[0, 1] = 42
    "});
}

#[test]
fn indexed_assign2d_float_value_to_float_matrix() {
    analyzed(indoc! {"
        m = [1.0, 2.0; 3.0, 4.0]
        m[0, 1] = 9.9
    "});
}

#[test]
fn indexed_assign2d_bool_promotes_to_int_matrix() {
    analyzed(indoc! {"
        m = [1, 2; 3, 4]
        m[0, 0] = true
    "});
}

#[test]
fn indexed_assign2d_int_promotes_to_float_matrix() {
    analyzed(indoc! {"
        m = [1.0, 2.0; 3.0, 4.0]
        m[0, 0] = 42
    "});
}

#[test]
fn indexed_assign2d_float_to_int_matrix_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            m[0, 1] = 1.5
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign2d_target_not_matrix_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            a[0, 1] = 42
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign2d_float_row_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            m[1.0, 0] = 42
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign2d_float_col_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            m[0, 1.0] = 42
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign2d_bool_row_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            m[true, 0] = 99
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn indexed_assign2d_bool_col_index_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            m[0, false] = 99
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn index2d_bool_row_read_gives_clear_diagnostic() {
    // Bool in a read index position must give the "Matrix index must be Int" message,
    // not the misleading "Slice requires a literal-bound range" fallback.
    assert_eq!(
        sema_error(&with_matrix("m[true, 0]")),
        SemaErrorKind::Type("Matrix index must be Int, got Bool.".into())
    );
}

#[test]
fn index2d_bool_col_read_gives_clear_diagnostic() {
    assert_eq!(
        sema_error(&with_matrix("m[0, false]")),
        SemaErrorKind::Type("Matrix index must be Int, got Bool.".into())
    );
}

// -----------------------------------------------------------------------------------------
// Step 19 — literal scalar index bounds checking (1D and 2D)
// -----------------------------------------------------------------------------------------

fn with_array4(expr: &str) -> String {
    format!("a = [10, 20, 30, 40]\n{expr}")
}

fn with_matrix4(expr: &str) -> String {
    format!("m = [1, 2, 3, 4; 5, 6, 7, 8; 9, 10, 11, 12; 13, 14, 15, 16]\n{expr}")
}

#[test]
fn literal_positive_oob_index_on_1d_is_sema_error() {
    assert_eq!(
        sema_error(&with_array4("a[4]")),
        SemaErrorKind::Type("Array index out of bounds.".into())
    );
}

#[test]
fn literal_negative_oob_index_on_1d_is_sema_error() {
    // -5 on a 4-element array: effective = -5 + 4 = -1 < 0.
    assert_eq!(
        sema_error(&with_array4("a[-5]")),
        SemaErrorKind::Type("Array index out of bounds.".into())
    );
}

#[test]
fn literal_negative_in_bounds_index_on_1d_is_valid() {
    assert_eq!(root_type(&with_array4("a[-4]")), PinpType::Int); // first element
    assert_eq!(root_type(&with_array4("a[-1]")), PinpType::Int); // last element
}

#[test]
fn literal_positive_oob_row_on_2d_is_sema_error() {
    assert_eq!(
        sema_error(&with_matrix4("m[4, 0]")),
        SemaErrorKind::Type("Array index out of bounds.".into())
    );
}

#[test]
fn literal_negative_oob_col_on_2d_is_sema_error() {
    assert_eq!(
        sema_error(&with_matrix4("m[0, -5]")),
        SemaErrorKind::Type("Array index out of bounds.".into())
    );
}

#[test]
fn literal_negative_in_bounds_index_on_2d_is_valid() {
    assert_eq!(root_type(&with_matrix4("m[-4, -4]")), PinpType::Int);
    assert_eq!(root_type(&with_matrix4("m[-1, -1]")), PinpType::Int);
}

#[test]
fn literal_oob_write_index_on_1d_is_sema_error() {
    assert_eq!(
        sema_error(&with_array4("a[-5] = 99")),
        SemaErrorKind::Type("Array index out of bounds.".into())
    );
}

#[test]
fn literal_valid_negative_write_index_on_1d_is_accepted() {
    assert!(!analyzed(&with_array4("a[-1] = 99")).top_level.is_empty());
}

#[test]
fn literal_oob_write_index_on_2d_is_sema_error() {
    assert_eq!(
        sema_error(&with_matrix4("m[0, -5] = 99")),
        SemaErrorKind::Type("Array index out of bounds.".into())
    );
}

// ---- step 20 — loose ends -------------------------------------------------------

// `_` as the value binder: a loop run once per element, the element unwanted (0017-D). It was
// an error until the analyses began reporting unread loop values and needed a way to silence them.

#[test]
fn an_underscore_value_binder_is_accepted_on_an_array() {
    for binders in ["_", "idx, _", "_, _"] {
        analyzed(&format!(
            "a = [1, 2, 3]\nn = 0\nfor {binders} in a\n    n += 1\nn"
        ));
    }
}

#[test]
fn an_underscore_value_binder_is_accepted_on_a_matrix() {
    for binders in ["_", "row, col, _", "_, _, _"] {
        analyzed(&with_matrix4(&format!(
            "n = 0\nfor {binders} in m\n    n += 1\nn"
        )));
    }
}

#[test]
fn an_underscore_value_binder_cannot_be_read() {
    let src = "a = [1, 2, 3]\nn = 0\nfor _ in a\n    n += _\nn";
    let mut ast = match parse(src) {
        Ok(ast) => ast,
        Err(_) => return, // `_` is not an expression at all
    };
    assert!(analyze(&mut ast).is_err(), "`_` names nothing to read");
}

#[test]
fn an_underscore_value_binder_does_not_hide_an_outer_name() {
    let ast = analyzed("x = 5\na = [1, 2]\nt = 0\nfor _ in a\n    t += x\nt");
    assert!(!ast.top_level.is_empty());
}

#[test]
fn indexed_compound_assign_1d_type_mismatch_is_sema_error() {
    // `a[0] += 1.5` on Int array: value becomes Float, not assignable to Int element.
    assert_eq!(
        sema_error(&with_array4("a[0] += 1.5")),
        SemaErrorKind::Type("Cannot assign Float to array element of type Int.".into())
    );
}

#[test]
fn indexed_compound_assign_2d_type_mismatch_is_sema_error() {
    // `m[0, 0] *= 2.5` on Int matrix: value becomes Float, not assignable to Int element.
    assert_eq!(
        sema_error(&with_matrix4("m[0, 0] *= 2.5")),
        SemaErrorKind::Type("Cannot assign Float to matrix element of type Int.".into())
    );
}

#[test]
fn indexed_compound_div_eq_on_int_array_is_sema_error() {
    // `/=` always produces Float; cannot store Float back into an Int array.
    assert_eq!(
        sema_error(&with_array4("a[0] /= 2")),
        SemaErrorKind::Type("Cannot assign Float to array element of type Int.".into())
    );
}

// --- `str` annotations rejected where a string cannot appear ------------------------------

#[test]
fn str_comprehension_annotation_is_rejected() {
    // A range counter cannot promote to a string; sema rejects the annotation before codegen.
    assert_eq!(
        sema_error("[1 for x:str in 1..3]"),
        SemaErrorKind::Type("Cannot promote range variable to string.".into())
    );
}

// --- string inference ----------------------------------------------------------------

#[test]
fn string_literal_is_str() {
    assert_eq!(root_type("'hi'"), PinpType::Str);
    assert_eq!(root_type("\"hi\""), PinpType::Str);
}

#[test]
fn fstring_is_str() {
    assert_eq!(root_type("f'hello'"), PinpType::Str);
    assert_eq!(
        root_type(indoc! {"
            x = 5
            f'n={x}'
        "}),
        PinpType::Str
    );
}

#[test]
fn str_conditional_branches_join_to_str() {
    assert_eq!(root_type("'a' if true else 'b'"), PinpType::Str);
}

// --- concatenation -------------------------------------------------------------------

#[test]
fn str_concat_is_str() {
    assert_eq!(root_type("'a' + 'b'"), PinpType::Str);
    assert_eq!(root_type("'a' + 'b' + 'c'"), PinpType::Str);
}

#[test]
fn str_concat_autowraps_scalar_rhs() {
    assert_eq!(root_type("'n=' + 5"), PinpType::Str);
    assert_eq!(root_type("'x=' + 1.5"), PinpType::Str);
    assert_eq!(root_type("'b=' + true"), PinpType::Str);
}

#[test]
fn str_variable_concat() {
    assert_eq!(
        root_type(indoc! {"
            s = 'hi'
            s + ' there'
        "}),
        PinpType::Str
    );
}

#[test]
fn int_plus_str_is_error() {
    assert!(matches!(sema_error("5 + 'x'"), SemaErrorKind::Type(_)));
}

#[test]
fn str_with_non_add_operator_is_error() {
    assert!(matches!(sema_error("'a' - 'b'"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("'a' * 'b'"), SemaErrorKind::Type(_)));
}

#[test]
fn str_concat_with_aggregate_rhs_is_error() {
    assert!(matches!(sema_error("'a' + (1..3)"), SemaErrorKind::Type(_)));
}

// --- comparisons ---------------------------------------------------------------------

#[test]
fn str_comparisons_are_bool() {
    for op in ["==", "!=", "<", "<=", ">", ">="] {
        assert_eq!(
            root_type(&format!("'a' {op} 'b'")),
            PinpType::Bool,
            "op `{op}`"
        );
    }
}

#[test]
fn str_vs_numeric_comparison_is_error() {
    assert!(matches!(sema_error("'a' < 5"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("5 == 'a'"), SemaErrorKind::Type(_)));
}

// --- .len ----------------------------------------------------------------------------

#[test]
fn str_len_is_int() {
    assert_eq!(root_type("'hi'.len"), PinpType::Int);
    assert_eq!(root_type("('a' + 'b').len"), PinpType::Int);
}

// --- str(x) conversion ---------------------------------------------------------------

#[test]
fn str_conversion_is_str() {
    for src in ["str(5)", "str(1.5)", "str(true)", "str('x')"] {
        assert_eq!(root_type(src), PinpType::Str, "`{src}`");
    }
}

#[test]
fn str_conversion_bad_arg_is_error() {
    assert!(matches!(sema_error("str(1..3)"), SemaErrorKind::Type(_)));
}

#[test]
fn str_conversion_wrong_arity_is_error() {
    assert!(matches!(sema_error("str()"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("str(1, 2)"), SemaErrorKind::Type(_)));
}

// --- meminfo() -----------------------------------------------------------------------

#[test]
fn meminfo_is_void() {
    assert_eq!(root_type("meminfo()"), PinpType::Void);
}

#[test]
fn meminfo_with_args_is_error() {
    assert!(matches!(sema_error("meminfo(1)"), SemaErrorKind::Type(_)));
}

// --- f-string interpolation validation -----------------------------------------------

#[test]
fn fstring_scalar_and_str_holes_ok() {
    assert_eq!(
        root_type(indoc! {"
            b = true
            i = 7
            d = 1.5
            s = 'x'
            f'{b} {i} {d} {s}'
        "}),
        PinpType::Str
    );
}

#[test]
fn fstring_global_hole_resolves() {
    assert_eq!(
        root_type(indoc! {"
            g = 5
            f'{::g}'
        "}),
        PinpType::Str
    );
}

#[test]
fn fstring_unknown_name_is_error() {
    assert!(matches!(
        sema_error("f'{nope}'"),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn fstring_aggregate_hole_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            a = [1, 2, 3]
            f'{a}'
        "}),
        SemaErrorKind::Type(_)
    ));
}

// --- rebind across str/numeric -------------------------------------------------------

#[test]
fn str_rebind_to_int_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            x = 'hi'
            x = 5
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn int_rebind_to_str_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            x = 5
            x = 'hi'
        "}),
        SemaErrorKind::Type(_)
    ));
}

// --- reserved built-in names ---------------------------------------------------------

#[test]
fn cannot_define_str_function() {
    assert!(matches!(
        sema_error("str(x: int): int is 5"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn cannot_define_meminfo_function() {
    assert!(matches!(
        sema_error("meminfo(): int is 5"),
        SemaErrorKind::Type(_)
    ));
}

// --- str-typed aggregate elements stay deferred --------------------------------------

#[test]
fn str_array_elements_are_rejected() {
    // `str`-typed array/matrix elements (and str comprehensions) are out of scope this iteration;
    // each `str` element reaches `to_array_element_type`, which rejects it.
    assert!(matches!(sema_error("['a', 'b']"), SemaErrorKind::Type(_)));
    assert!(matches!(
        sema_error("[str(1), 'x']"),
        SemaErrorKind::Type(_)
    ));
    assert!(matches!(sema_error("['a'; 'b']"), SemaErrorKind::Type(_)));
    assert!(matches!(
        sema_error("['x' for i in 1..3]"),
        SemaErrorKind::Type(_)
    ));
}

// --- str member negatives ------------------------------------------------------------

#[test]
fn str_only_exposes_len() {
    // `.len` is the one built-in member on str; ndim/rows/cols and unknown members are errors, so
    // the member table cannot silently broaden later.
    assert!(matches!(sema_error("'x'.ndim"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("'x'.rows"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("'x'.cols"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("'x'.foo"), SemaErrorKind::Type(_)));
}

// --- str through the function return / call path -------------------------------------

#[test]
fn function_can_return_str() {
    // The return path is a distinct sema check (body-vs-declared assignability) from local inference.
    assert_eq!(
        root_type(indoc! {"
            greet(): str is 'hi'
            greet()
        "}),
        PinpType::Str
    );
}

#[test]
fn str_call_result_supports_len() {
    assert_eq!(
        root_type(indoc! {"
            greet(): str is 'hi'
            greet().len
        "}),
        PinpType::Int
    );
}

#[test]
fn function_str_return_with_non_str_body_is_error() {
    // Body `Int` is not assignable to declared `Str`.
    assert!(matches!(
        sema_error("greet(): str is 1"),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn function_non_str_return_with_str_body_is_error() {
    // Body `Str` is not assignable to declared `Int`.
    assert!(matches!(
        sema_error("greet(): int is 'x'"),
        SemaErrorKind::Type(_)
    ));
}

// --- step 4b: duplicate for-binders --------------------------------------------------

#[test]
fn for_array_duplicate_binders_on_1d_is_error() {
    // `for i, i in arr` must not silently make `i` the value and drop the index.
    assert_eq!(
        sema_error(indoc! {"
            a = [10, 20, 30]
            for i, i in a
                i
        "}),
        SemaErrorKind::Type("Duplicate binder `i`.".into())
    );
}

#[test]
fn for_array_duplicate_binders_on_2d_is_error() {
    // Both a repeated index binder and a value binder reusing an index name are errors.
    assert_eq!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for r, r, v in m
                v
        "}),
        SemaErrorKind::Type("Duplicate binder `r`.".into())
    );
    assert_eq!(
        sema_error(indoc! {"
            m = [1, 2; 3, 4]
            for r, c, r in m
                c
        "}),
        SemaErrorKind::Type("Duplicate binder `r`.".into())
    );
}

#[test]
fn for_array_repeated_underscore_binders_stay_allowed() {
    // `_` is the don't-care binder: repeating it discards several positions and is not a clash.
    analyzed(indoc! {"
        m = [1, 2; 3, 4]
        for _, _, v in m
            v
    "});
}

// --- step 4b: pin down str corner cases ----------------------------------------------

#[test]
fn str_compound_concat_is_ok() {
    // `s += 'b'` desugars to `s = s + 'b'`, so it is ordinary concatenation.
    assert_eq!(
        root_type(indoc! {"
            s = 'a'
            s += 'b'
            s
        "}),
        PinpType::Str
    );
}

#[test]
fn str_compound_non_add_operator_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            s = 'a'
            s *= 'b'
        "}),
        SemaErrorKind::Type(_)
    ));
    assert!(matches!(
        sema_error(indoc! {"
            s = 'a'
            s -= 'b'
        "}),
        SemaErrorKind::Type(_)
    ));
    assert!(matches!(
        sema_error(indoc! {"
            s = 'a'
            s ^= 'b'
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn unary_operator_on_str_is_error() {
    assert!(matches!(sema_error("-'a'"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("not 'a'"), SemaErrorKind::Type(_)));
}

#[test]
fn str_as_range_bound_is_error() {
    assert!(matches!(sema_error("'a'..5"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("1..'a'"), SemaErrorKind::Type(_)));
    assert!(matches!(sema_error("1..5:'a'"), SemaErrorKind::Type(_)));
}

#[test]
fn for_over_str_is_error() {
    assert!(matches!(
        sema_error(indoc! {"
            for c in 'abc'
                c
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn str_comparison_chain_is_bool() {
    // A chain desugars to `and`-joined pairwise comparisons; each pair is str-vs-str.
    assert_eq!(root_type("'a' < 'b' < 'c'"), PinpType::Bool);
    assert_eq!(root_type("'a' == 'a' == 'a'"), PinpType::Bool);
}

#[test]
fn mixed_str_int_ternary_is_void() {
    // Str joins only with Str, so mixed branches leave the `if` valueless.
    assert_eq!(root_type("'a' if true else 5"), PinpType::Void);
    assert_eq!(
        sema_error("x = 'a' if true else 5"),
        SemaErrorKind::Type("Cannot assign a void value.".into())
    );
}

// --- return (0018) -----------------------------------------------------------------------

/// The code of the semantic error `src` produces; panics on an uncoded one.
fn sema_code(src: &str) -> DiagnosticCode {
    let kind = sema_error(src);
    kind.code()
        .unwrap_or_else(|| panic!("Expected a coded error, got {kind:?}."))
}

fn coded(code: DiagnosticCode, message: &str) -> SemaErrorKind {
    SemaErrorKind::Coded(code, message.into())
}

/// `src` analyses without error.
fn accepted(src: &str) {
    let mut ast = parse(src).expect("source should parse");
    if let Err(error) = analyze(&mut ast) {
        panic!("Expected no error, got {error:?} in:\n{src}");
    }
}

/// The type of the first `if` in `src`.
fn first_if_type(src: &str) -> PinpType {
    let ast = analyzed(src);
    let if_id = ast
        .nodes
        .iter()
        .position(|node| matches!(node, Node::If { .. }))
        .expect("an if");
    ast.types[if_id]
}

#[test]
fn a_returned_value_must_be_assignable_to_the_declared_type() {
    accepted(indoc! {"
        f(n: int): int is
            return n
        f(1)
    "});
    accepted(indoc! {"
        f(n: int): float is
            return n
        f(1)
    "});
    accepted(indoc! {"
        f(b: bool): bool is
            return b
        f(true)
    "});
    accepted(indoc! {"
        f(n: int): str is
            s = str(n)
            return s
        f(1)
    "});
    accepted(indoc! {"
        f(b: bool): int is
            return b
        f(true)
    "});
    assert_eq!(
        sema_error(indoc! {"
            f(x: float): int is
                return x
            f(1.0)
        "}),
        coded(
            DiagnosticCode::ReturnTypeMismatch,
            "Function `f` returns Float but is declared Int."
        )
    );
    for src in [
        indoc! {"
            f(n: int): int is
                s = str(n)
                return s
            f(1)
        "},
        indoc! {"
            f(n: int): str is
                return n
            f(1)
        "},
        indoc! {"
            f(n: int): bool is
                return n
            f(1)
        "},
        indoc! {"
            f(n: int): int is
                return [n, n]
            f(1)
        "},
        indoc! {"
            f(n: int): int is
                return 1..n
            f(1)
        "},
    ] {
        assert_eq!(
            sema_code(src),
            DiagnosticCode::ReturnTypeMismatch,
            "in:\n{src}"
        );
    }
}

#[test]
fn a_void_function_returns_bare() {
    accepted(indoc! {"
        g = 0
        f(n: int) is
            if n > 0
                return
            ::g = n
        f(1)
    "});
    assert_eq!(
        sema_error(indoc! {"
            f(n: int) is
                return n
            f(1)
        "}),
        coded(
            DiagnosticCode::VoidFunctionReturnsValue,
            "Function `f` is void and cannot return a value."
        )
    );
    // Even a void value is a value: `return` in a void function stays bare.
    assert_eq!(
        sema_code(indoc! {"
            g() is
                meminfo()
            f() is
                return g()
            f()
        "}),
        DiagnosticCode::VoidFunctionReturnsValue
    );
}

#[test]
fn a_bare_return_in_a_function_with_a_type_is_an_error() {
    assert_eq!(
        sema_error(indoc! {"
            f(n: int): int is
                if n > 0
                    return
                n
            f(1)
        "}),
        coded(
            DiagnosticCode::MissingReturnValue,
            "Function `f` must return a value of type Int."
        )
    );
    assert_eq!(
        sema_code(indoc! {"
            f(): str is
                return
            f()
        "}),
        DiagnosticCode::MissingReturnValue
    );
}

#[test]
fn return_outside_a_function_is_an_error() {
    let expected = coded(
        DiagnosticCode::ReturnOutsideFunction,
        "Return outside a function.",
    );
    for src in [
        "return 1",
        "return",
        indoc! {"
            x = 1
            if x > 0
                return x
            x
        "},
        indoc! {"
            n = 3
            while n > 0
                return
        "},
        indoc! {"
            for i in 1..3
                return i
        "},
        indoc! {"
            loop
                return
            until true
        "},
        indoc! {"
            f(): int is 1
            return f()
        "},
    ] {
        assert_eq!(sema_error(src), expected, "in:\n{src}");
    }
}

#[test]
fn an_if_whose_every_branch_returns_is_never() {
    let src = indoc! {"
        abs(n: int): int is
            if n < 0
                return -n
            else
                return n
        abs(-2)
    "};
    accepted(src);
    assert_eq!(first_if_type(src), PinpType::Never);
}

#[test]
fn every_arm_of_an_elif_chain_returning_with_an_else_is_never() {
    let src = indoc! {"
        sign(n: int): int is
            if n < 0
                return -1
            elif n == 0
                return 0
            else
                return 1
        sign(5)
    "};
    accepted(src);
    assert_eq!(first_if_type(src), PinpType::Never);
}

#[test]
fn a_returning_branch_does_not_affect_the_join() {
    // The other branch decides the type: int, int promoted to float, str.
    let int_if = indoc! {"
        f(n: int): int is
            if n < 0
                return 0
            else
                n
        f(1)
    "};
    accepted(int_if);
    assert_eq!(first_if_type(int_if), PinpType::Int);

    let float_if = indoc! {"
        f(n: int): float is
            if n < 0
                return 0
            else
                n / 2
        f(1)
    "};
    accepted(float_if);
    assert_eq!(first_if_type(float_if), PinpType::Float);

    let str_if = indoc! {"
        f(n: int): str is
            if n < 0
                'neg'
            else
                return 'pos'
        f(1)
    "};
    accepted(str_if);
    assert_eq!(first_if_type(str_if), PinpType::Str);
}

#[test]
fn an_if_without_else_stays_void_even_when_its_arm_returns() {
    let src = indoc! {"
        f(n: int) is
            if n < 0
                return
        f(1)
    "};
    accepted(src);
    assert_eq!(first_if_type(src), PinpType::Void);
}

#[test]
fn a_block_with_a_return_anywhere_in_it_diverges() {
    // The then-branch returns before its trailing `n`, so it never yields that value.
    let src = indoc! {"
        f(n: int): int is
            if n > 0
                return 1
                n
            else
                2
        f(1)
    "};
    accepted(src);
    assert_eq!(first_if_type(src), PinpType::Int);
}

#[test]
fn returns_nested_at_depth_make_the_outer_if_diverge() {
    accepted(indoc! {"
        f(a: int, b: int): int is
            if a > 0
                if b > 0
                    return 1
                else
                    return 2
            else
                return 3
        f(1, 2)
    "});
}

#[test]
fn a_never_value_cannot_be_assigned() {
    assert_eq!(
        sema_error(indoc! {"
            f(n: int): int is
                x = if n > 0
                    return 1
                else
                    return 2
                x
            f(1)
        "}),
        coded(
            DiagnosticCode::NeverValue,
            "Expression never produces a value."
        )
    );
}

#[test]
fn a_function_with_a_type_must_return_on_every_path() {
    let expected = coded(
        DiagnosticCode::MissingReturn,
        "Not all paths return a value in function `sign()`.",
    );
    for src in [
        // `if` without `else`, its arm returning.
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                if n == 0
                    return 0
            sign(1)
        "},
        // `if`/`elif`, all returning, no `else`.
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                elif n == 0
                    return 0
            sign(1)
        "},
        // `if`/`else`, one branch returning, the other ending in an assignment.
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                else
                    m = n
            sign(1)
        "},
        // An inner `if` without `else` in the outer `else`.
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                else
                    if n == 0
                        return 0
            sign(1)
        "},
        // Body ending in an assignment.
        indoc! {"
            sign(n: int): int is
                m = n
            sign(1)
        "},
        // Body ending in a loop that returns on every pass: the loop may not run at all.
        indoc! {"
            sign(n: int): int is
                while n > 0
                    return 1
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                loop
                    return 1
                until n > 0
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                for i in 1..n
                    return i
            sign(1)
        "},
        // A return only inside a loop, under a condition.
        indoc! {"
            sign(n: int): int is
                for i in 1..n
                    if i > 2
                        return i
            sign(1)
        "},
    ] {
        assert_eq!(sema_error(src), expected, "in:\n{src}");
    }
}

#[test]
fn each_missing_return_shape_is_accepted_once_completed() {
    for src in [
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                if n == 0
                    return 0
                1
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                elif n == 0
                    return 0
                else
                    return 1
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                if n < 0
                    return -1
                else
                    m = n
                0
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                m = n
                return m
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                while n > 0
                    return 1
                0
            sign(1)
        "},
        indoc! {"
            sign(n: int): int is
                for i in 1..n
                    if i > 2
                        return i
                return 0
            sign(1)
        "},
    ] {
        accepted(src);
    }
}

#[test]
fn a_wrong_typed_final_value_keeps_its_own_message() {
    assert!(matches!(
        sema_error(indoc! {"
            f(n: int): int is
                if n > 0
                    return 1
                2.5
            f(1)
        "}),
        SemaErrorKind::Type(message) if message.contains("body yields Float")
    ));
}

#[test]
fn a_void_function_may_end_in_a_statement() {
    accepted(indoc! {"
        g = 0
        set(x: int) is
            ::g = x
        set(1)
    "});
    accepted(indoc! {"
        g = 0
        set(x: int) is
            while x > 0
                x -= 1
                ::g = x
        set(1)
    "});
    accepted(indoc! {"
        g = 0
        set(x: int) is
            if x > 0
                ::g = x
        set(1)
    "});
}

#[test]
fn return_sees_locals_of_nested_bodies_parameters_and_globals() {
    accepted(indoc! {"
        g = 5
        f(n: int): int is
            if n > 0
                m = n * 2
                return m
            for i in 1..n
                return i + n
            return ::g
        f(1)
    "});
}

#[test]
fn a_nested_return_is_checked_against_the_enclosing_function() {
    accepted(indoc! {"
        f(n: int): float is
            while n > 0
                return n
            0.5
        f(1)
    "});
    assert_eq!(
        sema_code(indoc! {"
            f(n: int): int is
                while n > 0
                    if n > 1
                        return 0.5
                0
            f(1)
        "}),
        DiagnosticCode::ReturnTypeMismatch
    );
}

#[test]
fn a_return_value_is_analysed_like_any_expression() {
    assert!(matches!(
        sema_error(indoc! {"
            f(): int is
                return nope
            f()
        "}),
        SemaErrorKind::UnknownSymbol(_)
    ));
}

#[test]
fn a_function_after_one_with_returns_is_checked_against_its_own_type() {
    // The enclosing function's type must not leak into the next definition.
    assert_eq!(
        sema_code(indoc! {"
            f(): str is
                return 'a'
            g(): int is
                return 'b'
            g()
        "}),
        DiagnosticCode::ReturnTypeMismatch
    );
}

// --- break, continue, and loop labels (0019) -----------------------------------------------

fn break_outside() -> SemaErrorKind {
    coded(DiagnosticCode::BreakOutsideLoop, "Break outside a loop.")
}

fn continue_outside() -> SemaErrorKind {
    coded(
        DiagnosticCode::ContinueOutsideLoop,
        "Continue outside a loop.",
    )
}

fn unknown_label(name: &str) -> SemaErrorKind {
    coded(
        DiagnosticCode::UnknownLabel,
        &format!("No loop labelled `@{name}` around this statement."),
    )
}

fn shadowed_label(name: &str) -> SemaErrorKind {
    coded(
        DiagnosticCode::ShadowedLabel,
        &format!("Loop label `@{name}` already names an enclosing loop."),
    )
}

#[test]
fn break_and_continue_are_accepted_in_every_loop_kind() {
    for keyword in ["break", "continue"] {
        for template in [
            indoc! {"
                i = 0
                while i < 3
                    i += 1
                    KEYWORD
            "},
            indoc! {"
                i = 0
                loop
                    i += 1
                    KEYWORD
                until i > 3
            "},
            indoc! {"
                i = 0
                loop
                    i += 1
                    KEYWORD
                while i < 3
            "},
            indoc! {"
                for i in 1..3
                    KEYWORD
            "},
            indoc! {"
                for v in [1, 2]
                    KEYWORD
            "},
            indoc! {"
                for i, v in [1, 2]
                    KEYWORD
            "},
            indoc! {"
                for v in [1, 2; 3, 4]
                    KEYWORD
            "},
            indoc! {"
                for r, c, v in [1, 2; 3, 4]
                    KEYWORD
            "},
        ] {
            accepted(&template.replace("KEYWORD", keyword));
        }
    }
}

#[test]
fn break_and_continue_are_accepted_at_any_depth_inside_a_loop() {
    accepted(indoc! {"
        for i in 1..9
            if i == 2
                continue
            elif i == 3
                if i > 0
                    break
            else
                while true
                    break
                continue
    "});
    accepted(indoc! {"
        f(n: int): int is
            t = 0
            for i in 1..n
                for j in 1..n
                    if j > i
                        break
                    t += j
                if t > 10
                    break
            t
        f(4)
    "});
}

#[test]
fn break_and_continue_outside_a_loop_are_rejected() {
    for (keyword, expected) in [("break", break_outside()), ("continue", continue_outside())] {
        for template in [
            "KEYWORD",
            indoc! {"
                if true
                    KEYWORD
            "},
            indoc! {"
                f() is
                    KEYWORD
                f()
            "},
            indoc! {"
                f(n: int) is
                    if n > 0
                        KEYWORD
                f(1)
            "},
            indoc! {"
                f(n: int): int is
                    if n > 0
                        KEYWORD
                    n
                f(1)
            "},
            // After the loop has ended, in the same body.
            indoc! {"
                for i in 1..3
                    i
                KEYWORD
            "},
            // In a function called from a loop: that loop is the caller's.
            indoc! {"
                f(n: int) is
                    if n > 0
                        n
                    else
                        KEYWORD
                for i in 1..3
                    f(i)
            "},
        ] {
            let src = template.replace("KEYWORD", keyword);
            assert_eq!(sema_error(&src), expected, "in:\n{src}");
        }
    }
}

#[test]
fn break_and_continue_outside_a_loop_carry_their_codes() {
    assert_eq!(sema_code("break"), DiagnosticCode::BreakOutsideLoop);
    assert_eq!(sema_code("continue"), DiagnosticCode::ContinueOutsideLoop);
}

#[test]
fn a_loop_in_the_caller_does_not_reach_into_the_called_function() {
    assert_eq!(
        sema_error(indoc! {"
            f() is
                break
            while true
                f()
        "}),
        break_outside()
    );
    assert_eq!(
        sema_error(indoc! {"
            f() is
                continue @outer
            while true @outer
                f()
        "}),
        unknown_label("outer")
    );
}

#[test]
fn a_function_with_its_own_loop_accepts_break_and_continue() {
    accepted(indoc! {"
        f(n: int): int is
            t = 0
            for i in 1..n @numbers
                if i == 2
                    continue @numbers
                if i == 5
                    break @numbers
                t += i
            t
        f(9)
    "});
}

#[test]
fn a_labelled_break_or_continue_reaches_any_enclosing_loop() {
    for exit in [
        "break @outer",
        "continue @outer",
        "break @inner",
        "continue @inner",
    ] {
        let src = indoc! {"
            for i in 1..3 @outer
                for j in 1..3 @inner
                    if i == j
                        EXIT
        "}
        .replace("EXIT", exit);
        accepted(&src);
    }
    accepted(indoc! {"
        i = 0
        while i < 9 @a
            i += 1
            loop @b
                for v in [1, 2; 3, 4] @c
                    if v == 2
                        continue @a
                    if v == 3
                        break @b
                    if v == 4
                        continue @c
                break
            until true
    "});
}

#[test]
fn an_unlabelled_break_inside_a_labelled_inner_loop_needs_no_label() {
    accepted(indoc! {"
        for i in 1..3 @outer
            for j in 1..3 @inner
                break
            continue
    "});
}

#[test]
fn a_label_that_names_no_enclosing_loop_is_rejected() {
    for (src, name) in [
        // Never declared.
        (
            indoc! {"
                for i in 1..3
                    break @rows
            "},
            "rows",
        ),
        // A sibling loop's label.
        (
            indoc! {"
                for i in 1..3 @first
                    i
                for j in 1..3
                    break @first
            "},
            "first",
        ),
        // A loop nested inside: its label is out of reach from the outer body.
        (
            indoc! {"
                for i in 1..3
                    for j in 1..3 @inner
                        j
                    continue @inner
            "},
            "inner",
        ),
        // The loop has ended.
        (
            indoc! {"
                for i in 1..3 @rows
                    i
                if true
                    break @rows
            "},
            "rows",
        ),
        // Outside any loop at all.
        ("break @rows", "rows"),
        // Labels are not variables.
        (
            indoc! {"
                rows = 1
                for i in 1..3
                    break @rows
            "},
            "rows",
        ),
        // Nor binders.
        (
            indoc! {"
                for i in 1..3
                    continue @i
            "},
            "i",
        ),
    ] {
        assert_eq!(sema_error(src), unknown_label(name), "in:\n{src}");
    }
    assert_eq!(
        sema_code(indoc! {"
            for i in 1..3
                break @rows
        "}),
        DiagnosticCode::UnknownLabel
    );
}

#[test]
fn a_loop_may_not_reuse_the_label_of_a_loop_around_it() {
    for (src, name) in [
        (
            indoc! {"
                for i in 1..3 @rows
                    for j in 1..3 @rows
                        j
            "},
            "rows",
        ),
        (
            indoc! {"
                for i in 1..3 @rows
                    while true @cols
                        loop @rows
                            break
                        until true
                        break
            "},
            "rows",
        ),
        (
            indoc! {"
                f() is
                    while true @spin
                        if true
                            for i in 1..3 @spin
                                break
                        break
                f()
            "},
            "spin",
        ),
    ] {
        assert_eq!(sema_error(src), shadowed_label(name), "in:\n{src}");
    }
    assert_eq!(
        sema_code(indoc! {"
            for i in 1..3 @rows
                for j in 1..3 @rows
                    j
        "}),
        DiagnosticCode::ShadowedLabel
    );
}

#[test]
fn sibling_loops_and_loops_in_different_functions_may_share_a_label() {
    accepted(indoc! {"
        for i in 1..3 @rows
            break @rows
        for j in 1..3 @rows
            continue @rows
    "});
    accepted(indoc! {"
        f() is
            for i in 1..3 @rows
                break @rows
        g() is
            for i in 1..3 @rows
                break @rows
        for i in 1..3 @rows
            f()
            g()
    "});
    accepted(indoc! {"
        for i in 1..3 @outer
            for j in 1..3 @rows
                break @rows
            for k in 1..3 @rows
                break @outer
    "});
}

#[test]
fn a_label_may_share_its_name_with_a_variable_or_a_binder() {
    accepted(indoc! {"
        rows = 3
        for row in 1..rows @rows
            break @rows
        rows
    "});
    accepted(indoc! {"
        for i in 1..3 @i
            continue @i
    "});
}

#[test]
fn an_unused_label_is_accepted() {
    accepted(indoc! {"
        for i in 1..3 @rows
            i
    "});
}

#[test]
fn a_branch_ending_in_break_or_continue_does_not_affect_the_if_type() {
    for keyword in ["break", "continue"] {
        let src = indoc! {"
            f(n: int): float is
                t = 0.0
                for i in 1..n
                    t = if i > 2
                        2.5
                    else
                        KEYWORD
                t
            f(3)
        "}
        .replace("KEYWORD", keyword);
        assert_eq!(first_if_type(&src), PinpType::Float, "in:\n{src}");
    }
}

#[test]
fn an_if_whose_every_branch_leaves_the_loop_is_never() {
    for exits in [
        ("break", "continue"),
        ("continue", "break"),
        ("break", "return 1"),
        ("break @outer", "continue"),
    ] {
        let src = indoc! {"
            f(n: int): int is
                for i in 1..n @outer
                    if i > 2
                        FIRST
                    else
                        SECOND
                0
            f(3)
        "}
        .replace("FIRST", exits.0)
        .replace("SECOND", exits.1);
        assert_eq!(first_if_type(&src), PinpType::Never, "in:\n{src}");
    }
}

#[test]
fn an_if_that_only_leaves_the_loop_cannot_be_assigned() {
    for exits in [
        ("break", "continue"),
        ("break", "break"),
        ("continue", "return 1"),
    ] {
        let src = indoc! {"
            f(n: int): int is
                for i in 1..n
                    t = if i > 2
                        FIRST
                    else
                        SECOND
                0
            f(3)
        "}
        .replace("FIRST", exits.0)
        .replace("SECOND", exits.1);
        assert_eq!(
            sema_error(&src),
            coded(
                DiagnosticCode::NeverValue,
                "Expression never produces a value."
            ),
            "in:\n{src}"
        );
    }
}

#[test]
fn leaving_a_loop_never_makes_the_function_body_diverge() {
    // The loop is `Void` whatever its body does, so the function still falls off its end.
    for src in [
        indoc! {"
            f(n: int): int is
                while true
                    if n > 0
                        return n
                    break
            f(1)
        "},
        indoc! {"
            f(n: int): int is
                for i in 1..n
                    if i > 2
                        return i
                    else
                        continue
            f(1)
        "},
        indoc! {"
            f(n: int): int is
                loop
                    return n
                until true
            f(1)
        "},
    ] {
        assert_eq!(
            sema_error(src),
            coded(
                DiagnosticCode::MissingReturn,
                "Not all paths return a value in function `f()`."
            ),
            "in:\n{src}"
        );
    }
    accepted(indoc! {"
        f(n: int): int is
            while true
                if n > 0
                    return n
                break
            0
        f(1)
    "});
}

#[test]
fn a_void_function_may_end_in_a_loop_that_breaks() {
    accepted(indoc! {"
        g = 0
        f(n: int) is
            for i in 1..n
                if i > 2
                    break
                ::g += i
        f(5)
    "});
}

#[test]
fn a_break_in_one_function_does_not_hide_a_missing_label_in_the_next() {
    // The loop stack is per function: `f`'s loop is gone by the time `g` is analysed.
    assert_eq!(
        sema_error(indoc! {"
            f() is
                for i in 1..3 @rows
                    break @rows
            g() is
                break @rows
            f()
        "}),
        unknown_label("rows")
    );
}

// --- `str` function arguments (0020) ---------------------------------------------------------

#[test]
fn str_parameters_are_accepted_in_every_position_and_mixed_with_other_types() {
    for src in [
        indoc! {"
            f(s: str): int is 1
            f('a')
        "},
        indoc! {"
            f(n: int, s: str): int is n
            f(1, 'a')
        "},
        indoc! {"
            f(s: str, x: float, b: bool): float is x
            f('a', 1.5, true)
        "},
        indoc! {"
            f(a: str, b: str, c: str): int is 3
            f('a', 'b', 'c')
        "},
    ] {
        analyzed(src);
    }
}

#[test]
fn operations_on_a_str_parameter_are_typed() {
    let cases = [
        ("s", "str", PinpType::Str),
        ("s.len", "int", PinpType::Int),
        ("s + '!'", "str", PinpType::Str),
        ("s + 1", "str", PinpType::Str),
        ("f'<{s}>'", "str", PinpType::Str),
        ("str(s)", "str", PinpType::Str),
        ("s < 'b'", "bool", PinpType::Bool),
        ("s == 'b'", "bool", PinpType::Bool),
        ("s if s.len > 1 else 'b'", "str", PinpType::Str),
    ];
    for (body, result, expected) in cases {
        let src = format!(
            indoc! {"
                f(s: str): {} is {}
                f('a')
            "},
            result, body
        );
        assert_eq!(root_type(&src), expected, "{src}");
    }
}

#[test]
fn every_kind_of_str_value_is_a_valid_argument() {
    for src in [
        indoc! {"
            f(s: str): int is s.len
            x = 'abc'
            f(x)
        "},
        indoc! {"
            f(s: str): int is s.len
            f('a' + 'b')
        "},
        indoc! {"
            f(s: str): int is s.len
            f(str(42))
        "},
        indoc! {"
            f(s: str): int is s.len
            n = 3
            f(f'{n}')
        "},
        indoc! {"
            f(s: str): int is s.len
            g(): str is 'abc'
            f(g())
        "},
        indoc! {"
            f(s: str): int is s.len
            f('a' if true else 'b')
        "},
        indoc! {"
            f(s: str): str is s
            f(f(f('a')))
        "},
        indoc! {"
            g = 'abc'
            f(s: str): int is s.len
            h(): int is f(::g)
            h()
        "},
    ] {
        analyzed(src);
    }
}

#[test]
fn a_non_str_argument_to_a_str_parameter_is_rejected() {
    let cases = [
        (
            "s: str",
            "5",
            "Argument 1 of `f`: Int not assignable to Str.",
        ),
        (
            "s: str",
            "1.5",
            "Argument 1 of `f`: Float not assignable to Str.",
        ),
        (
            "s: str",
            "true",
            "Argument 1 of `f`: Bool not assignable to Str.",
        ),
        (
            "n: int, s: str",
            "1, 2",
            "Argument 2 of `f`: Int not assignable to Str.",
        ),
    ];
    for (params, args, message) in cases {
        let src = format!(
            indoc! {"
                f({}): int is 1
                f({})
            "},
            params, args
        );
        assert_eq!(
            sema_error(&src),
            SemaErrorKind::Type(message.into()),
            "{src}"
        );
    }
}

#[test]
fn a_str_argument_to_a_non_str_parameter_is_rejected() {
    let cases = [
        ("int", "Argument 1 of `f`: Str not assignable to Int."),
        ("float", "Argument 1 of `f`: Str not assignable to Float."),
        ("bool", "Argument 1 of `f`: Str not assignable to Bool."),
    ];
    for (param_type, message) in cases {
        let src = format!(
            indoc! {"
                f(x: {}): int is 1
                f('5')
            "},
            param_type
        );
        assert_eq!(
            sema_error(&src),
            SemaErrorKind::Type(message.into()),
            "{src}"
        );
    }
}

#[test]
fn a_str_parameter_does_not_fit_a_non_str_result() {
    assert!(matches!(
        sema_error(indoc! {"
            f(s: str): int is s
            f('a')
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn a_str_parameter_can_be_reassigned_a_str_but_nothing_else() {
    analyzed(indoc! {"
        f(s: str): str is
            s = s + '!'
            s += '?'
            s
        f('a')
    "});
    assert!(matches!(
        sema_error(indoc! {"
            f(s: str): str is
                s = 5
                s
            f('a')
        "}),
        SemaErrorKind::Type(_)
    ));
}

#[test]
fn arity_is_still_checked_with_str_parameters() {
    assert_eq!(
        sema_error(indoc! {"
            f(a: str, b: str): int is 1
            f('a')
        "}),
        SemaErrorKind::Type("Function `f` expects 2 argument(s), got 1.".into())
    );
}

#[test]
fn a_void_function_takes_a_str_argument() {
    analyzed(indoc! {"
        g = ''
        remember(s: str) is
            ::g = s
        remember('a')
        g
    "});
}

#[test]
fn a_str_parameter_shadows_a_str_global_of_the_same_name() {
    assert_eq!(
        root_type(indoc! {"
            s = 'global'
            f(s: str): int is s.len + ::s.len
            f('local')
        "}),
        PinpType::Int
    );
}

#[test]
fn a_str_parameter_is_not_a_range_to_iterate() {
    assert!(matches!(
        sema_error(indoc! {"
            f(s: str): int is
                for c in s
                    c
                0
            f('a')
        "}),
        SemaErrorKind::Type(_)
    ));
}

// --- Modifying an array while a `for` walks it (0021) ----------------------------------------

fn modified_while_iterating(name: &str) -> SemaErrorKind {
    coded(
        DiagnosticCode::ModifiedWhileIterating,
        &format!("Cannot modify `{name}` while a loop iterates over it."),
    )
}

#[test]
fn every_write_to_the_walked_array_is_rejected() {
    for write in [
        "a[0] = 100",
        "a[2] += 1",
        "a[0..1] = 0",
        "a = [4, 5, 6]",
        "a, b = b, a",
        "b, a = a, b",
        "b = a = [4, 5, 6]",
        "a = b = [4, 5, 6]",
        "::a[0] = 100",
        "::a[1] *= 2",
        "::a = [4, 5, 6]",
    ] {
        let src = format!(
            indoc! {"
                a = [1, 2, 3]
                b = [7, 8, 9]
                for v in a
                    {}
            "},
            write
        );
        assert_eq!(
            sema_error(&src),
            modified_while_iterating("a"),
            "in:\n{src}"
        );
    }
}

#[test]
fn the_rule_holds_for_every_binder_form() {
    for src in [
        indoc! {"
            a = [1, 2, 3]
            for i, v in a
                a[i] = v * 2
        "},
        indoc! {"
            a = [1, 2, 3]
            for _, _ in a
                a = [0, 0, 0]
        "},
        indoc! {"
            a = [1, 2; 3, 4]
            for v in a
                a[0, 0] = v
        "},
        indoc! {"
            a = [1, 2; 3, 4]
            for r, c, v in a
                a[r, c] += 1
        "},
        indoc! {"
            a = [1, 2; 3, 4]
            for r, c, v in a
                a = [5, 6; 7, 8]
        "},
    ] {
        assert_eq!(sema_error(src), modified_while_iterating("a"), "in:\n{src}");
    }
}

#[test]
fn a_write_at_any_depth_of_the_body_is_rejected() {
    for src in [
        indoc! {"
            a = [1, 2, 3]
            for v in a
                if v > 1
                    a[0] = v
        "},
        indoc! {"
            a = [1, 2, 3]
            for v in a
                if v > 1
                    v
                else
                    a[0] = v
        "},
        indoc! {"
            a = [1, 2, 3]
            for v in a
                n = 0
                while n < v
                    a[0] = n
                    n += 1
        "},
        indoc! {"
            a = [1, 2, 3]
            for v in a
                for i in 0..<3
                    a[i] = v
        "},
        indoc! {"
            a = [1, 2, 3]
            b = [4, 5]
            for v in a
                for w in b
                    a[0] = w
        "},
        // The inner loop walks the same array; the write is inside both.
        indoc! {"
            a = [1, 2, 3]
            for v in a
                for w in a
                    a[0] = v + w
        "},
        // An `if` used as a value is still part of the body.
        indoc! {"
            a = [1, 2, 3]
            for v in a
                x = if v > 1
                    a[0] = v
                    1
                else
                    2
        "},
        // A labelled loop, written after a `continue` in a branch.
        indoc! {"
            a = [1, 2, 3]
            for v in a @walk
                if v == 1
                    continue @walk
                a[1] = v
        "},
    ] {
        assert_eq!(sema_error(src), modified_while_iterating("a"), "in:\n{src}");
    }
}

#[test]
fn an_outer_loop_protects_its_array_inside_an_inner_loop_over_another() {
    assert_eq!(
        sema_error(indoc! {"
            outer = [1, 2]
            inner = [3, 4]
            for v in outer
                for w in inner
                    inner2 = [w]
                    outer = [v, w]
        "}),
        modified_while_iterating("outer")
    );
}

#[test]
fn the_walked_array_is_named_in_the_message() {
    assert_eq!(
        sema_error(indoc! {"
            rows = [1, 2, 3]
            for v in rows
                rows[0] = v
        "}),
        modified_while_iterating("rows")
    );
}

#[test]
fn in_a_function_both_a_local_and_a_global_source_are_protected() {
    for (src, name) in [
        (
            indoc! {"
                f(): int is
                    local = [1, 2, 3]
                    for v in local
                        local[0] = v
                    0
                f()
            "},
            "local",
        ),
        (
            indoc! {"
                a = [1, 2, 3]
                f(): int is
                    for v in ::a
                        ::a[0] = v
                    0
                f()
            "},
            "a",
        ),
        (
            indoc! {"
                a = [1, 2, 3]
                f(): int is
                    for v in ::a
                        ::a = [4, 5, 6]
                    0
                f()
            "},
            "a",
        ),
        // Two binders, written in a nested `if`.
        (
            indoc! {"
                a = [1, 2, 3]
                f(limit: int): void is
                    for i, v in ::a
                        if v > limit
                            ::a[i] = limit
                f(1)
            "},
            "a",
        ),
    ] {
        assert_eq!(
            sema_error(src),
            modified_while_iterating(name),
            "in:\n{src}"
        );
    }
}

#[test]
fn a_global_walked_at_the_top_level_is_protected_under_both_spellings() {
    for src in [
        indoc! {"
            a = [1, 2, 3]
            for v in ::a
                a[0] = v
        "},
        indoc! {"
            a = [1, 2, 3]
            for v in a
                ::a[0] = v
        "},
    ] {
        assert_eq!(sema_error(src), modified_while_iterating("a"), "in:\n{src}");
    }
}

#[test]
fn writes_outside_the_walked_binding_are_accepted() {
    for src in [
        // After the loop.
        indoc! {"
            a = [1, 2, 3]
            for v in a
                v
            a[0] = 100
            a = [4, 5, 6]
        "},
        // Before the loop.
        indoc! {"
            a = [1, 2, 3]
            a[0] = 0
            for v in a
                v
        "},
        // A copy of the walked array.
        indoc! {"
            a = [1, 2, 3]
            for v in a
                b = a
                b[0] = v
        "},
        // Another array.
        indoc! {"
            a = [1, 2, 3]
            total = [0]
            for v in a
                total[0] += v
        "},
        // The source is a slice: a fresh array with no name, so the array it came from is free.
        indoc! {"
            a = [1, 2, 3]
            for v in a[0..1]
                a[2] = v
                a = [4, 5, 6]
        "},
        // The source is a literal.
        indoc! {"
            a = [1, 2, 3]
            for v in [1, 2]
                a[0] = v
        "},
        // In-place update through the indices, the idiom the rule points to.
        indoc! {"
            a = [1, 2, 3]
            for i in 0..<3
                a[i] = a[i] * 2
        "},
        // A range variable is evaluated once; reassigning it does not disturb the walk.
        indoc! {"
            r = 1..3
            for i in r
                r = 5..9
        "},
        // Writing a scalar in the body.
        indoc! {"
            a = [1, 2, 3]
            total = 0
            for v in a
                total += v
        "},
        // Sibling loops: the first loop's protection ends with it.
        indoc! {"
            a = [1, 2, 3]
            b = [4, 5, 6]
            for v in a
                b[0] = v
            for w in b
                a[0] = w
        "},
        // An inner loop over another array ends; the outer one only protects its own.
        indoc! {"
            a = [1, 2, 3]
            b = [4, 5, 6]
            for v in a
                for w in b
                    w
                b[0] = v
        "},
    ] {
        accepted(src);
    }
}

#[test]
fn a_function_local_and_a_global_of_the_same_name_are_different_bindings() {
    for src in [
        // Walks the global; writes a local `a`, which is a new binding in the function.
        indoc! {"
            a = [1, 2, 3]
            f(): int is
                for v in ::a
                    a = [v]
                0
            f()
        "},
        // Walks a local `a`; writes the global.
        indoc! {"
            a = [1, 2, 3]
            f(): int is
                a = [7, 8]
                for v in a
                    ::a[0] = v
                    ::a = [4, 5, 6]
                0
            f()
        "},
        // A loop in one function does not reach into another.
        indoc! {"
            a = [1, 2, 3]
            g(): void is
                ::a[0] = 9
            f(): int is
                for v in ::a
                    v
                g()
                0
            f()
        "},
    ] {
        accepted(src);
    }
}

#[test]
fn a_function_called_from_the_body_may_still_write_the_walked_global() {
    // KI-0009: sema checks only the body itself. The loop retains its source, so this is safe.
    accepted(indoc! {"
        a = [1, 2, 3]
        poke(): void is
            ::a[0] = 100
            ::a = [4, 5, 6]
        for v in a
            poke()
    "});
}

#[test]
fn modifying_while_iterating_carries_its_code() {
    assert_eq!(
        sema_code(indoc! {"
            a = [1, 2, 3]
            for v in a
                a[0] = v
        "}),
        DiagnosticCode::ModifiedWhileIterating
    );
}

// --- recursion (0022) ----------------------------------------------------------------------

#[test]
fn a_function_may_call_itself() {
    accepted(indoc! {"
        fact(n: int): int is
            if n <= 1
                return 1
            n * fact(n - 1)
        fact(5)
    "});
}

#[test]
fn functions_may_call_each_other_in_either_order() {
    accepted(indoc! {"
        is_even(n: int): bool is
            if n == 0
                return true
            is_odd(n - 1)
        is_odd(n: int): bool is
            if n == 0
                return false
            is_even(n - 1)
        is_even(10)
    "});
}

#[test]
fn a_cycle_of_three_with_a_way_out_is_accepted() {
    accepted(indoc! {"
        a(n: int): int is
            if n <= 0
                return 0
            b(n - 1)
        b(n: int): int is c(n)
        c(n: int): int is a(n)
        a(9)
    "});
}

#[test]
fn a_body_may_call_a_function_defined_below_it() {
    accepted(indoc! {"
        outer(n: int): int is inner(n) + 1
        inner(n: int): int is n * 2
        outer(3)
    "});
}

#[test]
fn a_forward_call_has_the_callee_s_type() {
    assert_eq!(
        root_type(indoc! {"
            y = half(3)
            half(n: int): float is n / 2
            y
        "}),
        PinpType::Float
    );
    assert_eq!(
        root_type("x = later('a')\nlater(s: str): str is s + '!'\nx"),
        PinpType::Str
    );
}

#[test]
fn a_recursive_call_is_type_checked_like_any_call() {
    for (call, what) in [
        ("f(n, 1)", "arity"),
        ("f(1.5)", "argument type"),
        ("f('x')", "str"),
    ] {
        let src = format!("f(n: int): int is\n    if n <= 0\n        return 0\n    {call}\n");
        assert!(
            matches!(sema_error(&src), SemaErrorKind::Type(_)),
            "{what}: `{call}` should be a type error"
        );
    }
}

#[test]
fn a_recursive_result_takes_part_in_expressions() {
    accepted(indoc! {"
        stars(n: int): str is
            if n <= 0
                return ''
            stars(n - 1) + '*'
        stars(3).len
    "});
}

#[test]
fn recursion_may_appear_in_any_expression_position() {
    for body in [
        "a = [1, 2, 3]\n    a[f(n - 1) mod 3]",
        "total = 0\n    for i in 0..f(n - 1)\n        total += i\n    total",
        "if f(n - 1) > 0\n        return 1\n    0",
        "b = [f(n - 1) for i in 1..2]\n    b[0]",
        "x = f(n - 1) if n > 5 else 0\n    x",
        "f(f(n - 1))",
    ] {
        accepted(&format!(
            "f(n: int): int is\n    if n <= 0\n        return 0\n    {body}\nf(3)\n"
        ));
    }
}

#[test]
fn a_parameter_may_have_the_function_s_name() {
    accepted(indoc! {"
        f(f: int): int is
            if f <= 0
                return 0
            f(f - 1)
        f(3)
    "});
}

#[test]
fn a_missing_return_is_still_reported_when_a_branch_recurses() {
    assert_eq!(
        sema_code(indoc! {"
            f(n: int): int is
                if n > 0
                    return f(n - 1)
        "}),
        DiagnosticCode::MissingReturn
    );
}

// --- PINP3012 duplicate-function ---

fn duplicate_function(name: &str) -> SemaErrorKind {
    coded(
        DiagnosticCode::DuplicateFunction,
        &format!("Function `{name}()` is already defined."),
    )
}

#[test]
fn a_second_definition_of_a_name_is_rejected() {
    assert_eq!(
        sema_error("f(): int is 1\nf(): int is 2\n"),
        duplicate_function("f")
    );
}

#[test]
fn a_duplicate_with_another_signature_is_still_a_duplicate() {
    assert_eq!(
        sema_error("f(n: int): int is n\nf(): str is 'x'\n"),
        duplicate_function("f")
    );
}

#[test]
fn a_duplicate_is_reported_even_if_nothing_calls_it() {
    assert_eq!(
        sema_error("f(): int is 1\ng(): int is 2\nf(): int is 3\nf(): int is 4\n"),
        duplicate_function("f")
    );
}

#[test]
fn a_duplicate_is_found_before_a_body_is_checked() {
    // Phase 1 sees both definitions, so the duplicate wins over the type error in the second body.
    assert_eq!(
        sema_error("f(): int is 1\nf(): int is 'x'\n"),
        duplicate_function("f")
    );
}

// --- PINP3013 global-used-before-assignment ---

fn global_too_late(call: &str, global: &str, via: Option<&str>) -> SemaErrorKind {
    let via = via
        .map(|name| format!(" (in `{name}()`)"))
        .unwrap_or_default();
    coded(
        DiagnosticCode::GlobalUsedBeforeAssignment,
        &format!("`{call}()` uses `::{global}`{via}, which is assigned only after this call."),
    )
}

#[test]
fn a_top_level_call_may_not_use_a_global_assigned_below_it() {
    assert_eq!(
        sema_error(indoc! {"
            x = show()
            total = 40
            show(): int is ::total
        "}),
        global_too_late("show", "total", None)
    );
}

#[test]
fn the_use_is_found_through_other_functions() {
    assert_eq!(
        sema_error(indoc! {"
            x = report()
            total = 40
            report(): int is summarise()
            summarise(): int is middle() + 1
            middle(): int is ::total
        "}),
        global_too_late("report", "total", Some("middle"))
    );
}

#[test]
fn the_use_is_found_through_a_cycle() {
    assert_eq!(
        sema_error(indoc! {"
            x = pong(3)
            total = 1
            ping(n: int): int is
                if n == 0
                    return ::total
                pong(n - 1)
            pong(n: int): int is ping(n)
        "}),
        global_too_late("pong", "total", Some("ping"))
    );
}

#[test]
fn every_kind_of_use_counts() {
    for (global, setup, body) in [
        ("total", "total = 1", "::total = 5\n    0"),
        ("total", "total = 1", "::total += 5\n    0"),
        ("a", "a = [0, 0]", "::a[0] = 1\n    0"),
        ("a", "a = [0, 0]", "::a[1]"),
        ("name", "name = 'x'", "f'{::name}'.len"),
    ] {
        let src = format!("x = use_it()\n{setup}\nuse_it(): int is\n    {body}\n");
        assert_eq!(
            sema_error(&src),
            global_too_late("use_it", global, None),
            "in:\n{src}"
        );
    }
}

#[test]
fn a_call_anywhere_in_top_level_code_is_checked() {
    for call_site in [
        "for i in 1..3\n    x = show()",
        "if true\n    x = show()",
        "x = twice(show())",
        "a = [show() for i in 1..3]",
        "x = 1 if show() > 0 else 2",
        "while show() > 100\n    x = 1",
    ] {
        let src = format!(
            "twice(n: int): int is n * 2\n{call_site}\ntotal = 40\nshow(): int is ::total\n"
        );
        assert_eq!(
            sema_error(&src),
            global_too_late("show", "total", None),
            "in:\n{src}"
        );
    }
}

#[test]
fn a_call_after_the_assignment_is_accepted_even_from_above_the_definition() {
    accepted(indoc! {"
        total = 40
        x = report()
        report(): int is summarise()
        summarise(): int is ::total + 2
    "});
}

#[test]
fn a_call_reaching_no_global_may_come_first() {
    accepted(indoc! {"
        x = later(2)
        total = 40
        later(n: int): int is n * 2
    "});
}

#[test]
fn calls_inside_function_bodies_are_not_checked_on_their_own() {
    // `first` calls `second`, which uses a global assigned later; only a top-level call can run
    // them, and the one here comes after the assignment.
    accepted(indoc! {"
        first(): int is second()
        total = 1
        second(): int is ::total
        x = first()
    "});
}

#[test]
fn a_local_named_like_a_late_global_is_not_a_use() {
    accepted(indoc! {"
        x = f()
        total = 1
        f(): int is
            total = 5
            total
    "});
}

#[test]
fn the_first_offending_call_is_reported() {
    assert_eq!(
        sema_error(indoc! {"
            x = second()
            y = first()
            total = 1
            first(): int is ::total
            second(): int is first()
        "}),
        global_too_late("second", "total", Some("first"))
    );
}

// --- PINP3014 unconditional-recursion ---

fn never_returns(message: &str) -> SemaErrorKind {
    coded(DiagnosticCode::UnconditionalRecursion, message)
}

fn calls_itself(name: &str) -> SemaErrorKind {
    never_returns(&format!(
        "`{name}()` calls itself on every path, so it can never return."
    ))
}

#[test]
fn a_function_without_a_base_case_is_rejected() {
    assert_eq!(
        sema_error("f(n: int): int is f(n - 1)\n"),
        calls_itself("f")
    );
}

#[test]
fn a_base_case_after_the_recursive_call_does_not_count() {
    assert_eq!(
        sema_error(indoc! {"
            f(n: int): int is
                x = f(n - 1)
                if n == 0
                    return 0
                x
        "}),
        calls_itself("f")
    );
}

#[test]
fn recursion_on_every_path_is_rejected_wherever_it_happens() {
    for body in [
        // every arm of an if/elif/else
        "if n > 0\n        return f(n - 1)\n    elif n < 0\n        return f(n + 1)\n    else\n        return f(1)",
        // a returned value
        "return f(n - 1)",
        // the condition of a while, which runs at least once
        "while f(n - 1) > 0\n        return 1\n    0",
        // the body of loop..until, which runs at least once
        "loop\n        x = f(n - 1)\n    until n > 0\n    0",
        // the source of a for
        "total = 0\n    for i in 0..f(n - 1)\n        total += i\n    total",
        // the left operand of and
        "if f(n - 1) > 0 and n > 0\n        return 1\n    0",
        // an argument of another call
        "g(f(n - 1))",
    ] {
        let src = format!("g(x: int): int is x\nf(n: int): int is\n    {body}\n");
        assert_eq!(sema_error(&src), calls_itself("f"), "in:\n{src}");
    }
}

#[test]
fn a_void_function_without_a_way_out_is_rejected() {
    assert_eq!(sema_error("f() is\n    f()\n"), calls_itself("f"));
}

#[test]
fn a_cycle_of_two_without_a_way_out_is_rejected() {
    assert_eq!(
        sema_error(indoc! {"
            ping(n: int): int is pong(n)
            pong(n: int): int is ping(n + 1)
        "}),
        never_returns(
            "`ping()` and `pong()` call each other on every path, so neither can return."
        )
    );
}

#[test]
fn a_cycle_of_three_is_reported_at_its_first_member_in_cycle_order() {
    assert_eq!(
        sema_error(indoc! {"
            a(n: int): int is c(n)
            b(n: int): int is a(n + 1)
            c(n: int): int is b(n - 1)
        "}),
        never_returns("`a()`, `c()` and `b()` call each other on every path, so none can return.")
    );
}

#[test]
fn a_function_that_only_calls_into_a_cycle_is_not_itself_reported() {
    // `entry` never returns either, but the mistake is in the cycle; it is reported there.
    assert_eq!(
        sema_error(indoc! {"
            entry(n: int): int is ping(n)
            ping(n: int): int is pong(n)
            pong(n: int): int is ping(n + 1)
        "}),
        never_returns(
            "`ping()` and `pong()` call each other on every path, so neither can return."
        )
    );
}

#[test]
fn a_way_out_on_any_path_is_accepted() {
    for body in [
        // a base case in an arm
        "if n <= 0\n        return 0\n    f(n - 1)",
        // recursion only in a while body, which may not run
        "while n > 100\n        return f(n - 1)\n    0",
        // recursion only in a for body
        "total = 0\n    for i in 1..n\n        total += f(i - 1)\n    total",
        // recursion only in the right operand of and / or
        "if n > 0 and f(n - 1) > 0\n        return 1\n    0",
        "if n <= 0 or f(n - 1) > 0\n        return 1\n    0",
        // recursion only in one branch of an if expression
        "x = f(n - 1) if n > 0 else 0\n    x",
        // a break leaves loop..until before the call
        "loop\n        if n <= 0\n            break\n        return f(n - 1)\n    until false\n    0",
        // a labelled break from an inner loop leaves both
        "loop @outer\n        while true\n            if n <= 0\n                break @outer\n            return f(n - 1)\n    until false\n    0",
    ] {
        accepted(&format!("f(n: int): int is\n    {body}\nf(3)\n"));
    }
}

#[test]
fn an_endless_loop_without_recursion_is_not_reported() {
    accepted(indoc! {"
        spin(): int is
            loop
                x = 1
            until false
            0
    "});
}

#[test]
fn a_missed_case_is_left_to_the_runtime_guard() {
    // The analysis does not fold constants: `if false` counts as a way out. Not an error here;
    // PINP3015 (below) or the stack guard catches what this misses.
    accepted(indoc! {"
        f(n: int): int is
            if false
                return 0
            f(n - 1)
    "});
}

// --- PINP3015 unchanged-recursion ---

fn unchanged(name: &str) -> SemaErrorKind {
    coded(
        DiagnosticCode::UnchangedRecursion,
        &format!(
            "`{name}()` calls itself with its own parameters unchanged, so this call can never return."
        ),
    )
}

#[test]
fn a_self_call_with_the_same_parameter_is_rejected() {
    assert_eq!(
        sema_error(indoc! {"
            fact(n: int): int is
                if n <= 1
                    return 1
                n * fact(n)
        "}),
        unchanged("fact")
    );
}

#[test]
fn several_parameters_in_order_are_rejected() {
    assert_eq!(
        sema_error(indoc! {"
            gcd(a: int, b: int): int is
                if b == 0
                    return a
                gcd(a, b)
        "}),
        unchanged("gcd")
    );
}

#[test]
fn an_unchanged_call_on_a_path_never_taken_is_still_rejected() {
    assert_eq!(
        sema_error(indoc! {"
            f(n: int): int is
                if false
                    return f(n)
                n
        "}),
        unchanged("f")
    );
}

#[test]
fn a_function_without_parameters_calling_itself_is_unchanged() {
    assert_eq!(
        sema_error(indoc! {"
            f(): int is
                if false
                    return 1
                f()
        "}),
        unchanged("f")
    );
}

#[test]
fn a_call_that_never_returns_is_reported_as_unconditional_first() {
    assert_eq!(sema_error("f(n: int): int is f(n)\n"), calls_itself("f"));
}

#[test]
fn changed_state_is_accepted() {
    for program in [
        // an argument changes
        "gcd(a: int, b: int): int is\n    if b == 0\n        return a\n    gcd(b, a mod b)\ngcd(12, 8)",
        // a constant argument
        "f(n: int): int is\n    if n == 0\n        return 0\n    f(0)\nf(3)",
        // a parameter is assigned
        "f(n: int): int is\n    if n <= 0\n        return 0\n    n -= 1\n    f(n)\nf(3)",
        // a global is written
        "count = 0\nf(n: int): int is\n    if ::count > 3\n        return n\n    ::count += 1\n    f(n)\nf(3)",
        // another function is called, which may write a global
        "count = 0\nbump() is\n    ::count += 1\nf(n: int): int is\n    if ::count > 3\n        return n\n    bump()\n    f(n)\nf(3)",
        // a for variable with the parameter's name is another binding
        "f(n: int): int is\n    if n <= 0\n        return 0\n    total = 0\n    for n in 0..<1\n        total += f(n)\n    total\nf(3)",
        // so is a comprehension variable
        "f(n: int): int is\n    if n <= 0\n        return 0\n    b = [f(n) for n in 0..<1]\n    b[0]\nf(3)",
        // a str parameter changes
        "f(s: str): int is\n    if s.len > 3\n        return 0\n    f(s + 'x')\nf('')",
    ] {
        accepted(program);
    }
}

#[test]
fn a_call_in_the_statement_that_first_assigns_the_global_comes_before_it() {
    // The global holds a value only once its whole statement has run.
    for first_assignment in [
        "total = report()",
        "total, x = 1, report()",
        "x = total = report()",
    ] {
        let src = format!("{first_assignment}\nreport(): int is ::total\n");
        assert_eq!(
            sema_error(&src),
            global_too_late("report", "total", None),
            "in:\n{src}"
        );
    }
    accepted("total = 1\ntotal = report()\nreport(): int is ::total\n");
}

#[test]
fn a_name_assigned_inside_a_top_level_block_is_not_a_global() {
    // Block-scoped at the top level too, so a function cannot use it at all.
    assert!(matches!(
        sema_error("if true\n    total = 1\nf(): int is ::total\n"),
        SemaErrorKind::UnknownSymbol(_)
    ));
}
