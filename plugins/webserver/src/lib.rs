//! \file
//! \brief Webserver plugin: serves files from its vFAT folder over HTTP on
//!        port 80 once the user switched the server on in the plugin. Uses the
//!        inbound TCP listener (host_net_*) and background residency
//!        (host_set_resident) while the server runs.

#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

mod http;

mod plugin {
    use crate::http;
    use alloc::format;
    use alloc::vec::Vec;
    use cdc_badge_plugin::socket::TcpStream;
    use cdc_badge_plugin::{
        fs, i18n, lifecycle, log, net, nvs, plugin_main, time,
        ui::{self, ListBuilder},
        wifi, Error, PluginCell, Result,
    };

    plugin_main!();

    const TAG: &str = "webserver";
    const DEFAULT_PORT: u16 = 80;
    const ACT_HTTP: u32 = 1;
    const ACT_MENU: u32 = 2;
    // Menu rows.
    const ROW_SERVER: u32 = 0;
    const ROW_URL: u32 = 1;
    /// NVS "server": 1 once the user switched the server on.
    const NVS_SERVER: &str = "server";
    /// Wall-clock budget of one connection, reading and writing included.
    /// Every host call into the plugin holds the shared call lock, so a slow
    /// client gets an incomplete answer once the budget is spent.
    const SERVE_BUDGET_MS: u64 = 500;

    /// Listen port: NVS "port" (default 80). Configurable so the emulator/tests
    /// can use a free unprivileged port. Out-of-range values fall back to the
    /// default instead of being silently truncated.
    fn configured_port() -> Result<u16> {
        Ok(match nvs::get_u32("port")? {
            Some(v @ 1..=65535) => v as u16,
            Some(v) => {
                log::warn(TAG, &format!("ignoring invalid NVS port {}", v));
                DEFAULT_PORT
            }
            None => DEFAULT_PORT,
        })
    }
    const INDEX: &str = "index.html";
    const REQ_MAX: usize = 2048;
    /// Largest file served in one response. The buffer must fit into the
    /// plugin's 384 KiB linear memory (meta.json) next to stack and response
    /// head, and fs::read pre-allocates its max_len up front.
    const FILE_MAX: usize = 64 * 1024;

    const DEFAULT_INDEX: &str = "<!doctype html><html><head><meta charset=\"utf-8\">\
<title>CDC Badge</title></head><body style=\"font-family:sans-serif\">\
<h1>CDC Badge webserver</h1><p>Serving files from the plugin vFAT folder.</p>\
</body></html>\n";

    /// Requests served since load.
    static SERVED: PluginCell<u32> = PluginCell::new(0);
    /// Port the listener was actually bound to (0 = not listening). The NVS
    /// value can change afterwards, so display and close must not re-read it.
    static BOUND_PORT: PluginCell<u16> = PluginCell::new(0);
    /// WiFi hold of the running server.
    static WIFI_HOLD: PluginCell<Option<wifi::Hold>> = PluginCell::new(None);

    /// Deploy the bundled test page if the folder has no index yet.
    fn ensure_index() -> Result<()> {
        if fs::size(INDEX)?.is_none() {
            fs::write_str(INDEX, DEFAULT_INDEX)?;
        }
        Ok(())
    }

    /// Listen on the configured port, hold WiFi so clients can reach the badge
    /// and stay resident. The listener also runs while WiFi cannot join.
    fn start_server() -> Result<()> {
        log::if_err(TAG, ensure_index());
        let p = configured_port()?;
        net::listen(p, ACT_HTTP)?;
        BOUND_PORT.set(p);
        WIFI_HOLD.set(
            wifi::Hold::request(0)
                .map_err(|e| log::warn(TAG, &format!("wifi: {:?}", e)))
                .ok(),
        );
        log::if_err(TAG, lifecycle::set_resident(true));
        log::info(TAG, &format!("listening on port {}", p));
        Ok(())
    }

