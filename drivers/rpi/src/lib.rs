//! # `badger-rpi`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Raspberry Pi 3 (`BCM2837`), Pi 4
//! (`BCM2711`), and Pi 5 (`BCM2712` + `RP1`) hardware driver library for Badger OS:
//! - Board topology & DMA bus address translation (`board`)
//! - 32-bit MMIO bus contract + decorators (`mmio`)
//! - GPIO controllers for Pi 3, Pi 4, and Pi 5 with `PinScopedGpio`, `ReadOnlyGpio`, `CountedGpio`,
//!   and `SafeGpio` decorators (`gpio`)
//! - VideoCore Property Tag Mailbox with `TagFilteredMailbox`, `RetriedMailbox`, and
//!   `CountedMailbox` decorators (`mailbox`)
//! - Central SoC DMA Controller with `ChannelScopedDma`, `QuotaLimitedDma`, `CountedDma`,
//!   `SafeSocDma`, and DMA Quarantine `quiesce()` (`dma`)
//! - SD / EMMC2 block driver with `BoundedSd`, `ReadOnlySd`, `CountedSd`, and `SafeSd` (`sd`)

#![no_std]
#![forbid(unsafe_code)]

pub mod board;
pub mod dma;
pub mod framebuffer;
pub mod gpio;
pub mod hdmi_audio;
pub mod mailbox;
pub mod mmio;
pub mod sd;

pub use board::{
    BcmBusAliasMap, BoardProfile, BoundedBusMap, BusAddress, BusAddressMap, BusMapFault,
    CountedBusMap, DirectBusMap, FakeBusMap, GpioPullArchitecture, IommuSupport, RpiModel,
};
pub use dma::{
    BcmDma, ChannelScopedDma, CountedDma, DmaChannelId, DmaControlBlock, DmaTransferReceipt,
    DmaTransferRequest, Dreq, FakeSocDma, QuotaLimitedDma, RpiDmaFault, SafeSocDma, SocDma,
    TransferMode,
};
pub use framebuffer::{
    FramebufferFault, HdmiFramebufferInfo, HdmiFramebufferRequest, PixelOrder, VideoCoreDisplay,
};
pub use gpio::{
    BcmGpio, BcmPullStyle, CountedGpio, FakeGpio, GpioBank, GpioFault, GpioPin, PinFunction,
    PinLevel, PinMask, PinPull, PinScopedGpio, ReadOnlyGpio, Rp1Gpio, SafeGpio,
};
pub use hdmi_audio::{
    BcmHdmiAudio, HdmiAudioConfig, HdmiAudioDmaRing, HdmiAudioFault, Iec958Encoder,
    DEFAULT_720P60_PIXEL_CLOCK_HZ, DEFAULT_BCM2835_HSM_CLOCK_HZ, HDMI_AUDIO_HALF_WORDS,
    HDMI_AUDIO_RING_SEGMENTS,
};
pub use mailbox::{
    ClockId, CountedMailbox, FakeMailbox, FirmwareQueries, MailboxFault, MailboxMessage,
    PowerDeviceId, PowerState, PropertyMailbox, PropertyTag, RetriedMailbox, TagFilteredMailbox,
    VideoCoreMailbox, PROPERTY_CHANNEL,
};
pub use mmio::{BoundedMmioBus, CountedMmioBus, FakeMmioBus, ReadOnlyMmioBus, RpiMmioBus};
pub use sd::{
    find_mbr_partition, BcmEmmc, BoundedSd, CardAddressing, CountedSd, FakeEmmcBus, FakeSdCard,
    MbrPartition, ReadOnlySd, SafeSd, SdBlockDevice, SdCardIdentity, SdFault,
    BADGER_STORE_MBR_TYPE, SD_SECTOR_BYTES,
};
