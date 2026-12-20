[Human]

# Array memory

Arrays and matrices are freed as soon as nothing uses them, like strings already are.

Assigning an array gives the new variable its own copy as soon as it's modified:

```
a = [1, 2, 3]
b = a          # b is a reference to a
b[0] = 9       # b becomes a copy of a with a modifed element.
a[0]           # 1 — a is unchanged
```

Modifying an array while a `for` loop walks it is an error:

```
a = [1, 2, 3]
for v in a
    a[0] = 100     # error: Cannot modify `a` while a loop iterates over it.
```

To change elements in place, loop over the indices instead: `for i in 0..<3` then `a[i] = …`.

Out of scope: arrays as function parameters and results.

Planned, far future: a dynamic 1D array that grows and shrinks, like C++'s `vector<T>`.

[AI]

## Goal

Free every array and matrix exactly once (KI-0008), and give `b = a` value semantics: copy on
write, as MATLAB and R do.

## Decisions (2026-11-13)

1. **Value semantics, copied lazily** (human). Today `b = a` makes both names one array; from now
   on `b` behaves as its own copy. The copy is deferred until a shared array is written.
2. **Arrays as parameters and results stay out** (human): a later iteration, reusing these rules
   and 0020's (the callee owns its arguments).
3. **A reference count in a header.** Each array's storage starts with an 8-byte count, followed
   by the elements. An array value still points at its first element, so element access, slices,
   and the host's reading of a result are unchanged. Arrays hold only `int`, `float`, or `bool`,
   so no cycle can form and counting frees everything. The planned dynamic array (`vector<T>`,
   far future) will need a length and a capacity in the header as well. The header grows then;
   the value keeps pointing at the elements.
4. **The string model, with retain and release.** `desugar/ownership.rs` handles arrays the way it
   handles strings. Where a string is copied, an array is *retained* (its count raised); where a
   string is freed, an array is *released* (its count lowered, its storage freed at zero).
   - Owned: a literal, a range-filled array or comprehension, `identity`, a slice, a retain.
     Borrowed: a read of a variable.
   - Slots: every array variable and compiler temporary owns a reference. A store releases the old
     value and retains a borrowed new one. A function releases its slots on exit, and the top
     level its globals. A slot never written holds null, which release ignores.
   - Consumers: an element read or a slice of an owned array (`[1, 2, 3][i]`) takes it through an
     ownership temporary and releases it afterwards. A discarded owned array is released at once.
   - Result: the program's array result moves out to the host, which releases it after reading
     the elements.
5. **A write makes the array unique first.** `a[i] = v`, its compound forms, and `a[r..s] = v`
   are preceded by `a = array_unique(a)`. When the count is 1 that returns `a` unchanged.
   Otherwise it returns a fresh copy with count 1 and lowers the old count. The write then goes
   through `a`. The result is written back directly, not through a store: `array_unique` has
   already settled the old reference. Both happen after the indices and the value are computed,
   so code evaluated early for them (a call, an `if` expression) cannot share `a` between the
   check and the write. An index or value that calls a function is computed into a temporary
   first, as `store_string` does. Left inside the write, the call would run after
   `array_unique`, and a call that rebinds `::a` would free the array being written. The array is no longer saved ahead of that code; a value that rebinds
   `::a` is therefore written into the new array, which is the only one `a` names.
6. **Arrays a construct fills itself skip the check.** A comprehension, a range-filled array,
   and `identity` write elements into storage they have just allocated, which nothing else can
   share.
7. **Modifying an array while a `for` walks it is an error** (human). Inside the body of
   `for … in a`, sema rejects every write to `a`: reassignment, element and compound writes,
   slice fills, and matrix element writes, whether by bare name or as `::a`. The error is
   PINP3011 `modified-while-iterating`, at the written name. It applies to every binder form
   (`for v`, `for i, v`, `for r, c, v`) and to nested bodies, `if` and inner loops included.
   Only a source that is a variable is protected; a source that is a fresh array (a literal, a
   slice, a call) has no name to write through, and writing the array it was sliced from is
   allowed. A range variable may still be reassigned; the loop evaluated it once.
   Other languages: Rust rejects this at compile time, C# and Java throw at run time, Python lets
   the loop see the changes, Swift and MATLAB walk the value the loop started with.
8. **The loop still retains its source.** A function called from the body can rebind a global
   the loop walks; sema checks only the body itself, so it cannot see that (KI-0009). `for v in a`
   therefore retains `a` into a slot temporary, and the loop finishes over the storage it
   started with: one retain and one release per loop, not per element. The temporary is released
   when it is overwritten (the next time the loop starts) or at the function's exit. Until then,
   the first write to `a` after the loop copies it once.

