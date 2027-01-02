//! Floating top-left frosted status pill (`clock`, `date`, Wi-Fi/battery indicators, `⚙`
//! Settings trigger, and `⏻` Power trigger) composed from immutable [`Drawable`] glyphs.

use super::cards::{FilledBox, SharpBordered};
use super::overlay::{PowerActionList, PowerModalCard};
use super::RenderLayer;
use crate::font::Font;
use crate::scene::{
    AudioTelemetry, DesktopLayoutMetrics, DesktopScene, InstallerChrome, InstallerPillAction,
    InstallerPillGeometry, InstallerPowerAction, NavFocus, PillGeometry, PowerModalCopy,
    PowerModalGeometry, StatusPillAction,
};
use crate::shape::{
    AntiAliased, Capsule, Difference, Disc, Intersection, Ring, Rotated45, RoundedRectShape, Shape,
    Stroke, Union, UpwardFan,
};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Immutable [`Shape`] describing a Wi-Fi signal fan from concentric [`Ring`]s clipped by an
/// [`UpwardFan`] plus an origin [`Disc`].
#[derive(Clone, Copy)]
struct WifiShape;

impl WifiShape {
    const fn new() -> Self {
        Self
    }
}

impl Shape for WifiShape {
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let fan = UpwardFan::new(0, 580);
        let arcs = Union::new(
            Intersection::new(Ring::new(0, 580, 1260, 115), fan),
            Intersection::new(Ring::new(0, 580, 760, 115), fan),
        );
        Union::new(arcs, Disc::new(0, 580, 210)).signed_distance(x, y)
    }
}

/// Immutable [`Shape`] describing the hollow battery casing and positive terminal nub.
#[derive(Clone, Copy)]
struct BatteryShellShape;

impl BatteryShellShape {
    const fn new() -> Self {
        Self
    }
}

impl Shape for BatteryShellShape {
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        Union::new(
            Stroke::new(RoundedRectShape::new(-110, 0, 1020, 620, 180), 95),
            RoundedRectShape::new(1100, 0, 140, 270, 80),
        )
        .signed_distance(x, y)
    }
}

/// Immutable [`Shape`] describing the proportional inner charge bar of a battery (`0..=100`).
#[derive(Clone, Copy)]
struct BatteryChargeShape {
    percent: u8,
}

impl BatteryChargeShape {
    const fn new(percent: u8) -> Self {
        Self { percent }
    }
}

impl Shape for BatteryChargeShape {
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let pct = i32::from(self.percent.min(100));
        if pct == 0 {
            return i32::MAX;
        }
        let max_w = 1620i32;
        let fill_w = ((max_w * pct + 50) / 100).clamp(220, max_w);
        let half_w = fill_w / 2;
        let fill_cx = -920 + half_w;
        RoundedRectShape::new(fill_cx, 0, half_w, 410, 90).signed_distance(x, y)
    }
}

/// Immutable [`Drawable`] composing [`BatteryShellShape`] and [`BatteryChargeShape`] via two
/// [`AntiAliased`] decorators.
#[derive(Clone, Copy)]
struct BatteryGlyph {
    rect: Rect,
    percent: u8,
    outline: Color,
    fill: Color,
}

impl BatteryGlyph {
    const fn new(rect: Rect, percent: u8, outline: Color, fill: Color) -> Self {
        Self {
            rect,
            percent,
            outline,
            fill,
        }
    }
}

impl Drawable for BatteryGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        AntiAliased::new(BatteryShellShape::new(), self.rect, self.outline).draw(fb);
        if self.percent > 0 {
            AntiAliased::new(BatteryChargeShape::new(self.percent), self.rect, self.fill).draw(fb);
        }
    }
}

/// Formats a compact audio level badge (`"0%"`..`"100%"` or `"MUTE"`) into a zero-heap stack buffer.
struct AudioLabelBuf {
    bytes: [u8; 4],
    len: usize,
}

