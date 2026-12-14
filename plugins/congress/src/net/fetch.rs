//! \file
//! \brief Badge implementation of `Source` over the host HTTP client.

use super::{yield_now, Source, ERR_INCOMPLETE};
use crate::consts::{HTTP_TIMEOUT_MS, STEP_BYTES, STREAM_CHUNK};
use alloc::rc::Rc;
use cdc_badge_plugin::http::{Request, GET};
use cdc_badge_plugin::{Error, Result};
use core::cell::Cell;

/// \brief Plain GET requests with `HTTP_TIMEOUT_MS`. A request is performed in a step of its own, its body is
///        delivered in steps of at most `STEP_BYTES`.
pub struct HttpSource {
    /// Body bytes delivered so far.
    pub received: Rc<Cell<usize>>,
}

impl Source for HttpSource {
    async fn stream(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<u16> {
        yield_now().await;
        let req = Request::open(GET, url, HTTP_TIMEOUT_MS)?;
        for (k, v) in headers {
            req.header(k, v)?;
        }
        let status = u16::try_from(req.perform()?).map_err(|_| Error::Generic)?;
        if (200..300).contains(&status) {
            let mut buf = [0u8; STREAM_CHUNK];
            let mut total = 0usize;
            let mut in_step = STEP_BYTES;
            loop {
                if in_step >= STEP_BYTES {
                    yield_now().await;
                    in_step = 0;
                }
                let n = req.read_chunk(&mut buf)?;
                if n == 0 {
                    break;
                }
                total += n;
                in_step += n;
                self.received.set(self.received.get() + n);
                on_chunk(&buf[..n])?;
            }
            let expected = req.content_length();
            if expected > 0 && expected != total {
                return Err(Error::Other(ERR_INCOMPLETE));
            }
        }
        Ok(status)
    }
}
