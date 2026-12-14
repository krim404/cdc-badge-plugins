//! \file
//! \brief Thermal cat-printer plugin: prints vCards, free QR codes, vFAT
//!        files, received JPEGs and network/serial jobs on BLE cat printers
//!        (GB01/GB02/GB03/GT01/YT01/MX05/06/08/10/MXTP/X6/x6/X6h/SC05), and
//!        provides the `thermo_print` external feature so other plugins can
//!        print rasters or plain text via `use_ext_feature`.

#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

mod layout;
mod proto;
mod raster;
mod url;
mod wire;

mod plugin {

    use crate::{layout, proto, raster, url, wire};
    use alloc::string::String;
    use alloc::{format, vec::Vec};
    use cdc_badge_plugin::{
        ble, cmd, feature, fs, i18n, image, lifecycle, log, msg, net, nvs, plugin_main, qr,
        surface::Surface,
        time,
        ui::{self, ContextMenuBuilder, ListBuilder, SliderBuilder},
        vcard, wifi, Error,
    };

    plugin_main!();

    const TAG: &str = "thermo_printer";

    // Actions. Menus are multi-level: a top menu opens Print / Printer /
    // Settings submenus (back = view pop, host-managed).
    const ACT_TOP: u32 = 1; // top menu
    const ACT_T9_QR: u32 = 2;
    const ACT_VCARD_LIST: u32 = 3;
    const ACT_MODE_OWN: u32 = 4;
    const ACT_MODE_RECV: u32 = 5;
    const ACT_FILE_LIST: u32 = 6;
    const ACT_SCAN_LIST: u32 = 7;
    const ACT_SETTINGS: u32 = 8;
    const ACT_SLIDER_ENERGY: u32 = 9;
    const ACT_SLIDER_CHUNK: u32 = 10;
    const ACT_SLIDER_FEED: u32 = 11;
    const ACT_OUTPUT_MENU: u32 = 12;
    const ACT_PRINT_MENU: u32 = 13; // Print submenu
    const ACT_PRINTER_MENU: u32 = 14; // Printer submenu
    const ACT_PORT_INPUT: u32 = 15;
    const ACT_SCAN_HIDE: u32 = 16; // scan list covered or left
    const ACT_SCAN_SHOW: u32 = 17; // scan list visible again
    const ACT_JOB: u32 = 20;
    const ACT_DISCOVERED: u32 = 21;
    const ACT_NOTIFY: u32 = 22;
    const ACT_WRITE_DONE: u32 = 23;
    const ACT_NET: u32 = 24; // inbound print-server connection
    const ACT_MSG_JPEG: u32 = 25; // JPEG received over the badge message bus
    const ACT_SLIDER_SPEED: u32 = 26;
    const ACT_TOP_HIDE: u32 = 27; // top menu covered or left
    const ACT_TOP_SHOW: u32 = 28; // top menu visible again

    // Top menu rows.
    const TOP_PRINT: u32 = 0;
    const TOP_PRINTER: u32 = 1;
    const TOP_SETTINGS: u32 = 2;
    const TOP_CANCEL: u32 = 3;

    // Print submenu rows.
    const PR_OWN: u32 = 0;
    const PR_RECV: u32 = 1;
    const PR_QR: u32 = 2;
    const PR_FILE: u32 = 3;

    // Printer submenu rows.
    const PT_SCAN: u32 = 0;
    const PT_SERVER: u32 = 1;

    // Settings submenu rows.
    const SET_ENERGY: u32 = 0;
    const SET_SPEED: u32 = 1;
    const SET_CHUNK: u32 = 2;
    const SET_FEED: u32 = 3;
    const SET_PORT: u32 = 4;
    const SET_FONT: u32 = 5;
    const SET_RLE: u32 = 6;
    const SET_FORGET: u32 = 7;

    // vCard print modes (context-menu item ids).
    const MODE_TEXT: u32 = 0;
    const MODE_QR: u32 = 1;
    const MODE_TEXT_QR: u32 = 2;

    // Output choices for a composed raster.
    const OUT_PRINT: u32 = 0;
    const OUT_SAVE_JPG: u32 = 1;
    const OUT_SEND_JPG: u32 = 2;

    const NVS_PRINTER: &str = "printer_addr";
    const NVS_ENERGY: &str = "energy";
    const NVS_SPEED: &str = "speed";
    const NVS_RLE: &str = "rle"; // 1 = send compressible rows as 0xBF
    const NVS_CHUNK: &str = "chunk";
    const NVS_FEED: &str = "feed";
    const NVS_PORT: &str = "port";
    const NVS_FONT: &str = "font"; // 0 = FreeMonoBold 9pt, 1 = compact 6x8
    const NVS_SERVER: &str = "server"; // 1 = print server enabled

    const DEFAULT_PRINT_PORT: u16 = 9100;

    /// vFAT print-file size cap, bounding the file buffer, the decoded raster
    /// and the framed BLE job together.
    const FILE_MAX: usize = 128 * 1024;
    /// Height cap for decoded images and raster jobs, in printer rows.
    const MAX_ROWS: usize = raster::MAX_HEIGHT_PX as usize;
    /// Rows framed per refill of the send buffer while streaming a job.
    const ROWS_PER_REFILL: usize = 32;
    /// Network print-job cap (PJ header + payload), same memory rationale.
    const MAX_JOB: usize = FILE_MAX;
    /// Byte budget for the '\n'-separated vFAT listing from the host.
    const FS_LIST_MAX: usize = 4096;

    const SCAN_MS: u32 = 3000;
    const POLL_INTERVAL_MS: u64 = 200;
    /// Gap between repeated background scans on the "Scan printers" screen.
    const RESCAN_INTERVAL_MS: u64 = 3000;
    const CONNECT_TIMEOUT_MS: u64 = 10_000;
    const DISCOVER_TIMEOUT_MS: u64 = 8_000;
    /// With-response gate every N write-without-response chunks (only when
    /// the TX characteristic supports writes with response).
    const GATE_EVERY: u32 = 8;
    /// Longest wait for the printer's Ready after a BufferFull notification.
    const PAUSE_MAX_MS: u64 = 10_000;
    /// A transfer without an accepted write for this long fails.
    const JOB_STALL_MS: u64 = 30_000;
    /// Default BLE chunk size in bytes.
    const DEFAULT_CHUNK: u32 = 180;
    /// Per-read timeout and whole-connection budget for one network job.
    const NET_READ_TIMEOUT_MS: u32 = 250;
    const NET_CONN_DEADLINE_MS: u64 = 1_000;
    /// Timeout of the `OK`/`ERR` reply to a network job.
    const NET_WRITE_TIMEOUT_MS: u32 = 2000;
    /// Pause after a served connection before the next one is accepted, so
    /// a stream of connections leaves the other plugins their ticks.
    const NET_SERVE_GAP_MS: u64 = 1_000;
    /// JPEG start-of-image marker.
    const JPEG_SOI: [u8; 2] = [0xFF, 0xD8];
    /// Text page height cap in pixels (surface cap is 64 KiB = 1365 rows).
    const PAGE_MAX_ROWS: usize = 1200;
    /// Pages one text job prints at most (2 x 1200 rows, about 30 cm).
    const TEXT_PAGES_MAX: u8 = 2;
    const LINE_H: i16 = 20;
    /// Line height of the compact 6x8 body font.
    const COMPACT_LINE_H: i16 = 12;
    /// Source lines a text job keeps: as many as [`TEXT_PAGES_MAX`] pages hold
    /// in the compact font.
    const TEXT_LINES_MAX: usize = TEXT_PAGES_MAX as usize * PAGE_MAX_ROWS / COMPACT_LINE_H as usize;
    /// Bytes of a text job (or text file) that are laid out: more than
    /// [`TEXT_LINES_MAX`] full compact lines (64 characters each) hold.
    const TEXT_MAX_BYTES: usize = 16 * 1024;
    /// Serial command syntax, replied on an empty or unknown command.
    const CMD_USAGE: &str = "usage: text <text> | file <name>";
    const HEAD_H: i16 = 26;
    const MARGIN: i16 = 4;

    /// A raster ready to print: packed rows, MSB-first, 1 = black.
    struct Ras {
        bits: Vec<u8>,
        stride: usize,
        height: usize,
    }

    /// Print driver state machine, advanced by ticks and BLE actions.
    enum Drive {
        Idle,
        Scanning,
        Connecting {
            since: u64,
        },
        Discovering {
            since: u64,
        },
        Sending {
            ras: Ras,
            /// Next raster row to frame into `buf`.
            next_row: usize,
            /// The closing frames have been queued.
            finished: bool,
            feed_steps: u16,
            rle: bool,
            /// Framed bytes waiting to go out, consumed from `off`.
            buf: Vec<u8>,
            off: usize,
            /// Waiting for the write-complete action of a gated write.
            gated: bool,
            since_gate: u32,
            /// Set while the printer reports BufferFull.
            paused_since: Option<u64>,
            /// Uptime of the last accepted write (or of the start).
            last_progress: u64,
        },
    }

