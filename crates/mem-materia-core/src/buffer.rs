use alloc::sync::Arc;
use core::{fmt, ops::Range};

/// A range exceeds the visible bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeError;

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("range exceeds visible bytes")
    }
}

impl core::error::Error for RangeError {}

/// Exclusive storage owner and visible byte range.
///
/// The owner must expose a stable initialized region while retained.
/// Mutable access must expose the same region as immutable access.
#[derive(Debug)]
pub struct Buffer<B> {
    owner: B,
    start: usize,
    end: usize,
}

impl<B: AsRef<[u8]>> Buffer<B> {
    /// Moves an existing storage owner into a view.
    pub fn new(owner: B) -> Self {
        let end = owner.as_ref().len();
        Self {
            owner,
            start: 0,
            end,
        }
    }

    /// Visible byte length.
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    /// Whether there are no visible bytes.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Current range within the original storage.
    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Narrows the view relative to its current range.
    /// Invalid ranges leave the view unchanged.
    pub fn retain(&mut self, range: Range<usize>) -> Result<(), RangeError> {
        if range.start > range.end || range.end > self.len() {
            return Err(RangeError);
        }
        self.end = self.start + range.end;
        self.start += range.start;
        Ok(())
    }

    /// Returns the original owner and its visible range.
    pub fn into_parts(self) -> (B, Range<usize>) {
        (self.owner, self.start..self.end)
    }

    /// Promotes to immutable shared ownership without copying payload bytes.
    /// Allocates reference-count metadata.
    pub fn share(self) -> SharedBuffer<B> {
        SharedBuffer {
            owner: Arc::new(self.owner),
            start: self.start,
            end: self.end,
        }
    }
}

impl<B: AsRef<[u8]>> AsRef<[u8]> for Buffer<B> {
    fn as_ref(&self) -> &[u8] {
        &self.owner.as_ref()[self.start..self.end]
    }
}

impl<B: AsRef<[u8]> + AsMut<[u8]>> AsMut<[u8]> for Buffer<B> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.owner.as_mut()[self.start..self.end]
    }
}

/// Independently owned immutable range of shared storage.
#[derive(Debug)]
pub struct SharedBuffer<B> {
    owner: Arc<B>,
    start: usize,
    end: usize,
}

impl<B> Clone for SharedBuffer<B> {
    fn clone(&self) -> Self {
        Self {
            owner: Arc::clone(&self.owner),
            start: self.start,
            end: self.end,
        }
    }
}

impl<B: AsRef<[u8]>> SharedBuffer<B> {
    /// Shares the entire initialized region of an existing storage owner.
    /// Allocates reference-count metadata without copying the bytes.
    pub fn new(owner: B) -> Self {
        Buffer::new(owner).share()
    }

    /// Shares an exclusive view, preserving its original owner and range.
    pub fn from_owned(buffer: Buffer<B>) -> Self {
        buffer.share()
    }

    /// Visible byte length.
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    /// Whether there are no visible bytes.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Removes a prefix while retaining the same shared owner.
    pub fn split_to(&mut self, count: usize) -> Result<Self, RangeError> {
        if count > self.len() {
            return Err(RangeError);
        }
        let end = self.start + count;
        let prefix = Self {
            owner: Arc::clone(&self.owner),
            start: self.start,
            end,
        };
        self.start = end;
        Ok(prefix)
    }

    /// Recovers exclusive ownership, equivalent to `try_unshare`.
    /// On failure returns the unchanged shared view.
    pub fn try_into_owned(self) -> Result<Buffer<B>, Self> {
        self.try_unshare()
    }

    /// Recovers exclusive ownership if no other shared views remain.
    pub fn try_unshare(self) -> Result<Buffer<B>, Self> {
        let Self { owner, start, end } = self;
        match Arc::try_unwrap(owner) {
            Ok(owner) => Ok(Buffer { owner, start, end }),
            Err(owner) => Err(Self { owner, start, end }),
        }
    }
}

impl<B: AsRef<[u8]>> AsRef<[u8]> for SharedBuffer<B> {
    fn as_ref(&self) -> &[u8] {
        &self.owner.as_ref().as_ref()[self.start..self.end]
    }
}

