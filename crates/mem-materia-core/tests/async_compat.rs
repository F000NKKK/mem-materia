//! Compatibility probe for the existing Async Lattice buffer API.
//! These names are local aliases, not a second implementation or a dependency
//! on Async Lattice. The downstream migration requires its own CI gate.

mod io {
    pub use mem_materia_core::{
        Buffer as OwnedBuffer, BufferChain as SegmentedBuffer, Cursor as BufferCursor,
        RangeError as BufferRangeError, Segment as BufferSegment, SharedBuffer,
    };
}

use io::{BufferRangeError, BufferSegment, OwnedBuffer, SegmentedBuffer, SharedBuffer};

fn remaining(cursor: &io::BufferCursor<'_, Vec<u8>>) -> usize {
    cursor.remaining()
}

#[test]
fn legacy_names_preserve_owners_and_ranges() {
    let owner = b"headpayload".to_vec();
    let pointer = owner.as_ptr();
    let mut buffer = OwnedBuffer::new(owner);
    assert_eq!(buffer.retain(0..12), Err(BufferRangeError));
    buffer.retain(4..11).unwrap();
    let mut suffix = SharedBuffer::from_owned(buffer);
    let prefix = suffix.split_to(3).unwrap();
    assert_eq!(prefix.as_ref(), b"pay");
    assert_eq!(suffix.as_ref(), b"load");
    assert_eq!(prefix.as_ref().as_ptr(), pointer.wrapping_add(4));
    let suffix = suffix.try_into_owned().unwrap_err();
    drop(prefix);
    let (owner, range) = suffix.try_into_owned().unwrap().into_parts();
    assert_eq!(owner.as_ptr(), pointer);
    assert_eq!(range, 7..11);

    let shared = SharedBuffer::new(vec![1, 2]);
    assert_eq!(shared.try_into_owned().unwrap().as_ref(), &[1, 2]);
}

#[test]
fn legacy_chain_calls_preserve_borrowed_and_owned_access() {
    let mut input = SegmentedBuffer::new(8, 2);
    input.push(BufferSegment::new(vec![1])).unwrap();
    input.push(BufferSegment::new(vec![2, 3])).unwrap();
    let mut cursor = input.cursor();
    assert_eq!(remaining(&cursor), 3);
    assert_eq!(cursor.read_u16_be(), Some(0x0102));
    assert_eq!(remaining(&cursor), 1);

    assert_eq!(input.chunks().len(), 2);
    assert!(matches!(input.split_to(4), Err(BufferRangeError)));
    let mut prefix = input.split_to(1).unwrap();
    assert!(matches!(prefix.pop_front(), Some(BufferSegment::Owned(_))));
    assert_eq!(input.chunks().next(), Some([2, 3].as_slice()));
}