    /// What happens when the current print (or page) finishes.
    enum AfterPrint {
        Nothing,
        /// More text pages to render + print.
        NextPage,
    }

    struct State {
        drive: Drive,
        after: AfterPrint,
        /// Raster queued for printing once the printer link is up.
        pending: Option<Ras>,
        /// Remaining wrapped text lines for multi-page printing.
        pending_lines: Vec<layout::VcardLine>,
        /// Pages the running text job may still print after the current one.
        pages_left: u8,
        /// Composed raster waiting for the user's output choice, plus its JPEG.
        composed: Option<Ras>,
        composed_jpg: Option<Vec<u8>>,
        /// True while handling an ext-feature job (report result when done).
        job_active: bool,
        conn: u32,
        tx_handle: u16,
        /// GATT properties of the TX characteristic (`ble::PROP_*`).
        tx_props: u8,
        rx_handle: u16,
        last_poll_ms: u64,
        last_scan_ms: u64,
        now_ms: u64,
        /// True while the "Scan printers" screen is open: the scan repeats in
        /// the background and the list grows as printers are discovered.
        scan_menu: bool,
        /// Scan results filtered to known models, in list order.
        found: Vec<(String, [u8; 6], u8)>,
        /// Received-vCard index picked from the list, pending mode choice.
        picked_vcard: u16,
        /// vFAT file names in list order.
        files: Vec<String>,
        /// Print server (network listener) enabled.
        server_on: bool,
        /// Port the running listener is actually bound to (0 = not bound).
        /// The NVS port may change while the server runs.
        bound_port: u16,
        /// True between `plugin_on_enter` and `plugin_on_exit`.
        foreground: bool,
        /// True while the top menu is the visible view.
        top_menu: bool,
        /// The visible top menu lists "Cancel print".
        top_cancel: bool,
        /// WiFi hold of the running print server.
        wifi_hold: Option<wifi::Hold>,
        /// Uptime before which no further print-server connection is taken.
        net_resume_ms: u64,
    }

    impl State {
        const fn defaults() -> Self {
            Self {
                drive: Drive::Idle,
                after: AfterPrint::Nothing,
                pending: None,
                pending_lines: Vec::new(),
                pages_left: 0,
                composed: None,
                composed_jpg: None,
                job_active: false,
                conn: 0,
                tx_handle: 0,
                tx_props: 0,
                rx_handle: 0,
                last_poll_ms: 0,
                last_scan_ms: 0,
                now_ms: 0,
                scan_menu: false,
                found: Vec::new(),
                picked_vcard: 0,
                files: Vec::new(),
                server_on: false,
                bound_port: 0,
                foreground: false,
                top_menu: false,
                top_cancel: false,
                wifi_hold: None,
                net_resume_ms: 0,
            }
        }
    }

    static mut STATE: State = State::defaults();

