//! # `badger-virtio`
//!
//! Pure `no_std`, `#![forbid(unsafe_code)]`, zero-heap VirtIO 1.2 MMIO v2 transport, Split
//! Virtqueue, Block & Network drivers, and coarse 3-tier `NetCap` (`Offline` / `LanOnly` /
//! `InternetOnly`) packet policy for Badger OS user-space drivers and QEMU `virt`.

#![no_std]
#![forbid(unsafe_code)]

pub mod block;
pub mod net;
pub mod netcap;
pub mod queue;
pub mod transport;

pub use block::{
    AddressTranslator, BlockDevice, BlockFault, BoundedBlock, CountedBlock, FkBlockDevice,
    IdentityTranslator, LinearOffsetTranslator, ReadOnlyBlock, SectorId, VirtioBlkMemory,
    VirtioBlockDriver, SECTOR_SIZE, VIRTIO_BLK_F_FLUSH, VIRTIO_BLK_F_RO,
};
pub use net::{
    CappedNetDevice, CountedNetDevice, FkNetDevice, MacAddress, NetCapDevice, NetDevice, NetFault,
    SafeNetDevice, VirtioNetDriver, VirtioNetMemory, NET_DMA_SLOT_BYTES, VIRTIO_NET_F_MAC,
    VIRTIO_NET_F_STATUS, VIRTIO_NET_HDR_LEN,
};
pub use netcap::{
    CountedNetPolicy, IpClass, Ipv4Addr, Ipv6Addr, NetCap, NetCapPolicy, NetDenyReason, NetPolicy,
    NetPolicyVerdict, NetScope, ETHERTYPE_ARP, ETHERTYPE_IPV4, ETHERTYPE_IPV6, ETH_HEADER_LEN,
    ETH_MAX_FRAME_LEN,
};
pub use queue::{
    DescEntry, QueueFault, SplitVirtqueue, UsedCompletion, VirtqAvail, VirtqDesc, VirtqUsed,
    VirtqUsedElem, VIRTQ_DESC_F_NEXT, VIRTQ_DESC_F_WRITE,
};
pub use transport::{
    reg, CountedBus, FkVirtioBus, MmioRegisterBus, QueueAddresses, VirtioDeviceKind, VirtioFault,
    VirtioMmioTransport, VirtioStatus, VIRTIO_DEVICE_ID_BLOCK, VIRTIO_DEVICE_ID_GPU,
    VIRTIO_DEVICE_ID_INPUT, VIRTIO_DEVICE_ID_NET, VIRTIO_F_VERSION_1, VIRTIO_MMIO_MAGIC,
    VIRTIO_MMIO_VERSION_MODERN,
};
