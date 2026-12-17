use crate::{RangeError, Segment};
use alloc::collections::{TryReserveError, VecDeque};
use core::fmt;

/// A failed insertion into a bounded byte chain, retaining the segment.
///
/// Diagnostics never format the retained owner or its payload. The error
/// implements `Debug` and `Error` even if the storage owner does not.
pub enum ChainPushError<B> {
    /// Adding the segment would exceed the visible byte limit.
    ByteLimit(Segment<B>),
    /// Adding a nonempty segment would exceed the segment count limit.
    SegmentLimit(Segment<B>),
    /// The descriptor deque could not reserve space for another segment.
    DescriptorReservation {
        /// The unchanged segment that was not inserted.
        segment: Segment<B>,
        /// The original allocator or capacity reservation error.
        source: TryReserveError,
    },
}

impl<B> ChainPushError<B> {
    /// Recovers the unchanged segment without copying or sharing its owner.
    pub fn into_segment(self) -> Segment<B> {
        match self {
            Self::ByteLimit(segment)
            | Self::SegmentLimit(segment)
            | Self::DescriptorReservation { segment, .. } => segment,
        }
    }
}

impl<B> fmt::Display for ChainPushError<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ByteLimit(_) => f.write_str("chain byte limit exceeded"),
            Self::SegmentLimit(_) => f.write_str("chain segment limit exceeded"),
            Self::DescriptorReservation { source, .. } => {
                write!(f, "chain descriptor reservation failed: {source}")
            }
        }
    }
}

impl<B> fmt::Debug for ChainPushError<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ByteLimit(_) => f.debug_struct("ByteLimit").finish_non_exhaustive(),
            Self::SegmentLimit(_) => f.debug_struct("SegmentLimit").finish_non_exhaustive(),
            Self::DescriptorReservation { source, .. } => f
                .debug_struct("DescriptorReservation")
                .field("source", source)
                .finish_non_exhaustive(),
        }
    }
}

impl<B> core::error::Error for ChainPushError<B> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::DescriptorReservation { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Bounded logical byte sequence with an inline first segment.
///
/// No descriptor allocation for zero or one segment. Additional segments
/// use a deque. Whole segments move; only interior splits share storage.
#[derive(Debug)]
pub struct BufferChain<B> {
    head: Option<Segment<B>>,
    tail: VecDeque<Segment<B>>,
    len: usize,
    max_bytes: usize,
    max_segments: usize,
}

impl<B: AsRef<[u8]>> BufferChain<B> {
    /// Creates an empty sequence with visible byte and segment limits.
    pub const fn new(max_bytes: usize, max_segments: usize) -> Self {
        Self {
            head: None,
            tail: VecDeque::new(),
            len: 0,
            max_bytes,
            max_segments,
        }
    }

    /// Logical byte length.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the sequence contains no bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of nonempty segments.
    pub fn segment_count(&self) -> usize {
        usize::from(self.head.is_some()) + self.tail.len()
    }

    /// Adds a segment, returning ownership unchanged on limit failure.
    /// Empty segments are released immediately.
    ///
    /// For typed limit errors and fallible descriptor allocation, use
    /// [`Self::try_push`].
    #[inline]
    pub fn push(&mut self, segment: Segment<B>) -> Result<(), Segment<B>> {
        self.push_impl(segment, false)
            .map_err(ChainPushError::into_segment)
    }

    /// Adds a segment with typed limit and descriptor reservation errors.
    ///
    /// On error the chain and the returned segment remain unchanged. The
    /// byte limit is checked before the segment limit. Empty segments are
    /// released immediately, and the first nonempty segment needs no
    /// descriptor allocation.
    #[inline]
    pub fn try_push(&mut self, segment: Segment<B>) -> Result<(), ChainPushError<B>> {
        self.push_impl(segment, true)
    }

    #[inline]
    fn push_impl(&mut self, segment: Segment<B>, fallible: bool) -> Result<(), ChainPushError<B>> {
        let len = segment.len();
        if len == 0 {
            return Ok(());
        }
        if len > self.max_bytes - self.len {
            return Err(ChainPushError::ByteLimit(segment));
        }
        if self.head.is_none() {
            if self.max_segments == 0 {
                return Err(ChainPushError::SegmentLimit(segment));
            }
            self.head = Some(segment);
        } else {
            if self.tail.len() >= self.max_segments - 1 {
                return Err(ChainPushError::SegmentLimit(segment));
            }
            if fallible && let Err(source) = self.tail.try_reserve(1) {
                return Err(ChainPushError::DescriptorReservation { segment, source });
            }
            self.tail.push_back(segment);
        }
        self.len += len;
        Ok(())
    }

