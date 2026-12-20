// SPDX-License-Identifier: MIT-0

//! The array runtime: reference-counted storage for arrays and matrices, shared until written
//! (copy on write). An array value points at its first element; the 8-byte count sits just before.

// The runtime allocator shim (src/runtime/shim.c), so the leak counters see array storage.
unsafe extern "C" {
    fn pinp_alloc(size: usize) -> *mut u8;
    fn pinp_free(ptr: *mut u8);
}

/// The size of the header holding the count.
const HEADER: usize = 8;

/// The count in `array`'s header.
///
/// # Safety
/// `array` must come from [`pinp_array_allocate`] and not be released yet.
unsafe fn count(array: *mut u8) -> *mut i64 {
    unsafe { array.sub(HEADER).cast::<i64>() }
}

/// New storage for `bytes` of elements, its count 1. The elements are left unset.
#[unsafe(no_mangle)]
pub extern "C" fn pinp_array_allocate(bytes: i64) -> *mut u8 {
    // SAFETY: the shim returns `HEADER + bytes` writable bytes, aligned for the count.
    unsafe {
        let storage = pinp_alloc(HEADER + bytes as usize);
        storage.cast::<i64>().write(1);
        storage.add(HEADER)
    }
}

/// Raises `array`'s count, returning it.
///
/// # Safety
/// `array` must come from [`pinp_array_allocate`] and not be released yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pinp_array_retain(array: *mut u8) -> *mut u8 {
    unsafe { *count(array) += 1 };
    array
}

/// Lowers `array`'s count, freeing the storage at zero. Null — a slot never written — is ignored.
///
/// # Safety
/// `array` must be null or come from [`pinp_array_allocate`] and not be released yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pinp_array_release(array: *mut u8) {
    if array.is_null() {
        return;
    }
    unsafe {
        let count = count(array);
        *count -= 1;
        if *count == 0 {
            pinp_free(count.cast());
        }
    }
}

/// `array` itself when nothing shares it, otherwise a copy of its `bytes` of elements with count
/// 1, the original's count lowered.
///
/// # Safety
/// `array` must come from [`pinp_array_allocate`], not be released yet, and hold `bytes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pinp_array_unique(array: *mut u8, bytes: i64) -> *mut u8 {
    unsafe {
        if *count(array) == 1 {
            return array;
        }
        *count(array) -= 1;
        let copy = pinp_array_allocate(bytes);
        std::ptr::copy_nonoverlapping(array, copy, bytes as usize);
        copy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    #[derive(Default, Debug)]
    struct MemoryCounts {
        outstanding_bytes: i64,
        allocation_count: i64,
        free_count: i64,
    }

    fn memory_counts() -> MemoryCounts {
        unsafe extern "C" {
            fn pinp_memory_info(info: *mut MemoryCounts);
        }
        let mut counts = MemoryCounts::default();
        // SAFETY: the signature matches the shim's, and the out-parameter is a live local.
        unsafe { pinp_memory_info(&mut counts) };
        counts
    }

    /// Every allocation since `before` freed, and every byte given back.
    fn assert_balanced(before: &MemoryCounts) {
        let after = memory_counts();
        assert_eq!(
            after.allocation_count - before.allocation_count,
            after.free_count - before.free_count
        );
        assert_eq!(after.outstanding_bytes, before.outstanding_bytes);
    }

    fn count(array: *mut u8) -> i64 {
        // SAFETY: every array in these tests is live.
        unsafe { super::count(array).read() }
    }

    fn filled(values: &[i64]) -> *mut u8 {
        let array = pinp_array_allocate(8 * values.len() as i64);
        for (position, &value) in values.iter().enumerate() {
            // SAFETY: the storage holds `values.len()` words.
            unsafe { array.cast::<i64>().add(position).write(value) };
        }
        array
    }

    fn elements(array: *mut u8, length: usize) -> Vec<i64> {
        // SAFETY: the array is live and holds `length` words.
        (0..length)
            .map(|position| unsafe { array.cast::<i64>().add(position).read() })
            .collect()
    }

    #[test]
    fn a_new_array_has_a_count_of_one_and_its_release_frees_it() {
        let before = memory_counts();
        let array = filled(&[1, 2, 3]);
        assert_eq!(count(array), 1);
        assert_eq!(
            memory_counts().allocation_count,
            before.allocation_count + 1
        );
        unsafe { pinp_array_release(array) };
        assert_balanced(&before);
    }

    #[test]
    fn retain_shares_the_storage_until_the_last_release() {
        let before = memory_counts();
        let array = filled(&[7, 8]);
        let retained = unsafe { pinp_array_retain(array) };
        assert_eq!(retained, array);
        assert_eq!(count(array), 2);
        unsafe { pinp_array_release(array) };
        assert_eq!(count(array), 1);
        assert_eq!(elements(array, 2), [7, 8], "still live after one release");
        unsafe { pinp_array_release(array) };
        assert_balanced(&before);
    }

    #[test]
    fn releasing_null_does_nothing() {
        let before = memory_counts();
        unsafe { pinp_array_release(std::ptr::null_mut()) };
        assert_balanced(&before);
    }

    #[test]
    fn unique_returns_an_unshared_array_itself_without_allocating() {
        let array = filled(&[1, 2]);
        let before = memory_counts();
        let unique = unsafe { pinp_array_unique(array, 16) };
        assert_eq!(unique, array);
        assert_eq!(count(array), 1);
        assert_eq!(memory_counts().allocation_count, before.allocation_count);
        unsafe { pinp_array_release(unique) };
    }

    #[test]
    fn unique_copies_a_shared_array_and_leaves_the_original_to_its_other_owner() {
        let before = memory_counts();
        let array = filled(&[4, 5, 6]);
        let other_owner = unsafe { pinp_array_retain(array) };
        let unique = unsafe { pinp_array_unique(array, 24) };
        assert_ne!(unique, array);
        assert_eq!(count(unique), 1);
        assert_eq!(count(other_owner), 1);
        assert_eq!(elements(unique, 3), [4, 5, 6]);
        // SAFETY: the copy is unshared and holds three words.
        unsafe { unique.cast::<i64>().write(40) };
        assert_eq!(
            elements(other_owner, 3),
            [4, 5, 6],
            "the original is untouched"
        );
        unsafe {
            pinp_array_release(unique);
            pinp_array_release(other_owner);
        }
        assert_balanced(&before);
    }

    #[test]
    fn unique_copies_exactly_the_bytes_given() {
        // A bool array is one byte per element, so its size need not be a multiple of eight.
        let before = memory_counts();
        let array = pinp_array_allocate(3);
        // SAFETY: the storage holds three bytes.
        unsafe { std::ptr::copy_nonoverlapping([1u8, 0, 1].as_ptr(), array, 3) };
        let other_owner = unsafe { pinp_array_retain(array) };
        let unique = unsafe { pinp_array_unique(array, 3) };
        // SAFETY: the copy holds three bytes.
        assert_eq!(unsafe { std::slice::from_raw_parts(unique, 3) }, [1, 0, 1]);
        unsafe {
            pinp_array_release(unique);
            pinp_array_release(other_owner);
        }
        assert_balanced(&before);
    }

    #[test]
    fn an_empty_array_still_has_its_count() {
        let before = memory_counts();
        let array = pinp_array_allocate(0);
        assert_eq!(count(array), 1);
        unsafe { pinp_array_release(array) };
        assert_balanced(&before);
    }
}
