//! Centered system version and live USB diagnostics (`ABOUT`) modal overlay.

use core::fmt::Write;

use badger_compositor::{Color, Drawable, Font, Framebuffer, Rect, ScaledFont, SystemFont};

use crate::layout::ConsoleLayout;
use crate::session::{ConsoleSession, ConsoleStatusBar};

use super::super::label::{StackStr, TextLabel};
use super::super::palette::{TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY};
use super::{ModalCard, ModalMetrics, ModalTitle};

/// Centered `ABOUT` modal rendering build version, uptime, and live USB gamepad telemetry.
pub(crate) struct AboutModal<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> AboutModal<'a> {
    const TITLE: &'static str = "ABOUT";
    const CLOSE_LABEL: &'static str = "B2: BACK";
    const FOOTER: &'static str = "B2 / ESC: BACK";

    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }
}

impl Drawable for AboutModal<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let screen = self.layout.screen();
        let scale = self.layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let diag = AboutDiagnostics::from_status(self.session.status_bar());
        let rows = diag.rows();

        let pad_x = 16 * scale;
        let pad_y = 12 * scale;
        let header_h = font.line_height() + 10 * scale;
        let footer_h = font.line_height() + 10 * scale;
        let row_h = font.line_height() + 10 * scale;
        let body_h = (rows.len() as u32) * row_h + 16 * scale;

        let modal_w = (screen.width() * 68 / 100)
            .max(280 * scale)
            .min(screen.width().saturating_sub(16 * scale));
        let modal_h = (pad_y * 2 + header_h + body_h + footer_h)
            .min(screen.height().saturating_sub(16 * scale));
        let modal_x = screen.x() + screen.width().saturating_sub(modal_w) / 2;
        let modal_y = screen.y() + screen.height().saturating_sub(modal_h) / 2;
        let modal = Rect::new(modal_x, modal_y, modal_w, modal_h);

        let metrics = ModalMetrics::new(
            modal,
            pad_x,
            pad_y,
            modal.y() + pad_y + header_h,
            modal.bottom().saturating_sub(footer_h + pad_y / 2),
        );

        let card = ModalCard::new(
            metrics,
            ModalTitle::LeftWithClose {
                title: Self::TITLE,
                close: Self::CLOSE_LABEL,
            },
            Self::FOOTER,
            scale,
        );
        card.draw(fb);

        let label_x = modal.x() + pad_x;
        let value_col_x = label_x + diag.max_label_width(&font) + 14 * scale;
        let value_col_w = modal
            .right()
            .saturating_sub(pad_x)
            .saturating_sub(value_col_x);
        let mut row_y = metrics.header_div_y() + 10 * scale;
        for (label, value, value_color) in rows {
            TextLabel::left(
                Rect::new(label_x, row_y, value_col_x.saturating_sub(label_x), row_h),
                label,
                scale,
                TEXT_MUTED,
            )
            .draw(fb);
            let value_w = font.measure_width(value);
            let value_x = modal
                .right()
                .saturating_sub(pad_x + value_w)
                .max(value_col_x);
            TextLabel::left(
                Rect::new(value_x, row_y, value_col_w.max(value_w), row_h),
                value,
                scale,
                value_color,
            )
            .draw(fb);
            row_y = row_y.saturating_add(row_h);
        }
    }
}

/// Immutable zero-heap formatted diagnostic rows displayed inside the `ABOUT` modal.
struct AboutDiagnostics {
    version: &'static str,
    uptime: StackStr<32>,
    usb_link: StackStr<32>,
    usb_poll: StackStr<64>,
    hid_report: StackStr<32>,
}

impl AboutDiagnostics {
    /// Code-free primary constructor.
    const fn new(
        version: &'static str,
        uptime: StackStr<32>,
        usb_link: StackStr<32>,
        usb_poll: StackStr<64>,
        hid_report: StackStr<32>,
    ) -> Self {
        Self {
            version,
            uptime,
            usb_link,
            usb_poll,
            hid_report,
        }
    }

    /// Formats a [`ConsoleStatusBar`] snapshot into immutable display strings.
    fn from_status(status: ConsoleStatusBar) -> Self {
        let mut uptime = StackStr::<32>::new();
        let secs = status.uptime_secs();
        let hours = secs / 3_600;
        let mins = (secs % 3_600) / 60;
        let rem_secs = secs % 60;
        let _ = write!(uptime, "{hours:02}:{mins:02}:{rem_secs:02} ({secs}S)");

        let mut usb_link = StackStr::<32>::new();
        let mut usb_poll = StackStr::<64>::new();
        let mut hid_report = StackStr::<32>::new();

        match status.usb() {
            Some(usb) if usb.endpoint_num() > 0 => {
                let _ = write!(usb_link, "EP{}/{}", usb.endpoint_num(), usb.speed().tag());
                let _ = write!(
                    usb_poll,
                    "OK:{}  N:{}  E:{}",
                    usb.ok_count(),
                    usb.nak_count(),
                    usb.err_count()
                );
                match usb.last_err() {
                    0 => {}
                    1 => {
                        let _ = usb_poll.write_str(" (TMO)");
                    }
                    2 => {
                        let _ = usb_poll.write_str(" (STL)");
                    }
                    code => {
                        let _ = write!(usb_poll, " ({:04X})", code & 0xFFFF);
                    }
                }
                let raw_len = usize::from(usb.last_report_len()).min(8);
                if raw_len > 0 {
                    let raw = usb.last_report();
                    for (idx, &b) in raw[..raw_len].iter().enumerate() {
                        if idx > 0 {
                            let _ = hid_report.write_str(" ");
                        }
                        let _ = write!(hid_report, "{b:02X}");
                    }
                } else {
                    let _ = hid_report.write_str("--");
                }
            }
            Some(_) => {
                let _ = usb_link.write_str("IDLE");
                let _ = usb_poll.write_str("--");
                let _ = hid_report.write_str("--");
            }
            None => {
                let _ = usb_link.write_str("NONE");
                let _ = usb_poll.write_str("--");
                let _ = hid_report.write_str("--");
            }
        }

        Self::new(
            status.build_version(),
            uptime,
            usb_link,
            usb_poll,
            hid_report,
        )
    }

    /// Key/value rows in display order.
    fn rows(&self) -> [(&str, &str, Color); 5] {
        [
            ("VERSION", self.version, TEXT_PRIMARY),
            ("UPTIME", self.uptime.as_str(), TEXT_SECONDARY),
            ("USB LINK", self.usb_link.as_str(), TEXT_SECONDARY),
            ("USB POLL", self.usb_poll.as_str(), TEXT_SECONDARY),
            ("HID REPORT", self.hid_report.as_str(), TEXT_MUTED),
        ]
    }

    /// Widest label column width across all diagnostic rows.
    fn max_label_width(&self, font: &ScaledFont<SystemFont>) -> u32 {
        let mut max_w = 0u32;
        for (label, _, _) in self.rows() {
            max_w = max_w.max(font.measure_width(label));
        }
        max_w
    }
}