impl AudioLabelBuf {
    const fn from_audio(audio: AudioTelemetry) -> Self {
        match audio {
            AudioTelemetry::Hidden => Self {
                bytes: [0; 4],
                len: 0,
            },
            AudioTelemetry::Muted(_) => Self {
                bytes: *b"MUTE",
                len: 4,
            },
            AudioTelemetry::Active(pct) => {
                let p = if pct > 100 { 100 } else { pct };
                if p == 100 {
                    Self {
                        bytes: *b"100%",
                        len: 4,
                    }
                } else if p >= 10 {
                    Self {
                        bytes: [b'0' + (p / 10), b'0' + (p % 10), b'%', 0],
                        len: 3,
                    }
                } else {
                    Self {
                        bytes: [b'0' + p, b'%', 0, 0],
                        len: 2,
                    }
                }
            }
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// Immutable [`Drawable`] painting a crisp graphical volume progress bar and compact percentage /
/// `MUTE` badge inside the Status Pill.
#[derive(Clone, Copy)]
struct VolumeIndicator {
    bar: Rect,
    text_x: u32,
    text_y: u32,
    audio: AudioTelemetry,
    theme: DesktopTheme,
}

impl VolumeIndicator {
    const fn new(
        bar: Rect,
        text_x: u32,
        text_y: u32,
        audio: AudioTelemetry,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            bar,
            text_x,
            text_y,
            audio,
            theme,
        }
    }
}

impl Drawable for VolumeIndicator {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let muted = self.audio.is_muted();
        let pct = self.audio.percent();
        let border = if muted {
            self.theme.err
        } else {
            self.theme.border_soft
        };
        let fill_col = if muted || pct == 0 {
            self.theme.err
        } else {
            self.theme.accent
        };
        let text_col = if muted {
            self.theme.err
        } else {
            self.theme.text_soft
        };
        SharpBordered::new(
            FilledBox::new(self.bar, self.theme.card_bg),
            self.bar,
            border,
        )
        .draw(fb);
        let inner = self.bar.inset(1);
        if !muted && pct > 0 && inner.width() > 0 && inner.height() > 0 {
            let fill_w = (inner
                .width()
                .saturating_mul(u32::from(pct))
                .saturating_add(50)
                / 100)
                .clamp(1, inner.width());
            fb.fill_rect(
                Rect::new(inner.x(), inner.y(), fill_w, inner.height()),
                fill_col,
            );
        }
        let label = AudioLabelBuf::from_audio(self.audio);
        self.theme
            .chrome_font()
            .paint_text(fb, self.text_x, self.text_y, label.as_str(), text_col);
    }
}

/// Immutable [`Shape`] describing an 8-tooth Settings gear (`⚙`) with a genuinely transparent
/// center hole via [`Difference`] and [`Rotated45`].
#[derive(Clone, Copy)]
struct SettingsGearShape;

impl SettingsGearShape {
    const fn new() -> Self {
        Self
    }
}

impl Shape for SettingsGearShape {
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let cross = Union::new(
            Capsule::new(-840, 0, 840, 0, 165),
            Capsule::new(0, -840, 0, 840, 165),
        );
        let teeth = Union::new(cross, Rotated45::new(cross));
        Difference::new(
            Union::new(Disc::new(0, 0, 660), teeth),
            Disc::new(0, 0, 310),
        )
        .signed_distance(x, y)
    }
}

/// Immutable [`Shape`] describing the Power symbol (`⏻`) with genuine geometric transparency via
/// [`Difference`] and [`Union`].
#[derive(Clone, Copy)]
pub(super) struct PowerShape;

impl PowerShape {
    pub(super) const fn new() -> Self {
        Self
    }
}

impl Shape for PowerShape {
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let open_ring = Difference::new(
            Ring::new(0, 80, 720, 130),
            RoundedRectShape::new(0, -680, 300, 360, 0),
        );
        let stem = Capsule::new(0, -860, 0, -100, 130);
        Union::new(open_ring, stem).signed_distance(x, y)
    }
}

/// [`Drawable`] decorator painting a sharp-cornered keyboard-focus frame around a status-pill
/// trigger before delegating glyph rendering to `origin`.
#[derive(Clone, Copy)]
pub(super) struct FocusedPillTrigger<D> {
    origin: D,
    rect: Rect,
    theme: DesktopTheme,
}

impl<D> FocusedPillTrigger<D> {
    pub(super) const fn new(origin: D, rect: Rect, theme: DesktopTheme) -> Self {
        Self {
            origin,
            rect,
            theme,
        }
    }
}

