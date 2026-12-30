//! VideoCore HDMI Framebuffer allocation and tear-free virtual-offset page flipping over the
//! Raspberry Pi Property Tag Mailbox (`BCM2835` Pi Zero / `BCM2837` Pi 3 / `BCM2711` Pi 4).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero heap allocation.

use core::fmt;

use crate::mailbox::{
    MailboxFault, MailboxMessage, PropertyMailbox, PropertyTag, CODE_REQUEST, MAX_MAILBOX_WORDS,
};

/// Pixel channel order negotiated with VideoCore (`SetPixelOrder`, tag `0x0004_8006`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelOrder {
    /// Blue in lowest byte (`0x00RRGGBB` / XRGB8888 on little-endian ARM, VideoCore code `0`).
    Bgr,
    /// Red in lowest byte (`0x00BBGGRR` / XBGR8888 on little-endian ARM, VideoCore code `1`).
    Rgb,
}

impl PixelOrder {
    /// Raw VideoCore `SET_PIXEL_ORDER` tag value.
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::Bgr => 0,
            Self::Rgb => 1,
        }
    }

    /// Decodes a raw VideoCore `SET_PIXEL_ORDER` response word.
    #[must_use]
    pub const fn from_code(raw: u32) -> Self {
        match raw {
            0 => Self::Bgr,
            _ => Self::Rgb,
        }
    }
}

/// Immutable HDMI framebuffer configuration request passed to [`VideoCoreDisplay::allocate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdmiFramebufferRequest {
    width: u32,
    height: u32,
    virtual_height: u32,
    pixel_order: PixelOrder,
}

impl HdmiFramebufferRequest {
    /// Code-free primary constructor for a 32-bpp HDMI framebuffer request.
    #[must_use]
    pub const fn new(
        width: u32,
        height: u32,
        virtual_height: u32,
        pixel_order: PixelOrder,
    ) -> Self {
        Self {
            width,
            height,
            virtual_height,
            pixel_order,
        }
    }

    /// Standard 720p (`1280×720`) 16:9 TV framebuffer (single-buffered, 32-bpp BGR/XRGB).
    #[must_use]
    pub const fn tv_720p() -> Self {
        Self::new(1280, 720, 720, PixelOrder::Bgr)
    }

    /// Double-buffered 720p (`1280×720`, `virtual_height = 1440`) for tear-free VSync page flips.
    #[must_use]
    pub const fn tv_720p_double_buffered() -> Self {
        Self::new(1280, 720, 1440, PixelOrder::Bgr)
    }

    /// Fast 16:9 `640×360` framebuffer (single-buffered, 32-bpp BGR/XRGB) scaled cleanly by HVS.
    #[must_use]
    pub const fn tv_360p() -> Self {
        Self::new(640, 360, 360, PixelOrder::Bgr)
    }

    /// Fast 16:9 `640×360` double-buffered framebuffer scaled cleanly (2× to 720p, 3× to 1080p)
    /// by the VideoCore HVS hardware scaler for smooth 60 Hz ARMv6 performance.
    #[must_use]
    pub const fn tv_360p_double_buffered() -> Self {
        Self::new(640, 360, 720, PixelOrder::Bgr)
    }

    /// Balanced 16:9 `960×540` double-buffered framebuffer scaled to 720p/1080p by VideoCore HVS.
    #[must_use]
    pub const fn tv_540p_double_buffered() -> Self {
        Self::new(960, 540, 1080, PixelOrder::Bgr)
    }

    /// Requested visible width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Requested visible height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Requested virtual framebuffer height in pixels (`>= height`; `2 * height` for double-buffering).
    #[must_use]
    pub const fn virtual_height(self) -> u32 {
        self.virtual_height
    }

    /// Requested pixel byte order.
    #[must_use]
    pub const fn pixel_order(self) -> PixelOrder {
        self.pixel_order
    }
}