    /// Removes a complete leading segment, moving its owner.
    #[inline]
    pub fn pop(&mut self) -> Option<Segment<B>> {
        let segment = self.head.take()?;
        self.len -= segment.len();
        if self.len != 0 {
            self.head = self.tail.pop_front();
        }
        Some(segment)
    }

    /// Borrows nonempty contiguous byte ranges in logical order.
    ///
    /// The iterator has an exact remaining segment count, supports traversal
    /// from either end, and stays exhausted. It neither consumes nor copies
    /// storage owners.
    pub fn chunks(
        &self,
    ) -> impl ExactSizeIterator<Item = &[u8]> + DoubleEndedIterator + core::iter::FusedIterator + '_
    {
        Chunks {
            head: self.head.as_ref(),
            tail: self.tail.iter(),
        }
    }

    /// Moves a complete leading segment, equivalent to `pop`.
    #[inline]
    pub fn pop_front(&mut self) -> Option<Segment<B>> {
        self.pop()
    }

    /// Detaches a prefix as another owned sequence, equivalent to `take_prefix`.
    /// A zero-length request preserves the original chain and its capacity.
    pub fn split_to(&mut self, count: usize) -> Result<Self, RangeError> {
        self.take_prefix(count)
    }

    /// Detaches precisely the requested prefix as an independently owned
    /// sequence. The suffix stays available for the next message.
    /// A range failure leaves the input unchanged.
    pub fn take_prefix(&mut self, count: usize) -> Result<Self, RangeError> {
        if count > self.len {
            return Err(RangeError);
        }
        if count == 0 {
            return Ok(Self::new(self.max_bytes, self.max_segments));
        }
        if count == self.len {
            return Ok(core::mem::replace(
                self,
                Self::new(self.max_bytes, self.max_segments),
            ));
        }
        let mut prefix = Self::new(self.max_bytes, self.max_segments);
        let mut remaining = count;
        while remaining != 0 {
            let len = self.head.as_ref().expect("nonempty chain").len();
            if len <= remaining {
                let segment = self.pop().expect("nonempty chain");
                prefix.push(segment).ok().expect("validated prefix limits");
                remaining -= len;
            } else {
                let segment = self.head.take().expect("nonempty chain");
                let (part, suffix) = segment.split_interior(remaining);
                self.head = Some(suffix);
                self.len -= remaining;
                prefix.push(part).ok().expect("validated prefix limits");
                remaining = 0;
            }
        }
        Ok(prefix)
    }

    /// Discards leading bytes without returning a second owner.
    ///
    /// Whole segments are released; a partial segment is narrowed in place,
    /// without copying bytes, allocating descriptors or sharing an exclusive
    /// owner. An invalid count leaves the chain unchanged.
    pub fn discard_prefix(&mut self, count: usize) -> Result<(), RangeError> {
        if count > self.len {
            return Err(RangeError);
        }
        let mut remaining = count;
        while remaining != 0 {
            let len = self.head.as_ref().expect("nonempty chain").len();
            if len <= remaining {
                drop(self.pop().expect("nonempty chain"));
                remaining -= len;
            } else {
                self.head
                    .as_mut()
                    .expect("nonempty chain")
                    .discard_prefix(remaining);
                self.len -= remaining;
                break;
            }
        }
        Ok(())
    }

    fn segment(&self, index: usize) -> Option<&Segment<B>> {
        if index == 0 {
            self.head.as_ref()
        } else {
            self.tail.get(index - 1)
        }
    }

    /// Creates a forward-only borrowed cursor.
    pub fn cursor(&self) -> Cursor<'_, B> {
        Cursor {
            chain: self,
            segment: 0,
            offset: 0,
            remaining: self.len,
        }
    }
}

// Unlike Chain, this iterator can prove its length: both the inline head
// and the deque belong to the same bounded collection of nonempty segments.
struct Chunks<'a, B> {
    head: Option<&'a Segment<B>>,
    tail: alloc::collections::vec_deque::Iter<'a, Segment<B>>,
}