impl<D: Drawable> Drawable for FocusedPillTrigger<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        SharpBordered::new(
            FilledBox::new(self.rect, self.theme.accent_soft),
            self.rect,
            self.theme.accent,
        )
        .draw(fb);
        self.origin.draw(fb);
    }
}

/// Immutable [`Drawable`] cluster painting the status-pill Wi-Fi and battery icons.
#[derive(Clone, Copy)]
struct PillTelemetryCluster<'a> {
    geom: PillGeometry,
    telemetry: crate::scene::StatusTelemetry<'a>,
    theme: DesktopTheme,
}

impl<'a> PillTelemetryCluster<'a> {
    const fn new(
        geom: PillGeometry,
        telemetry: crate::scene::StatusTelemetry<'a>,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            telemetry,
            theme,
        }
    }

    const fn layout(self) -> (u32, u32, u32, u32, u32) {
        let pill = self.geom.bounds();
        let extra = self.theme.ui_scale().extra();
        let wifi_w = 13u32.saturating_add(extra.saturating_mul(8));
        let bat_w = 17u32.saturating_add(extra.saturating_mul(10));
        let icon_h = 12u32.saturating_add(extra.saturating_mul(8));
        let icon_gap = 7u32.saturating_add(extra.saturating_mul(4));
        let has_actions =
            self.geom.settings_button().is_some() && self.geom.power_button().is_some();
        let bat_x = if has_actions {
            let anchor = match (self.geom.keyboard_button(), self.geom.settings_button()) {
                (Some(kbd), _) => kbd.x(),
                (None, Some(settings)) => settings.x(),
                (None, None) => pill.right(),
            };
            anchor
                .saturating_sub(9u32.saturating_add(extra.saturating_mul(4)))
                .saturating_sub(bat_w)
        } else {
            pill.right()
                .saturating_sub(5u32.saturating_add(extra.saturating_mul(2)))
                .saturating_sub(bat_w)
        };
        let wifi_x = bat_x.saturating_sub(icon_gap).saturating_sub(wifi_w);
        (wifi_x, bat_x, wifi_w, bat_w, icon_h)
    }

    const fn left_x(self) -> u32 {
        self.layout().0
    }
}

impl Drawable for PillTelemetryCluster<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let pill = self.geom.bounds();
        let wifi_col = if self.telemetry.wifi_connected() {
            self.theme.ok
        } else {
            self.theme.text_muted
        };
        let bat_low = self.telemetry.battery_percent() <= 20;
        let bat_fill = if bat_low {
            self.theme.err
        } else {
            self.theme.ok
        };
        let bat_outline = if bat_low {
            self.theme.err
        } else {
            self.theme.text_soft
        };
        let (wifi_x, bat_x, wifi_w, bat_w, icon_h) = self.layout();
        let icon_y = pill
            .y()
            .saturating_add(pill.height().saturating_sub(icon_h) / 2);
        AntiAliased::new(
            WifiShape::new(),
            Rect::new(wifi_x, icon_y, wifi_w, icon_h),
            wifi_col,
        )
        .draw(fb);
        BatteryGlyph::new(
            Rect::new(bat_x, icon_y, bat_w, icon_h),
            self.telemetry.battery_percent(),
            bat_outline,
            bat_fill,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] rendering a crisp 2-letter layout/language badge (`US` / `DE` / `EN`)
/// centered inside `rect`.
#[derive(Clone, Copy)]
pub(super) struct PillBadgeText<'a> {
    rect: Rect,
    label: &'a str,
    ink: Color,
    theme: DesktopTheme,
}

impl<'a> PillBadgeText<'a> {
    pub(super) const fn new(rect: Rect, label: &'a str, ink: Color, theme: DesktopTheme) -> Self {
        Self {
            rect,
            label,
            ink,
            theme,
        }
    }
}

impl Drawable for PillBadgeText<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = self.theme.chrome_font();
        let text_w = font.measure_width(self.label);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(fb, text_x, text_y, self.label, self.ink);
    }
}

