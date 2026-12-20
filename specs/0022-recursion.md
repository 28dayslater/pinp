[Human]

# Recursion

A function may call itself, and functions may call each other, in any order of definition:

```
fact(n: int): int is
    if n <= 1
        return 1
    n * fact(n - 1)

is_even(n: int): bool is
    if n == 0
        return true
    is_odd(n - 1)          # defined below: no forward declaration

is_odd(n: int): bool is
    if n == 0
        return false
    is_even(n - 1)
```

"I don't want to have a dumb recursion. I want PINP to error out on some known gotchas. PINP is
not C and more like Rust about checks. If there is a way to detect a stupid coding error, PINP
should detect and explain." No forward declarations: they would be noise.

Runaway recursion stops with an error that names the function; it never crashes the process.

[AI]

## Goal

Lift define-before-use for calls, without forward declarations and without letting a call reach
a global before it is assigned. Turn the two recursion mistakes that are certain into errors,
and stack exhaustion into a runtime error.

## Where PINP stands

- Sema registers a function's signature only after checking its body
  ([`analyzer.rs:122`](../src/sema/analyzer.rs)): "a call can reach a function only after its
  definition (so no forward references and no recursion)". Calling one first is
  `Call to undefined function` (`call_before_definition_is_error`).
- Desugar already declares every function before desugaring any body
  ([`desugar/mod.rs:36`](../src/desugar/mod.rs)), and Cranelift declares every function before
  defining any ([`codegen/cranelift/mod.rs:197`](../src/codegen/cranelift/mod.rs)). The backend
  needs nothing to call forward or recursively.
- Two definitions with one name are not detected anywhere: the later one silently wins in sema
  and in desugar's `function_ids`. Harmless while a call sees only what is above it; ambiguous
  once it can see below.
- A `::name` inside a function resolves only against globals assigned above the function
  (`lookup_global`, scope frame 0 as it stands when the body is checked).
- Runtime errors leave through `pinp_runtime_error`, a `longjmp` to `pinp_run`
  ([`shim.c`](../src/runtime/shim.c)). Nothing guards the stack: deep recursion would run into
  the guard page and kill the process with SIGSEGV.
- The analysis layer reports warnings, on request (`analysis::check`); `PinpJit::new` runs parse,
  sema and the backend only. An error has to come from sema.

## Decisions (2026-12-19)

1. **Two phases in sema** (human: no forward declarations). Phase 1 records every function's
   signature; phase 2 checks the bodies and the top-level code as today. A call may name a
   function defined anywhere, itself included. Signatures are complete in the header (no return
   type means `Void`), so phase 1 needs no body.
2. **Duplicate function names are an error,** PINP3012 `duplicate-function`, at the second
   definition's name: `Function \`f()\` is already defined.` With calls reaching in both
   directions, which of two `f`s a call meant has no answer.