/// Immutable descriptor returned by VideoCore after successfully allocating an HDMI framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdmiFramebufferInfo {
    bus_addr: u32,
    size_bytes: u32,
    pitch_bytes: u32,
    width: u32,
    height: u32,
    virtual_height: u32,
    depth_bpp: u32,
    pixel_order: PixelOrder,
}

impl HdmiFramebufferInfo {
    /// Code-free primary constructor.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        bus_addr: u32,
        size_bytes: u32,
        pitch_bytes: u32,
        width: u32,
        height: u32,
        virtual_height: u32,
        depth_bpp: u32,
        pixel_order: PixelOrder,
    ) -> Self {
        Self {
            bus_addr,
            size_bytes,
            pitch_bytes,
            width,
            height,
            virtual_height,
            depth_bpp,
            pixel_order,
        }
    }

    /// Raw VideoCore bus address returned by `AllocateBuffer` (e.g. `0x4E80_0000`).
    #[must_use]
    pub const fn bus_addr(self) -> u32 {
        self.bus_addr
    }

    /// CPU physical RAM address (`bus_addr & 0x3FFF_FFFF`) ready for ARM MMIO/slice mapping.
    #[must_use]
    pub const fn arm_phys_addr(self) -> u32 {
        self.bus_addr & 0x3fff_ffff
    }

    /// Total allocated framebuffer size in bytes.
    #[must_use]
    pub const fn size_bytes(self) -> u32 {
        self.size_bytes
    }

    /// Bytes per horizontal scanline (`>= width * 4`).
    #[must_use]
    pub const fn pitch_bytes(self) -> u32 {
        self.pitch_bytes
    }

    /// Stride in 32-bit pixels per scanline (`pitch_bytes / 4`).
    #[must_use]
    pub const fn stride_pixels(self) -> u32 {
        self.pitch_bytes / 4
    }

    /// Visible HDMI width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Visible HDMI height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Virtual height in pixels (`>= 2 * height` when double-buffered).
    #[must_use]
    pub const fn virtual_height(self) -> u32 {
        self.virtual_height
    }

    /// Bits per pixel (`32`).
    #[must_use]
    pub const fn depth_bpp(self) -> u32 {
        self.depth_bpp
    }

    /// Negotiated VideoCore pixel channel order.
    #[must_use]
    pub const fn pixel_order(self) -> PixelOrder {
        self.pixel_order
    }

    /// Returns `true` when VideoCore allocated at least two vertical pages for double-buffering.
    #[must_use]
    pub const fn is_double_buffered(self) -> bool {
        self.virtual_height >= self.height.saturating_mul(2)
    }

    /// Byte offset of vertical page `page` (`0` = front, `1` = back) inside the framebuffer RAM.
    #[must_use]
    pub const fn page_offset_bytes(self, page: u32) -> u32 {
        page.saturating_mul(self.height)
            .saturating_mul(self.pitch_bytes)
    }
}

/// Typed failure returned by [`VideoCoreDisplay`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramebufferFault {
    /// Underlying VideoCore Property Mailbox error.
    Mailbox(MailboxFault),
    /// Caller supplied zero dimensions or `virtual_height < height`.
    InvalidDimensions,
    /// VideoCore returned a zero framebuffer address, zero size, unsupported depth, or too-small pitch.
    FirmwareInvalidGeometry,
}

impl From<MailboxFault> for FramebufferFault {
    fn from(err: MailboxFault) -> Self {
        Self::Mailbox(err)
    }
}

impl fmt::Display for FramebufferFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mailbox(err) => write!(f, "VideoCore display mailbox error: {err}"),
            Self::InvalidDimensions => f.write_str("invalid HDMI framebuffer dimensions"),
            Self::FirmwareInvalidGeometry => {
                f.write_str("VideoCore returned invalid HDMI framebuffer geometry")
            }
        }
    }
}

/// Thin VideoCore HDMI display controller composing a [`PropertyMailbox`].
pub struct VideoCoreDisplay<M> {
    mailbox: M,
    scratch_phys: u64,
}