    /// Close the listener and give up the WiFi hold and the residency.
    fn stop_server() -> Result<()> {
        // Port 0 closes this plugin's listener regardless of the bound port,
        // so a changed NVS value cannot leak the real listener.
        match net::close(0) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        BOUND_PORT.set(0);
        WIFI_HOLD.set(None);
        lifecycle::set_resident(false)
    }

    /// Switch the server on or off; "on" is stored once the listener runs.
    fn toggle_server() -> Result<()> {
        if BOUND_PORT.get() != 0 {
            stop_server()?;
            return nvs::set_u32(NVS_SERVER, 0);
        }
        start_server()?;
        nvs::set_u32(NVS_SERVER, 1)
    }

    /// Milliseconds left until `deadline`, 0 once it passed.
    fn remaining_ms(deadline: u64) -> u32 {
        u32::try_from(deadline.saturating_sub(time::uptime_ms())).unwrap_or(u32::MAX)
    }

    /// Read until the request line is complete (first CRLF), the buffer is
    /// full, the client stops sending or the connection's deadline passes.
    fn read_request_line(stream: &TcpStream, buf: &mut [u8], deadline: u64) -> usize {
        let mut got = 0;
        while got < buf.len() {
            let left = remaining_ms(deadline);
            if left == 0 {
                break;
            }
            match stream.read(&mut buf[got..], left) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    got += n;
                    if buf[..got].windows(2).any(|w| w == b"\r\n") {
                        break;
                    }
                }
            }
        }
        got
    }

    /// Load a served file. `Ok(None)` when it is missing or larger than
    /// FILE_MAX: oversized files get a 404 like missing ones.
    fn load_file(name: &str) -> Result<Option<Vec<u8>>> {
        // Query the size first: fs::read pre-allocates max_len, so passing
        // FILE_MAX unconditionally would allocate the full cap per request.
        match fs::size(name)? {
            Some(size) if size <= FILE_MAX => fs::read(name, size),
            _ => Ok(None),
        }
    }

    /// Serve one accepted connection: read the request, map it to a file, reply.
    /// HEAD gets the GET answer without its body. A storage failure answers 500
    /// and returns the error.
    fn serve(stream: &TcpStream) -> Result<()> {
        let deadline = time::uptime_ms() + SERVE_BUDGET_MS;
        let mut buf = [0u8; REQ_MAX];
        let n = read_request_line(stream, &mut buf, deadline);
        if n == 0 {
            return Ok(());
        }
        // Only the request line is parsed; header bytes may be anything.
        let line_end = buf[..n].windows(2).position(|w| w == b"\r\n").unwrap_or(n);
        let req = core::str::from_utf8(&buf[..line_end]).unwrap_or("");
        let (path, head_only) = match http::parse_request(req) {
            http::Request::Get(p) => (p, false),
            http::Request::Head(p) => (p, true),
            http::Request::OtherMethod => {
                let allow = "Allow: GET, HEAD\r\n";
                send_error(stream, "405 Method Not Allowed", allow, false, deadline);
                return Ok(());
            }
            http::Request::Bad => {
                send_error(stream, "400 Bad Request", "", false, deadline);
                return Ok(());
            }
        };
        let loaded = match http::resolve_file(&path) {
            Some(f) => load_file(&f).map(|d| d.map(|d| (f, d))),
            None => Ok(None),
        };
        match loaded {
            Ok(Some((name, body))) => {
                let head = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    http::content_type(&name),
                    body.len()
                );
                write_all(stream, head.as_bytes(), deadline);
                if !head_only {
                    write_all(stream, &body, deadline);
                }
                SERVED.set(SERVED.get().wrapping_add(1));
            }
            Ok(None) => send_error(stream, "404 Not Found", "", head_only, deadline),
            Err(e) => {
                send_error(stream, "500 Internal Server Error", "", head_only, deadline);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Serve the next pending connection, if any.
    fn accept_one() -> Result<()> {
        if let Some(stream) = net::accept()? {
            serve(&stream)?;
        }
        Ok(())
    }

    /// Send a minimal error response with the status line as plain-text body;
    /// `head_only` sends the head alone.
    fn send_error(
        stream: &TcpStream,
        status: &str,
        extra_headers: &str,
        head_only: bool,
        deadline: u64,
    ) {
        let head = format!(
            "HTTP/1.0 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
            status,
            status.len() + 1,
            extra_headers
        );
        write_all(stream, head.as_bytes(), deadline);
        if !head_only {
            write_all(stream, status.as_bytes(), deadline);
            write_all(stream, b"\n", deadline);
        }
    }

    /// Write until done, a socket error, or the connection's deadline passes.
    fn write_all(stream: &TcpStream, data: &[u8], deadline: u64) {
        let mut off = 0;
        while off < data.len() {
            let left = remaining_ms(deadline);
            if left == 0 {
                break;
            }
            match stream.write(&data[off..], left) {
                Ok(0) | Err(_) => break,
                Ok(k) => off += k,
            }
        }
    }

    /// Start the server when the user switched it on. Without the setting
    /// nothing listens, no WiFi hold is taken and the plugin does not stay
    /// resident, so the boot load ends right after this call.
    fn restore_server() -> Result<()> {
        if nvs::get_u32(NVS_SERVER)? == Some(1) {
            start_server()?;
        }
        Ok(())
    }

    #[no_mangle]
    pub extern "C" fn plugin_init() -> i32 {
        log::if_err(TAG, restore_server());
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_deinit() -> i32 {
        if BOUND_PORT.get() != 0 {
            log::if_err(TAG, net::close(0));
            BOUND_PORT.set(0);
        }
        WIFI_HOLD.set(None);
        0
    }

    /// Show the URL so the user sees where to reach the server. Include the
    /// port unless it is the HTTP default (80), matching browser URL
    /// conventions. Display the actually bound port, not the (possibly changed
    /// since) NVS value.
    fn show_url() -> Result<()> {
        let p = match BOUND_PORT.get() {
            0 => configured_port()?,
            bound => bound,
        };
        let url = wifi::ip()
            .map(|ip| {
                if p == 80 {
                    format!("http://{}/", ip)
                } else {
                    format!("http://{}:{}/", ip, p)
                }
            })
            .unwrap_or_else(|_| i18n::tr_key("no_ip").into());
        ui::push_info(
            i18n::tr_meta("name"),
            format!("{}\n{}: {}", url, i18n::tr_key("served"), SERVED.get()),
        )
    }

    /// The server switch, and while the server runs a row with its URL.
    fn show_menu(replace: bool) -> Result<()> {
        let mut lb = ListBuilder::new(i18n::tr_meta("name")).on_select(ACT_MENU);
        if BOUND_PORT.get() != 0 {
            lb = lb
                .item(i18n::tr_key("srv_on"), ROW_SERVER, ui::UI_ICON_PLAY)
                .item(i18n::tr_key("show_url"), ROW_URL, ui::UI_ICON_INFO);
        } else {
            lb = lb.item(i18n::tr_key("srv_off"), ROW_SERVER, ui::UI_ICON_PLAY);
        }
        if replace {
            lb.replace()
        } else {
            lb.push()
        }
    }

    fn on_menu(row: u32) -> Result<()> {
        match row {
            ROW_SERVER => {
                let was_on = BOUND_PORT.get() != 0;
                let toggled = toggle_server();
                show_menu(true)?;
                let running = BOUND_PORT.get() != 0;
                if !was_on && !running {
                    ui::push_message(i18n::tr_key("srv_failed"), ui::UI_ICON_ERROR, 2500)?;
                } else if !was_on {
                    show_url()?;
                }
                toggled
            }
            ROW_URL => show_url(),
            _ => Ok(()),
        }
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_enter() -> i32 {
        log::if_err(TAG, show_menu(false));
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_exit() -> i32 {
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_tick(_uptime_ms: u64) -> i32 {
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
        match action_id {
            // One connection per action; the host re-fires the action on the
            // next tick while its accept ring still holds connections.
            ACT_HTTP => log::if_err(TAG, accept_one()),
            ACT_MENU => log::if_err(TAG, on_menu(user_data)),
            _ => {}
        }
        0
    }
}
