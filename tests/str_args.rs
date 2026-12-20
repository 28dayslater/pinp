// SPDX-License-Identifier: MIT-0

//! End-to-end `str` function arguments (0020): the values that reach a function, the caller's
//! strings left untouched, and the argument shapes the ownership rules treat differently. The
//! freeing of each shape is checked in `memory_leaks.rs`.

mod common;
use common::{eval_bool, eval_int, eval_str};
use indoc::indoc;

#[test]
fn the_spec_examples() {
    assert_eq!(
        eval_str(indoc! {"
            shout(text: str): str is
                text + '!'

            longer(a: str, b: str): str is a if a.len >= b.len else b

            shout(longer('Grandpa', 'pinp'))
        "}),
        "Grandpa!"
    );
}

#[test]
fn inline_heap_and_empty_strings_arrive_intact() {
    for text in [
        "",
        "a",
        "fifteen bytes!!",
        "sixteen bytes!!!",
        "a string well past the inline maximum",
    ] {
        let src = format!(
            indoc! {"
                echo(s: str): str is s
                echo('{0}')
            "},
            text
        );
        assert_eq!(eval_str(&src), text);
    }
}

#[test]
fn a_reassigned_parameter_leaves_the_callers_variable_untouched() {
    assert_eq!(
        eval_str(indoc! {"
            bang(s: str): str is
                s += '!'
                s = s + s
                s
            x = 'a string well past the inline maximum'
            y = bang(x)
            x + '|' + y
        "}),
        "a string well past the inline maximum|a string well past the inline maximum!a string well past the inline maximum!"
    );
}

#[test]
fn every_kind_of_argument() {
    assert_eq!(
        eval_str(indoc! {"
            tag(s: str): str is '<' + s + '>'
            make(): str is 'made'
            x = 'var'
            n = 7
            tag('lit') + tag(x) + tag(x + '+') + tag(str(n)) + tag(f'n={n}') + tag(make()) + tag('t' if n > 0 else 'f')
        "}),
        "<lit><var><var+><7><n=7><made><t>"
    );
}

#[test]
fn a_parameter_is_passed_on_through_a_chain_of_calls() {
    assert_eq!(
        eval_str(indoc! {"
            inner(s: str): str is s + '3'
            middle(s: str): str is inner(s + '2')
            outer(s: str): str is middle(s + '1')
            outer('a string well past the inline maximum ')
        "}),
        "a string well past the inline maximum 123"
    );
}

#[test]
fn nested_calls_pass_results_straight_on() {
    assert_eq!(
        eval_str(indoc! {"
            wrap(s: str): str is '(' + s + ')'
            wrap(wrap(wrap('x')))
        "}),
        "(((x)))"
    );
}

#[test]
fn the_same_variable_passed_twice() {
    assert_eq!(
        eval_str(indoc! {"
            pair(a: str, b: str): str is a + '|' + b
            x = 'a string well past the inline maximum'
            pair(x, x)
        "}),
        "a string well past the inline maximum|a string well past the inline maximum"
    );
}

#[test]
fn str_parameters_mixed_with_other_types_in_any_order() {
    assert_eq!(
        eval_str(indoc! {"
            pick(n: int, s: str, x: float, b: bool, t: str): str is s + n if b and x > 1.0 else t
            pick(4, 'yes', 1.5, true, 'no') + pick(4, 'yes', 0.5, true, 'no')
        "}),
        "yes4no"
    );
}

#[test]
fn more_str_arguments_than_there_are_argument_registers() {
    assert_eq!(
        eval_str(indoc! {"
            join7(a: str, b: str, c: str, d: str, e: str, f: str, g: str): str is a + b + c + d + e + f + g
            long = 'a string well past the inline maximum'
            join7('1', long, '3', '4', long, '6', '7')
        "}),
        "1a string well past the inline maximum34a string well past the inline maximum67"
    );
}

#[test]
fn comparisons_and_length_on_parameters() {
    assert!(eval_bool(indoc! {"
        ordered(a: str, b: str, c: str): bool is a < b and b < c and a != c
        ordered('apple', 'banana', 'cherry')
    "}));
    assert_eq!(
        eval_int(indoc! {"
            total(a: str, b: str): int is a.len + b.len
            total('café', 'a string well past the inline maximum')
        "}),
        5 + 37
    );
}

#[test]
fn a_global_rebound_by_the_callee_does_not_change_its_argument() {
    assert_eq!(
        eval_str(indoc! {"
            g = 'a string well past the inline maximum'
            keep(s: str): str is
                ::g = 'replaced'
                s
            keep(g) + '|' + g
        "}),
        "a string well past the inline maximum|replaced"
    );
}

#[test]
fn a_global_rebound_by_a_later_argument_is_copied_before() {
    assert_eq!(
        eval_str(indoc! {"
            g = 'a string well past the inline maximum'
            both(a: str, b: str): str is a + '|' + b
            rebind(): str is
                ::g = 'replaced'
                'later'
            both(g, rebind())
        "}),
        "a string well past the inline maximum|later"
    );
}

#[test]
fn an_argument_left_of_hoisted_code() {
    // The if-expression is hoisted ahead of the call, so `x` is saved first.
    assert_eq!(
        eval_str(indoc! {"
            both(a: str, b: str): str is a + '|' + b
            x = 'a string well past the inline maximum'
            c = true
            both(x, 'yes' if c else 'no')
        "}),
        "a string well past the inline maximum|yes"
    );
}

#[test]
fn a_void_function_stores_its_argument() {
    assert_eq!(
        eval_str(indoc! {"
            g = ''
            remember(s: str) is
                ::g = s
            remember('a string well past the inline maximum')
            g
        "}),
        "a string well past the inline maximum"
    );
}

#[test]
fn an_early_return_of_a_parameter() {
    assert_eq!(
        eval_str(indoc! {"
            first_nonempty(a: str, b: str): str is
                if a.len > 0
                    return a
                b
            first_nonempty('', 'second') + first_nonempty('first', 'second')
        "}),
        "secondfirst"
    );
}

#[test]
fn a_str_argument_in_a_loop() {
    assert_eq!(
        eval_int(indoc! {"
            size(s: str): int is s.len
            t = 0
            word = 'ab'
            for i in 1..100
                t += size(word)
            t
        "}),
        200
    );
}