/// A movable segment, exclusive until sharing is necessary.
#[derive(Debug)]
pub enum Segment<B> {
    /// Exclusive storage and range.
    Owned(Buffer<B>),
    /// Immutable shared storage and range.
    Shared(SharedBuffer<B>),
}

impl<B: AsRef<[u8]>> Segment<B> {
    /// Wraps an existing owner without allocating.
    pub fn new(owner: B) -> Self {
        Self::Owned(Buffer::new(owner))
    }

    /// Visible byte length.
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(buffer) => buffer.len(),
            Self::Shared(buffer) => buffer.len(),
        }
    }

    /// Whether the segment contains no visible bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    // Discarding bytes does not create a second owner. The chain validates
    // the count before narrowing an existing segment.
    pub(crate) fn discard_prefix(&mut self, count: usize) {
        debug_assert!(count <= self.len());
        match self {
            Self::Owned(buffer) => buffer.start += count,
            Self::Shared(buffer) => buffer.start += count,
        }
    }

    // Only the chain's validated interior splits use this helper.
    pub(crate) fn split_interior(self, count: usize) -> (Self, Self) {
        debug_assert!(count > 0 && count < self.len());
        let mut suffix = match self {
            Self::Owned(buffer) => buffer.share(),
            Self::Shared(buffer) => buffer,
        };
        let prefix = suffix.split_to(count).expect("validated segment split");
        (Self::Shared(prefix), Self::Shared(suffix))
    }
}

impl<B: AsRef<[u8]>> AsRef<[u8]> for Segment<B> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Owned(buffer) => buffer.as_ref(),
            Self::Shared(buffer) => buffer.as_ref(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn exclusive_ranges_and_shared_split_preserve_storage() {
        let bytes = vec![1, 2, 3, 4, 5];
        let ptr = bytes.as_ptr();
        let mut view = Buffer::new(bytes);
        assert!(view.retain(1..6).is_err());
        assert_eq!(view.as_ref().as_ptr(), ptr);
        view.retain(1..5).unwrap();
        view.as_mut()[0] = 9;
        let mut suffix = view.share();
        let prefix = suffix.split_to(2).unwrap();
        assert_eq!(prefix.as_ref(), &[9, 3]);
        assert_eq!(prefix.as_ref().as_ptr(), ptr.wrapping_add(1));
        assert_eq!(suffix.as_ref().as_ptr(), ptr.wrapping_add(3));
        let suffix = suffix.try_unshare().unwrap_err();
        drop(prefix);
        let (owner, range) = suffix.try_unshare().unwrap().into_parts();
        assert_eq!(owner.as_ptr(), ptr);
        assert_eq!(range, 3..5);
    }

    #[test]
    fn segment_length_uses_range_metadata_without_accessing_owner() {
        #[derive(Debug)]
        struct Storage<'a>(&'a core::cell::Cell<usize>, [u8; 4]);

        impl AsRef<[u8]> for Storage<'_> {
            fn as_ref(&self) -> &[u8] {
                self.0.set(self.0.get() + 1);
                &self.1
            }
        }

        let reads = core::cell::Cell::new(0);
        let mut segment = Segment::new(Storage(&reads, [1, 2, 3, 4]));
        assert_eq!(reads.get(), 1);
        assert_eq!(segment.len(), 4);
        segment.discard_prefix(1);
        assert_eq!(segment.len(), 3);
        let (prefix, suffix) = segment.split_interior(1);
        assert_eq!(prefix.len(), 1);
        assert_eq!(suffix.len(), 2);
        assert!(!suffix.is_empty());
        assert_eq!(reads.get(), 1);
        assert_eq!(suffix.as_ref(), &[3, 4]);
    }

    #[test]
    fn final_shared_view_releases_owner_once() {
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
        let drops = core::cell::Cell::new(0);
        let mut suffix = Buffer::new(Lease(&drops, [0; 4])).share();
        let prefix = suffix.split_to(2).unwrap();
        drop(suffix);
        assert_eq!(drops.get(), 0);
        drop(prefix);
        assert_eq!(drops.get(), 1);
    }
}