impl<M> VideoCoreDisplay<M> {
    /// Code-free primary constructor binding `mailbox` and 16-byte-aligned `scratch_phys`.
    #[must_use]
    pub const fn new(mailbox: M, scratch_phys: u64) -> Self {
        Self {
            mailbox,
            scratch_phys,
        }
    }

    /// Shared reference to the underlying mailbox.
    #[must_use]
    pub const fn mailbox(&self) -> &M {
        &self.mailbox
    }
}

impl<M: PropertyMailbox> VideoCoreDisplay<M> {
    /// Atomically configures HDMI resolution, 32-bpp depth, pixel order, allocates the VideoCore
    /// framebuffer, and queries its scanline pitch in one Property Mailbox transaction.
    pub fn allocate(
        &mut self,
        req: HdmiFramebufferRequest,
    ) -> Result<HdmiFramebufferInfo, FramebufferFault> {
        if req.width == 0 || req.height == 0 || req.virtual_height < req.height {
            return Err(FramebufferFault::InvalidDimensions);
        }

        let mut w = [0_u32; MAX_MAILBOX_WORDS];
        // Header (2 words) + 7 tags (32 words) + end tag (1 word) = 35 words (140 bytes).
        w[0] = 35 * 4;
        w[1] = CODE_REQUEST;

        // Tag 0: SetPhysicalSize (words 2..7)
        w[2] = PropertyTag::SetPhysicalSize.id();
        w[3] = 8;
        w[4] = 8;
        w[5] = req.width;
        w[6] = req.height;

        // Tag 1: SetVirtualSize (words 7..12)
        w[7] = PropertyTag::SetVirtualSize.id();
        w[8] = 8;
        w[9] = 8;
        w[10] = req.width;
        w[11] = req.virtual_height;

        // Tag 2: SetVirtualOffset (words 12..17)
        w[12] = PropertyTag::SetVirtualOffset.id();
        w[13] = 8;
        w[14] = 8;
        w[15] = 0;
        w[16] = 0;

        // Tag 3: SetDepth = 32 bpp (words 17..21)
        w[17] = PropertyTag::SetDepth.id();
        w[18] = 4;
        w[19] = 4;
        w[20] = 32;

        // Tag 4: SetPixelOrder (words 21..25)
        w[21] = PropertyTag::SetPixelOrder.id();
        w[22] = 4;
        w[23] = 4;
        w[24] = req.pixel_order.code();

        // Tag 5: AllocateBuffer, 4096-byte aligned (words 25..30)
        w[25] = PropertyTag::AllocateBuffer.id();
        w[26] = 8;
        w[27] = 4;
        w[28] = 4096;
        w[29] = 0;

        // Tag 6: GetPitch (words 30..34)
        w[30] = PropertyTag::GetPitch.id();
        w[31] = 4;
        w[32] = 0;
        w[33] = 0;

        // End tag (word 34)
        w[34] = 0;

        let mut msg = MailboxMessage::from_raw_words(w);
        self.mailbox.call(self.scratch_phys, &mut msg)?;

        let out = msg.words();
        let width = out[5];
        let height = out[6];
        let virtual_height = out[11];
        let depth_bpp = out[20];
        let pixel_order = PixelOrder::from_code(out[24]);
        let bus_addr = out[28];
        let size_bytes = out[29];
        let pitch_bytes = out[33];

        let min_pitch = width.saturating_mul(4);
        let min_size = pitch_bytes.saturating_mul(virtual_height);
        if width == 0
            || height == 0
            || depth_bpp != 32
            || bus_addr == 0
            || pitch_bytes < min_pitch
            || size_bytes < min_size
        {
            return Err(FramebufferFault::FirmwareInvalidGeometry);
        }

        Ok(HdmiFramebufferInfo::new(
            bus_addr,
            size_bytes,
            pitch_bytes,
            width,
            height,
            virtual_height,
            depth_bpp,
            pixel_order,
        ))
    }

