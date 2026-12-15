//! Raw bulk initialization of exclusively reserved slab slots.

use core::ptr;

#[inline]
fn take_run(mask: &mut usize) -> Option<(usize, usize)> {
    if *mask == 0 {
        return None;
    }
    let start = mask.trailing_zeros();
    let count = (*mask >> start).trailing_ones();
    // Avoid a shift by the full width for an all-ones machine word.
    let bits = (usize::MAX >> (usize::BITS - count)) << start;
    *mask &= !bits;
    Some((start as usize, count as usize))
}

/// Clears the visible bytes of selected slots and padding between adjacent
/// selected slots.
///
/// # Safety
/// For every bit of mask, base + bit denotes an exclusively owned slot.
/// The pointer is the start of one live slab allocation, stride >= size,
/// and each selected slot's full stride lies within that allocation.
/// No live references overlap the bytes written. The caller has acquired
/// the slot publication before calling this function.
#[inline]
pub(super) unsafe fn zero_mask(
    pointer: *mut u8,
    stride: usize,
    size: usize,
    base: usize,
    mut mask: usize,
) {
    if size == 0 {
        return;
    }
    // Sparse selections have no contiguous runs to merge. Avoid the
    // extra run-length decoding and preserve the original per-slot path.
    if mask & (mask >> 1) == 0 {
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            // SAFETY: this bit denotes one reserved slot in the slab.
            unsafe { ptr::write_bytes(pointer.add((base + bit) * stride), 0, size) };
        }
        return;
    }
    while let Some((start, count)) = take_run(&mut mask) {
        let offset = (base + start) * stride;
        let bytes = (count - 1) * stride + size;
        // SAFETY: the run contains only consecutive reserved slots. Its
        // span lies within the checked slab and excludes neighboring slots.
        unsafe { ptr::write_bytes(pointer.add(offset), 0, bytes) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn run_decomposition_matches_every_sixteen_bit_pattern() {
        // Exhaustive coverage of small masks; Miri uses the smaller
        // exhaustive domain to keep interpreter cost bounded.
        let bits = if cfg!(miri) { 8 } else { 16 };
        for original in 0..(1_usize << bits) {
            let mut remaining = original;
            let mut reconstructed = 0;
            let mut previous_end = None;
            while let Some((start, count)) = take_run(&mut remaining) {
                assert!(count > 0);
                if let Some(end) = previous_end {
                    assert!(start > end);
                }
                let run = ((1_usize << count) - 1) << start;
                assert_eq!(original & run, run);
                assert_eq!(reconstructed & run, 0);
                reconstructed |= run;
                previous_end = Some(start + count);
            }
            assert_eq!(reconstructed, original);
        }
    }

    #[test]
    fn full_word_and_highest_bit_do_not_shift_out_of_range() {
        let mut all = usize::MAX;
        assert_eq!(take_run(&mut all), Some((0, usize::BITS as usize)));
        assert_eq!(take_run(&mut all), None);
        let mut high = 1 << (usize::BITS - 1);
        assert_eq!(take_run(&mut high), Some((usize::BITS as usize - 1, 1)));
        assert_eq!(take_run(&mut high), None);
    }

    #[test]
    fn every_eight_bit_mask_preserves_unreserved_bytes_and_guards() {
        for size in [0, 1, 7, 16, 33, 64] {
            for stride in [size, size + 7, size + 64] {
                for mask in 0..256 {
                    let mut slab = vec![0xa5; stride * 10 + 16];
                    let pointer = slab.as_mut_ptr();
                    // SAFETY: one allocation, slots 1..=8 are selected
                    // by mask, and no references are held during writes.
                    unsafe { zero_mask(pointer, stride, size, 1, mask) };
                    for (offset, &byte) in slab.iter().enumerate() {
                        let expected = if size != 0 && offset < stride * 10 {
                            let slot = offset / stride;
                            let within = offset % stride;
                            if (1..=8).contains(&slot) && mask & (1 << (slot - 1)) != 0 {
                                let next_selected = slot < 8 && mask & (1 << slot) != 0;
                                if within < size || next_selected {
                                    0
                                } else {
                                    0xa5
                                }
                            } else {
                                0xa5
                            }
                        } else {
                            0xa5
                        };
                        assert_eq!(
                            byte, expected,
                            "size={size}, stride={stride}, mask={mask}, offset={offset}"
                        );
                    }
                }
            }
        }
    }
}