## Changes

- **Runtime** (`src/runtime/array.rs`, new): `pinp_array_allocate(bytes)` (count 1),
  `pinp_array_retain(array) -> array`, `pinp_array_release(array)` (null ignored), and
  `pinp_array_unique(array, bytes) -> array`. All allocate through `pinp_alloc`/`pinp_free`, so
  the leak counters see them.
- **IR:** `RuntimeFunction::ArrayRetain`, `ArrayRelease` (a statement, like `str_free`), and
  `ArrayUnique`, printed `array_retain`, `array_release`, `array_unique`.
- **Desugar:** ownership generalised from `str` to every *managed* type (`str`, arrays,
  matrices), choosing copy/retain and free/release by type. Element writes call `array_unique`
  first. Comprehension, range-fill, and `identity` temporaries become ownership temporaries. The
  `for` source goes through `write`, not a raw `write_local`. A compound assignment reads the
  array through its variable for both the read and the write, rather than saving it in a raw
  temporary that could outlive a release.
- **Backend:** `ArrayAllocate` calls `pinp_array_allocate`. `array_unique` passes the byte size,
  which is known from the type. The host releases an array or matrix result once it has read it.
- **Analyses:** liveness does not count `array_release` as a read, as with `str_free`.
- **Sema:** a stack of the bindings the enclosing `for`s walk, identified by name and scope
  frame, consulted by every assignment and element write. New code PINP3011.

## Test plan

- `src/runtime/array.rs`: allocate, retain, and release counts; release frees at zero; null is
  ignored; unique returns the array itself when the count is 1, and otherwise a copy with the same
  elements while the original keeps the rest of its count.
- `src/desugar/tests.rs`: a store releases the old array and retains a borrowed one; a literal is
  moved; an element write is preceded by `array_unique`; a comprehension skips it; an owned
  operand of an element read or a slice is released after; a discarded array is released; a
  function releases its array locals; the `for` source is retained into a slot.
- `src/analysis/checks/liveness.rs`: a release is not a read.
- `src/sema/tests.rs`: every kind of write to the walked array is rejected, in every binder form,
  at any depth, by bare name and `::`; writes after the loop, to a copy, to the array a slice
  source came from, and to other arrays are accepted; a shadowing local in a function is a
  different binding; nested loops over the same array; the code and the position.
- `tests/arrays.rs` and `tests/matrices.rs`: value semantics through the JIT. A write to a copy
  leaves the original unchanged, in either direction, for globals, locals, `::` writes, compound
  and slice-fill writes, matrices, and a copy made in a loop. A function that rebinds the walked
  global leaves the walk unchanged (KI-0009).
- `tests/string_leaks.rs` (renamed `tests/memory_leaks.rs`): every array shape balanced — literals,
  overwrites, copies then writes, temporaries, slices, comprehensions, `identity`, `for` over arrays
  and matrices with `break`/`continue`/`return`, a global rebound in a function, the program's
  array and matrix results. KI-0008 is closed and its row deleted.

## Implementation notes (2026-11-13)

As designed. Found on the way:

- **Runtime symbols:** the JIT finds runtime functions only in the dynamic symbol table, so the four
  `pinp_array_*` names joined `EXPORTED_SYMBOLS` in `build.rs`.
- **A computed index no longer saves the array.** Writing an index temporary (`a[i + 1]`) used to
  save the array read ahead of it. With arrays counted, that save became a retain and a release
  on every such read, two runtime calls per pass in a loop. Writing an `int` temporary can change
  the array only through a call, so the array is saved only when the index calls a function.
- **A calling index protects a borrowed array.** An element read or slice whose index calls a
  function retains a borrowed array first (`consume` now treats such an index like an owned
  operand), so a call that rebinds `::a` cannot free the array being read.
- **Test corrections:**
  - The runtime tests compared the allocator's counters, which only grow, to their earlier
    values. They now check that allocations and frees balance.
  - `result_of` follows a result saved ahead of the exit frees to the value written there.
  - Eleven array snapshots in `src/desugar/tests.rs` were re-pinned. Each diff showed only the
    expected changes: releases, retains, `array_unique`, and compound writes no longer saving the
    array.

**Follow-up:** every element write calls `pinp_array_unique`, even when the count is 1. Doing the
count check inline in the emitted code would make that common case a load and a branch. Left for
the optimisation work.

**Status:** 1,530 tests pass; clippy and rustfmt clean. KI-0008 closed; KI-0009 opened.