impl<'a, B: AsRef<[u8]>> Iterator for Chunks<'a, B> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        self.head
            .take()
            .or_else(|| self.tail.next())
            .map(AsRef::as_ref)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.len();
        (remaining, Some(remaining))
    }
}

impl<B: AsRef<[u8]>> DoubleEndedIterator for Chunks<'_, B> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.tail
            .next_back()
            .or_else(|| self.head.take())
            .map(AsRef::as_ref)
    }
}

impl<B: AsRef<[u8]>> ExactSizeIterator for Chunks<'_, B> {
    fn len(&self) -> usize {
        usize::from(self.head.is_some()) + self.tail.len()
    }
}

impl<B: AsRef<[u8]>> core::iter::FusedIterator for Chunks<'_, B> {}

/// Borrowed parser cursor over discontiguous memory.
pub struct Cursor<'a, B> {
    chain: &'a BufferChain<B>,
    segment: usize,
    offset: usize,
    remaining: usize,
}

impl<'a, B: AsRef<[u8]>> Cursor<'a, B> {
    /// Number of bytes remaining.
    pub fn remaining(&self) -> usize {
        self.remaining
    }

    /// Next contiguous byte range, empty at end of input.
    pub fn chunk(&self) -> &'a [u8] {
        self.chain
            .segment(self.segment)
            .map_or(&[], |segment| &segment.as_ref()[self.offset..])
    }

    /// Advances using segment range metadata, without touching payload bytes.
    /// Invalid input leaves the position unchanged.
    pub fn advance(&mut self, count: usize) -> Result<(), RangeError> {
        if count > self.remaining {
            return Err(RangeError);
        }
        if count == 0 {
            return Ok(());
        }
        if count == self.remaining {
            self.segment = self.chain.segment_count();
            self.offset = 0;
            self.remaining = 0;
            return Ok(());
        }
        let mut left = count;
        self.remaining -= count;
        while left != 0 {
            let segment = self.chain.segment(self.segment).expect("cursor before end");
            let available = segment.len() - self.offset;
            if left < available {
                self.offset += left;
                break;
            }
            left -= available;
            self.segment += 1;
            self.offset = 0;
        }
        Ok(())
    }

    /// Reads one scalar byte.
    pub fn read_u8(&mut self) -> Option<u8> {
        let chunk = self.chunk();
        let byte = *chunk.first()?;
        self.consume_chunk(1, chunk.len());
        Some(byte)
    }

    /// Reads a big-endian scalar across segment boundaries.
    /// Insufficient input leaves the position unchanged.
    pub fn read_u16_be(&mut self) -> Option<u16> {
        if self.remaining < 2 {
            return None;
        }
        let chunk = self.chunk();
        match *chunk {
            [first, second, ..] => {
                self.consume_chunk(2, chunk.len());
                Some(u16::from_be_bytes([first, second]))
            }
            [first] => {
                // Commit the new position only after borrowing both bytes.
                let next_index = self.segment + 1;
                let next = self.chain.segment(next_index)?.as_ref();
                let second = *next.first()?;
                let exhausted = next.len() == 1;
                self.segment = next_index + usize::from(exhausted);
                self.offset = usize::from(!exhausted);
                self.remaining -= 2;
                Some(u16::from_be_bytes([first, second]))
            }
            [] => None,
        }
    }

    /// Reads a fixed-width field without flattening the chain or allocating.
    ///
    /// Insufficient input leaves the position unchanged. A zero-width read
    /// succeeds without reading storage or changing the position.
    ///
    /// ```
    /// use mem_materia_core::{BufferChain, Segment};
    ///
    /// let mut chain = BufferChain::new(4, 2);
    /// chain.push(Segment::new(&b"ab"[..])).unwrap();
    /// chain.push(Segment::new(&b"cd"[..])).unwrap();
    /// let mut cursor = chain.cursor();
    /// assert_eq!(cursor.read_array::<3>(), Some(*b"abc"));
    /// assert_eq!(cursor.read_array::<2>(), None);
    /// assert_eq!(cursor.read_array::<1>(), Some(*b"d"));
    /// ```
    pub fn read_array<const N: usize>(&mut self) -> Option<[u8; N]> {
        if N > self.remaining {
            return None;
        }
        let mut output = [0; N];
        if N == 0 {
            return Some(output);
        }

        let first = self.chunk();
        if let Some(array) = first.first_chunk::<N>() {
            self.consume_chunk(N, first.len());
            return Some(*array);
        }

        self.copy_spans(first, &mut output);
        Some(output)
    }

    /// Reads exactly `output.len()` bytes into a caller-provided slice.
    ///
    /// Insufficient input leaves both the cursor and output unchanged.
    /// Empty output succeeds without touching storage. No allocation or
    /// flattening is performed, even when the range spans several segments.
    ///
    /// ```
    /// use mem_materia_core::{BufferChain, Segment};
    ///
    /// let mut chain = BufferChain::new(4, 2);
    /// chain.push(Segment::new(&b"ab"[..])).unwrap();
    /// chain.push(Segment::new(&b"cd"[..])).unwrap();
    /// let mut cursor = chain.cursor();
    /// let mut output = [0; 3];
    /// cursor.read_exact_into(&mut output).unwrap();
    /// assert_eq!(&output, b"abc");
    /// assert!(cursor.read_exact_into(&mut output).is_err());
    /// assert_eq!(&output, b"abc");
    /// assert_eq!(cursor.remaining(), 1);
    /// ```
    pub fn read_exact_into(&mut self, output: &mut [u8]) -> Result<(), RangeError> {
        if output.len() > self.remaining {
            return Err(RangeError);
        }
        if !output.is_empty() {
            self.copy_spans(self.chunk(), output);
        }
        Ok(())
    }

    // The destination is nonempty and the immutable chain has at least
    // that many bytes. Each touched owner is borrowed once.
    fn copy_spans(&mut self, mut chunk: &'a [u8], mut output: &mut [u8]) {
        while output.len() > chunk.len() {
            let count = chunk.len();
            debug_assert_ne!(count, 0);
            let (prefix, tail) = output.split_at_mut(count);
            prefix.copy_from_slice(chunk);
            self.consume_chunk(count, count);
            output = tail;
            chunk = self.chunk();
        }

        let count = output.len();
        output.copy_from_slice(&chunk[..count]);
        self.consume_chunk(count, chunk.len());
    }

    // Only for bytes already read from the current nonempty chunk.
    fn consume_chunk(&mut self, count: usize, available: usize) {
        self.remaining -= count;
        if count == available {
            self.segment += 1;
            self.offset = 0;
        } else {
            self.offset += count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn split_preserves_whole_owners_and_shared_boundary() {
        let a = vec![1, 2, 3];
        let b = vec![4, 5, 6, 7];
        let a_ptr = a.as_ptr();
        let b_ptr = b.as_ptr();
        let mut chain = BufferChain::new(8, 2);
        chain.push(Segment::new(a)).unwrap();
        chain.push(Segment::new(b)).unwrap();
        assert!(chain.take_prefix(8).is_err());
        assert_eq!(chain.len(), 7);

        let mut message = chain.take_prefix(5).unwrap();
        let whole = message.pop().unwrap();
        assert!(matches!(whole, Segment::Owned(_)));
        assert_eq!(whole.as_ref().as_ptr(), a_ptr);
        let partial = message.pop().unwrap();
        assert!(matches!(partial, Segment::Shared(_)));
        assert_eq!(partial.as_ref().as_ptr(), b_ptr);
        assert_eq!(partial.as_ref(), &[4, 5]);
        assert_eq!(chain.chunks().next().unwrap(), &[6, 7]);
        assert_eq!(
            chain.chunks().next().unwrap().as_ptr(),
            b_ptr.wrapping_add(2)
        );
    }

    #[test]
    fn single_segment_and_full_transfer_do_not_allocate_descriptors() {
        let mut chain = BufferChain::new(8, 2);
        chain.push(Segment::new(vec![1, 2])).unwrap();
        assert_eq!(chain.tail.capacity(), 0);
        let mut all = chain.take_prefix(2).unwrap();
        assert_eq!(all.tail.capacity(), 0);
        assert!(matches!(all.pop(), Some(Segment::Owned(_))));
        assert!(chain.is_empty());
    }

    #[test]
    fn inline_fast_path_preserves_limits_and_reuses_reserved_tail() {
        let mut disabled = BufferChain::new(8, 0);
        assert!(disabled.push(Segment::new(vec![])).is_ok());
        assert!(disabled.push(Segment::new(vec![1])).is_err());
        assert!(disabled.pop().is_none());

        let mut chain = BufferChain::new(2, 2);
        chain.push(Segment::new(vec![1])).unwrap();
        chain.push(Segment::new(vec![2])).unwrap();
        assert_eq!(chain.pop().unwrap().as_ref(), &[1]);
        assert_eq!(chain.pop().unwrap().as_ref(), &[2]);
        let capacity = chain.tail.capacity();
        assert!(capacity > 0);
        chain.push(Segment::new(vec![3, 4])).unwrap();
        assert!(chain.push(Segment::new(vec![5])).is_err());
        assert_eq!(chain.pop().unwrap().as_ref(), &[3, 4]);
        assert!(chain.pop().is_none());
        assert_eq!(chain.tail.capacity(), capacity);

        let mut limited = BufferChain::new(8, 1);
        limited.push(Segment::new(vec![1])).unwrap();
        assert!(limited.push(Segment::new(vec![2])).is_err());
        assert_eq!(limited.pop().unwrap().as_ref(), &[1]);
        assert_eq!(limited.tail.capacity(), 0);
    }

    #[test]
    fn discard_prefix_keeps_exclusive_storage_and_limits() {
        let bytes = vec![1, 2, 3, 4];
        let ptr = bytes.as_ptr();
        let mut chain = BufferChain::new(4, 1);
        chain.push(Segment::new(bytes)).unwrap();
        assert_eq!(chain.discard_prefix(5), Err(RangeError));
        chain.discard_prefix(0).unwrap();
        assert_eq!(chain.len(), 4);
        assert_eq!(chain.chunks().next().unwrap().as_ptr(), ptr);
        chain.discard_prefix(2).unwrap();
        assert_eq!(chain.len(), 2);
        assert_eq!(chain.segment_count(), 1);
        assert_eq!(chain.tail.capacity(), 0);
        let suffix = chain.pop().unwrap();
        assert_eq!(suffix.as_ref(), &[3, 4]);
        assert_eq!(suffix.as_ref().as_ptr(), ptr.wrapping_add(2));
        assert!(matches!(suffix, Segment::Owned(_)));
        assert!(chain.is_empty());
        chain.push(Segment::new(vec![5; 4])).unwrap();
        assert!(chain.push(Segment::new(vec![6])).is_err());
    }

    #[test]
    fn discard_releases_whole_owners_and_narrows_shared_suffix() {
        #[derive(Debug)]
        struct Lease<'a>(&'a core::cell::Cell<usize>, [u8; 4]);

        impl AsRef<[u8]> for Lease<'_> {
            fn as_ref(&self) -> &[u8] {
                &self.1
            }
        }

        impl Drop for Lease<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let first = core::cell::Cell::new(0);
        let second = core::cell::Cell::new(0);
        let mut shared = crate::Buffer::new(Lease(&second, [5, 6, 7, 8])).share();
        let held = shared.split_to(1).unwrap();
        let ptr = shared.as_ref().as_ptr();
        let mut chain = BufferChain::new(8, 2);
        chain
            .push(Segment::new(Lease(&first, [1, 2, 3, 4])))
            .unwrap();
        chain.push(Segment::Shared(shared)).unwrap();
        chain.discard_prefix(5).unwrap();
        assert_eq!(first.get(), 1);
        assert_eq!(second.get(), 0);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain.segment_count(), 1);
        assert_eq!(chain.chunks().next().unwrap(), &[7, 8]);
        assert_eq!(chain.chunks().next().unwrap().as_ptr(), ptr.wrapping_add(1));
        assert_eq!(held.as_ref(), &[5]);
        chain.discard_prefix(2).unwrap();
        assert!(chain.is_empty());
        assert_eq!(chain.segment_count(), 0);
        assert_eq!(second.get(), 0);
        drop(held);
        assert_eq!(second.get(), 1);
    }

    #[test]
    fn chunks_borrow_in_order_and_allow_early_exit() {
        let mut chain = BufferChain::new(8, 3);
        chain.push(Segment::new(vec![1, 2])).unwrap();
        chain.push(Segment::new(vec![])).unwrap();
        chain.push(Segment::new(vec![3])).unwrap();
        chain.push(Segment::new(vec![4, 5])).unwrap();
        {
            let mut chunks = chain.chunks();
            assert_eq!(chunks.next(), Some([1, 2].as_slice()));
        }
        let mut chunks = chain.chunks();
        assert_eq!(chunks.next(), Some([1, 2].as_slice()));
        assert_eq!(chunks.next(), Some([3].as_slice()));
        assert_eq!(chunks.next(), Some([4, 5].as_slice()));
        assert_eq!(chunks.next(), None);
        assert_eq!(chunks.next(), None);
        assert_eq!(chain.len(), 5);
        assert_eq!(chain.segment_count(), 3);
    }

    #[test]
    fn exact_chunks_support_mixed_direction_and_repeated_exhaustion() {
        let mut chain = BufferChain::new(8, 3);
        assert_eq!(chain.chunks().len(), 0);
        chain.push(Segment::new(vec![1])).unwrap();
        chain.push(Segment::new(vec![2, 3])).unwrap();
        chain.push(Segment::new(vec![4])).unwrap();
        let mut chunks = chain.chunks();
        assert_eq!(chunks.size_hint(), (3, Some(3)));
        assert_eq!(chunks.next_back(), Some([4].as_slice()));
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks.next(), Some([1].as_slice()));
        assert_eq!(chunks.size_hint(), (1, Some(1)));
        assert_eq!(chunks.next_back(), Some([2, 3].as_slice()));
        assert_eq!(chunks.len(), 0);
        assert_eq!(chunks.next(), None);
        assert_eq!(chunks.next_back(), None);
        assert_eq!(chain.len(), 4);
    }

    #[test]
    fn zero_split_preserves_empty_reserved_queue() {
        let mut chain = BufferChain::new(8, 2);
        chain.push(Segment::new(vec![1])).unwrap();
        chain.push(Segment::new(vec![2])).unwrap();
        chain.pop_front().unwrap();
        chain.pop_front().unwrap();
        let capacity = chain.tail.capacity();
        assert!(capacity > 0);
        let empty = chain.split_to(0).unwrap();
        assert!(empty.is_empty());
        assert_eq!(chain.tail.capacity(), capacity);
        assert_eq!(empty.tail.capacity(), 0);
    }

    #[test]
    fn cursor_skips_owned_and_shared_bytes_without_reading_storage() {
        use core::cell::Cell;

        #[derive(Debug)]
        struct Metered<'a>(&'a Cell<usize>, [u8; 4]);

        impl AsRef<[u8]> for Metered<'_> {
            fn as_ref(&self) -> &[u8] {
                self.0.set(self.0.get() + 1);
                &self.1
            }
        }

        let reads = Cell::new(0);
        let mut chain = BufferChain::new(8, 2);
        chain.push(Segment::new(Metered(&reads, *b"abcd"))).unwrap();
        chain
            .push(Segment::Shared(crate::SharedBuffer::new(Metered(
                &reads, *b"efgh",
            ))))
            .unwrap();
        let mut cursor = chain.cursor();
        reads.set(0);
        cursor.advance(1).unwrap();
        assert_eq!(cursor.advance(usize::MAX), Err(RangeError));
        cursor.advance(4).unwrap();
        assert_eq!(reads.get(), 0);
        assert_eq!(cursor.read_u8(), Some(b'f'));
        assert_eq!(reads.get(), 1);
        cursor.advance(2).unwrap();
        assert_eq!(cursor.remaining(), 0);
        assert!(cursor.chunk().is_empty());
        assert_eq!(cursor.advance(0), Ok(()));
        assert_eq!(cursor.advance(1), Err(RangeError));
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn cursor_reads_words_with_one_storage_view_per_touched_segment() {
        use core::cell::Cell;

        #[derive(Debug)]
        struct Metered<'a>(&'a Cell<usize>, &'static [u8]);

        impl AsRef<[u8]> for Metered<'_> {
            fn as_ref(&self) -> &[u8] {
                self.0.set(self.0.get() + 1);
                self.1
            }
        }

        let first = Cell::new(0);
        let second = Cell::new(0);
        let mut chain = BufferChain::new(5, 2);
        chain
            .push(Segment::new(Metered(&first, &[0x12, 0x34, 0x56])))
            .unwrap();
        chain
            .push(Segment::Shared(crate::SharedBuffer::new(Metered(
                &second,
                &[0x78, 0x9a],
            ))))
            .unwrap();
        let mut cursor = chain.cursor();
        first.set(0);
        second.set(0);

        assert_eq!(cursor.read_u16_be(), Some(0x1234));
        assert_eq!((first.get(), second.get()), (1, 0));
        assert_eq!(cursor.read_u16_be(), Some(0x5678));
        assert_eq!((first.get(), second.get()), (2, 1));
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(cursor.read_u16_be(), None);
        assert_eq!((first.get(), second.get()), (2, 1));
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(cursor.read_u8(), Some(0x9a));
        assert_eq!(cursor.read_u8(), None);
        assert_eq!((first.get(), second.get()), (2, 2));
    }

    #[test]
    fn cursor_reads_successive_words_through_mixed_one_and_three_byte_segments() {
        let bytes = core::array::from_fn::<_, 129, _>(|index| index as u8);
        let mut chain = BufferChain::new(bytes.len(), bytes.len());
        let (chunks, remainder) = bytes.as_chunks::<4>();
        for chunk in chunks {
            chain.push(Segment::new(&chunk[..3])).unwrap();
            chain.push(Segment::new(&chunk[3..])).unwrap();
        }
        chain.push(Segment::new(remainder)).unwrap();
        let mut cursor = chain.cursor();
        for word in bytes.as_chunks::<2>().0 {
            assert_eq!(cursor.read_u16_be(), Some(u16::from_be_bytes(*word)));
        }
        assert_eq!(cursor.read_u16_be(), None);
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(cursor.read_u8(), bytes.last().copied());
        assert_eq!(cursor.remaining(), 0);
        assert!(cursor.chunk().is_empty());
    }

    #[test]
    fn cursor_read_into_matches_all_eight_byte_partitions_and_preserves_output_on_failure() {
        let bytes = *b"abcdefgh";
        for mask in 0..(1 << (bytes.len() - 1)) {
            let mut chain = BufferChain::new(bytes.len(), bytes.len());
            let mut start = 0;
            for end in 1..=bytes.len() {
                if end == bytes.len() || mask & (1 << (end - 1)) != 0 {
                    chain.push(Segment::new(&bytes[start..end])).unwrap();
                    start = end;
                }
            }
            for start in 0..=bytes.len() {
                for len in 0..=bytes.len() + 1 {
                    let mut cursor = chain.cursor();
                    cursor.advance(start).unwrap();
                    let mut output = [0xa5; 11];
                    let result = cursor.read_exact_into(&mut output[1..1 + len]);
                    let got = if let Some(expected) = bytes.get(start..start + len) {
                        assert_eq!(result, Ok(()));
                        assert_eq!(&output[1..1 + len], expected);
                        assert_eq!(output[0], 0xa5);
                        assert!(output[1 + len..].iter().all(|&b| b == 0xa5));
                        len
                    } else {
                        assert_eq!(result, Err(RangeError));
                        assert_eq!(output, [0xa5; 11]);
                        0
                    };
                    assert_eq!(cursor.remaining(), bytes.len() - start - got);
                    assert_eq!(cursor.read_u8(), bytes.get(start + got).copied());
                }
            }
        }
        let empty: BufferChain<&[u8]> = BufferChain::new(0, 0);
        let mut cursor = empty.cursor();
        assert_eq!(cursor.read_exact_into(&mut []), Ok(()));
        assert_eq!(cursor.read_exact_into(&mut [0]), Err(RangeError));
    }

    #[test]
    fn cursor_array_reads_match_every_partition_and_start_offset() {
        fn check<const N: usize>(chain: &BufferChain<&[u8]>, bytes: &[u8], start: usize) {
            let mut cursor = chain.cursor();
            cursor.advance(start).unwrap();
            let expected = bytes[start..].first_chunk::<N>().copied();
            assert_eq!(cursor.read_array::<N>(), expected);
            let read = if expected.is_some() { N } else { 0 };
            assert_eq!(cursor.remaining(), bytes.len() - start - read);
            assert_eq!(cursor.read_u8(), bytes.get(start + read).copied());
        }

        let bytes = *b"abcdefgh";
        for mask in 0..(1 << (bytes.len() - 1)) {
            let mut chain = BufferChain::new(bytes.len(), bytes.len());
            let mut start = 0;
            for end in 1..=bytes.len() {
                if end == bytes.len() || mask & (1 << (end - 1)) != 0 {
                    chain.push(Segment::new(&bytes[start..end])).unwrap();
                    start = end;
                }
            }
            for start in 0..=bytes.len() {
                check::<0>(&chain, &bytes, start);
                check::<1>(&chain, &bytes, start);
                check::<2>(&chain, &bytes, start);
                check::<3>(&chain, &bytes, start);
                check::<4>(&chain, &bytes, start);
                check::<8>(&chain, &bytes, start);
                check::<9>(&chain, &bytes, start);
            }
        }
        check::<0>(&BufferChain::new(0, 0), b"", 0);
        check::<1>(&BufferChain::new(0, 0), b"", 0);
    }

    #[test]
    fn cursor_array_touches_each_owner_once_and_does_not_read_on_short_input() {
        use core::cell::Cell;

        #[derive(Debug)]
        struct Metered<'a>(&'a Cell<usize>, &'static [u8]);

        impl AsRef<[u8]> for Metered<'_> {
            fn as_ref(&self) -> &[u8] {
                self.0.set(self.0.get() + 1);
                self.1
            }
        }

        let reads = [Cell::new(0), Cell::new(0), Cell::new(0)];
        let mut chain = BufferChain::new(8, 3);
        chain
            .push(Segment::new(Metered(&reads[0], b"abc")))
            .unwrap();
        chain
            .push(Segment::Shared(crate::SharedBuffer::new(Metered(
                &reads[1], b"de",
            ))))
            .unwrap();
        chain
            .push(Segment::new(Metered(&reads[2], b"fgh")))
            .unwrap();
        for count in &reads {
            count.set(0);
        }
        let mut cursor = chain.cursor();
        cursor.advance(1).unwrap();
        assert_eq!(cursor.read_array::<8>(), None);
        assert_eq!(cursor.read_array::<0>(), Some([]));
        assert!(reads.iter().all(|count| count.get() == 0));
        assert_eq!(cursor.remaining(), 7);

        assert_eq!(cursor.read_array::<6>().unwrap(), *b"bcdefg");
        assert!(reads.iter().all(|count| count.get() == 1));
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(cursor.read_array::<1>(), Some(*b"h"));
        assert_eq!(cursor.remaining(), 0);
        assert!(cursor.chunk().is_empty());
    }

    #[test]
    fn cursor_matches_contiguous_reference_for_every_eight_byte_partition() {
        let bytes = *b"abcdefgh";
        for mask in 0..(1 << (bytes.len() - 1)) {
            let mut chain = BufferChain::new(bytes.len(), bytes.len());
            let mut start = 0;
            let boundaries = |end: &usize| *end == bytes.len() || mask & (1 << (*end - 1)) != 0;
            for end in (1..=bytes.len()).filter(boundaries) {
                chain.push(Segment::new(&bytes[start..end])).unwrap();
                start = end;
            }
            for from in 0..=bytes.len() {
                for to in from..=bytes.len() {
                    let mut cursor = chain.cursor();
                    cursor.advance(from).unwrap();
                    cursor.advance(to - from).unwrap();
                    let block_end = (to + 1..=bytes.len()).find(boundaries).unwrap_or(to);
                    assert_eq!(cursor.chunk(), &bytes[to..block_end], "mask {mask} at {to}");
                    assert_eq!(cursor.remaining(), bytes.len() - to);
                    assert_eq!(cursor.advance(bytes.len() - to + 1), Err(RangeError));
                    assert_eq!(cursor.chunk(), &bytes[to..block_end]);
                    let scalar = bytes
                        .get(to..to + 2)
                        .map(|p| u16::from_be_bytes([p[0], p[1]]));
                    assert_eq!(cursor.read_u16_be(), scalar);
                    assert_eq!(
                        cursor.remaining(),
                        bytes.len() - to - 2 * usize::from(scalar.is_some())
                    );
                }
            }
        }
    }

    #[test]
    fn cursor_crosses_boundaries_and_limits_preserve_ownership() {
        let mut chain = BufferChain::new(4, 2);
        chain.push(Segment::new(vec![0x12])).unwrap();
        chain.push(Segment::new(vec![0x34, 0x56])).unwrap();
        let rejected = chain.push(Segment::new(vec![0x78])).unwrap_err();
        assert_eq!(rejected.as_ref(), &[0x78]);
        let mut cursor = chain.cursor();
        assert_eq!(cursor.read_u16_be(), Some(0x1234));
        assert!(cursor.advance(2).is_err());
        assert_eq!(cursor.read_u16_be(), None);
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(cursor.read_u8(), Some(0x56));
        assert!(cursor.chunk().is_empty());
    }
}
