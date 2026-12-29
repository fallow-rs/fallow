//! Byte offsets for tokens in the duplication cache.

use oxc_span::Span;

use super::super::token_stream::ExactSpans;
use super::span_in_source;

/// Encode the distance from the previous start and the length as LEB128 numbers.
/// Most spans need one byte for each number.
pub(super) fn pack_spans(spans: impl ExactSizeIterator<Item = Span>) -> Vec<u8> {
    let mut packed = Vec::with_capacity(spans.len() * 2);
    let mut previous = 0u32;
    for span in spans {
        let distance = span.start.wrapping_sub(previous).cast_signed();
        push_number(
            &mut packed,
            (distance.cast_unsigned() << 1) ^ (distance >> 31).cast_unsigned(),
        );
        push_number(&mut packed, span.end.wrapping_sub(span.start));
        previous = span.start;
    }
    packed.shrink_to_fit();
    packed
}

fn push_number(packed: &mut Vec<u8>, mut number: u32) {
    while number >= 0x80 {
        packed.push(number.to_le_bytes()[0] | 0x80);
        number >>= 7;
    }
    packed.push(number.to_le_bytes()[0]);
}

/// Count the spans. Reject an incomplete pair or a final byte that requires more data.
pub(super) fn packed_span_count(packed: &[u8]) -> Option<usize> {
    let numbers = packed.iter().filter(|&&byte| byte < 0x80).count();
    (numbers % 2 == 0 && packed.last().is_none_or(|&byte| byte < 0x80)).then_some(numbers / 2)
}

/// Decode exactly `count` spans and check each range against the source length.
pub(super) fn unpack_spans(packed: &[u8], count: usize, source_len: usize) -> Option<ExactSpans> {
    if u16::try_from(source_len).is_ok() {
        decode_spans(packed, count, source_len, |span| {
            Some([
                u16::try_from(span.start).ok()?,
                u16::try_from(span.end).ok()?,
            ])
        })
        .map(ExactSpans::Short)
    } else {
        decode_spans(packed, count, source_len, Some).map(ExactSpans::Full)
    }
}

fn decode_spans<T>(
    packed: &[u8],
    count: usize,
    source_len: usize,
    convert: impl Fn(Span) -> Option<T>,
) -> Option<Vec<T>> {
    // Each span takes two bytes or more, which limits the allocation.
    if packed.len() / 2 < count {
        return None;
    }
    let mut spans = Vec::with_capacity(count);
    let mut rest = packed;
    let mut previous = 0u32;
    for _ in 0..count {
        let number = pull_number(&mut rest)?;
        let distance = (number >> 1).cast_signed() ^ (number & 1).cast_signed().wrapping_neg();
        // The distance wraps, as in `pack_spans`. The range check below rejects
        // a start that is not in the source.
        let start = previous.wrapping_add_signed(distance);
        let end = start.checked_add(pull_number(&mut rest)?)?;
        spans.push(convert(span_in_source(start, end, source_len)?)?);
        previous = start;
    }
    rest.is_empty().then_some(spans)
}

/// Read one number. Reject incomplete numbers and values that exceed 32 bits.
fn pull_number(packed: &mut &[u8]) -> Option<u32> {
    let mut number = 0u32;
    for shift in [0, 7, 14, 21, 28] {
        let (&byte, rest) = packed.split_first()?;
        *packed = rest;
        let bits = u32::from(byte & 0x7f);
        if shift == 28 && byte > 0x0f {
            return None;
        }
        number |= bits << shift;
        if byte < 0x80 {
            return Some(number);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_spans_fit_the_source_offsets() {
        for end in [u32::from(u16::MAX), u32::from(u16::MAX) + 1] {
            let spans = [Span::new(end - 1, end), Span::new(0, 0)];
            let packed = pack_spans(spans.into_iter());
            let decoded = unpack_spans(&packed, spans.len(), end as usize).expect("valid offsets");
            assert_eq!(decoded.get(0), Some(spans[0]));
            assert_eq!(decoded.get(1), Some(spans[1]));
            assert_eq!(decoded.get(2), None);
            assert!(unpack_spans(&packed, spans.len(), end as usize - 1).is_none());
            assert_eq!(
                matches!(decoded, ExactSpans::Short(_)),
                end == u32::from(u16::MAX)
            );
        }
    }

    #[test]
    fn packed_spans_round_trip() {
        let spans = [
            Span::new(3, 8),
            Span::new(3, 3),
            Span::new(300, 70_000),
            Span::new(0, 1),
            Span::new(u32::MAX - 1, u32::MAX),
            Span::new(1, 2),
        ];
        let packed = pack_spans(spans.into_iter());
        assert_eq!(packed_span_count(&packed), Some(spans.len()));
        let decoded = unpack_spans(&packed, spans.len(), u32::MAX as usize).expect("valid spans");
        for (index, span) in spans.into_iter().enumerate() {
            assert_eq!(decoded.get(index), Some(span));
        }
        assert_eq!(packed_span_count(&packed[..packed.len() - 1]), None);
    }
}
