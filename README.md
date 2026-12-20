# PINP - PINP Is Not Python

## A programming language project that starts small but aims beyond a toy implementation.

PINP is developed by Greg Burek together with Claude (Anthropic), an AI partner and the main force
that makes things previously impossible possible and normal.

**Platform:** only Linux is supported at this time.

### Project values

PINP is open-source software released under the MIT No Attribution License (MIT-0): anyone may
use, copy, change, and redistribute it for any purpose, without even keeping a notice. We publish
it for the general interest of humanity. The license imposes no restrictions based on nationality,
government, organization, or field of use, and this statement is not part of it and does not
modify it.

We, the project's maintainers, nevertheless intend PINP to serve democratic, educational, scientific,
and other civilian purposes, and the defence of free societies. We oppose the use of PINP by the
governments, armed forces, intelligence services, or security apparatuses of Russia, Iran,
North Korea, China, or other authoritarian states for aggression, repression, surveillance,
censorship, or other violations of human rights. This is not directed at the people of these
countries, who are often the first victims of such regimes.

We explicitly support the use of PINP by nations, their armed forces and allies, civil-defence
organizations, and individuals to defend against aggression by the mentioned states, including
military, cyber, and intelligence defence.

We recognize that authoritarian regimes are unlikely to respect a software license or a
non-binding statement such as this, and that preventing such use may be practically impossible.

If you use our work to harm or oppress others, the license may not stop you. God will judge you.

### Our ambition is to implement a language that:

- Reads like pseudocode.
- Minimizes syntactic noise while preserving explicit semantics.
- Feels like Python without trying to be Python.
- Is statically typed with local type inference.
- Is fast enough for everyday use: programs are compiled to native code the moment they run.

We develop PINP with a professional AI-augmented software engineering workflow:

- Specification-driven development.
- Obsessively test-driven (red → green → refactor): tests, including adversarial ones that try to
  break the code, come before any implementation.
- Review-driven development using both human and alternative AI models.
- Continuous human supervision throughout.
- Small iterations, further divided when necessary (reviews at each step).
- Proper git workflow and scope control.

Testing is a continuous focus, and we aim for test coverage at the top of the industry:

- Our tests exercise over 95% of the compiler's code, measured with
  [`cargo llvm-cov`](https://github.com/taiki-e/cargo-llvm-cov) (97.6% at the time of writing).
- Language test coverage, meaning every language feature and rule exercised by a test, is a
  separate goal; we aim for close to 100%.
- For every release we will run code coverage and mutation testing
  ([`cargo mutants`](https://mutants.rs), which deliberately breaks the code to check that some
  test notices) and report the results in its release notes.
- We aspire to meet MC/DC (modified condition/decision coverage), the coverage standard
  required of the most safety-critical avionics software: every condition in every decision is
  shown by a test to change the outcome on its own. We are not there yet, but we will.
  We know of no tool that measures MC/DC for Rust code yet, so that is a challenge to overcome
  too.

AI-augmented development makes this level of rigour practical for a small team. PINP is a work in
progress, so gaps do turn up; when they do, we add the missing tests.

### How PINP runs your code

PINP is a just-in-time compiler: every time you run a program, it is compiled to native machine
code and executed straight away. Life is too short to re-invent backend compiler technology, so
we build PINP on an existing code generator rather than writing our own.

That code generator is [Cranelift](https://cranelift.dev). LLVM is an amazing piece of engineering,
and we started PINP on it — but it is too bulky for a compiler that always compiles at run time,
which is what PINP wants to be. LLVM is large, slow to start, and built to squeeze the last bit of
speed out of programs compiled ahead of time. Cranelift is designed for exactly PINP's case: it
compiles quickly, keeps PINP a small, self-contained program, and, like PINP, is written in Rust.

We plan ahead-of-time (AOT) compilation for the future.

### An early taste of how it feels

Indentation blocks, inferred local types, no braces or semicolons.
Types appear on parameters and return values, and wherever needed to disambiguate.

```
sum_to(n: int): float is
    i, s = 0, .0 # Python style declarations, but types are inferred (i: int, s: float)
    # No () around condition like in C and no trailing : like in Python
    while i < n
        s, i = s + i/2, i+1
    s  # The last expression is the function's value

sum_to(5)  # 5.0
```

`if`/`else` is an expression, functions can be one-liners:

```
max(a: int, b: int): int is a if a > b else b

max(3, 9)
```

`return` leaves a function early:

```
sign(n: int): int is
    if n < 0
        return -1
    if n == 0
        return 0
    1
```

#### Loops

`while` tests before each pass; `loop … until` (or `loop … while`) runs the body first and tests
after it:

```
i = 1
while i < 100
    i *= 2
i  # 128

n = 0
loop
    n += 1
until n * n > 50
n  # 8
```

`for … in` walks a range. `..` includes the end, `..<` stops before it, `..>` counts down to just
above it, and `:step` sets the step:

```
for i in 1..5       # 1, 2, 3, 4, 5
for i in 0..<5      # 0, 1, 2, 3, 4
for i in 10..>0:-3  # 10, 7, 4, 1
for i in 1..10:4    # 1, 5, 9
for i in 5..1       # 5, 4, 3, 2, 1
```

It walks arrays too — the values alone, or each index with its value — and matrices, row by row,
with the row and column if asked for:

```
total = 0
for v in [3, 1, 4]
    total += v               # 8

for i, v in [3, 1, 4]
    total += i * v           # 0*3 + 1*1 + 2*4

for r, c, v in [1, 2; 3, 4]
    if r == c
        total += v           # the diagonal: 1 + 4
```

The same `for` builds an array in one line:

```
squares = [i * i for i in 1..5]  # [1, 4, 9, 16, 25]
```

`continue` skips to the next pass and `break` leaves the loop:

```
odd = 0
for i in 1..10
    if i mod 2 == 0
        continue
    odd += i
odd  # 25
```

A trailing `@label` names a loop, so `break` and `continue` can reach it from inside another:

```
found = 0
for i in 1..9 @rows
    for j in 1..9
        if i * j == 42
            found = i * 10 + j
            break @rows
found  # 67
```

There is no language manual yet. For the time being, the specs and tests give an idea of the
intended syntax.

Note: this is very much a work in progress. There is a long way ahead.