    #[inline]
    fn s() -> &'static mut State {
        unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
    }

    // --- Settings ---------------------------------------------------------------

    /// The value of `r`; an error is logged and yields `None`.
    fn logged<T>(r: cdc_badge_plugin::Result<T>) -> Option<T> {
        r.map_err(|e| log::warn(TAG, &format!("{:?}", e))).ok()
    }

    /// A stored setting; a failed read is logged and counts as unset.
    fn setting(key: &str) -> Option<u32> {
        logged(nvs::get_u32(key)).flatten()
    }

    /// Show a toast while the plugin is in the foreground. In the background
    /// nothing is shown: network clients, serial commands and feature callers
    /// get the result on their own channel.
    fn toast<T: AsRef<[u8]>>(text: T, icon: u8, duration_ms: u16) {
        if s().foreground {
            log::if_err(TAG, ui::push_toast(text, icon, duration_ms));
        }
    }

    /// [`toast`] as a message view.
    fn message<T: AsRef<[u8]>>(text: T, icon: u8, duration_ms: u32) {
        if s().foreground {
            log::if_err(TAG, ui::push_message(text, icon, duration_ms));
        }
    }

    /// Whether a settings write went through; a failure is logged and shown.
    fn stored(result: cdc_badge_plugin::Result<()>) -> bool {
        match result {
            Ok(()) => true,
            Err(e) => {
                log::warn(TAG, &format!("save failed: {:?}", e));
                message(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, 2500);
                false
            }
        }
    }

    fn energy() -> u16 {
        setting(NVS_ENERGY)
            .map(|v| v as u16)
            .unwrap_or(proto::DEFAULT_ENERGY)
    }

    fn speed() -> u8 {
        setting(NVS_SPEED)
            .map(|v| v as u8)
            .unwrap_or(proto::DEFAULT_SPEED)
    }

    fn rle_enabled() -> bool {
        setting(NVS_RLE).unwrap_or(0) == 1
    }

    /// Bytes per BLE write: the configured chunk, capped at the payload the
    /// negotiated MTU allows (`get_mtu` already excludes the ATT header).
    fn chunk_size() -> usize {
        let cfg = setting(NVS_CHUNK).unwrap_or(DEFAULT_CHUNK) as usize;
        let mtu = ble::get_mtu(s().conn) as usize;
        if mtu > 0 {
            cfg.min(mtu)
        } else {
            cfg
        }
    }

    fn feed_steps() -> u16 {
        setting(NVS_FEED)
            .map(|v| v as u16)
            .unwrap_or(proto::DEFAULT_FEED_STEPS)
    }

    /// Print-server TCP port (NVS, default 9100 = JetDirect).
    fn print_port() -> u16 {
        setting(NVS_PORT)
            .map(|v| v as u16)
            .filter(|&p| p != 0)
            .unwrap_or(DEFAULT_PRINT_PORT)
    }

    /// Body text font id: 0 = FreeMonoBold 9pt (default), 1 = compact 6x8.
    fn body_font() -> u8 {
        // NVS stores the setting (0 = normal, 1 = compact); the host font ids
        // are the inverse mapping: 0 = built-in 6x8, 1 = FreeMonoBold 9pt.
        if setting(NVS_FONT).unwrap_or(0) == 1 {
            0 // ui FONT_BUILTIN (6x8 dense)
        } else {
            1 // FreeMonoBold 9pt
        }
    }

    /// Line height in pixels for the chosen body font.
    fn body_line_h() -> i16 {
        if setting(NVS_FONT).unwrap_or(0) == 1 {
            COMPACT_LINE_H
        } else {
            LINE_H
        }
    }

    fn saved_printer() -> Option<([u8; 6], u8)> {
        let blob = logged(nvs::get_blob(NVS_PRINTER, 7))??;
        if blob.len() != 7 {
            return None;
        }
        let mut addr = [0u8; 6];
        addr.copy_from_slice(&blob[..6]);
        Some((addr, blob[6]))
    }

    // --- Composition -------------------------------------------------------------

    /// Render a QR for `data` centered on a full-width surface. With
    /// `with_jpg` the JPEG side channel is encoded while the surface exists.
    fn compose_qr_surface(data: &str, with_jpg: bool) -> Option<(Ras, Option<Vec<u8>>)> {
        let modules = qr::measure(data, 20, qr::Ecc::Low).ok()?;
        let scale = proto::qr_scale(modules);
        let bmp = qr::render_bitmap(data, 20, qr::Ecc::Low, scale, 2).ok()?;
        let surf = Surface::create(proto::WIDTH_PX, bmp.side_px + 8).ok()?;
        let x = ((proto::WIDTH_PX - bmp.side_px) / 2) as i16;
        surf.draw_bitmap(x, 4, bmp.side_px as i16, bmp.side_px as i16, &bmp.data)
            .ok()?;
        let jpg = if with_jpg {
            surf.export_jpg(85).ok()
        } else {
            None
        };
        Some((export_ras(&surf)?, jpg))
    }

    /// Render a QR for `data` centered on a full-width surface.
    fn compose_qr(data: &str) -> Option<Ras> {
        compose_qr_surface(data, false).map(|(ras, _)| ras)
    }

    fn export_ras(surf: &Surface) -> Option<Ras> {
        let r = surf.export().ok()?;
        Some(Ras {
            bits: r.data,
            stride: r.stride_bytes as usize,
            height: r.height_px as usize,
        })
    }

    /// Render up to one page of lines onto a surface; leftover lines stay
    /// queued. Returns `None` only on a rendering failure.
    fn compose_lines_page(lines: &mut Vec<layout::VcardLine>) -> Option<Ras> {
        if lines.is_empty() {
            return None;
        }
        // Measure with a scratch surface to word-wrap against the real fonts.
        let scratch = Surface::create(proto::WIDTH_PX, 8).ok()?;
        let max_w = (proto::WIDTH_PX as i16 - 2 * MARGIN) as u16;
        let line_h = |headline: bool| -> i32 {
            if headline {
                HEAD_H as i32
            } else {
                body_line_h() as i32
            }
        };
        let wrap = |headline: bool, text: &str| -> Vec<String> {
            let font = if headline { 2u8 } else { body_font() };
            if scratch.set_font(font).is_err() {
                return Vec::new();
            }
            layout::wrap_text(text, max_w, &|t| {
                scratch.measure_text(t).map(|(w, _)| w).unwrap_or(u16::MAX)
            })
        };
        let (rendered, y) =
            layout::paginate(lines, MARGIN as i32, PAGE_MAX_ROWS as i32, &line_h, &wrap);
        drop(scratch);

        let height = (y + MARGIN as i32).clamp(8, u16::MAX as i32) as u16;
        let surf = Surface::create(proto::WIDTH_PX, height).ok()?;
        let mut cy: i16 = MARGIN;
        for (headline, text) in &rendered {
            let (font, h) = if *headline {
                (2u8, HEAD_H)
            } else {
                (body_font(), body_line_h())
            };
            surf.set_font(font).ok()?;
            // GFX fonts draw from the baseline: offset by the line height.
            surf.draw_text(MARGIN, cy + h - 4, text).ok()?;
            cy += h;
        }
        export_ras(&surf)
    }

    /// Stack two rasters vertically (text above QR for Text+QR mode).
    fn stack(a: Ras, b: Ras) -> Ras {
        let stride = a.stride.max(b.stride);
        let height = a.height + b.height;
        let mut bits = alloc::vec![0u8; stride * height];
        for y in 0..a.height {
            bits[y * stride..y * stride + a.stride]
                .copy_from_slice(&a.bits[y * a.stride..(y + 1) * a.stride]);
        }
        for y in 0..b.height {
            let dy = a.height + y;
            bits[dy * stride..dy * stride + b.stride]
                .copy_from_slice(&b.bits[y * b.stride..(y + 1) * b.stride]);
        }
        Ras {
            bits,
            stride,
            height,
        }
    }

    fn compose_vcard(raw: &str, mode: u32) -> Option<Ras> {
        let text = || -> Option<Ras> {
            let mut lines = layout::vcard_to_lines(raw);
            compose_lines_page(&mut lines)
        };
        match mode {
            MODE_TEXT => text(),
            MODE_QR => compose_qr(raw),
            MODE_TEXT_QR => {
                let t = text()?;
                let q = compose_qr(raw)?;
                Some(stack(t, q))
            }
            _ => None,
        }
    }

    /// Decode a PNG/JPEG into a print-width raster. The firmware decoder runs
    /// first to read the size and enforces its own limits; images whose scaled
    /// height exceeds [`MAX_ROWS`] are refused after that, before rendering.
    fn render_image(data: &[u8]) -> Option<Ras> {
        let (w, h) = image::info(data).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let scaled_h = (h as usize * proto::WIDTH_PX as usize).div_ceil(w as usize);
        if scaled_h > MAX_ROWS {
            log::warn(TAG, &format!("image too tall: {} rows", scaled_h));
            return None;
        }
        let img = image::render(data, proto::WIDTH_PX).ok()?;
        Some(Ras {
            bits: img.data,
            stride: img.stride_bytes as usize,
            height: img.height_px as usize,
        })
    }

    // --- Output routing ----------------------------------------------------------

    /// Offer Print / Save JPG / Send JPG for a composed surface raster.
    fn offer_output(ras: Ras, jpg: Option<Vec<u8>>) {
        s().composed = Some(ras);
        s().composed_jpg = jpg;
        let mut menu = ContextMenuBuilder::new(i18n::tr_key("output"))
            .on_select(ACT_OUTPUT_MENU)
            .item(i18n::tr_key("out_print"), OUT_PRINT, ui::UI_ICON_PLAY);
        if s().composed_jpg.is_some() {
            menu = menu.item(i18n::tr_key("out_save"), OUT_SAVE_JPG, ui::UI_ICON_SUCCESS);
            if s()
                .composed_jpg
                .as_ref()
                .map(|j| j.len() <= 4096)
                .unwrap_or(false)
            {
                menu = menu.item(
                    i18n::tr_key("out_send"),
                    OUT_SEND_JPG,
                    ui::UI_ICON_ARROW_RIGHT,
                );
            }
        }
        log::if_err(TAG, menu.push());
    }

    /// True when the print driver has nothing in flight.
    fn drive_idle() -> bool {
        matches!(s().drive, Drive::Idle)
    }

    /// True while a print runs: scanning for its printer, connecting or
    /// sending.
    fn job_running() -> bool {
        match s().drive {
            Drive::Idle => false,
            Drive::Scanning => s().pending.is_some(),
            _ => true,
        }
    }

    /// Queue a raster and bring the printer link up. `auto_pick` allows a scan
    /// that picks and saves a printer when none is saved; it is set only for
    /// prints started on the badge while the plugin is in the foreground.
    /// Refused (`false`) while the driver is not idle, so a second job cannot
    /// replace `pending`/`after` mid-transfer and corrupt the running print,
    /// and when no printer is saved and `auto_pick` is not set; the caller
    /// reports the rejection on its own channel (toast, `ERR\n`, ext-feature
    /// status, command reply).
    fn start_print(ras: Ras, after: AfterPrint, auto_pick: bool) -> bool {
        if !drive_idle() || (!auto_pick && saved_printer().is_none()) {
            return false;
        }
        s().pending = Some(ras);
        s().after = after;
        connect_or_scan();
        true
    }

    /// [`start_print`] for flows started on the badge: toasts "Printer busy"
    /// on rejection.
    fn start_print_ui(ras: Ras, after: AfterPrint) {
        if !start_print(ras, after, s().foreground) {
            message(i18n::tr_key("busy"), ui::UI_ICON_ERROR, 2500);
        }
    }

    // --- Printer link ------------------------------------------------------------

    /// Drop everything queued for printing and report a failed job.
    fn clear_queue() {
        s().pending = None;
        s().pending_lines.clear();
        s().after = AfterPrint::Nothing;
        finish_job(feature::STATUS_ERROR);
    }

    /// Forget the printer link so the next print reconnects from scratch.
    fn reset_link() {
        if s().conn != 0 {
            match ble::disconnect(s().conn) {
                // The printer or the host already dropped the link.
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => log::warn(TAG, &format!("disconnect: {:?}", e)),
            }
        }
        log::if_err(TAG, ble::on_write_complete(0));
        s().conn = 0;
        s().tx_handle = 0;
        s().tx_props = 0;
        s().rx_handle = 0;
    }

    fn connect_or_scan() {
        if !ble::is_enabled() {
            message(i18n::tr_key("ble_off"), ui::UI_ICON_ERROR, 2500);
            clear_queue();
            return;
        }
        // A saved printer is never replaced automatically: when it cannot be
        // reached the print fails.
        if let Some((addr, addr_type)) = saved_printer() {
            if ble::connect(addr, addr_type).is_ok() {
                toast(i18n::tr_key("connecting"), ui::UI_ICON_SENSOR, 2000);
                s().drive = Drive::Connecting { since: s().now_ms };
            } else {
                fail_print("connect");
            }
            return;
        }
        start_scan(true);
    }

    fn start_scan(auto_pick: bool) {
        if ble::scan_start(SCAN_MS).is_err() {
            message(i18n::tr_key("scan_failed"), ui::UI_ICON_ERROR, 2500);
            clear_queue();
            return;
        }
        s().found.clear();
        s().drive = Drive::Scanning;
        // auto_pick drives the strongest match automatically (print flow).
        // Otherwise the "Scan printers" screen is opened: the scan repeats in
        // the background and the result list grows as printers are found.
        if auto_pick {
            s().scan_menu = false;
            toast(i18n::tr_key("scanning"), ui::UI_ICON_SENSOR, 2000);
        } else {
            let shown = ListBuilder::new(i18n::tr_key("printers"))
                .on_select(ACT_SCAN_LIST)
                .push();
            // Without the list on screen the scan only runs once, its result
            // is dropped.
            s().scan_menu = shown.is_ok();
            if let Err(e) = shown {
                log::warn(TAG, &format!("scan list: {:?}", e));
                return;
            }
            // Pause the background rescan whenever the list is covered or
            // left (Back, pop), resume when visible again.
            log::if_err(TAG, ui::set_view_lifecycle(ACT_SCAN_HIDE, ACT_SCAN_SHOW));
            log::if_err(TAG, ui::set_list_empty(i18n::tr_key("scanning")));
        }
    }

    /// Rebuild the on-screen printer list from `found` (background rescan).
    fn render_scan_list() {
        let mut lb = ListBuilder::new(i18n::tr_key("printers")).on_select(ACT_SCAN_LIST);
        for (name, addr, _) in &s().found {
            let label = format!("{} {:02X}{:02X}", name, addr[4], addr[5]);
            lb = lb.item(&label, 0, ui::UI_ICON_SENSOR);
        }
        // replace() keeps the hide/show hooks of the scan list.
        if let Err(e) = lb.replace() {
            log::warn(TAG, &format!("scan list: {:?}", e));
            s().scan_menu = false;
            return;
        }
        if s().found.is_empty() {
            log::if_err(TAG, ui::set_list_empty(i18n::tr_key("scanning")));
        }
    }

    fn scan_finished() {
        let results = logged(ble::scan_results(32)).unwrap_or_default();

        if s().pending.is_some() {
            // Print flow: pick the strongest known printer automatically.
            match results
                .iter()
                .filter(|r| proto::is_known_model(&r.name))
                .max_by_key(|r| r.rssi)
            {
                Some(best) => {
                    let mut blob = [0u8; 7];
                    blob[..6].copy_from_slice(&best.addr);
                    blob[6] = best.addr_type;
                    // A failed save is shown; this print still goes to it.
                    stored(nvs::set_blob(NVS_PRINTER, &blob));
                    // Name the picked printer: it receives this and every
                    // later print until another one is chosen.
                    toast(
                        format!(
                            "{} {} {:02X}{:02X}",
                            i18n::tr_key("printer_picked"),
                            best.name,
                            best.addr[4],
                            best.addr[5]
                        ),
                        ui::UI_ICON_SENSOR,
                        3000,
                    );
                    if ble::connect(best.addr, best.addr_type).is_ok() {
                        s().drive = Drive::Connecting { since: s().now_ms };
                        return;
                    }
                    message(i18n::tr_key("connect_failed"), ui::UI_ICON_ERROR, 2500);
                }
                None => {
                    message(i18n::tr_key("no_printer"), ui::UI_ICON_ERROR, 2500);
                }
            }
            s().drive = Drive::Idle;
            clear_queue();
            return;
        }

        // Scan menu flow: merge newly seen printers into the list (keep the
        // ones already found), refresh it, and arm the next background scan.
        for r in results.iter().filter(|r| proto::is_known_model(&r.name)) {
            match s().found.iter_mut().find(|e| e.1 == r.addr) {
                Some(e) => {
                    e.0 = r.name.clone();
                    e.2 = r.addr_type;
                }
                None => s().found.push((r.name.clone(), r.addr, r.addr_type)),
            }
        }
        s().drive = Drive::Idle;
        s().last_scan_ms = s().now_ms;
        if s().scan_menu {
            render_scan_list();
        }
    }

    /// True when `conn` leads to the saved printer; a foreign peer that
    /// connected meanwhile is left alone until the connect timeout.
    fn is_saved_printer(conn: u32) -> bool {
        match (saved_printer(), ble::conn_peer(conn)) {
            (Some((want, _)), Ok((have, _))) => want == have,
            _ => false,
        }
    }

    fn on_connected() {
        s().conn = ble::conn_handle();
        if s().conn == 0 {
            return;
        }
        if ble::discover(s().conn, proto::SERVICE_UUID_LE, ACT_DISCOVERED).is_ok() {
            s().drive = Drive::Discovering { since: s().now_ms };
        } else {
            fail_print("discover");
        }
    }

    fn on_discovered() {
        let chars = logged(ble::consume_discovery(8)).unwrap_or_default();
        s().tx_handle = 0;
        s().tx_props = 0;
        s().rx_handle = 0;
        for c in &chars {
            if c.uuid == proto::TX_UUID_LE {
                s().tx_handle = c.value_handle;
                s().tx_props = c.properties;
            } else if c.uuid == proto::RX_UUID_LE {
                s().rx_handle = c.value_handle;
            }
        }
        if s().tx_handle == 0 {
            fail_print("no tx characteristic");
            return;
        }
        // Without status notifications or write completions the print still
        // runs; a transfer that stops moving fails after JOB_STALL_MS.
        if s().rx_handle != 0 {
            log::if_err(
                TAG,
                ble::subscribe_char(s().conn, s().rx_handle, ACT_NOTIFY),
            );
        }
        log::if_err(TAG, ble::on_write_complete(ACT_WRITE_DONE));
        begin_send();
    }

    fn begin_send() {
        let Some(ras) = s().pending.take() else {
            s().drive = Drive::Idle;
            return;
        };
        log::info(TAG, &format!("printing {} rows", ras.height));
        toast(i18n::tr_key("printing"), ui::UI_ICON_PLAY, 2000);
        s().drive = Drive::Sending {
            buf: proto::job_setup(energy(), speed()),
            ras,
            next_row: 0,
            finished: false,
            feed_steps: feed_steps(),
            rle: rle_enabled(),
            off: 0,
            gated: false,
            since_gate: 0,
            paused_since: None,
            last_progress: s().now_ms,
        };
        // Leaving the plugin does not stop a transfer.
        update_residency();
    }

    /// Stop the running print: drop the printer link and everything queued.
    fn stop_print() {
        s().drive = Drive::Idle;
        reset_link();
        clear_queue();
        update_residency();
    }

    fn fail_print(why: &str) {
        log::warn(TAG, &format!("print failed: {}", why));
        message(i18n::tr_key("print_failed"), ui::UI_ICON_ERROR, 2500);
        stop_print();
    }

    /// "Cancel print" from the top menu; an ext-feature job reports an error.
    fn cancel_print() {
        if !job_running() {
            return;
        }
        log::info(TAG, "print cancelled");
        stop_print();
        toast(i18n::tr_key("print_cancelled"), ui::UI_ICON_INFO, 2000);
    }

    /// Report the ext-feature result when a job drove this print.
    fn finish_job(status: i32) {
        if s().job_active {
            s().job_active = false;
            log::if_err(TAG, feature::report_result(status));
        }
    }

    /// Keep `lines` for the next page of the running text job while it may
    /// print one; otherwise drop them (the text is cut after
    /// [`TEXT_PAGES_MAX`] pages).
    fn queue_text_rest(lines: Vec<layout::VcardLine>) -> AfterPrint {
        if lines.is_empty() {
            return AfterPrint::Nothing;
        }
        if s().pages_left == 0 {
            log::warn(TAG, "text job cut at the page limit");
            return AfterPrint::Nothing;
        }
        s().pages_left -= 1;
        s().pending_lines = lines;
        AfterPrint::NextPage
    }

    fn on_send_complete() {
        if let AfterPrint::NextPage = core::mem::replace(&mut s().after, AfterPrint::Nothing) {
            let mut lines = core::mem::take(&mut s().pending_lines);
            match compose_lines_page(&mut lines) {
                Some(ras) => {
                    s().after = queue_text_rest(lines);
                    s().pending = Some(ras);
                    begin_send();
                    return;
                }
                None if !lines.is_empty() => {
                    fail_print("page render");
                    return;
                }
                None => {}
            }
        }
        toast(i18n::tr_key("printed"), ui::UI_ICON_SUCCESS, 2000);
        finish_job(feature::STATUS_DONE);
        s().drive = Drive::Idle;
        // Every print connects afresh: the printer link is not kept.
        reset_link();
        update_residency();
    }

    /// Refill an exhausted send buffer with the next rows or the closing
    /// frames. Returns `false` once the whole job has been consumed.
    fn refill_send_buffer() -> bool {
        let Drive::Sending {
            ras,
            next_row,
            finished,
            feed_steps,
            rle,
            buf,
            off,
            ..
        } = &mut s().drive
        else {
            return false;
        };
        loop {
            if *off < buf.len() {
                return true;
            }
            *off = 0;
            if *next_row < ras.height {
                let to = (*next_row + ROWS_PER_REFILL).min(ras.height);
                *buf = proto::job_rows(&ras.bits, ras.stride, *next_row, to, *rle);
                *next_row = to;
            } else if !*finished {
                *buf = proto::job_finish(*feed_steps);
                *finished = true;
            } else {
                return false;
            }
        }
    }

    /// Push one chunk of job bytes per tick. Flow control: the printer's
    /// BufferFull/Ready notifications pause and resume the stream; when the
    /// TX characteristic also accepts writes with response, every GATE_EVERY
    /// chunks one such write waits for its completion.
    fn pump_send() {
        let conn = s().conn;
        let chunk = chunk_size().max(20);
        let tx = s().tx_handle;
        let props = s().tx_props;
        let now = s().now_ms;
        enum Step {
            Wait,
            Done,
            Write { end: usize, with_response: bool },
        }
        let (waiting, stalled) = match &s().drive {
            Drive::Sending {
                gated,
                paused_since,
                last_progress,
                ..
            } => (
                *gated
                    || paused_since.is_some_and(|since| now.saturating_sub(since) < PAUSE_MAX_MS),
                now.saturating_sub(*last_progress) >= JOB_STALL_MS,
            ),
            _ => return,
        };
        if stalled {
            fail_print("no progress");
            return;
        }
        let step = if waiting {
            Step::Wait
        } else if !refill_send_buffer() {
            Step::Done
        } else {
            match &mut s().drive {
                Drive::Sending {
                    buf,
                    off,
                    since_gate,
                    paused_since,
                    finished,
                    ..
                } => {
                    *paused_since = None;
                    let end = (*off + chunk).min(buf.len());
                    let last = *finished && end == buf.len();
                    let can_no_rsp = props & ble::PROP_WRITE_NO_RSP != 0 || props == 0;
                    let can_rsp = props & ble::PROP_WRITE != 0;
                    let gate_due = *since_gate + 1 >= GATE_EVERY || last;
                    Step::Write {
                        end,
                        with_response: !can_no_rsp || (can_rsp && gate_due),
                    }
                }
                _ => return,
            }
        };
        match step {
            Step::Wait => {}
            Step::Done => on_send_complete(),
            Step::Write { end, with_response } => {
                let written = match &s().drive {
                    Drive::Sending { buf, off, .. } => {
                        ble::write_char(conn, tx, &buf[*off..end], with_response).is_ok()
                    }
                    _ => return,
                };
                if !written {
                    fail_print("write");
                    return;
                }
                if let Drive::Sending {
                    off,
                    gated,
                    since_gate,
                    last_progress,
                    ..
                } = &mut s().drive
                {
                    *off = end;
                    *last_progress = now;
                    if with_response {
                        *gated = true;
                        *since_gate = 0;
                    } else {
                        *since_gate += 1;
                    }
                }
            }
        }
    }

    // --- Menus & flows -----------------------------------------------------------

    /// Show the top menu, pushed or in place of the visible one; it lists
    /// "Cancel print" while a print runs.
    fn render_top_menu(replace: bool) {
        let running = job_running();
        let mut lb = ListBuilder::new(i18n::tr_meta("name"))
            .on_select(ACT_TOP)
            .item(i18n::tr_key("m_print"), TOP_PRINT, ui::UI_ICON_PLAY)
            .item(i18n::tr_key("m_printer"), TOP_PRINTER, ui::UI_ICON_SENSOR)
            .item(i18n::tr_key("m_settings"), TOP_SETTINGS, ui::UI_ICON_INFO);
        if running {
            lb = lb.item(
                i18n::tr_key("m_cancel"),
                TOP_CANCEL,
                ui::UI_ICON_INVERSE_BULLET,
            );
        }
        let shown = if replace { lb.replace() } else { lb.push() };
        // A top menu that is not on screen is not refreshed again.
        s().top_menu = shown.is_ok();
        if let Err(e) = shown {
            log::warn(TAG, &format!("top menu: {:?}", e));
            return;
        }
        log::if_err(TAG, ui::set_view_lifecycle(ACT_TOP_HIDE, ACT_TOP_SHOW));
        s().top_cancel = running;
    }

    fn push_print_menu() -> cdc_badge_plugin::Result<()> {
        ListBuilder::new(i18n::tr_key("m_print"))
            .on_select(ACT_PRINT_MENU)
            .item(i18n::tr_key("m_own"), PR_OWN, ui::UI_ICON_INFO)
            .item(i18n::tr_key("m_recv"), PR_RECV, ui::UI_ICON_INFO)
            .item(i18n::tr_key("m_qr"), PR_QR, ui::UI_ICON_PLAY)
            .item(i18n::tr_key("m_file"), PR_FILE, ui::UI_ICON_INFO)
            .push()
    }

    fn printer_menu_builder() -> ListBuilder {
        let server_label = if s().server_on {
            // Show where the running server listens ("no IP" until WiFi is up).
            let ip = wifi::ip().unwrap_or_else(|_| i18n::tr_key("no_ip").into());
            format!("{} {}:{}", i18n::tr_key("srv_on"), ip, s().bound_port)
        } else {
            i18n::tr_key("srv_off").into()
        };
        ListBuilder::new(i18n::tr_key("m_printer"))
            .on_select(ACT_PRINTER_MENU)
            .item(i18n::tr_key("m_scan"), PT_SCAN, ui::UI_ICON_SENSOR)
            .item(&server_label, PT_SERVER, ui::UI_ICON_PLAY)
    }

    fn push_printer_menu() -> cdc_badge_plugin::Result<()> {
        printer_menu_builder().push()
    }

    fn mode_menu(action: u32) -> cdc_badge_plugin::Result<()> {
        ContextMenuBuilder::new(i18n::tr_key("mode"))
            .on_select(action)
            .item(i18n::tr_key("mode_text"), MODE_TEXT, ui::UI_ICON_INFO)
            .item(i18n::tr_key("mode_qr"), MODE_QR, ui::UI_ICON_PLAY)
            .item(i18n::tr_key("mode_both"), MODE_TEXT_QR, ui::UI_ICON_INFO)
            .push()
    }

    fn open_recv_list() -> cdc_badge_plugin::Result<()> {
        let count = logged(vcard::received_count()).unwrap_or(0);
        let mut lb = ListBuilder::new(i18n::tr_key("m_recv")).on_select(ACT_VCARD_LIST);
        for i in 0..count {
            let label = vcard::received_display(i).unwrap_or_else(|_| format!("#{}", i));
            lb = lb.item(&label, i as u32, ui::UI_ICON_INFO);
        }
        lb.push()?;
        if count == 0 {
            ui::set_list_empty(i18n::tr_key("no_cards"))?;
        }
        Ok(())
    }

    fn open_file_list() -> cdc_badge_plugin::Result<()> {
        let names = fs::list(FS_LIST_MAX)?;
        // The host cuts the listing silently at the byte cap: a (nearly) full
        // buffer means entries beyond it are missing.
        let listed: usize = names.iter().map(|n| n.len() + 1).sum();
        if listed + 1 >= FS_LIST_MAX {
            log::warn(
                TAG,
                "vFAT listing filled the 4 KiB cap; files may be missing",
            );
        }
        s().files = names
            .into_iter()
            .filter(|f| {
                let lower = f.to_ascii_lowercase();
                lower.ends_with(".png")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".txt")
                    || lower.ends_with(".md")
            })
            .collect();
        let mut lb = ListBuilder::new(i18n::tr_key("m_file")).on_select(ACT_FILE_LIST);
        for f in &s().files {
            lb = lb.item(f, 0, ui::UI_ICON_INFO);
        }
        lb.push()?;
        if s().files.is_empty() {
            ui::set_list_empty(i18n::tr_key("no_files"))?;
        }
        Ok(())
    }

    /// Print a vFAT file: text (`.txt`, `.md`, the first [`TEXT_MAX_BYTES`])
    /// or an image. `auto_pick` as in [`start_print`]. Shows the failure on
    /// screen; returns `true` once the job is queued.
    fn print_file(name: &str, auto_pick: bool) -> bool {
        if !drive_idle() {
            message(i18n::tr_key("busy"), ui::UI_ICON_ERROR, 2500);
            return false;
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".txt") || lower.ends_with(".md") {
            let Some(text) = logged(fs::read(name, TEXT_MAX_BYTES))
                .flatten()
                .and_then(utf8_prefix)
            else {
                message(i18n::tr_key("read_failed"), ui::UI_ICON_ERROR, 2500);
                return false;
            };
            if !print_text(&text, auto_pick) {
                message(i18n::tr_key("read_failed"), ui::UI_ICON_ERROR, 2500);
                return false;
            }
            return true;
        }
        // Image file: host decodes, scales to print width and dithers. Check
        // the size first - fs::read pre-allocates max_len, which must stay
        // well below the 576 KiB linear memory (meta.json).
        let Some(size) = logged(fs::size(name))
            .flatten()
            .filter(|&sz| sz <= FILE_MAX)
        else {
            message(i18n::tr_key("read_failed"), ui::UI_ICON_ERROR, 2500);
            return false;
        };
        let Some(data) = logged(fs::read(name, size)).flatten() else {
            message(i18n::tr_key("read_failed"), ui::UI_ICON_ERROR, 2500);
            return false;
        };
        match render_image(&data) {
            Some(ras) => start_print(ras, AfterPrint::Nothing, auto_pick),
            None => {
                message(i18n::tr_key("img_failed"), ui::UI_ICON_ERROR, 2500);
                false
            }
        }
    }

    /// `bytes` as UTF-8, dropping a character the read cut at the end; `None`
    /// when they are not UTF-8.
    fn utf8_prefix(mut bytes: Vec<u8>) -> Option<String> {
        if let Err(e) = core::str::from_utf8(&bytes) {
            if e.error_len().is_some() {
                return None;
            }
            bytes.truncate(e.valid_up_to());
        }
        String::from_utf8(bytes).ok()
    }

    fn open_settings() -> cdc_badge_plugin::Result<()> {
        let font_label = if setting(NVS_FONT).unwrap_or(0) == 1 {
            i18n::tr_key("font_compact")
        } else {
            i18n::tr_key("font_normal")
        };
        let rle_label = if rle_enabled() {
            i18n::tr_key("rle_on")
        } else {
            i18n::tr_key("rle_off")
        };
        ContextMenuBuilder::new(i18n::tr_key("m_settings"))
            .on_select(ACT_SETTINGS)
            .item(i18n::tr_key("s_energy"), SET_ENERGY, ui::UI_ICON_INFO)
            .item(i18n::tr_key("s_speed"), SET_SPEED, ui::UI_ICON_INFO)
            .item(i18n::tr_key("s_chunk"), SET_CHUNK, ui::UI_ICON_INFO)
            .item(i18n::tr_key("s_feed"), SET_FEED, ui::UI_ICON_INFO)
            .item(i18n::tr_key("s_port"), SET_PORT, ui::UI_ICON_INFO)
            .item(font_label, SET_FONT, ui::UI_ICON_INFO)
            .item(rle_label, SET_RLE, ui::UI_ICON_INFO)
            .item(i18n::tr_key("s_forget"), SET_FORGET, ui::UI_ICON_ERROR)
            .push()
    }

    /// Enable/disable the network print server. "On" is stored only once the
    /// listener runs; "off" also gives up the WiFi hold and the residency.
    fn toggle_server() {
        if s().server_on {
            stop_server();
            if stored(nvs::set_u32(NVS_SERVER, 0)) {
                toast(i18n::tr_key("srv_stopped"), ui::UI_ICON_INFO, 2000);
            }
            return;
        }
        let port = print_port();
        if let Err(e) = start_server(port) {
            log::warn(TAG, &format!("print server: {:?}", e));
            message(i18n::tr_key("srv_failed"), ui::UI_ICON_ERROR, 2500);
            return;
        }
        if stored(nvs::set_u32(NVS_SERVER, 1)) {
            show_server_started(port);
        }
    }

    fn show_server_started(port: u16) {
        let ip = wifi::ip().unwrap_or_else(|_| i18n::tr_key("no_ip").into());
        message(
            format!("{} {}:{}", i18n::tr_key("srv_started"), ip, port),
            ui::UI_ICON_SUCCESS,
            3000,
        );
    }

    /// Listen on `port`, then hold WiFi so clients can reach the badge and
    /// stay resident. The listener also runs while WiFi cannot join.
    fn start_server(port: u16) -> cdc_badge_plugin::Result<()> {
        net::listen(port, ACT_NET)?;
        s().server_on = true;
        s().bound_port = port;
        s().wifi_hold = logged(wifi::Hold::request(0));
        update_residency();
        Ok(())
    }

    /// Close the listener and give up the WiFi hold and the residency.
    fn stop_server() {
        // Port 0: the host closes this plugin's listener regardless of the
        // port (the NVS value may have changed while it ran).
        match net::close(0) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => log::warn(TAG, &format!("close listener: {:?}", e)),
        }
        s().server_on = false;
        s().bound_port = 0;
        s().wifi_hold = None;
        update_residency();
    }

    /// Stay loaded while the print server runs or a transfer is in flight.
    fn update_residency() {
        let keep = s().server_on || matches!(s().drive, Drive::Sending { .. });
        log::if_err(TAG, lifecycle::set_resident(keep));
    }

    /// Apply a changed server port: a running listener is rebound so the NVS
    /// value and the live server never drift apart. When rebinding fails the
    /// server goes off, also in the stored setting.
    fn apply_port(port: u16) {
        if !s().server_on {
            return; // saved only; picked up on the next server start
        }
        log::if_err(TAG, net::close(0));
        match net::listen(port, ACT_NET) {
            Ok(()) => {
                s().bound_port = port;
                show_server_started(port);
            }
            Err(e) => {
                log::warn(TAG, &format!("print server: {:?}", e));
                stop_server();
                stored(nvs::set_u32(NVS_SERVER, 0));
                message(i18n::tr_key("srv_failed"), ui::UI_ICON_ERROR, 2500);
            }
        }
    }

    /// Decode a print-job wire frame (text / image / raster) and start printing.
    /// A network job never picks a printer: it needs a saved one.
    fn handle_job_frame(frame: &[u8]) -> bool {
        let Some(job) = wire::parse(frame) else {
            return false;
        };
        match job.kind {
            wire::TYPE_TEXT => print_text(core::str::from_utf8(job.payload).unwrap_or(""), false),
            // start_print is false while a print runs: the client gets ERR.
            wire::TYPE_IMAGE => match render_image(job.payload) {
                Some(ras) => start_print(ras, AfterPrint::Nothing, false),
                None => false,
            },
            wire::TYPE_RASTER => match raster::parse(job.payload) {
                Some(j) => start_print(
                    Ras {
                        bits: j.rows.to_vec(),
                        stride: j.stride_bytes as usize,
                        height: j.height_px as usize,
                    },
                    AfterPrint::Nothing,
                    false,
                ),
                None => false,
            },
            _ => false,
        }
    }

    /// Compose a QR raster and hand it to the output chooser (with JPEG export).
    fn compose_and_offer_qr(data: &str) {
        match compose_qr_surface(data, true) {
            Some((ras, jpg)) => offer_output(ras, jpg),
            None => message(i18n::tr_key("qr_failed"), ui::UI_ICON_ERROR, 2500),
        }
    }

    /// A JPEG received from another badge. In the foreground it is offered
    /// for printing; in the background (the transfer loads the plugin there)
    /// it is saved to the vFAT folder, where "Print, File" lists it.
    fn receive_jpeg(data: Vec<u8>) -> cdc_badge_plugin::Result<()> {
        if !data.starts_with(&JPEG_SOI) {
            log::warn(TAG, "received image is not a JPEG");
            return Err(Error::InvalidArg);
        }
        if !s().foreground {
            let name = format!("received_{}.jpg", time::uptime_ms() / 1000);
            fs::write(&name, &data)?;
            log::info(TAG, &format!("received JPEG saved as {}", name));
            return Ok(());
        }
        match render_image(&data) {
            Some(ras) => offer_output(ras, Some(data)),
            None => message(i18n::tr_key("img_failed"), ui::UI_ICON_ERROR, 2500),
        }
        Ok(())
    }

    /// Source lines of a text job: the first [`TEXT_MAX_BYTES`] of `text` (cut
    /// at a character boundary), at most [`TEXT_LINES_MAX`] lines, NUL bytes
    /// as spaces.
    fn text_lines(text: &str) -> Vec<layout::VcardLine> {
        let mut end = text.len().min(TEXT_MAX_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text[..end]
            .lines()
            .take(TEXT_LINES_MAX)
            .map(|l| layout::VcardLine {
                headline: false,
                text: l.replace('\0', " "),
            })
            .collect()
    }

    /// Render + print a text block (word-wrapped, paginated, at most
    /// [`TEXT_PAGES_MAX`] pages; the rest is cut). Shared by the text wire job,
    /// the serial command, file printing and the `thermo_print` feature.
    /// `auto_pick` as in [`start_print`].
    fn print_text(text: &str, auto_pick: bool) -> bool {
        if !drive_idle() {
            return false;
        }
        let mut lines = text_lines(text);
        let Some(first) = compose_lines_page(&mut lines) else {
            return false;
        };
        s().pages_left = TEXT_PAGES_MAX - 1;
        let after = queue_text_rest(lines);
        if start_print(first, after, auto_pick) {
            return true;
        }
        s().pending_lines.clear();
        s().after = AfterPrint::Nothing;
        false
    }

    /// Read one PJ frame from an accepted print-server connection and print
    /// it. Bounded on every axis: [`NET_READ_TIMEOUT_MS`] per read,
    /// [`NET_CONN_DEADLINE_MS`] per connection, jobs capped at [`MAX_JOB`]: a
    /// slow or hostile client holds the plugin call for at most the deadline
    /// and cannot balloon the receive buffer.
    fn serve_net_job(stream: &cdc_badge_plugin::socket::TcpStream) {
        let deadline = time::uptime_ms() + NET_CONN_DEADLINE_MS;
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 2048];
        // Full frame size, known once the header has been received.
        let mut want: Option<usize> = None;
        loop {
            if time::uptime_ms() >= deadline {
                break; // frame still incomplete: the parse below answers ERR
            }
            match stream.read(&mut chunk, NET_READ_TIMEOUT_MS) {
                Ok(0) => break, // EOF
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if want.is_none() && buf.len() >= wire::PJ_HEADER_LEN {
                        // Validate magic and the announced payload length
                        // before buffering anything beyond the header.
                        let magic = u16::from_le_bytes([buf[0], buf[1]]);
                        let len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
                        if magic != wire::MAGIC || len > MAX_JOB - wire::PJ_HEADER_LEN {
                            log::if_err(TAG, stream.write(b"ERR\n", NET_WRITE_TIMEOUT_MS));
                            return;
                        }
                        let total = wire::PJ_HEADER_LEN + len;
                        buf.truncate(total);
                        buf.reserve(total - buf.len());
                        want = Some(total);
                    }
                    if want.is_some_and(|w| buf.len() >= w) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        // "OK" means the job was parsed and queued, not that it printed.
        let ok = handle_job_frame(&buf);
        log::if_err(
            TAG,
            stream.write(if ok { b"OK\n" } else { b"ERR\n" }, NET_WRITE_TIMEOUT_MS),
        );
    }

    /// Start the network print server if it was switched on (NVS), on init
    /// after a reboot (the manifest's `autoload` loads the plugin, the
    /// residency keeps it). Without the setting nothing listens, no WiFi hold
    /// is taken and the plugin does not stay resident.
    fn restore_server() {
        if setting(NVS_SERVER).unwrap_or(0) != 1 {
            return;
        }
        if let Err(e) = start_server(print_port()) {
            log::warn(TAG, &format!("print server: {:?}", e));
        }
    }

    // --- Lifecycle ----------------------------------------------------------------

    #[no_mangle]
    pub extern "C" fn plugin_init() -> i32 {
        if let Err(e) = feature::register_provider("thermo_print", ACT_JOB) {
            log::warn(TAG, &format!("provider registration failed: {:?}", e));
        }
        if let Err(e) = msg::register_handler("image/jpeg", ACT_MSG_JPEG) {
            log::warn(
                TAG,
                &format!("message handler registration failed: {:?}", e),
            );
        }
        // Bring the print server back up after a reboot / autoload if enabled.
        restore_server();
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
        // Serial print via `PLUGIN CMD thermo_printer ...`. The CMD channel is
        // line-based (text only); binary jobs go over the network listener or
        // are staged as a vFAT file and printed via `file <name>`. The reply
        // says whether the job was queued; a rejected job (printer busy, no
        // saved printer outside the foreground, file unreadable or nothing
        // printable) fails with `HOST_ERR_BUSY`, an empty or unknown command
        // with `HOST_ERR_INVALID_ARG`.
        cmd::handle(len, |command| {
            let command = command.trim();
            let queued = if let Some(rest) = command.strip_prefix("text ") {
                print_text(rest, s().foreground)
            } else if let Some(name) = command.strip_prefix("file ") {
                print_file(name.trim(), s().foreground)
            } else {
                cmd::reply_line(CMD_USAGE)?;
                return Err(Error::InvalidArg);
            };
            if queued {
                cmd::reply_line("queued")
            } else {
                cmd::reply_line(
                    "rejected: printer busy, no saved printer, file unreadable or nothing to print",
                )?;
                Err(Error::Busy)
            }
        })
    }

    #[no_mangle]
    pub extern "C" fn plugin_deinit() -> i32 {
        reset_link();
        s().wifi_hold = None;
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_enter() -> i32 {
        s().foreground = true;
        render_top_menu(false);
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_exit() -> i32 {
        s().foreground = false;
        s().scan_menu = false;
        s().top_menu = false;
        if matches!(s().drive, Drive::Sending { .. }) {
            // A transfer is running (e.g. a job the resident print server
            // accepted): leaving the UI must not kill it - let it finish.
            return 0;
        }
        reset_link();
        s().drive = Drive::Idle;
        clear_queue();
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
        s().now_ms = uptime_ms;
        if s().top_menu && job_running() != s().top_cancel {
            render_top_menu(true);
        }
        match &s().drive {
            Drive::Idle => {
                // Repeat the scan in the background while the "Scan printers"
                // screen is open, so the list keeps filling in.
                if s().scan_menu
                    && uptime_ms.saturating_sub(s().last_scan_ms) >= RESCAN_INTERVAL_MS
                    && ble::scan_start(SCAN_MS).is_ok()
                {
                    s().drive = Drive::Scanning;
                }
            }
            Drive::Scanning => {
                if uptime_ms.saturating_sub(s().last_poll_ms) >= POLL_INTERVAL_MS {
                    s().last_poll_ms = uptime_ms;
                    if ble::scan_done() {
                        scan_finished();
                    }
                }
            }
            Drive::Connecting { since } => {
                let conn = ble::conn_handle();
                if conn != 0 && is_saved_printer(conn) {
                    on_connected();
                } else if uptime_ms.saturating_sub(*since) > CONNECT_TIMEOUT_MS {
                    fail_print("connect timeout");
                }
            }
            Drive::Discovering { since } => {
                if uptime_ms.saturating_sub(*since) > DISCOVER_TIMEOUT_MS {
                    fail_print("discover timeout");
                }
            }
            Drive::Sending { .. } => pump_send(),
        }
        0
    }

    #[no_mangle]
    pub extern "C" fn plugin_on_action(action_id: u32, idx: u32, user_data: u32) -> i32 {
        log::if_err(TAG, on_action(action_id, idx, user_data));
        0
    }

    fn on_action(action_id: u32, idx: u32, user_data: u32) -> cdc_badge_plugin::Result<()> {
        match action_id {
            ACT_TOP => {
                // Leaving the top menu into any branch closes the scan screen.
                s().scan_menu = false;
                match user_data {
                    TOP_PRINT => push_print_menu()?,
                    TOP_PRINTER => push_printer_menu()?,
                    TOP_SETTINGS => open_settings()?,
                    TOP_CANCEL => cancel_print(),
                    _ => {}
                }
            }
            // The tick brings the visible top menu in line with job_running().
            ACT_TOP_HIDE => s().top_menu = false,
            ACT_TOP_SHOW => s().top_menu = true,
            ACT_PRINT_MENU => match user_data {
                PR_OWN => match logged(vcard::own()).flatten() {
                    Some(_) => mode_menu(ACT_MODE_OWN)?,
                    None => message(i18n::tr_key("no_own"), ui::UI_ICON_ERROR, 2500),
                },
                PR_RECV => open_recv_list()?,
                PR_QR => ui::push_t9_input(i18n::tr_key("qr_input"), None, 128, ACT_T9_QR)?,
                PR_FILE => open_file_list()?,
                _ => {}
            },
            ACT_PRINTER_MENU => {
                s().scan_menu = false;
                match user_data {
                    PT_SCAN => {
                        if drive_idle() {
                            start_scan(false);
                        } else {
                            message(i18n::tr_key("busy"), ui::UI_ICON_ERROR, 2500);
                        }
                    }
                    PT_SERVER => {
                        toggle_server();
                        // Refresh the list in place: server row shows the new
                        // state (and IP:port while running).
                        printer_menu_builder().replace()?;
                    }
                    _ => {}
                }
            }
            ACT_NET => {
                // One connection per action; the host re-fires the action on
                // every tick while connections wait (each at most 5 s).
                if time::uptime_ms() >= s().net_resume_ms {
                    if let Some(stream) = net::accept()? {
                        serve_net_job(&stream);
                        s().net_resume_ms = time::uptime_ms() + NET_SERVE_GAP_MS;
                    }
                }
            }
            ACT_MSG_JPEG => receive_jpeg(msg::consume(msg::PAYLOAD_MAX)?.data)?,
            ACT_T9_QR if user_data == 1 => {
                if let Some(text) = logged(ui::consume_input_text(128)).flatten() {
                    let payload = match url::normalize(&text) {
                        url::Normalized::Url(u) => u,
                        url::Normalized::Text(t) => t,
                    };
                    if !payload.is_empty() {
                        compose_and_offer_qr(&payload);
                    }
                }
            }
            ACT_VCARD_LIST => {
                s().picked_vcard = idx as u16;
                mode_menu(ACT_MODE_RECV)?;
            }
            ACT_MODE_OWN => {
                if let Some(raw) = logged(vcard::own()).flatten() {
                    match compose_vcard(&raw, user_data) {
                        Some(ras) => start_print_ui(ras, AfterPrint::Nothing),
                        None => message(i18n::tr_key("compose_failed"), ui::UI_ICON_ERROR, 2500),
                    }
                }
            }
            ACT_MODE_RECV => {
                if let Some(raw) = logged(vcard::received(s().picked_vcard)) {
                    match compose_vcard(&raw, user_data) {
                        Some(ras) => start_print_ui(ras, AfterPrint::Nothing),
                        None => message(i18n::tr_key("compose_failed"), ui::UI_ICON_ERROR, 2500),
                    }
                }
            }
            ACT_FILE_LIST => {
                if let Some(name) = s().files.get(idx as usize).cloned() {
                    print_file(&name, s().foreground);
                }
            }
            ACT_SCAN_LIST => {
                s().scan_menu = false; // printer chosen: stop the background scan
                if let Some(&(_, addr, addr_type)) = s().found.get(idx as usize) {
                    let mut blob = [0u8; 7];
                    blob[..6].copy_from_slice(&addr);
                    blob[6] = addr_type;
                    ui::pop()?; // done with the scan list: back to the printer menu
                    if stored(nvs::set_blob(NVS_PRINTER, &blob)) {
                        toast(i18n::tr_key("saved_printer"), ui::UI_ICON_SUCCESS, 2000);
                    }
                }
            }
            ACT_SCAN_HIDE => {
                // The scan list was covered or left: pause the background
                // rescan so no replace() clobbers whatever is on top now.
                s().scan_menu = false;
            }
            ACT_SCAN_SHOW => {
                // The scan list is visible again: resume rescanning promptly.
                s().scan_menu = true;
                s().last_scan_ms = 0;
            }
            ACT_SETTINGS => match user_data {
                SET_ENERGY => SliderBuilder::new(i18n::tr_key("s_energy"))
                    .range(proto::MIN_ENERGY as i32, proto::MAX_ENERGY as i32)
                    .initial(energy() as i32)
                    .step(2000)
                    .on_save(ACT_SLIDER_ENERGY)
                    .push()?,
                SET_SPEED => SliderBuilder::new(i18n::tr_key("s_speed"))
                    .range(proto::MIN_SPEED as i32, proto::MAX_SPEED as i32)
                    .initial(speed() as i32)
                    .step(4)
                    .on_save(ACT_SLIDER_SPEED)
                    .push()?,
                SET_CHUNK => SliderBuilder::new(i18n::tr_key("s_chunk"))
                    .range(20, 244)
                    .initial(setting(NVS_CHUNK).unwrap_or(DEFAULT_CHUNK) as i32)
                    .step(10)
                    .unit("B")
                    .on_save(ACT_SLIDER_CHUNK)
                    .push()?,
                SET_FEED => SliderBuilder::new(i18n::tr_key("s_feed"))
                    .range(0, 400)
                    .initial(feed_steps() as i32)
                    .step(16)
                    .on_save(ACT_SLIDER_FEED)
                    .push()?,
                SET_PORT => {
                    // Numeric T9 entry; a 1024..65535 slider with step 1 is
                    // unusable on the badge keys.
                    let initial = format!("{}", print_port());
                    ui::push_t9_input(i18n::tr_key("s_port"), Some(&initial), 5, ACT_PORT_INPUT)?;
                }
                SET_FONT => {
                    // Toggle body font (0 = FreeMonoBold 9pt, 1 = compact 6x8).
                    let next = if setting(NVS_FONT).unwrap_or(0) == 1 {
                        0
                    } else {
                        1
                    };
                    if stored(nvs::set_u32(NVS_FONT, next)) {
                        toast(i18n::tr_key("font_saved"), ui::UI_ICON_SUCCESS, 1500);
                    }
                    // The context menu closed itself; reopen it with the new label.
                    open_settings()?;
                }
                SET_RLE => {
                    let next = if rle_enabled() { 0 } else { 1 };
                    stored(nvs::set_u32(NVS_RLE, next));
                    open_settings()?;
                }
                SET_FORGET => {
                    // NotFound: no printer was saved.
                    let erased = match nvs::erase(NVS_PRINTER) {
                        Err(Error::NotFound) => Ok(()),
                        r => r,
                    };
                    if stored(erased) {
                        toast(i18n::tr_key("forgot_printer"), ui::UI_ICON_SUCCESS, 2000);
                    }
                }
                _ => {}
            },
            ACT_PORT_INPUT if user_data == 1 => {
                if let Some(text) = logged(ui::consume_input_text(8)).flatten() {
                    match text.trim().parse::<u32>() {
                        Ok(p) if (1024..=65535).contains(&p) => {
                            if stored(nvs::set_u32(NVS_PORT, p)) {
                                apply_port(p as u16);
                            }
                        }
                        _ => message(i18n::tr_key("bad_port"), ui::UI_ICON_ERROR, 2500),
                    }
                }
            }
            ACT_SLIDER_ENERGY | ACT_SLIDER_SPEED | ACT_SLIDER_CHUNK | ACT_SLIDER_FEED
                if user_data == 1 =>
            {
                if let Some(v) = logged(ui::consume_input_int()).flatten() {
                    let key = match action_id {
                        ACT_SLIDER_ENERGY => NVS_ENERGY,
                        ACT_SLIDER_SPEED => NVS_SPEED,
                        ACT_SLIDER_CHUNK => NVS_CHUNK,
                        _ => NVS_FEED,
                    };
                    stored(nvs::set_u32(key, v as u32));
                }
            }
            ACT_OUTPUT_MENU => {
                let ras = s().composed.take();
                let jpg = s().composed_jpg.take();
                match user_data {
                    OUT_PRINT => {
                        if let Some(ras) = ras {
                            start_print_ui(ras, AfterPrint::Nothing);
                        }
                    }
                    OUT_SAVE_JPG => {
                        if let Some(jpg) = jpg {
                            let name = format!("print_{}.jpg", s().now_ms / 1000);
                            if stored(fs::write(&name, &jpg)) {
                                toast(
                                    format!("{} {}", i18n::tr_key("saved"), name),
                                    ui::UI_ICON_SUCCESS,
                                    2500,
                                );
                            }
                        }
                    }
                    OUT_SEND_JPG => {
                        if let Some(jpg) = jpg {
                            log::if_err(TAG, msg::send_interactive("image/jpeg", &jpg));
                        }
                    }
                    _ => {}
                }
            }
            ACT_JOB => {
                // ext-feature job: pull the raster payload and print it.
                if let Some(job) = logged(feature::consume_job(feature::PAYLOAD_MAX)).flatten() {
                    if !drive_idle() {
                        // A transfer is running: reject instead of corrupting it.
                        log::warn(TAG, "thermo_print job rejected: printer busy");
                        return feature::report_result(feature::STATUS_ERROR);
                    }
                    s().job_active = true;
                    let auto_pick = s().foreground;
                    let started = match raster::parse(&job.data) {
                        Some(j) => start_print(
                            Ras {
                                bits: j.rows.to_vec(),
                                stride: j.stride_bytes as usize,
                                height: j.height_px as usize,
                            },
                            AfterPrint::Nothing,
                            auto_pick,
                        ),
                        None => match raster::parse_text(&job.data) {
                            Some(t) => print_text(t, auto_pick),
                            None => {
                                log::warn(TAG, "malformed thermo_print job");
                                false
                            }
                        },
                    };
                    if !started {
                        finish_job(feature::STATUS_ERROR);
                    }
                }
            }
            // Only the discovery this plugin started for its own link counts.
            ACT_DISCOVERED if matches!(s().drive, Drive::Discovering { .. }) => on_discovered(),
            ACT_NOTIFY => {
                // Status notifications from the printer's RX characteristic
                // drive flow control; anything else is logged or ignored.
                let mut buf = [0u8; 64];
                let now = s().now_ms;
                while let Ok(Some((value_handle, n))) = ble::consume_notification(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if value_handle != s().rx_handle {
                        continue;
                    }
                    match proto::parse_status(&buf[..n]) {
                        Some(status) => {
                            if let Drive::Sending { paused_since, .. } = &mut s().drive {
                                *paused_since = match status {
                                    proto::Status::BufferFull => Some(now),
                                    proto::Status::Ready => None,
                                };
                            }
                        }
                        None => log::hex(TAG, "printer status", &buf[..n]),
                    }
                }
            }
            ACT_WRITE_DONE => {
                // idx = attribute handle, user_data = NimBLE status (0 = ok).
                // The CCCD write of the RX subscription completes here too.
                if idx as u16 != s().tx_handle || !matches!(s().drive, Drive::Sending { .. }) {
                    return Ok(());
                }
                if user_data != 0 {
                    fail_print("write status");
                } else if let Drive::Sending { gated, .. } = &mut s().drive {
                    *gated = false;
                }
            }
            _ => {}
        }
        Ok(())
    }
} // mod plugin