/// Honest algebraic visual state for one interactive Status Pill trigger (`Idle`, `Active`,
/// `Focused`) — eliminates duplicated `if focused { FocusedPillTrigger::new(...) } else { ... }`
/// branching across desktop and installer Status Pills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PillTriggerState {
    /// Neutral resting state (`theme.text_soft`).
    Idle,
    /// Associated overlay/modal is open (`theme.accent` glyph without focus box).
    Active,
    /// Keyboard focus currently highlights this trigger (`FocusedPillTrigger` + `theme.accent`).
    Focused,
}

impl PillTriggerState {
    const fn ink(self, theme: DesktopTheme) -> Color {
        match self {
            Self::Idle => theme.text_soft,
            Self::Active | Self::Focused => theme.accent,
        }
    }

    fn paint_slot<F: Framebuffer, D: Drawable>(
        self,
        fb: &mut F,
        rect: Rect,
        glyph: D,
        theme: DesktopTheme,
    ) {
        match self {
            Self::Focused => FocusedPillTrigger::new(glyph, rect, theme).draw(fb),
            Self::Idle | Self::Active => glyph.draw(fb),
        }
    }
}

/// Reusable [`Drawable`] painting a 2-letter badge trigger slot (`US`/`DE`/`EN`) inside any Status
/// Pill.
#[derive(Clone, Copy)]
pub(super) struct PillBadgeSlot<'a> {
    rect: Rect,
    label: &'a str,
    state: PillTriggerState,
    theme: DesktopTheme,
}

impl<'a> PillBadgeSlot<'a> {
    pub(super) const fn new(
        rect: Rect,
        label: &'a str,
        state: PillTriggerState,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            label,
            state,
            theme,
        }
    }
}

impl Drawable for PillBadgeSlot<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let badge = PillBadgeText::new(
            self.rect,
            self.label,
            self.state.ink(self.theme),
            self.theme,
        );
        self.state.paint_slot(fb, self.rect, badge, self.theme);
    }
}

/// Reusable [`Drawable`] painting the `⏻` Power trigger slot inside any Status Pill.
#[derive(Clone, Copy)]
pub(super) struct PillPowerSlot {
    rect: Rect,
    state: PillTriggerState,
    theme: DesktopTheme,
}

impl PillPowerSlot {
    pub(super) const fn new(rect: Rect, state: PillTriggerState, theme: DesktopTheme) -> Self {
        Self { rect, state, theme }
    }
}

impl Drawable for PillPowerSlot {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let glyph = AntiAliased::new(
            PowerShape::new(),
            self.rect.inset(4),
            self.state.ink(self.theme),
        );
        self.state.paint_slot(fb, self.rect, glyph, self.theme);
    }
}

/// Immutable [`Drawable`] cluster painting the status-pill divider, optional `US`/`DE` Keyboard
/// layout toggle, `⚙` Settings trigger, and `⏻` Power trigger.
#[derive(Clone, Copy)]
struct PillActionCluster<'a> {
    geom: PillGeometry,
    keyboard_label: &'a str,
    focused_action: Option<StatusPillAction>,
    power_active: bool,
    theme: DesktopTheme,
}

impl<'a> PillActionCluster<'a> {
    const fn new(
        geom: PillGeometry,
        keyboard_label: &'a str,
        focused_action: Option<StatusPillAction>,
        power_active: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            keyboard_label,
            focused_action,
            power_active,
            theme,
        }
    }
}

impl Drawable for PillActionCluster<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (Some(settings_rect), Some(power_rect)) =
            (self.geom.settings_button(), self.geom.power_button())
        else {
            return;
        };
        let pill = self.geom.bounds();
        let leftmost_x = self
            .geom
            .keyboard_button()
            .map_or(settings_rect.x(), Rect::x);
        let sep_x = leftmost_x.saturating_sub(4);
        fb.fill_rect(
            Rect::new(
                sep_x,
                pill.y().saturating_add(6),
                1,
                pill.height().saturating_sub(12),
            ),
            self.theme.border_soft,
        );
        if let Some(kbd_rect) = self.geom.keyboard_button() {
            let kbd_state = if self.focused_action == Some(StatusPillAction::Keyboard) {
                PillTriggerState::Focused
            } else {
                PillTriggerState::Idle
            };
            PillBadgeSlot::new(kbd_rect, self.keyboard_label, kbd_state, self.theme).draw(fb);
        }

        let settings_state = if self.focused_action == Some(StatusPillAction::Settings) {
            PillTriggerState::Focused
        } else {
            PillTriggerState::Idle
        };
        settings_state.paint_slot(
            fb,
            settings_rect,
            AntiAliased::new(
                SettingsGearShape::new(),
                settings_rect.inset(4),
                settings_state.ink(self.theme),
            ),
            self.theme,
        );

        let power_state = if self.focused_action == Some(StatusPillAction::Power) {
            PillTriggerState::Focused
        } else if self.power_active {
            PillTriggerState::Active
        } else {
            PillTriggerState::Idle
        };
        PillPowerSlot::new(power_rect, power_state, self.theme).draw(fb);
    }
}

