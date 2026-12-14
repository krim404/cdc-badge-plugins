//! \file
//! \brief Network access seam: a streaming byte source the sync logic is written against, and the stepping that
//!        spreads a sync over plugin ticks.

#[cfg(target_arch = "wasm32")]
pub mod fetch;

use cdc_badge_plugin::Result;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// Host code `Error::Other` carries when the received body is shorter than announced.
pub const ERR_INCOMPLETE: i32 = -1000;

/// \brief GET access to URLs, delivering the response body in pieces.
pub trait Source {
    /// \brief Fetch `url`; `on_chunk` receives the body pieces of a 2xx response only.
    /// \return The HTTP status, or `Err` on a connection failure at any point of the transfer.
    fn stream(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> impl Future<Output = Result<u16>>;
}

/// \brief Future that is pending once.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        Poll::Pending
    }
}

/// \brief End the current step; the code after the `.await` runs in the next `step`.
pub fn yield_now() -> impl Future<Output = ()> {
    YieldNow(false)
}

/// \brief Run `job` up to its next `yield_now` or to its end. Nothing wakes a job: its owner steps it again on a
///        later tick.
pub fn step<F: Future + ?Sized>(job: Pin<&mut F>) -> Poll<F::Output> {
    job.poll(&mut Context::from_waker(Waker::noop()))
}