    /// Updates the VideoCore virtual viewport `(x, y)` offset (used to flip between page 0 and
    /// page 1 when double-buffering).
    pub fn set_virtual_offset(&mut self, x: u32, y: u32) -> Result<(u32, u32), FramebufferFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::SetVirtualOffset, &[x, y], 2);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        let out_x = msg
            .value_word(0)
            .ok_or(FramebufferFault::FirmwareInvalidGeometry)?;
        let out_y = msg
            .value_word(1)
            .ok_or(FramebufferFault::FirmwareInvalidGeometry)?;
        Ok((out_x, out_y))
    }

    /// Blanks (`true`) or unblanks (`false`) the VideoCore HDMI output via
    /// [`PropertyTag::BlankScreen`].
    pub fn blank_screen(&mut self, blank: bool) -> Result<(), FramebufferFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::BlankScreen, &[u32::from(blank)], 1);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BoardProfile, RpiModel};
    use crate::mailbox::FakeMailbox;

    #[test]
    fn pi_zero_profile_matches_bcm2835_mmio_map() {
        let zero = BoardProfile::pi_zero();
        assert_eq!(zero.model(), RpiModel::PiZero);
        assert_eq!(zero.peripheral_base(), 0x2000_0000);
        assert_eq!(zero.mailbox_base(), 0x2000_b880);
        assert_eq!(zero.uart0_base(), 0x2020_1000);
        assert_eq!(
            BoardProfile::from_fdt_model("Raspberry Pi Zero Rev 1.3"),
            Some(zero)
        );
    }

    #[test]
    fn allocates_double_buffered_720p_hdmi_framebuffer_and_masks_bus_alias() {
        let mut display = VideoCoreDisplay::new(FakeMailbox::pi4_defaults(), 0x0010_0000);
        let info = display
            .allocate(HdmiFramebufferRequest::tv_720p_double_buffered())
            .expect("720p allocation should succeed");

        assert_eq!(info.width(), 1280);
        assert_eq!(info.height(), 720);
        assert_eq!(info.virtual_height(), 1440);
        assert!(info.is_double_buffered());
        assert_eq!(info.depth_bpp(), 32);
        assert_eq!(info.pitch_bytes(), 1280 * 4);
        assert_eq!(info.stride_pixels(), 1280);
        assert_eq!(info.bus_addr(), 0x4E80_0000);
        assert_eq!(info.arm_phys_addr(), 0x0E80_0000);
        assert_eq!(info.page_offset_bytes(1), 1280 * 4 * 720);

        let flipped = display
            .set_virtual_offset(0, 720)
            .expect("page flip should succeed");
        assert_eq!(flipped, (0, 720));
    }

    #[test]
    fn allocates_360p_and_540p_scaled_performance_profiles() {
        let mut display = VideoCoreDisplay::new(FakeMailbox::pi4_defaults(), 0x0010_0000);
        let p360 = display
            .allocate(HdmiFramebufferRequest::tv_360p_double_buffered())
            .expect("360p allocation should succeed");
        assert_eq!(
            (p360.width(), p360.height(), p360.virtual_height()),
            (640, 360, 720)
        );
        assert!(p360.is_double_buffered());

        let p540 = display
            .allocate(HdmiFramebufferRequest::tv_540p_double_buffered())
            .expect("540p allocation should succeed");
        assert_eq!(
            (p540.width(), p540.height(), p540.virtual_height()),
            (960, 540, 1080)
        );
        assert!(p540.is_double_buffered());
    }

    #[test]
    fn rejects_invalid_zero_or_inverted_virtual_dimensions() {
        let mut display = VideoCoreDisplay::new(FakeMailbox::pi4_defaults(), 0x0010_0000);
        assert_eq!(
            display.allocate(HdmiFramebufferRequest::new(0, 720, 720, PixelOrder::Bgr)),
            Err(FramebufferFault::InvalidDimensions)
        );
        assert_eq!(
            display.allocate(HdmiFramebufferRequest::new(1280, 720, 360, PixelOrder::Bgr)),
            Err(FramebufferFault::InvalidDimensions)
        );
    }
}