3. **A top-level call may not reach a global before it is assigned** (D1, human). Function
   definitions do nothing at run time, so what a top-level call can break is limited to the
   globals the functions it reaches use. The rule:

   > A top-level call is accepted if every global used by any function it can reach is assigned
   > above the call.

   - *Used* is any `::name` in a function body: a read, a write, an element write, an f-string
     hole. A write is included because an element write through a global that is not yet
     assigned writes through a null pointer.
   - *Reach* is the transitive closure of the call graph, cycles included.
   - *Above* compares source positions with the first top-level assignment of the global.
   - Error PINP3013 `global-used-before-assignment`, at the call:
     ``\`report()\` uses `::total`, which is assigned only after this call.`` When the use is in a
     function the call reaches through others: ``\`report()\` uses `::total` (in `summarise()`),
     which is assigned only after this call.``
   - Calls inside function bodies are not checked: they run only when a top-level call reaches
     them, and that call is checked for everything it reaches.
   - The rule inside function bodies is unchanged: `::name` must be assigned above the function.
     It is what keeps each function's requirement at or above its own definition.

   Rejected: requiring every reachable function to be defined above the call (refuses script
   order, helpers below the code, even when no global is involved); checking globals at run time
   (a cost on every read, and a flag per global).
4. **Recursion that can never return is an error** (D3 part A, human). PINP3014
   `unconditional-recursion`, at the function's name. A function *must call* `g` when every path
   from its entry to a `return` or to its end calls `g`. When the must-call relation has a cycle,
   none of its functions can return:
   - ``\`f()\` calls itself on every path, so it can never return.``
   - ``\`is_even()\` and \`is_odd()\` call each other on every path, so neither can return.``
   - three or more: ``\`a()\`, \`b()\` and \`c()\` call each other on every path, so none can return.``

   Reported once per cycle, at the member defined first, naming the members in cycle order from
   it. The analysis is conservative (below): it may miss a case, never report a function that
   can return. A function with no path to an exit at all (an endless `loop`) is not reported:
   that is not recursion.
5. **A self-call with the function's own parameters, unchanged, is an error** (D3 part A).
   PINP3015 `unchanged-recursion`, at the call:
   ``\`fact()\` calls itself with its own parameters unchanged, so this call can never return.``
   Reported when all hold:
   - each argument is the parameter in the same position, as a bare name;
   - the function assigns no parameter anywhere;
   - it binds no `for` variable or comprehension variable with a parameter's name (that name
     would then be another binding);
   - it writes no global (`::x = …`, `::a[i] = …`, compound forms);
   - it calls no function other than itself.

   Then the inner call starts from the same parameters and globals as the outer one, and PINP
   has no input, so it repeats forever. A call on a path that is never taken is still reported:
   it is either dead or endless, and both are mistakes. Mutual recursion with unchanged
   arguments is not covered.
6. **A runtime stack guard** (D2, human). Every function except the entry compares the stack
   pointer, on entry, with a limit, and raises the runtime error
   `Stack overflow in \`f()\`: the recursion is too deep.` The limit is the low end of the running
   thread's stack plus a 64 KiB margin for the runtime's own calls, computed by
   `pinp_stack_limit()` in the shim (`pthread_getattr_np`). The entry calls it once and stores the
   result in a module global, which each function loads: one load, one compare, one branch per
   call. Rejected: Cranelift's own `stack_limit`, which traps (a signal, not an error message);
   catching SIGSEGV on an alternate stack (process-wide signal handlers inside a library); a call
   depth counter (a load and a store on every call and return, and a depth that means nothing
   for frames of different sizes).
7. **Frames left by a runtime error are not freed** (preserved). Every runtime error leaves by
   `longjmp`, so the strings and arrays of the frames it skips leak. That was true before 0022;
   deep recursion makes it larger. A new ledger row, KI-0010, records it.

## Must-call analysis (decision 4)

A walk over each function's AST, in `src/sema/recursion.rs`, after phase 2. It carries the set of
functions called so far on the current path, and meets paths by intersection:

| construct | rule |
|---|---|
| sequence | left to right; a statement that cannot complete ends the walk of its block |
| call | arguments left to right, then the callee joins the set (user functions only) |
| `and`, `or` | the left operand only; the right one may not run (its `return`s are still collected) |
| `if` (statement or expression) | each condition runs once the previous one is false; the result is the intersection of the arms, and of the last condition when there is no `else` |
| `while` | the condition runs at least once; the body may not run |
| `loop … until` | the body runs at least once, then the condition; a `break` leaves with what it had |
| `for`, comprehension | the source runs; the body or element may not run |
| `return` | its value runs, then the set is recorded as one exit |
| `break`, `continue` | the set joins the loop it names (or the innermost) |

The function must call what every exit has: the intersection of its recorded exits and its
normal end. A function with no exit has no must-call set. Iterating a loop only adds calls, so
one pass over each body is exact for this question; no fixpoint is needed.

## Changes

- **Sema** (`src/sema/mod.rs`, `analyzer.rs`): phase 1; duplicate check; each function records
  the globals it uses (with the first position of each) and the functions it calls; top-level
  calls are recorded with their positions. After phase 2: the D1 check, then
  `recursion::check` (decisions 4 and 5). Fail-fast as today: the first error stops.
- **Diagnostics**: PINP3012 `duplicate-function`, PINP3013 `global-used-before-assignment`,
  PINP3014 `unconditional-recursion`, PINP3015 `unchanged-recursion`, all errors.
- **Runtime** (`shim.c`, `pinp_runtime.h`, `build.rs`): `pinp_stack_limit()`, exported.
- **Backend** (`codegen/cranelift`): a module global for the limit; the entry stores it; every
  other function checks it on entry. `emit_check` takes a message built at compile time.
- **Ledger**: KI-0010 (decision 7). The test `call_before_definition_is_error` changes meaning:
  that program is now accepted.

## Out of scope

- The warnings of D3 part B: a base case `n == 0` that a decreasing `n` can step past, a step
  that moves away from the base case. Planned next, with their own adversarial suite.
