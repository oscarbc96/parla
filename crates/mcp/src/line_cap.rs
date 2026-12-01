//! A cap on the length of one request line. The transport reads a line into
//! memory before it parses it, so without a cap a client decides how much the
//! app buffers. A line over the cap is cut, never parsed, and answered with a
//! JSON-RPC "Invalid request" error; the connection goes on.

use std::{
    io,
    pin::Pin,
    task::{Context, Poll, ready},
};

use tokio::io::{AsyncRead, ReadBuf};

/// Bytes read from the peer at a time.
const CHUNK: usize = 8 * 1024;

/// What replaces the rest of an oversize line. The NUL ends the part already
/// passed on as a line that is not JSON whatever came before it, which the
/// transport drops without parsing a request out of it. `{}` is JSON but no
/// message: the transport answers it with "Invalid request" and a null id,
/// the id of the refused request being unknown.
const REFUSAL: &[u8] = b"\0\n{}\n";

/// Passes `inner` on, with every line longer than `max` bytes (newline
/// included) replaced by [`REFUSAL`]. Holds at most a chunk and its filtered
/// copy, however long the line.
pub(crate) struct CappedLines<R> {
    inner: R,
    max: usize,
    /// Bytes of the current line passed on so far.
    line_len: usize,
    /// Inside a refused line, up to its newline.
    discarding: bool,
    scratch: Box<[u8]>,
    out: Vec<u8>,
    out_pos: usize,
}

impl<R> CappedLines<R> {
    pub(crate) fn new(inner: R, max: usize) -> Self {
        Self {
            inner,
            max,
            line_len: 0,
            discarding: false,
            scratch: vec![0; CHUNK].into_boxed_slice(),
            out: Vec::with_capacity(CHUNK),
            out_pos: 0,
        }
    }

    /// Filters the first `n` bytes of `scratch` into `out`.
    fn filter(&mut self, n: usize) {
        self.out.clear();
        self.out_pos = 0;
        let mut rest = &self.scratch[..n];
        while !rest.is_empty() {
            let newline = rest.iter().position(|b| *b == b'\n');
            let (segment, tail) = rest.split_at(newline.map_or(rest.len(), |i| i + 1));
            rest = tail;
            if self.discarding {
                self.discarding = newline.is_none();
            } else if self.line_len + segment.len() > self.max {
                self.out.extend_from_slice(REFUSAL);
                self.line_len = 0;
                self.discarding = newline.is_none();
            } else {
                self.out.extend_from_slice(segment);
                self.line_len = match newline {
                    Some(_) => 0,
                    None => self.line_len + segment.len(),
                };
            }
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for CappedLines<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.out_pos < this.out.len() {
                let n = buf.remaining().min(this.out.len() - this.out_pos);
                buf.put_slice(&this.out[this.out_pos..this.out_pos + n]);
                this.out_pos += n;
                return Poll::Ready(Ok(()));
            }
            let mut chunk = ReadBuf::new(&mut this.scratch);
            ready!(Pin::new(&mut this.inner).poll_read(cx, &mut chunk))?;
            let n = chunk.filled().len();
            if n == 0 {
                return Poll::Ready(Ok(()));
            }
            // A chunk inside a refused line filters to nothing: read on, an
            // empty read would mean the end of the stream.
            this.filter(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use super::*;

    async fn capped(input: &[u8], max: usize) -> String {
        let mut out = Vec::new();
        CappedLines::new(input, max)
            .read_to_end(&mut out)
            .await
            .unwrap();
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn lines_up_to_the_cap_pass_unchanged() {
        assert_eq!(capped(b"abc\n\nde\nf", 4).await, "abc\n\nde\nf");
    }

    #[tokio::test]
    async fn a_longer_line_is_replaced_and_the_next_one_kept() {
        assert_eq!(capped(b"abcd\nok\n", 4).await, "\0\n{}\nok\n");
        assert_eq!(capped(b"ok\nabcdefgh", 4).await, "ok\n\0\n{}\n");
    }

    #[tokio::test]
    async fn a_line_longer_than_many_chunks_is_refused_once() {
        let mut input = vec![b'a'; 5 * CHUNK + 7];
        input.extend_from_slice(b"\nok\n");
        let out = capped(&input, CHUNK + 10).await;
        assert_eq!(out, format!("{}\0\n{{}}\nok\n", "a".repeat(CHUNK)));
    }
}