/// [`RenderLayer`] decorator painting the floating top-left frosted status pill (clock, date,
/// Wi-Fi/battery indicators, `US`/`DE` Keyboard layout toggle, `⚙` Settings trigger, and `⏻` Power
/// trigger).
#[derive(Clone, Copy, Debug)]
pub struct StatusPillLayer<L> {
    origin: L,
}

impl<L> StatusPillLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for StatusPillLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let Some(pill_geom) = metrics.pill() else {
            return;
        };
        let pill = pill_geom.bounds();

        let theme = scene.theme();
        let font = theme.chrome_font();
        let chrome = scene.chrome();
        let telemetry = chrome.telemetry();

        let pill_focused = chrome.nav_focus() == NavFocus::NavStatus;
        let pill_border = if pill_focused {
            theme.accent
        } else {
            theme.pill_border
        };
        SharpBordered::new(FilledBox::new(pill, theme.pill_bg), pill, pill_border).draw(fb);

        let text_y = pill
            .y()
            .saturating_add(pill.height().saturating_sub(font.line_height()) / 2);
        let mut clipped = ClippedFramebuffer::new(fb, pill.inset(2));
        let scale = theme.ui_scale();
        let factor = scale.factor();
        let pad_x = 10u32.saturating_add(scale.extra().saturating_mul(3));
        let clock_x = pill.x().saturating_add(pad_x);
        font.paint_text(&mut clipped, clock_x, text_y, telemetry.clock(), theme.text);

        let telemetry_cluster = PillTelemetryCluster::new(pill_geom, telemetry, theme);
        let clock_gap = 6u32.saturating_add(scale.extra().saturating_mul(3));
        let clock_span = font
            .measure_width(telemetry.clock())
            .max(30u32.saturating_mul(factor));
        let content_min_x = clock_x.saturating_add(clock_span).saturating_add(clock_gap);
        let mut telemetry_left = telemetry_cluster.left_x();

        let audio = telemetry.audio();
        if audio.is_visible() {
            let label = AudioLabelBuf::from_audio(audio);
            let label_w = font.measure_width(label.as_str());
            let extra = scale.extra();
            let bar_w = 24u32.saturating_add(extra.saturating_mul(14));
            let bar_h = 8u32.saturating_add(extra.saturating_mul(4));
            let label_gap = 4u32.saturating_add(extra.saturating_mul(2));
            let cluster_gap = 8u32.saturating_add(extra.saturating_mul(4));
            let total_w = bar_w.saturating_add(label_gap).saturating_add(label_w);
            let bar_x = telemetry_left
                .saturating_sub(cluster_gap)
                .saturating_sub(total_w);
            if bar_x >= content_min_x {
                let bar_y = pill
                    .y()
                    .saturating_add(pill.height().saturating_sub(bar_h) / 2);
                let text_x = bar_x.saturating_add(bar_w).saturating_add(label_gap);
                VolumeIndicator::new(
                    Rect::new(bar_x, bar_y, bar_w, bar_h),
                    text_x,
                    text_y,
                    audio,
                    theme,
                )
                .draw(&mut clipped);
                telemetry_left = bar_x;
            }
        }

        if !telemetry.date().is_empty() {
            let date_x = content_min_x;
            let date_w = font.measure_width(telemetry.date());
            if date_x.saturating_add(date_w).saturating_add(clock_gap) <= telemetry_left {
                font.paint_text(
                    &mut clipped,
                    date_x,
                    text_y,
                    telemetry.date(),
                    theme.text_soft,
                );
            }
        }

        telemetry_cluster.draw(&mut clipped);

        if pill_geom.settings_button().is_some() && pill_geom.power_button().is_some() {
            let focused_action = pill_focused.then_some(chrome.pill_action());
            PillActionCluster::new(
                pill_geom,
                chrome.keyboard_code(),
                focused_action,
                chrome.power_modal().is_open(),
                theme,
            )
            .draw(&mut clipped);
        }
    }
}