- Termination in general (size-change termination); mutual recursion with unchanged arguments.
- Tail calls (Cranelift's `return_call`): optimisation work, 0029.
- Globals used in a function above their assignment, which would need global types before
  bodies.
- A global assigned only in one branch of a top-level `if` counts as assigned after it, for
  this check as for top-level reads today.

## Test plan

- **Sema** (`src/sema/tests.rs`), accepted: self recursion; mutual and three-way; a forward call
  from a body; a top-level call to a function defined below; recursion inside an f-string hole,
  an index, a range, a condition, a comprehension; a parameter or local named like the function;
  the missing-return rule with recursive branches; a top-level call after the global it reaches.
- **Sema**, D1 rejected: the global used directly, through one and through two functions, through
  a cycle; a write, an element write, an f-string hole; a call inside a top-level loop, `if`,
  argument, comprehension; the first offending call reported; the message names the function
  in which the use is. Accepted near misses: the global assigned between the definition and the
  call; a call from a body; a global of the same name as a local.
- **Sema**, PINP3012: two definitions; three; the position of the second.
- **Sema**, PINP3014 rejected: no base case; the base case after the recursive call; recursion in
  every arm of an `if`/`elif`/`else`; in the condition of a `while`; in the body of
  `loop … until`; in a returned value; mutual and three-way cycles; message and position.
  Accepted (no false positives): a base case in any arm; recursion only in a `while` body, a
  `for` body, a comprehension element, the right operand of `and`/`or`; a `break` out of a
  `loop … until` before the call; an endless loop without recursion; a cycle in which one
  member has a way out.
- **Sema**, PINP3015 rejected: `f(n)` in `f(n)`, two parameters in order, the call in a branch
  never taken. Accepted: swapped arguments, `n - 1`, a constant, a parameter assigned anywhere, a
  global written, another function called, a `for` or comprehension variable with the
  parameter's name.
- **End to end** (`tests/recursion.rs`, new): factorial, Fibonacci, GCD, Ackermann(2, 3), mutual
  even/odd, a forward call at top level, recursion with `str` arguments and results, with array
  locals, writing a `::global`; 100,000 frames deep without error; runaway recursion giving
  `Stack overflow in \`down()\`: the recursion is too deep.`, on a test thread with a small stack
  too, and a second run of the same program afterwards giving the same error; the error names
  the function where the stack ran out in mutual recursion.
- **Memory** (`tests/memory_leaks.rs`): recursion with `str` and array locals balanced at
  depths 1, 10 and 1,000.
- **Diagnostics** (`src/diagnostic.rs`): the four codes and names.

## Implementation notes (2026-12-19)

As designed, in `src/sema/call_graph.rs` (D1), `src/sema/recursion.rs` (decisions 4 and 5),
`record_signatures` in `analyzer.rs` (phase 1, PINP3012), `pinp_stack_limit` in `shim.c`, and
`emit_stack_guard` in `codegen/cranelift/mod.rs`. Found on the way:

- **A global holds its value only after its whole statement.** In `total = report()`, the call
  runs before `total` is assigned, and `report()` reaching `::total` is the D1 mistake. The
  assignment's position is therefore the end of its statement, the latest end of its values,
  not the target's start. The same holds for `total, x = 1, report()` and `x = total = report()`.
  Test: `a_call_in_the_statement_that_first_assigns_the_global_comes_before_it`.
- **A name assigned inside a top-level block is not a global.** Blocks are scopes at the top
  level too (`analyze_block`), so only an unnested top-level assignment creates a global. The last
  bullet of Out of scope was wrong: a function cannot use such a name at all; it is
  `Unknown global`. Test: `a_name_assigned_inside_a_top_level_block_is_not_a_global`.
- **Every `::name` goes through one place.** `global_type` replaces the direct reads of the global
  frame in `lookup_global` and `assign_place`, and records the use for the call graph.
- **The call graph has no SCC pass.** The D1 summary is a fixpoint over the functions in
  definition order (values only grow, so it ends; cycles need no special case). The cycle report
  of decision 4 is a breadth-first search for the shortest cycle from each function, successors
  in definition order, so the message does not depend on hashing.
- **The guard costs one load, one unsigned compare and one branch per call**, with the error path
  in a cold block. A limit of 0, when the thread's bounds cannot be read, never fails.
- **Test corrections:** two `root_type` tests ended in a function definition, and a near miss for
  PINP3015 used `0..1` (inclusive), which really would recurse forever; it is `0..<1` now.

**Status:** 1,596 tests pass (1 ignored); clippy and rustfmt clean. KI-0010 opened; KI-0009's row
points at the call graph.
