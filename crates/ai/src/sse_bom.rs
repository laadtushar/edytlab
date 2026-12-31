//! Byte order marks at the start of an event stream (RUSTSEC-2026-0733).
//!
//! `eventsource-stream` 0.2.3 panics when the first text of a stream is
//! U+FEFF: it removes the mark by slicing at byte 1 of a three-byte
//! character. The format allows a leading mark, so a stream that starts with
//! one is valid, and whoever controls the start of the response body (the
//! provider, or the server at a base URL the user typed) could crash the
//! task reading it. No release has the fix, so every stream passes through
//! [`without_leading_bom`] before the parser.

use futures_util::stream::{self, Stream, StreamExt};

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// `stream` with every byte order mark at its start removed, so the parser
/// never sees one.
///
/// The marks may arrive split over several chunks, so the start is held
/// until it is clear that what follows is not a mark. The parser drops one
/// leading mark anyway; any further one would only be junk in the first
/// field name, and dropping it too is what keeps the parser from panicking.
/// After the start, chunks pass through untouched.
pub(crate) fn without_leading_bom<S, B, E>(
    stream: S,
) -> std::pin::Pin<Box<impl Stream<Item = Result<B, E>>>>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]> + From<Vec<u8>>,
{
    struct State<S> {
        inner: std::pin::Pin<Box<S>>,
        head: Option<Vec<u8>>,
    }
    let start = State {
        inner: Box::pin(stream),
        head: Some(Vec::new()),
    };
    Box::pin(stream::unfold(start, |mut state| async move {
        loop {
            let next = state.inner.next().await;
            let Some(head) = state.head.as_mut() else {
                return next.map(|item| (item, state));
            };
            match next {
                Some(Ok(chunk)) => {
                    head.extend_from_slice(chunk.as_ref());
                    while head.starts_with(BOM) {
                        head.drain(..BOM.len());
                    }
                    if head.is_empty() || BOM.starts_with(head) {
                        // Nothing yet, or what may still become a mark.
                        continue;
                    }
                    let head = state.head.take().unwrap_or_default();
                    return Some((Ok(B::from(head)), state));
                }
                Some(Err(e)) => {
                    // A failed read ends the stream for its reader; the few
                    // bytes held back would not have made an event.
                    state.head = None;
                    return Some((Err(e), state));
                }
                None => {
                    // A stream that ends inside a mark: pass the bytes on and
                    // let the parser refuse them as text that is not UTF-8.
                    let head = state.head.take().unwrap_or_default();
                    return (!head.is_empty()).then(|| (Ok(B::from(head)), state));
                }
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventsource_stream::Eventsource;

    fn chunks(parts: &[&[u8]]) -> Vec<Result<Vec<u8>, std::io::Error>> {
        parts.iter().map(|p| Ok(p.to_vec())).collect()
    }

    async fn events(parts: &[&[u8]]) -> Vec<String> {
        without_leading_bom(stream::iter(chunks(parts)))
            .eventsource()
            .filter_map(|e| async move { e.ok().map(|e| e.data) })
            .collect()
            .await
    }

    async fn bytes(parts: &[&[u8]]) -> Vec<u8> {
        without_leading_bom(stream::iter(chunks(parts)))
            .map(|c| c.unwrap())
            .collect::<Vec<Vec<u8>>>()
            .await
            .concat()
    }

    #[tokio::test]
    async fn a_stream_that_starts_with_a_bom_is_read_instead_of_panicking() {
        assert_eq!(events(&[b"\xEF\xBB\xBFdata: one\n\n"]).await, ["one"]);
    }

    #[tokio::test]
    async fn a_bom_split_over_chunks_is_still_removed() {
        assert_eq!(
            events(&[b"\xEF", b"\xBB", b"\xBFdata: one\n\n", b"data: two\n\n"]).await,
            ["one", "two"]
        );
        assert_eq!(
            events(&[b"\xEF\xBB", b"\xBF", b"data: one\n\n"]).await,
            ["one"]
        );
    }

    #[tokio::test]
    async fn two_boms_in_a_row_do_not_panic_either() {
        assert_eq!(
            events(&[b"\xEF\xBB\xBF\xEF\xBB\xBFdata: one\n\n"]).await,
            ["one"]
        );
    }

    #[tokio::test]
    async fn a_stream_without_a_bom_passes_through_unchanged() {
        let parts: &[&[u8]] = &[b"\xEF\xBB", b"x", b"data: one\n\n", b"\xEF\xBB\xBF"];
        assert_eq!(bytes(parts).await, parts.concat());
        assert_eq!(
            events(&[b"data: one\n\n", b"data: two\n\n"]).await,
            ["one", "two"]
        );
    }

    #[tokio::test]
    async fn only_the_start_is_held_and_empty_chunks_are_skipped() {
        let out = without_leading_bom(stream::iter(chunks(&[b"", b"\xEF\xBB\xBF", b"ab", b"cd"])))
            .map(|c| c.unwrap())
            .collect::<Vec<Vec<u8>>>()
            .await;
        assert_eq!(out, [b"ab".to_vec(), b"cd".to_vec()]);
    }

    #[tokio::test]
    async fn a_stream_that_ends_inside_a_bom_gives_back_its_bytes() {
        assert_eq!(bytes(&[b"\xEF\xBB"]).await, b"\xEF\xBB");
        assert!(bytes(&[b"\xEF\xBB\xBF"]).await.is_empty());
    }
}
