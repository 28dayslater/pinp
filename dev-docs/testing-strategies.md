# Testing strategies

Ways of checking PINP beyond hand-written expected values: what is in place, and what is worth
adding. Ideas, not commitments; each gets a spec entry when it is taken up.

## In place

- **IR corpus check:** every end-to-end program is desugared, flattened, and verified at both
  levels.
- **Leak balance:** `tests/memory_leaks.rs` checks the allocator's own counters after every
  program — each allocation freed exactly once.

While the LLVM backend existed (0017-C to G), every end-to-end program also ran on both backends,
which had to agree exactly; it ended with the backend.

## Measuring the tests

Releases will run both of these and report the results in the release notes; there is no release
process yet, so they are run by hand for now.

- **Code coverage** with `cargo llvm-cov`. There is no rustup here, so point it at the system
  LLVM, which must match rustc's:
  `LLVM_COV=/usr/bin/llvm-cov LLVM_PROFDATA=/usr/bin/llvm-profdata cargo llvm-cov`.
  The reported total counts the inline `mod tests { … }` blocks; subtract them for the number
  quoted in the README. 2026-12-01, main: 97.6% of 6,635 lines.
- **Mutation testing** with `cargo mutants`: each surviving mutant is a code change no test
  notices. A full run takes about three hours, and an unguarded one ran the machine out of memory,
  so cap memory and priority:
  `ulimit -v 6291456; RUST_TEST_THREADS=4 systemd-run --user --scope -p MemoryMax=16G
  -p MemorySwapMax=0 -p CPUWeight=1 nice -n 19 ionice -c 3 cargo mutants --jobs 2
  --jobserver true --jobserver-tasks 8` (add `--iterate` to resume). The `ulimit` turns a mutant
  that allocates without bound into a test failure instead of an out-of-memory kill. First run,
  2026-11-29 on the 0021 tree: 91.0% of viable mutants caught; about 40 of the survivors are
  equivalent mutants (changes that cannot alter behaviour).

## Worth adding

- **MC/DC** (modified condition/decision coverage), which the README states as an aspiration: every
  condition in every decision shown by a test to change the outcome on its own. Needs a tool that
  measures it for Rust code; until then, line coverage plus mutation testing stand in for it.
- **Metamorphic testing.** Programs that must give identical results without anyone knowing the
  result: `a + b` against `b + a`, `a * b` against `b * a`, a loop against its unrolled form, an
  expression against the same one through a temporary or a function. Only where PINP's semantics
  permit it — integer `+`/`*` wrap and commute; float `+` and `*` commute but do not associate,
  and NaN never compares equal, so float relations need care. With one backend left, the natural
  successor to the differential run.
- **Optimisation equivalence**, once PINP has optimisations: every program run with them on and
  off, results and runtime errors compared.
- **Reference calculations.** Expected values computed in Rust rather than written by hand, for
  well-defined operations: integer arithmetic (`wrapping_*`, `checked_div` for the error cases),
  float arithmetic and `powf` compared bit for bit, comparisons, ranges as Rust iterators. Partly
  done: the Cranelift emitter's tests compute some (`powf`, `i64::MIN`); most end-to-end tests
  still compare against literals. Pairs well with generated inputs — the expectation is computed,
  so the inputs need not be hand-picked.
