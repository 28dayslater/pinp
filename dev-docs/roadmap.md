# Roadmap: two targets

**Status:** draft for discussion (2026-11-13). Iteration numbers after 0022 are proposals.

PINP works toward two targets that test different things:

- **Target A — a 1000-line program.** A meaningful algorithm of about 1000 lines, possibly split
  across several source files (modules), compiled and run with minimal parse-to-result latency.
  It tests the language at scale: whether real code can be organised in it, and whether the
  compiler stays fast as programs grow. The lines must go into the algorithm, not into working
  around missing features.
- **Target B — the Computer Language Benchmarks Game.** Ten small programs that many languages
  implement, measured on elapsed time (startup and JIT compilation included), memory, and size.
  It tests the quality of the generated code and gives an outside comparison with C, Python, Lua,
  Julia, and others. Its programs are small, single-file, and run for seconds, so it says
  little about compile latency or code organisation. That is what Target A is for.

## Where PINP stands (after 0022)

| Have | Missing |
|---|---|
| `int`, `float`, `bool`, `str` | arrays as parameters and results (0025) |
| fixed-shape arrays and matrices, value semantics, freed by count (0021) | |
| comprehensions, slices, `identity` | arrays whose length is known only at run time |
| functions with scalar and `str` parameters; recursion, calls in any order, a stack guard (0022) | output (`print`), formatted numbers, byte output |
| every loop form, `break`/`continue`, labels, `return` | math (`sqrt`, `abs`, …) and conversions (`int`, `float`) |
| `::` globals | command-line arguments |
| strings: literals, concatenation, comparison, `.len`, f-strings | records (classes), recursive data |
| static analyses with coded diagnostics | string indexing, slicing, parsing |
| Cranelift JIT; compiling (`PinpJit::new`) and running (`run`) are separate | multiple source files (modules) |
| | a runner binary, per-phase timing, any program over ~100 lines |

Today a 1000-line program would be mostly copy-paste. A function can work only on a specific
global array, so each array needs its own copy of every helper.

## Target A: the reference program

The goal needs a concrete program as its acceptance test. It is written early and grows with each
iteration: every iteration adds the part it unlocks. It lives in the repository and doubles as the
latency benchmark. It generates its input with its own pseudo-random generator, so it needs no
file input.

Candidates (decision R1):

- **Logistics planner** (recommended). A road network generated at random, shortest paths
  (Dijkstra with a binary heap), a minimum spanning tree, a knapsack-style loading plan (dynamic
  programming), sorting, and a printed report. Mostly integers and arrays; it needs records but
  few of them. Fits modules naturally: `graph`, `heap`, `planning`, `report`.
- **Heat or particle simulation.** Float arrays and matrices, a linear solver, statistics. Closest
  to what PINP already does well, so it exercises less that is new.
- **Ray tracer.** The classic, but it creates millions of small vectors. With classes that live
  on the heap (decision C1), it measures the allocator more than the compiler. Better as a later
  goal.

## Target B: the Benchmarks Game, in tiers

Every program reads its problem size from the command line and must print exactly the expected
output, which is compared byte for byte.

| Tier | Program | Needs | Reachable after |
|---|---|---|---|
| 1 | n-body | floats, `sqrt`, fixed arrays (records ideal), floats printed to 9 decimals | 0024 |
| 1 | fannkuch-redux | int arrays, permutations | 0024 (fixed capacity, n ≤ 12); cleaner after 0025 |
| 1 | mandelbrot | float loops, binary (PBM) output to standard output | 0024 |
| 1 | spectral-norm | float arrays sized at run time, passed to functions | 0025 |
| 2 | fasta | string building, a pseudo-random generator, line output | 0028 |
| 2 | binary-trees | recursive trees allocated in bulk; stresses the allocator | 0022 + 0026, and a way for a class to refer to itself (ADTs) |
| 3 | k-nucleotide | hash maps, reading standard input | a standard library — out of scope |
| 3 | reverse-complement | standard input as bytes, buffers | a standard library — out of scope |
| 3 | regex-redux | a regular-expression engine | out of scope |
| 3 | pidigits | arbitrary-precision integers | out of scope |

Rules for PINP's entries (decision B1): single-threaded programs written the way the language
is meant to be used, compared with the single-threaded entries of other languages. The
expected outputs and reference timings are produced locally from the C and Python entries.

## Iterations

Ordered by what blocks the two targets; sizes are rough (S, M, L).

