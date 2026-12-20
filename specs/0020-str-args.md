[Human]

# `str` function arguments

A function can take strings as arguments:

```
greet(name: str, times: int): str is
    f'hello {name} ' * times    # str * int is not yet implemented (planned with the str API)

shout(text: str): str is
    text + '!'

longer(a: str, b: str): str is a if a.len >= b.len else b

shout(longer('Grandpa', 'pinp'))
```

An argument may be reassigned inside the function like any other variable; the caller's string is
never affected.

Out of scope: `str` elements in arrays, mutable strings, default argument values.

[AI]

## Goal

Lift sema's "String parameters are not yet supported." and give `str` arguments a freeing model.

## Decisions (2026-11-13)

1. **The callee owns its string arguments** (human). The caller hands over a string of its own:
   an owned argument — a literal, a join, a conversion, a call's result — is moved; a borrowed
   one — a read of a variable — is copied (`str_copy`). A string of up to 15 bytes is held inline
   in the two words passed in registers, so its copy allocates nothing.
2. **A parameter is an ordinary `str` slot.** The callee frees it on exit with its other slots,
   a reassignment frees the old value first, and a parameter returned as the result is copied
   before the frees — all existing rules of `desugar/ownership.rs`, unchanged.
3. **Evaluation order makes a global argument safe.** `f(::g, h())` copies `::g` before `h` runs,
   so `h` rebinding `::g` cannot free the string `f` receives.

## Changes

- **Sema:** drop the `str` parameter rejection. Argument checking already uses `assignable`;
  nothing converts to `str` implicitly, so `f(5)` against `s: str` stays an error.
- **Desugar:** `call` passes each `str` argument through `owned`. An earlier argument saved
  ahead of a later one's hoisted code lands in a temporary slot and is copied out of it; that
  extra copy is left to the planned copy-elision pass.
- **Backend:** none — a `str` parameter is already two `I64` words.
- **Analyses:** none — freeing is not reading, so an unread `str` parameter behaves like an unread
  `int` one (not reported).

## Test plan

- `src/sema/tests.rs`: `str` parameters accepted, in every position and mixed with other types;
  each operation on a parameter typed; non-`str` arguments to `str` parameters and the reverse
  rejected; reassignment to a non-`str` rejected; arity still checked.
- `src/desugar/tests.rs`: literal and call-result arguments moved, local and global ones copied,
  the callee frees its parameter, returns a copy of it, frees the old value on reassignment, and a
  copied argument evaluated before a later argument's call.
- `tests/str_args.rs`: values through the JIT — inline and heap strings, the caller's variable
  untouched, chains, the same variable twice, many parameters (stack-passed words), a global
  rebound by the callee.
- `tests/string_leaks.rs`: every shape above balanced.

## Implementation notes (2026-11-13)

As designed: sema's rejection removed, and `call` passes each `str` argument through `owned`.
Test corrections: the two recursion tests were dropped — a function cannot call itself yet
("Call to undefined function"), so recursion arrives with its own iteration, 0022; two desugar tests
compared indented IR fragments with `contains` and now pin the whole function.

**Status:** 1,461 tests pass; clippy and rustfmt clean.