/// Shared flush-left top-corner Status Pill (`HH:MM | EN/DE | ⏻`) rendered identically across
/// pre-session screens ([`crate::InstallerCompositor`] and [`crate::FirstBootCompositor`]).
#[derive(Clone, Copy)]
pub(super) struct CompactStatusPill<'a> {
    geom: InstallerPillGeometry,
    clock: &'a str,
    language_label: &'a str,
    chrome: InstallerChrome,
    theme: DesktopTheme,
}

impl<'a> CompactStatusPill<'a> {
    pub(super) const fn new(
        geom: InstallerPillGeometry,
        clock: &'a str,
        language_label: &'a str,
        chrome: InstallerChrome,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            clock,
            language_label,
            chrome,
            theme,
        }
    }
}

impl Drawable for CompactStatusPill<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let pill = self.geom.bounds();
        let pill_border = if self.chrome.is_status_pill() {
            self.theme.accent
        } else {
            self.theme.pill_border
        };
        SharpBordered::new(FilledBox::new(pill, self.theme.pill_bg), pill, pill_border).draw(fb);

        let font = self.theme.chrome_font();
        let text_y = pill
            .y()
            .saturating_add(pill.height().saturating_sub(font.line_height()) / 2);
        let mut clipped = ClippedFramebuffer::new(fb, pill.inset(2));
        if !self.clock.is_empty() {
            font.paint_text(
                &mut clipped,
                pill.x().saturating_add(10),
                text_y,
                self.clock,
                self.theme.text,
            );
        }

        if let Some(sep_x) = self.geom.divider_x() {
            clipped.fill_rect(
                Rect::new(
                    sep_x,
                    pill.y().saturating_add(6),
                    1,
                    pill.height().saturating_sub(12),
                ),
                self.theme.border_soft,
            );
        }

        let focused_action = self.chrome.pill_action();
        if let Some(lang_rect) = self.geom.language_button() {
            let lang_state = if focused_action == Some(InstallerPillAction::Language) {
                PillTriggerState::Focused
            } else {
                PillTriggerState::Idle
            };
            PillBadgeSlot::new(lang_rect, self.language_label, lang_state, self.theme)
                .draw(&mut clipped);
        }

        if let Some(power_rect) = self.geom.power_button() {
            let power_state = if focused_action == Some(InstallerPillAction::Power) {
                PillTriggerState::Focused
            } else if self.chrome.is_power_modal() {
                PillTriggerState::Active
            } else {
                PillTriggerState::Idle
            };
            PillPowerSlot::new(power_rect, power_state, self.theme).draw(&mut clipped);
        }
    }
}

/// Shared centered Trusted-Path Power modal (`Restart` / `Shut Down` / `Cancel`) rendered
/// identically across pre-session screens ([`crate::InstallerCompositor`] and
/// [`crate::FirstBootCompositor`]).
#[derive(Clone, Copy)]
pub(super) struct CompactPowerModal {
    screen: Rect,
    selected: InstallerPowerAction,
    power_copy: PowerModalCopy,
    theme: DesktopTheme,
}

impl CompactPowerModal {
    pub(super) const fn new(
        screen: Rect,
        selected: InstallerPowerAction,
        power_copy: PowerModalCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            screen,
            selected,
            power_copy,
            theme,
        }
    }
}

impl Drawable for CompactPowerModal {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let modal_geom = PowerModalGeometry::compute(self.screen, InstallerPowerAction::ALL.len());
        PowerModalCard::new(
            modal_geom,
            PowerActionList::new(&InstallerPowerAction::POWER_ACTIONS, self.selected.index()),
            self.power_copy,
            self.theme,
        )
        .draw(fb);
    }
}
