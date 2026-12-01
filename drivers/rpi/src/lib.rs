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
pub mod gpio;
pub mod mailbox;
pub mod mmio;
pub mod sd;

pub use board::{
    BcmBusAliasMap, BoardProfile, BoundedBusMap, BusAddress, BusAddressMap, BusMapFault,
    CountedBusMap, DirectBusMap, FkBusMap, GpioPullArchitecture, IommuSupport, RpiModel,
};
pub use dma::{
    BcmDmaController, ChannelScopedDma, CountedDma, DmaChannelId, DmaControlBlock,
    DmaTransferReceipt, DmaTransferRequest, Dreq, FkSocDma, QuotaLimitedDma, RpiDmaFault,
    SafeSocDma, SocDmaEngine, TransferMode,
};
pub use gpio::{
    BcmGpio, BcmPullStyle, CountedGpio, FkGpio, GpioController, GpioFault, GpioPin, PinFunction,
    PinLevel, PinMask, PinPull, PinScopedGpio, ReadOnlyGpio, Rp1Gpio, SafeGpio,
};
pub use mailbox::{
    ClockId, CountedMailbox, FirmwareQueries, FkMailbox, MailboxFault, MailboxMessage,
    PowerDeviceId, PowerState, PropertyMailbox, PropertyTag, RetriedMailbox, TagFilteredMailbox,
    VideoCoreMailbox, PROPERTY_CHANNEL,
};
pub use mmio::{BoundedMmioBus, CountedMmioBus, FkMmioBus, ReadOnlyMmioBus, RpiMmioBus};
pub use sd::{
    BcmEmmcDriver, BoundedSd, CardAddressing, CountedSd, FkEmmcBus, FkSdCard, ReadOnlySd, SafeSd,
    SdBlockDevice, SdCardIdentity, SdFault, SD_SECTOR_BYTES,
};
