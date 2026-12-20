// SPDX-License-Identifier: MIT-0

//! End-to-end recursion (0022): functions calling themselves and each other, forward calls, and
//! the stack guard that turns runaway recursion into a runtime error.

mod common;
use common::{eval_bool, eval_int, eval_result, eval_str};
use indoc::indoc;
use pinp::codegen::PinpJit;

/// Runs `body` on a fresh thread with a stack of `bytes`, so a test controls how deep recursion
/// may go instead of inheriting the test harness's default.
fn on_stack<T: Send + 'static>(bytes: usize, body: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(bytes)
        .spawn(body)
        .expect("thread should start")
        .join()
        .expect("thread should not panic")
}

const MIB: usize = 1024 * 1024;

const RUNAWAY: &str = indoc! {"
    down(n: int): int is
        if n == 0
            return 0
        down(n + 1) + 1
    down(1)
"};

const RUNAWAY_ERROR: &str = "Stack overflow in `down()`: the recursion is too deep.";

#[test]
fn the_spec_examples() {
    assert_eq!(
        eval_int(indoc! {"
            fact(n: int): int is
                if n <= 1
                    return 1
                n * fact(n - 1)
            fact(20)
        "}),
        2_432_902_008_176_640_000
    );
    assert!(eval_bool(indoc! {"
        is_even(n: int): bool is
            if n == 0
                return true
            is_odd(n - 1)

        is_odd(n: int): bool is
            if n == 0
                return false
            is_even(n - 1)

        is_even(10)
    "}));
}

#[test]
fn classic_recursive_functions() {
    let fib = "fib(n: int): int is\n    if n < 2\n        return n\n    fib(n - 1) + fib(n - 2)\n";
    assert_eq!(eval_int(&format!("{fib}fib(20)")), 6765);
    let gcd = "gcd(a: int, b: int): int is\n    if b == 0\n        return a\n    gcd(b, a mod b)\n";
    assert_eq!(eval_int(&format!("{gcd}gcd(1071, 462)")), 21);
    assert_eq!(
        eval_int(indoc! {"
            ack(m: int, n: int): int is
                if m == 0
                    return n + 1
                if n == 0
                    return ack(m - 1, 1)
                ack(m - 1, ack(m, n - 1))
            ack(2, 3)
        "}),
        9
    );
}

#[test]
fn odd_results_of_mutual_recursion() {
    let pair = indoc! {"
        is_even(n: int): bool is
            if n == 0
                return true
            is_odd(n - 1)
        is_odd(n: int): bool is
            if n == 0
                return false
            is_even(n - 1)
    "};
    assert!(!eval_bool(&format!("{pair}is_even(7)")));
    assert!(eval_bool(&format!("{pair}is_odd(7)")));
    assert!(eval_bool(&format!("{pair}is_even(0)")));
}

#[test]
fn a_top_level_call_may_precede_the_definition() {
    assert_eq!(
        eval_int(indoc! {"
            x = twice(21)
            twice(n: int): int is n * 2
            x
        "}),
        42
    );
}

#[test]
fn a_global_assigned_above_a_forward_call_is_read() {
    assert_eq!(
        eval_int(indoc! {"
            total = 40
            x = report()
            report(): int is summarise()
            summarise(): int is ::total + 2
            x
        "}),
        42
    );
}

#[test]
fn recursion_builds_and_returns_strings() {
    assert_eq!(
        eval_str(indoc! {"
            repeat(text: str, n: int): str is
                if n == 0
                    return ''
                text + repeat(text, n - 1)
            repeat('ab', 4)
        "}),
        "abababab"
    );
}

#[test]
fn each_frame_has_its_own_array_locals() {
    assert_eq!(
        eval_int(indoc! {"
            sum_down(n: int): int is
                if n == 0
                    return 0
                a = [n, n, n]
                rest = sum_down(n - 1)
                a[0] + rest
            sum_down(100)
        "}),
        5050
    );
}

#[test]
fn recursion_writes_a_global_on_the_way_down() {
    assert_eq!(
        eval_int(indoc! {"
            calls = 0
            count(n: int) is
                ::calls += 1
                if n > 0
                    count(n - 1)
            count(9)
            calls
        "}),
        10
    );
}

#[test]
fn deep_but_finite_recursion_completes() {
    let value = on_stack(64 * MIB, || {
        PinpJit::new("depth(n: int): int is\n    if n == 0\n        return 0\n    1 + depth(n - 1)\ndepth(100000)")
            .expect("should compile")
            .run()
    });
    assert_eq!(value, Ok(pinp::codegen::PinpValue::Int(100_000)));
}

#[test]
fn runaway_recursion_is_a_runtime_error() {
    assert_eq!(eval_result(RUNAWAY), Err(RUNAWAY_ERROR.to_string()));
}

#[test]
fn runaway_recursion_on_a_small_stack_is_still_an_error() {
    let result = on_stack(256 * 1024, || {
        PinpJit::new(RUNAWAY).expect("should compile").run()
    });
    assert_eq!(result, Err(RUNAWAY_ERROR.to_string()));
}

#[test]
fn the_same_program_overflows_again_on_a_second_run() {
    let results = on_stack(2 * MIB, || {
        let jit = PinpJit::new(RUNAWAY).expect("should compile");
        (jit.run(), jit.run())
    });
    assert_eq!(results.0, Err(RUNAWAY_ERROR.to_string()));
    assert_eq!(results.1, Err(RUNAWAY_ERROR.to_string()));
}

#[test]
fn a_program_runs_normally_after_another_overflowed_on_the_thread() {
    let results = on_stack(2 * MIB, || {
        let failed = PinpJit::new(RUNAWAY).expect("should compile").run();
        let fine =
            PinpJit::new("f(n: int): int is\n    if n == 0\n        return 7\n    f(n - 1)\nf(50)")
                .expect("should compile")
                .run();
        (failed, fine)
    });
    assert_eq!(results.0, Err(RUNAWAY_ERROR.to_string()));
    assert_eq!(results.1, Ok(pinp::codegen::PinpValue::Int(7)));
}

#[test]
fn mutual_runaway_recursion_names_one_of_the_cycle() {
    let error = eval_result(indoc! {"
        is_even(n: int): bool is
            if n == 0
                return true
            is_odd(n - 1)
        is_odd(n: int): bool is
            if n == 0
                return false
            is_even(n - 1)
        is_even(-1)
    "})
    .expect_err("negative input never reaches 0");
    assert!(
        [
            "Stack overflow in `is_even()`: the recursion is too deep.",
            "Stack overflow in `is_odd()`: the recursion is too deep.",
        ]
        .contains(&error.as_str()),
        "unexpected error: {error}"
    );
}

#[test]
fn a_non_recursive_program_is_unaffected_by_the_guard() {
    assert_eq!(
        eval_int("a(): int is b() + 1\nb(): int is c() + 1\nc(): int is 1\na()"),
        3
    );
}
