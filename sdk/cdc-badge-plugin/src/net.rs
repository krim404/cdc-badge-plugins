//! \file
//! \brief Inbound TCP listener: the server side the `socket` module lacks.
//!
//! The plugin picks a port with [`listen`]; the firmware binds and listens in
//! that call, accepts on the plugin tick and fires the registered action while
//! connections wait. The handler calls [`accept`] to take the next connection
//! as a [`TcpStream`] and drives it with the normal read/write. Requires
//! `capabilities.net_listen`. WiFi must be up (see the `wifi` module) for
//! clients to reach the badge; the listener binds regardless and simply waits.
//! One listener for all plugins: [`listen`] fails with `Busy` while another
//! plugin listens or the port is in use. A connection not accepted within 5 s
//! is closed.

use crate::socket::TcpStream;
use crate::{check, ffi, optional, Error, Result};

/// \brief Start a TCP listener on `port`; fires `action_id` while clients wait.
pub fn listen(port: u16, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_net_listen(port, action_id) })
}

/// \brief Take the next accepted connection.
///
/// Call from the handler fired by [`listen`]. The returned stream uses the same
/// read/write/close as an outbound socket and closes on drop.
/// \return The connection, `Ok(None)` when none is pending, `Err` on failure.
pub fn accept() -> Result<Option<TcpStream>> {
    let rc = unsafe { ffi::host_net_accept() };
    if rc >= 1 {
        Ok(Some(TcpStream::from_handle(rc)))
    } else {
        optional(Err(Error::from_code(rc)))
    }
}

/// \brief Stop the listener (pass 0 or the listening port).
pub fn close(port: u16) -> Result<()> {
    check(unsafe { ffi::host_net_close(port) })
}