### 0022 — Recursion (M, planned)
A function may call itself, and functions may call each other in a cycle. Sema needs a function's
signature before its body is checked; the analyses compute summaries over strongly connected
components of the call graph. Unlocks divide and conquer and the natural forms of tree and graph
algorithms.

### 0023 — Runner and timing (S)
- The `pinp` binary: run a file given as an argument, or read standard input; print the result.
  The `bober` dispatch on `argv[0]` can ship with it.
- `--time`: how long lexing, parsing, sema, desugar, flatten, analyses, Cranelift and the run each
  took.
- A scaling probe: generated programs of 100 to 5000 lines, timed per phase. It finds any pass
  that grows faster than the program does, before real programs depend on it.
- A benchmark harness: `benchmarks/` holds each Benchmarks Game program, its expected output, and
  a script that checks the output and records the time beside the C and Python entries.

Measurement comes before the large features, so each of them reports its effect on latency.

### 0024 — Output, math, arguments (M)
- `print(…)` for every type, arrays and matrices included; f-strings cover the formatting, and
  gain a precision (`{x:.9f}`).
- Byte output to standard output, for binary formats (mandelbrot's PBM image).
- `abs`, `min`, `max`, `sqrt`, `floor`, `ceil`, `exp`, `log`, `sin`, `cos`; `int(x)` and
  `float(x)` conversions. Most map to one Cranelift instruction or one libm call.
- Command-line arguments: the runner passes the words after the file name, and the program reads
  them (e.g. `arg_int(1)`; the spelling is to be decided).

Milestone B1: n-body, fannkuch-redux, and mandelbrot pass.

### 0025 — Arrays as parameters and results (L, likely parts A and B)
The largest design question in the plan.
- **A1, the shape in the type.** Arrays carry their shape in the type today. A `sort` that takes
  any length needs a parameter type without one (`a: int[]`) and the length at run time. The
  0021 header gains a length beside the count; the planned `vector<T>` needs it anyway.
- **A2, parameter semantics.** Value semantics follow from 0021: the callee gets a reference, and
  a write copies it. Changing the caller's array then takes a result: `a = sorted(a)`. That copy
  can be avoided: when the argument is the variable's last use, the reference can be moved
  instead of retained, so the count stays 1 and nothing is copied. The alternative is an explicit
  `mut` parameter.
- Arrays as results, then arrays sized at run time (`zeros(n)`).
- Updates the KI-0009 design: the write summaries include writes through array parameters.

Milestone B2: spectral-norm passes; fannkuch-redux is rewritten without the fixed capacity.
Target A's reference program starts in its final, multi-function shape.

### 0026 — Classes, basic (L, `feat/002N-basic-classes`)
Records with fields and methods, per the work-in-progress spec. The open decisions are in the
review notes; the one that matters most for this plan:
- **C1, reference or value semantics.** Reference semantics (freed with the last owner, like
  arrays) are simple and suit graphs and objects with identity. Small numeric records (a 3D
  vector) then cost an allocation each. Value semantics for small records, or an explicit
  `struct`/`class` split, can come later. It decides whether a ray tracer is viable, and how
  n-body reads.

### 0027 — Modules (M)
- `import graph` loads `graph.pinp` from the importing file's directory. Names are reached as
  `graph.shortest_path`. `from graph import shortest_path` is optional sugar.
- The whole program is compiled together: one call graph across files, so the summaries and
  dead-function elimination work across modules as well.
- Rules to settle (M1): cyclic imports (rejected at first), the order in which module globals are
  initialised (import order), `_name` private to its module (as for class members), diagnostics
  carrying the file name.
- Latency: files are lexed and parsed independently; in parallel only if 0023's numbers say so.

### 0028 — Strings, essentials (M)
Indexing, slicing, `split`, `int("42")`, building long strings efficiently, padding for table
output, `str * int`. Covers what Target A's report and fasta need, not a full string library.

Milestone B3: fasta passes.

### 0029 — Latency and code-quality pass (M)
Uses Target A's reference program, 0023's probe, and the Tier 1 benchmarks. Options, cheapest
first, each taken only if measurements justify it:
- Fix whatever the scaling probe shows growing faster than the program.
- Dead-function elimination (already adopted): unused library functions never reach Cranelift.
- Cranelift settings per function size, e.g. less optimisation for large, once-run top-level
  code.
- Compiling functions in parallel (independent Cranelift contexts).
- Lazy compilation: a function is compiled on its first call. This is the large win for big
  programs that use little of their library code.
- Inlining small functions and removing bounds checks that the loop range makes redundant: the
  Benchmarks Game's inner loops are where this shows.
- Caching compiled code between runs, keyed by a hash of the source. This verges on ahead-of-time
  compilation and is likely beyond these targets.

Milestone A: the reference program, in modules, runs within the latency target.

### Later — binary-trees (Tier 2)
Needs a way to build recursive data: algebraic data types (`Tree = Leaf | Node(left, right)`) or
classes that can refer to themselves. Without `None`, the ADT route is the natural one. It also
puts PINP's allocator and reference counting under a well-known load.

### Python habits (S, unnumbered) — TODO, future work
**Status:** TODO. Not scheduled; picked up after the two targets are under way.

PINP looks like Python but isn't, so Python habits look right to people and to AI models alike.
Where code that is valid Python fails to parse or check, PINP says what to write instead:

```
error: `def` is Python; PINP writes `name(params): type is`.
error: PINP has no `range()`; for 0 to n - 1 write `0..<n`.
error: PINP has no `:` after a condition.
error: `%` is Python; PINP writes `mod`.
error: `global x` is Python; PINP writes `::x` where it uses the global.
```

Candidates: `def`, `range(…)`, a trailing `:`, `%`, `global`/`nonlocal`, `elif:`/`else:`,
`True`/`False`/`None`, `and`/`or` written `&&`/`||`, `i++`, `print x`, `len(a)` for `a.len`.

- **Readability (decision P1):** the hints live in one module, as a table of patterns and
  messages consulted only when the parser or sema has already failed. Grammar methods gain no
  branches for Python, only one call at the point where an error is raised, so the happy path
  reads as before.
- **Only on failure:** a hint never changes what is accepted; it replaces the message of an
  error PINP raises anyway. It reads the tokens at and before the error's position, never ahead.
- **Tests:** each hint has a Python snippet that must give it, and a near miss that must not
  (e.g. `mod` used correctly, a `:` that is a range step or a type annotation).
- **Related PINP gotchas,** not Python habits, for the same treatment later: inclusive ranges
  (`0..n` includes `n`, unlike Python and Rust; with a fixed-shape array, `a[i]` in `for i in
  0..3` over a length-3 array is out of bounds and is detectable statically), and a range whose
  direction follows its bounds (`start..end` counts down when `start > end`, where Python's
  `range` would be empty).

When scheduled, it fits beside a runner release: the runner is where people, and agents, first meet PINP's errors.

### Alongside
- KI-0007 (counted loops near the integer limits): a correctness fix, worth doing before larger
  programs run into it.
- The KI-0009 check (calls inside a `for` body writing the walked array), after 0022 and 0025.

## Not needed for either target (Tiers 1–2)
`Result` and error handling, closures, generics, coroutines, `vector<T>` (fixed capacities and
run-time sizes suffice), file input, threads, ahead-of-time compilation. Each is planned on its
own; none blocks these targets. Tier 3 of the Benchmarks Game waits for a standard library.

## Targets, not gates (decision L1)
Measured by `--time` and the benchmark harness:

- Target A: source to result for 1000 lines in about **100 ms**, the project's standing target
  for typical code; compile time growing linearly with program size; no single phase over half
  of the total.
- Target B: Tier 1 programs within a small multiple of the single-threaded C entries, and well
  ahead of Python. The multiple is set once the first measurements exist.

## Decisions to make

| ID | Question | Recommendation |
|---|---|---|
| R1 | Target A's reference program | Logistics planner; a ray tracer as a later goal |
| B1 | Rules for Benchmarks Game entries | Single-threaded, idiomatic; compared with single-threaded entries |
| A1 | Array parameter types | Unsized `int[]`, length in the header |
| A2 | Array parameter semantics | Value semantics (from 0021) with move on last use; no `mut` |
| C1 | Class semantics | Reference semantics now; small value records later, if needed |
| M1 | Module rules | `import name`, qualified access, no cycles, import-order initialisation |
| L1 | Latency and speed targets | As above |
| O1 | Order of 0026 and 0027 | Classes first: both targets need records more than files |
| P1 | Where Python-habit hints live | One table-driven module, consulted only on the error path |

## Suggested order
0022 recursion → 0023 runner, timing, harness → 0024 output, math, arguments (milestone B1) →
0025 array parameters (B2) → 0026 classes → 0027 modules → 0028 strings (B3) → 0029 latency and
code quality (milestone A) → binary-trees with ADTs.

Target A's reference program starts after 0023, as a single file within today's limits, and is
rewritten into its final shape as 0025 to 0027 land.
