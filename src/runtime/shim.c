// SPDX-License-Identifier: MIT-0
//
// The pinp runtime shim over mimalloc. It owns the `pinp_*` ABI (see
// pinp_runtime.h) and keeps byte-exact allocation bookkeeping: routing every
// allocation through here lets a leak check be exact, where mimalloc's own
// process stats are only page-granular.

// For pthread_getattr_np, which reports the running thread's stack bounds.
#define _GNU_SOURCE

#include "pinp_runtime.h"
#include <pthread.h>
#include <mimalloc.h>
#include <setjmp.h>

// A program runs on one thread, but several threads may each run their own (the test
// harness does), so the counters are per thread — no atomics, and no thread sees another's.
static _Thread_local int64_t outstanding_bytes = 0;
static _Thread_local int64_t allocation_count = 0;
static _Thread_local int64_t free_count = 0;

void *pinp_alloc(size_t size) {
    void *ptr = mi_malloc(size);
    if (ptr) {
        // Charge the usable size, not the request, so pinp_free can credit the
        // same amount back without being told the original size.
        outstanding_bytes += (int64_t)mi_usable_size(ptr);
        allocation_count += 1;
    }
    return ptr;
}

void pinp_free(void *ptr) {
    if (ptr) {
        outstanding_bytes -= (int64_t)mi_usable_size(ptr);
        free_count += 1;
    }
    mi_free(ptr);
}

void pinp_memory_info(pinp_mem_info *out) {
    out->outstanding_bytes = outstanding_bytes;
    out->allocation_count = allocation_count;
    out->free_count = free_count;
}

// ---------------------------------------------------------------------------
// Runtime error recovery
// ---------------------------------------------------------------------------

// Per thread too: an error must land in the `pinp_run` frame of the thread that raised it.
static _Thread_local jmp_buf pinp_jmpbuf;
static _Thread_local const char *pinp_pending_error = NULL;

// TODO(KI-0010): the frames skipped by the longjmp never release their strings and arrays.
void pinp_runtime_error(const char *message) {
    pinp_pending_error = message;
    longjmp(pinp_jmpbuf, 1);
}

void pinp_run(void (*entry)(void *), void *result, const char **error_out) {
    pinp_pending_error = NULL;
    *error_out = NULL;
    if (setjmp(pinp_jmpbuf) == 0) {
        entry(result);
    } else {
        *error_out = pinp_pending_error;
    }
}

// ---------------------------------------------------------------------------
// Stack guard (0022)
// ---------------------------------------------------------------------------

// Room left below the limit for what runs after a function's check: its own frame and the
// runtime calls it makes (the allocator, the error path itself).
#define PINP_STACK_MARGIN (64 * 1024)

uintptr_t pinp_stack_limit(void) {
    pthread_attr_t attributes;
    void *lowest = NULL;
    size_t size = 0;
    if (pthread_getattr_np(pthread_self(), &attributes) == 0) {
        pthread_attr_getstack(&attributes, &lowest, &size);
        pthread_attr_destroy(&attributes);
    }
    // Stacks grow down, so the limit sits just above the lowest usable address. If the bounds
    // cannot be read, 0 disables the guard rather than failing every call.
    return lowest == NULL ? 0 : (uintptr_t)lowest + PINP_STACK_MARGIN;
}
