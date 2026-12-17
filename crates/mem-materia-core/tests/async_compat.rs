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

#[test]
fn copying_range_from_shared_prefix_preserves_the_next_visible_byte() {
    use mem_materia_core::{BufferChain, Segment};

    let mut chain = BufferChain::new(12, 3);
    for bytes in [&b"Xabc"[..], &b"defg"[..], &b"hiYZ"[..]] {
        chain.push(Segment::new(bytes)).unwrap();
    }
    chain.discard_prefix(1).unwrap();
    let prefix = chain.split_to(10).unwrap();

    let mut cursor = prefix.cursor();
    let mut scratch = [0xA5; 12];
    cursor.read_exact_into(&mut scratch[1..8]).unwrap();
    assert_eq!(&scratch[1..8], b"abcdefg");
    assert_eq!(cursor.chunk(), b"hiY");
    assert!(cursor.read_exact_into(&mut scratch[8..12]).is_err());
    cursor.read_exact_into(&mut scratch[8..10]).unwrap();
    assert_eq!(&scratch, b"\xA5abcdefghi\xA5\xA5");
    assert_eq!(cursor.read_u8(), Some(b'Y'));
    assert_eq!(cursor.remaining(), 0);
    assert_eq!(chain.cursor().chunk(), b"Z");
}

#[test]
fn cursor_keeps_logical_order_after_removing_and_refilling_front_segments() {
    let mut buffer = SegmentedBuffer::new(32, 5);
    for chunk in [
        &b"ab"[..],
        &b"cde"[..],
        &b"fg"[..],
        &b"hij"[..],
        &b"klm"[..],
    ] {
        buffer.push(BufferSegment::new(chunk)).unwrap();
    }
    for expected in [&b"ab"[..], &b"cde"[..], &b"fg"[..]] {
        assert_eq!(buffer.pop_front().unwrap().as_ref(), expected);
    }
    for chunk in [&b"nop"[..], &b"qr"[..], &b"stuv"[..]] {
        buffer.push(BufferSegment::new(chunk)).unwrap();
    }
    let mut cursor = buffer.cursor();
    cursor.advance(4).unwrap();
    assert_eq!(cursor.chunk(), b"lm");
    let mut output = [0; 6];
    cursor.read_exact_into(&mut output).unwrap();
    assert_eq!(&output, b"lmnopq");
    assert_eq!(cursor.chunk(), b"r");
    assert_eq!(cursor.read_array::<4>(), Some(*b"rstu"));
    assert_eq!(cursor.remaining(), 1);
    assert_eq!(cursor.read_u8(), Some(b'v'));
    assert!(cursor.chunk().is_empty());
}

#[test]
fn typed_chain_limit_errors_return_original_owner_and_leave_chain_unchanged() {
    use mem_materia_core::{BufferChain, ChainPushError, Segment};

    let mut chain = BufferChain::new(4, 1);
    chain.try_push(Segment::new(vec![1, 2])).unwrap();
    let owner = vec![3, 4, 5];
    let pointer = owner.as_ptr();
    let error = chain.try_push(Segment::new(owner)).unwrap_err();
    assert!(matches!(error, ChainPushError::ByteLimit(_)));
    let segment = error.into_segment();
    assert_eq!(segment.as_ref().as_ptr(), pointer);
    assert_eq!(chain.len(), 2);
    assert_eq!(chain.segment_count(), 1);
    assert_eq!(chain.chunks().next(), Some([1, 2].as_slice()));

    let owner = vec![3, 4];
    let pointer = owner.as_ptr();
    let error = chain.try_push(Segment::new(owner)).unwrap_err();
    assert!(matches!(error, ChainPushError::SegmentLimit(_)));
    let segment = error.into_segment();
    assert_eq!(segment.as_ref().as_ptr(), pointer);
    assert_eq!(chain.pop().unwrap().as_ref(), &[1, 2]);
    chain.try_push(segment).unwrap();
    let segment = chain.pop().unwrap();
    assert_eq!(segment.as_ref().as_ptr(), pointer);
}

#[test]
fn typed_chain_insertion_preserves_empty_and_multisegment_semantics() {
    use mem_materia_core::{BufferChain, ChainPushError, Segment};

    let mut disabled = BufferChain::new(8, 0);
    disabled.try_push(Segment::new(vec![])).unwrap();
    assert!(matches!(
        disabled.try_push(Segment::new(vec![1])),
        Err(ChainPushError::SegmentLimit(_))
    ));
    assert!(disabled.is_empty());

    let mut chain = BufferChain::new(3, 2);
    chain.try_push(Segment::new(vec![1])).unwrap();
    chain.try_push(Segment::new(vec![2, 3])).unwrap();
    assert_eq!(chain.len(), 3);
    assert_eq!(chain.segment_count(), 2);
    let mut chunks = chain.chunks();
    assert_eq!(chunks.next(), Some([1].as_slice()));
    assert_eq!(chunks.next(), Some([2, 3].as_slice()));
    assert_eq!(chunks.next(), None);
}

#[test]
fn descriptor_reservation_error_preserves_source_and_segment() {
    use mem_materia_core::{ChainPushError, Segment};
    use std::error::Error;

    let source = Vec::<u8>::new().try_reserve(usize::MAX).unwrap_err();
    let owner = vec![9];
    let pointer = owner.as_ptr();
    let error = ChainPushError::DescriptorReservation {
        segment: Segment::new(owner),
        source,
    };
    assert!(error.source().is_some());
    let segment = error.into_segment();
    assert_eq!(segment.as_ref().as_ptr(), pointer);
}

#[test]
fn chain_push_error_supports_non_debug_owners() {
    use mem_materia_core::{BufferChain, ChainPushError, Segment};
    use std::error::Error;

    struct Owner(Vec<u8>);

    impl AsRef<[u8]> for Owner {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }

    let owner = Owner(vec![7, 8]);
    let pointer = owner.as_ref().as_ptr();
    let mut chain = BufferChain::new(1, 1);
    let error = chain.try_push(Segment::new(owner)).unwrap_err();
    let diagnostic: &dyn Error = &error;
    assert_eq!(diagnostic.to_string(), "chain byte limit exceeded");
    assert_eq!(format!("{diagnostic:?}"), "ByteLimit { .. }");
    assert!(matches!(error, ChainPushError::ByteLimit(_)));
    assert_eq!(error.into_segment().as_ref().as_ptr(), pointer);
    assert!(chain.is_empty());
}

#[test]
fn chain_push_error_debug_does_not_format_retained_storage() {
    use mem_materia_core::{BufferChain, Segment};

    struct Owner;

    impl AsRef<[u8]> for Owner {
        fn as_ref(&self) -> &[u8] {
            b"private payload"
        }
    }

    impl std::fmt::Debug for Owner {
        fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            panic!("error diagnostics must not access the owner")
        }
    }

    let mut chain = BufferChain::new(64, 0);
    let error = chain.try_push(Segment::new(Owner)).unwrap_err();
    assert_eq!(format!("{error:?}"), "SegmentLimit { .. }");
    assert_eq!(error.into_segment().as_ref(), b"private payload");
}
