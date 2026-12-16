// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What an editor sends its agent counts as the person using it: an ACP
//! client speaks only when its person does something (a prompt, a cancel, an
//! answer to a permission request), so every byte read from it sets the
//! presence activity flag.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};

/// A reader that sets `used` whenever it reads something.
pub struct ActivityReader<R> {
    inner: R,
    used: Option<Arc<AtomicBool>>,
}

impl<R> ActivityReader<R> {
    /// Reads `inner`, setting `used` (when there is one) on every read that
    /// returns bytes.
    pub fn new(inner: R, used: Option<Arc<AtomicBool>>) -> Self {
        Self { inner, used }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for ActivityReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            if let Some(used) = &self.used {
                used.store(true, Ordering::Release);
            }
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt as _;

    use super::*;

    #[tokio::test]
    async fn bytes_from_the_editor_are_the_persons_use() {
        let used = Arc::new(AtomicBool::new(false));
        let mut reader = ActivityReader::new(&b"{}"[..], Some(Arc::clone(&used)));
        let mut out = Vec::new();
        reader.read_to_end(&mut out).await.unwrap();
        assert_eq!(out, b"{}");
        assert!(used.load(Ordering::Acquire));
        let quiet = Arc::new(AtomicBool::new(false));
        let mut empty = ActivityReader::new(&b""[..], Some(Arc::clone(&quiet)));
        empty.read_to_end(&mut Vec::new()).await.unwrap();
        assert!(!quiet.load(Ordering::Acquire), "nothing read is no use");
    }
}
