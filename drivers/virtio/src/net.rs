//! Pure `#![forbid(unsafe_code)]` VirtIO 1.2 Network Driver (Section 5.1), [`NetDevice`]
//! contract, [`NetCapDevice`] 3-tier enforcement decorator, and deterministic [`FakeNetDevice`].

use core::fmt;
use core::sync::atomic::{fence, Ordering};

use badger_dma::{CacheCoherency, DmaAddress, DmaDirection};

use crate::block::AddressMap;
use crate::netcap::{
    NetCap, NetCapPolicy, NetDenyReason, NetPolicy, NetPolicyVerdict, ETH_HEADER_LEN,
    ETH_MAX_FRAME_LEN,
};
use crate::queue::{DescEntry, SplitVirtqueue};
use crate::transport::{MmioRegisterBus, VirtioDeviceKind, VirtioFault, VirtioMmioTransport};

/// VirtIO 1.0+ `struct virtio_net_hdr_v1` length in bytes (`12`).
pub const VIRTIO_NET_HDR_LEN: usize = 12;
/// Total DMA slot capacity (`12`-byte VirtIO header + `1514`-byte Ethernet II frame).
pub const NET_DMA_SLOT_BYTES: usize = VIRTIO_NET_HDR_LEN + ETH_MAX_FRAME_LEN;

/// VirtIO Net feature: device provides a valid MAC address in config bytes `0..6`.
pub const VIRTIO_NET_F_MAC: u64 = 1 << 5;
/// VirtIO Net feature: link status field available in config space.
pub const VIRTIO_NET_F_STATUS: u64 = 1 << 16;

const RX_QUEUE_INDEX: u16 = 0;
const TX_QUEUE_INDEX: u16 = 1;
const RX_SLOT_COUNT: usize = 4;
const DEFAULT_POLL_BUDGET: u32 = 1_000_000;

/// Immutable 6-byte IEEE 802 MAC address value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacAddress([u8; 6]);

impl MacAddress {
    /// Primary constructor from 6 octets.
    #[must_use]
    pub const fn new(octets: [u8; 6]) -> Self {
        Self(octets)
    }

    /// Raw 6-byte array.
    #[must_use]
    pub const fn octets(self) -> [u8; 6] {
        self.0
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

/// Typed failure raised by [`NetDevice`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetFault {
    /// Frame is shorter than 14 bytes or larger than 1514 bytes.
    InvalidFrameLength(usize),
    /// Caller's receive buffer is too small to hold the incoming Ethernet frame.
    BufferTooSmall { needed: usize, capacity: usize },
    /// Frame was blocked by the 3-tier [`NetCap`] policy (`Offline` / `LanOnly` / `InternetOnly`).
    PolicyDenied(NetDenyReason),
    /// TX quota budget was exhausted by [`CappedNetDevice`].
    QuotaExceeded,
    /// Underlying VirtIO transport or queue error.
    Transport(VirtioFault),
}

impl fmt::Display for NetFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFrameLength(n) => write!(f, "invalid Ethernet frame length {n}"),
            Self::BufferTooSmall { needed, capacity } => {
                write!(f, "RX buffer too small (needed {needed}, cap {capacity})")
            }
            Self::PolicyDenied(reason) => write!(f, "{reason}"),
            Self::QuotaExceeded => f.write_str("network transmit quota exceeded"),
            Self::Transport(err) => write!(f, "virtio-net transport fault: {err}"),
        }
    }
}

/// Minimal 3-method hardware-blind contract for Ethernet network interfaces.
pub trait NetDevice {
    /// Returns the NIC's hardware MAC address.
    fn mac_address(&self) -> MacAddress;

    /// Transmits a single raw Ethernet II frame (`14 ..= 1514` bytes).
    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault>;

    /// Polls for a received Ethernet II frame, writing it into `buf` and returning its byte length.
    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault>;
}

/// Cache-line aligned DMA frame slot holding `[virtio_net_hdr_v1 | Ethernet II frame]`.
#[repr(C, align(64))]
struct AlignedNetSlot {
    bytes: [u8; NET_DMA_SLOT_BYTES],
}

impl AlignedNetSlot {
    const fn new() -> Self {
        Self {
            bytes: [0; NET_DMA_SLOT_BYTES],
        }
    }
}

/// Pinned DMA backing memory for [`VirtioNet`].
///
/// Caller-owned storage borrowed by [`VirtioNet`] so physical ring and buffer addresses
/// registered with VirtIO hardware never shift if the driver handle is moved.
#[repr(C, align(4096))]
pub struct VirtioNetMemory {
    rx_queue: SplitVirtqueue<8>,
    tx_queue: SplitVirtqueue<8>,
    tx_slot: AlignedNetSlot,
    rx_slots: [AlignedNetSlot; RX_SLOT_COUNT],
    rx_desc_to_slot: [u8; 8],
}

impl VirtioNetMemory {
    /// Code-free primary constructor initializing zeroed RX/TX rings and DMA frame slots.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rx_queue: SplitVirtqueue::new(),
            tx_queue: SplitVirtqueue::new(),
            tx_slot: AlignedNetSlot::new(),
            rx_slots: [
                AlignedNetSlot::new(),
                AlignedNetSlot::new(),
                AlignedNetSlot::new(),
                AlignedNetSlot::new(),
            ],
            rx_desc_to_slot: [0; 8],
        }
    }
}

impl Default for VirtioNetMemory {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure `#![forbid(unsafe_code)]` VirtIO 1.2 Network Driver implementing [`NetDevice`].
pub struct VirtioNet<'a, B, C, T> {
    transport: VirtioMmioTransport<B>,
    memory: &'a mut VirtioNetMemory,
    cache: C,
    translator: T,
    mac: MacAddress,
    poll_budget: u32,
}

impl<'a, B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> VirtioNet<'a, B, C, T> {
    /// Probes, negotiates VirtIO 1.2 network features, configures Queue 0 (RX) and Queue 1 (TX),
    /// pre-posts RX DMA buffers, and activates the device (`DRIVER_OK`).
    pub fn initialize(
        mut transport: VirtioMmioTransport<B>,
        memory: &'a mut VirtioNetMemory,
        mut cache: C,
        translator: T,
    ) -> Result<Self, VirtioFault> {
        let negotiated = transport.negotiate_features(
            VirtioDeviceKind::Network,
            VIRTIO_NET_F_MAC | VIRTIO_NET_F_STATUS,
        )?;
        let mac = if (negotiated & VIRTIO_NET_F_MAC) != 0 {
            MacAddress::new(transport.read_config_bytes::<6>(0))
        } else {
            MacAddress::new([0x02, 0xba, 0xd6, 0xe2, 0x00, 0x01])
        };

        let rx_addrs = memory
            .rx_queue
            .queue_addresses(|ptr| translator.virt_to_phys(ptr));
        let tx_addrs = memory
            .tx_queue
            .queue_addresses(|ptr| translator.virt_to_phys(ptr));

        transport.configure_queue(RX_QUEUE_INDEX, memory.rx_queue.capacity(), rx_addrs)?;
        transport.configure_queue(TX_QUEUE_INDEX, memory.tx_queue.capacity(), tx_addrs)?;
        transport.finish_init();

        // Pre-post all RX DMA slots so the device can receive frames immediately.
        let mut slot = 0;
        while slot < RX_SLOT_COUNT {
            let phys = translator
                .virt_to_phys(core::ptr::addr_of!(memory.rx_slots[slot].bytes) as *const u8);
            cache
                .prepare(
                    DmaAddress::new(phys),
                    NET_DMA_SLOT_BYTES,
                    DmaDirection::FromDevice,
                )
                .map_err(VirtioFault::Cache)?;
            let head = memory
                .rx_queue
                .push_chain(&[DescEntry::device_write(phys, NET_DMA_SLOT_BYTES as u32)])
                .map_err(VirtioFault::Queue)?;
            memory.rx_desc_to_slot[head as usize] = slot as u8;
            slot += 1;
        }
        transport.notify_queue(RX_QUEUE_INDEX);

        Ok(Self {
            transport,
            memory,
            cache,
            translator,
            mac,
            poll_budget: DEFAULT_POLL_BUDGET,
        })
    }

    /// Borrows the underlying [`VirtioMmioTransport`].
    #[must_use]
    pub const fn transport(&self) -> &VirtioMmioTransport<B> {
        &self.transport
    }

    fn repost_rx_slot(&mut self, slot: usize) -> Result<(), NetFault> {
        let phys = self
            .translator
            .virt_to_phys(core::ptr::addr_of!(self.memory.rx_slots[slot].bytes) as *const u8);
        self.cache
            .prepare(
                DmaAddress::new(phys),
                NET_DMA_SLOT_BYTES,
                DmaDirection::FromDevice,
            )
            .map_err(|e| NetFault::Transport(VirtioFault::Cache(e)))?;
        let head = self
            .memory
            .rx_queue
            .push_chain(&[DescEntry::device_write(phys, NET_DMA_SLOT_BYTES as u32)])
            .map_err(|e| NetFault::Transport(VirtioFault::Queue(e)))?;
        self.memory.rx_desc_to_slot[head as usize] = slot as u8;
        self.transport.notify_queue(RX_QUEUE_INDEX);
        Ok(())
    }
}

impl<B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> NetDevice for VirtioNet<'_, B, C, T> {
    fn mac_address(&self) -> MacAddress {
        self.mac
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault> {
        if frame.len() < ETH_HEADER_LEN || frame.len() > ETH_MAX_FRAME_LEN {
            return Err(NetFault::InvalidFrameLength(frame.len()));
        }

        // Zero the 12-byte virtio_net_hdr_v1 prefix (no checksum offload / no GSO).
        let mut i = 0;
        while i < VIRTIO_NET_HDR_LEN {
            self.memory.tx_slot.bytes[i] = 0;
            i += 1;
        }
        self.memory.tx_slot.bytes[VIRTIO_NET_HDR_LEN..VIRTIO_NET_HDR_LEN + frame.len()]
            .copy_from_slice(frame);

        let total_len = VIRTIO_NET_HDR_LEN + frame.len();
        let tx_phys = self
            .translator
            .virt_to_phys(core::ptr::addr_of!(self.memory.tx_slot.bytes) as *const u8);
        self.cache
            .prepare(DmaAddress::new(tx_phys), total_len, DmaDirection::ToDevice)
            .map_err(|e| NetFault::Transport(VirtioFault::Cache(e)))?;

        self.memory
            .tx_queue
            .push_chain(&[DescEntry::device_read(tx_phys, total_len as u32)])
            .map_err(|e| NetFault::Transport(VirtioFault::Queue(e)))?;
        self.transport.notify_queue(TX_QUEUE_INDEX);

        let mut spins = 0_u32;
        while self.memory.tx_queue.pop_used().is_none() {
            spins += 1;
            if spins >= self.poll_budget {
                return Err(NetFault::Transport(VirtioFault::DeviceTimeout));
            }
            core::hint::spin_loop();
        }
        let _ = self.transport.acknowledge_interrupt();
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault> {
        let Some(done) = self.memory.rx_queue.pop_used() else {
            return Ok(None);
        };
        let _ = self.transport.acknowledge_interrupt();
        fence(Ordering::SeqCst);

        let slot = self.memory.rx_desc_to_slot[done.head() as usize] as usize;
        let phys = self
            .translator
            .virt_to_phys(core::ptr::addr_of!(self.memory.rx_slots[slot].bytes) as *const u8);
        self.cache
            .finish(
                DmaAddress::new(phys),
                NET_DMA_SLOT_BYTES,
                DmaDirection::FromDevice,
            )
            .map_err(|e| NetFault::Transport(VirtioFault::Cache(e)))?;

        let written = (done.bytes_written() as usize).min(NET_DMA_SLOT_BYTES);
        if written <= VIRTIO_NET_HDR_LEN {
            self.repost_rx_slot(slot)?;
            return Ok(None);
        }
        let payload_len = written - VIRTIO_NET_HDR_LEN;
        if payload_len > buf.len() {
            self.repost_rx_slot(slot)?;
            return Err(NetFault::BufferTooSmall {
                needed: payload_len,
                capacity: buf.len(),
            });
        }

        buf[..payload_len]
            .copy_from_slice(&self.memory.rx_slots[slot].bytes[VIRTIO_NET_HDR_LEN..written]);
        self.repost_rx_slot(slot)?;
        Ok(Some(payload_len))
    }
}

/// Composable [`NetDevice`] decorator enforcing coarse 3-tier [`NetCap`] isolation
/// (`Offline` / `LanOnly` / `InternetOnly`) on both TX and RX paths.
pub struct NetCapDevice<D> {
    origin: D,
    policy: NetCapPolicy,
    tx_denied: u64,
    rx_dropped: u64,
}

impl<D> NetCapDevice<D> {
    /// Code-free primary constructor binding `origin` and `cap`.
    #[must_use]
    pub const fn new(origin: D, cap: NetCap) -> Self {
        Self {
            origin,
            policy: NetCapPolicy::new(cap),
            tx_denied: 0,
            rx_dropped: 0,
        }
    }

    /// Returns the enforced [`NetCap`].
    #[must_use]
    pub const fn cap(&self) -> NetCap {
        self.policy.cap()
    }

    /// Total outgoing frames rejected before reaching the underlying NIC.
    #[must_use]
    pub const fn tx_denied(&self) -> u64 {
        self.tx_denied
    }

    /// Total incoming frames silently dropped for violating the active [`NetCap`].
    #[must_use]
    pub const fn rx_dropped(&self) -> u64 {
        self.rx_dropped
    }

    /// Unwraps and returns the underlying device.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.origin
    }
}

impl<D: NetDevice> NetDevice for NetCapDevice<D> {
    fn mac_address(&self) -> MacAddress {
        self.origin.mac_address()
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault> {
        match self.policy.evaluate_tx(frame) {
            NetPolicyVerdict::Allow => self.origin.transmit(frame),
            NetPolicyVerdict::Deny(reason) => {
                self.tx_denied = self.tx_denied.saturating_add(1);
                Err(NetFault::PolicyDenied(reason))
            }
        }
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault> {
        const MAX_RX_DRAIN: usize = 16;
        let mut drained = 0;
        while drained < MAX_RX_DRAIN {
            let Some(len) = self.origin.receive(buf)? else {
                return Ok(None);
            };
            match self.policy.evaluate_rx(&buf[..len]) {
                NetPolicyVerdict::Allow => return Ok(Some(len)),
                NetPolicyVerdict::Deny(_) => {
                    // Scrub dropped frame bytes so forbidden traffic never leaks in caller's buffer.
                    let mut i = 0;
                    while i < len {
                        buf[i] = 0;
                        i += 1;
                    }
                    self.rx_dropped = self.rx_dropped.saturating_add(1);
                    drained += 1;
                }
            }
        }
        Ok(None)
    }
}

/// Composable [`NetDevice`] decorator enforcing a per-session TX frame budget.
pub struct CappedNetDevice<D> {
    origin: D,
    max_tx_frames: u64,
    tx_used: u64,
}

impl<D> CappedNetDevice<D> {
    /// Code-free primary constructor binding `origin` and `max_tx_frames`.
    #[must_use]
    pub const fn new(origin: D, max_tx_frames: u64) -> Self {
        Self {
            origin,
            max_tx_frames,
            tx_used: 0,
        }
    }

    /// Remaining TX frame budget.
    #[must_use]
    pub const fn remaining(&self) -> u64 {
        self.max_tx_frames.saturating_sub(self.tx_used)
    }
}

impl<D: NetDevice> NetDevice for CappedNetDevice<D> {
    fn mac_address(&self) -> MacAddress {
        self.origin.mac_address()
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault> {
        if self.tx_used >= self.max_tx_frames {
            return Err(NetFault::QuotaExceeded);
        }
        self.origin.transmit(frame)?;
        self.tx_used += 1;
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault> {
        self.origin.receive(buf)
    }
}

/// Composable [`NetDevice`] decorator counting transmitted and received frames and bytes.
pub struct CountedNetDevice<D> {
    origin: D,
    tx_frames: u64,
    tx_bytes: u64,
    rx_frames: u64,
    rx_bytes: u64,
}

impl<D> CountedNetDevice<D> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            tx_frames: 0,
            tx_bytes: 0,
            rx_frames: 0,
            rx_bytes: 0,
        }
    }

    /// Total frames transmitted successfully.
    #[must_use]
    pub const fn tx_frames(&self) -> u64 {
        self.tx_frames
    }

    /// Total frame bytes transmitted successfully.
    #[must_use]
    pub const fn tx_bytes(&self) -> u64 {
        self.tx_bytes
    }

    /// Total frames received successfully.
    #[must_use]
    pub const fn rx_frames(&self) -> u64 {
        self.rx_frames
    }

    /// Total frame bytes received successfully.
    #[must_use]
    pub const fn rx_bytes(&self) -> u64 {
        self.rx_bytes
    }
}

impl<D: NetDevice> NetDevice for CountedNetDevice<D> {
    fn mac_address(&self) -> MacAddress {
        self.origin.mac_address()
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault> {
        self.origin.transmit(frame)?;
        self.tx_frames = self.tx_frames.saturating_add(1);
        self.tx_bytes = self.tx_bytes.saturating_add(frame.len() as u64);
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault> {
        let result = self.origin.receive(buf)?;
        if let Some(len) = result {
            self.rx_frames = self.rx_frames.saturating_add(1);
            self.rx_bytes = self.rx_bytes.saturating_add(len as u64);
        }
        Ok(result)
    }
}

/// Standard Elegant Objects envelope combining [`NetCapDevice`] and [`CappedNetDevice`].
pub struct SafeNetDevice<D> {
    inner: CappedNetDevice<NetCapDevice<D>>,
}

impl<D> SafeNetDevice<D> {
    const fn from_inner(inner: CappedNetDevice<NetCapDevice<D>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `origin` in 3-tier [`NetCap`] enforcement + TX quota.
    #[must_use]
    pub const fn new(origin: D, cap: NetCap, max_tx_frames: u64) -> Self {
        Self::from_inner(CappedNetDevice::new(
            NetCapDevice::new(origin, cap),
            max_tx_frames,
        ))
    }
}

impl<D: NetDevice> NetDevice for SafeNetDevice<D> {
    fn mac_address(&self) -> MacAddress {
        self.inner.mac_address()
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault> {
        self.inner.transmit(frame)
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault> {
        self.inner.receive(buf)
    }
}

/// Deterministic in-memory [`NetDevice`] fake with fixed TX/RX frame queues for host tests and
/// `adapter-linux-sim`.
pub struct FakeNetDevice<const CAP: usize> {
    mac: MacAddress,
    tx_log: [[u8; ETH_MAX_FRAME_LEN]; CAP],
    tx_lens: [usize; CAP],
    tx_count: usize,
    rx_queue: [[u8; ETH_MAX_FRAME_LEN]; CAP],
    rx_lens: [usize; CAP],
    rx_head: usize,
    rx_tail: usize,
}

impl<const CAP: usize> FakeNetDevice<CAP> {
    /// Code-free primary constructor with fixed `mac`.
    #[must_use]
    pub const fn new(mac: MacAddress) -> Self {
        Self {
            mac,
            tx_log: [[0; ETH_MAX_FRAME_LEN]; CAP],
            tx_lens: [0; CAP],
            tx_count: 0,
            rx_queue: [[0; ETH_MAX_FRAME_LEN]; CAP],
            rx_lens: [0; CAP],
            rx_head: 0,
            rx_tail: 0,
        }
    }

    /// Enqueues an incoming Ethernet frame to be returned by the next [`NetDevice::receive`].
    pub fn inject_rx(&mut self, frame: &[u8]) {
        assert!(
            self.rx_tail < CAP,
            "FakeNetDevice RX queue capacity exceeded"
        );
        assert!(
            frame.len() <= ETH_MAX_FRAME_LEN,
            "FakeNetDevice injected frame exceeds MTU"
        );
        self.rx_queue[self.rx_tail][..frame.len()].copy_from_slice(frame);
        self.rx_lens[self.rx_tail] = frame.len();
        self.rx_tail += 1;
    }

    /// Number of frames transmitted to this fake NIC.
    #[must_use]
    pub const fn tx_count(&self) -> usize {
        self.tx_count
    }

    /// Inspects transmitted frame `index`.
    #[must_use]
    pub fn tx_frame(&self, index: usize) -> Option<&[u8]> {
        if index < self.tx_count {
            Some(&self.tx_log[index][..self.tx_lens[index]])
        } else {
            None
        }
    }
}

impl<const CAP: usize> NetDevice for FakeNetDevice<CAP> {
    fn mac_address(&self) -> MacAddress {
        self.mac
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), NetFault> {
        if frame.len() < ETH_HEADER_LEN || frame.len() > ETH_MAX_FRAME_LEN {
            return Err(NetFault::InvalidFrameLength(frame.len()));
        }
        assert!(
            self.tx_count < CAP,
            "FakeNetDevice TX log capacity exceeded"
        );
        self.tx_log[self.tx_count][..frame.len()].copy_from_slice(frame);
        self.tx_lens[self.tx_count] = frame.len();
        self.tx_count += 1;
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, NetFault> {
        if self.rx_head >= self.rx_tail {
            return Ok(None);
        }
        let len = self.rx_lens[self.rx_head];
        if len > buf.len() {
            return Err(NetFault::BufferTooSmall {
                needed: len,
                capacity: buf.len(),
            });
        }
        buf[..len].copy_from_slice(&self.rx_queue[self.rx_head][..len]);
        self.rx_head += 1;
        Ok(Some(len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netcap::{test_frames::*, IpClass, Ipv4Addr, NetScope};

    #[test]
    fn netcap_device_enforces_tx_and_rx_isolation_and_scrubs_dropped_rx() {
        let mac = MacAddress::new([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let mut fake = FakeNetDevice::<4>::new(mac);
        let lan_rx = ipv4_frame(Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(10, 0, 2, 15));
        let web_rx = ipv4_frame(Ipv4Addr::new(93, 184, 216, 34), Ipv4Addr::new(10, 0, 2, 15));
        fake.inject_rx(&lan_rx);
        fake.inject_rx(&web_rx);

        let mut guarded = NetCapDevice::new(fake, NetCap::internet_only());

        // TX to LAN must be blocked before hitting FakeNetDevice
        let lan_tx = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(
            guarded.transmit(&lan_tx),
            Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
                scope: NetScope::InternetOnly,
                class: IpClass::PrivateLan,
            }))
        );
        assert_eq!(guarded.tx_denied(), 1);

        // TX to public internet succeeds
        let web_tx = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(93, 184, 216, 34));
        guarded.transmit(&web_tx).unwrap();

        // First RX is from LAN -> silently drained and skipped; second RX from public internet delivered intact!
        let mut rx_buf = [0xaa_u8; 64];
        assert_eq!(guarded.receive(&mut rx_buf).unwrap(), Some(web_rx.len()));
        assert_eq!(guarded.rx_dropped(), 1);
        assert_eq!(&rx_buf[..web_rx.len()], &web_rx);

        // When only a forbidden LAN frame is queued, buffer is scrubbed to zero and None is returned.
        let mut raw = guarded.into_inner();
        raw.inject_rx(&lan_rx);
        let mut guarded = NetCapDevice::new(raw, NetCap::internet_only());
        let mut scrub_buf = [0xaa_u8; 64];
        assert_eq!(guarded.receive(&mut scrub_buf).unwrap(), None);
        assert_eq!(guarded.rx_dropped(), 1);
        assert!(scrub_buf[..lan_rx.len()].iter().all(|&b| b == 0));

        let raw = guarded.into_inner();
        assert_eq!(raw.tx_count(), 1);
    }

    #[test]
    fn safe_net_device_combines_netcap_and_tx_quota_enforcement() {
        let fake = FakeNetDevice::<4>::new(MacAddress::new([0x52, 0x54, 0x00, 0xaa, 0xbb, 0xcc]));
        let mut safe = CountedNetDevice::new(SafeNetDevice::new(fake, NetCap::lan_only(), 1));

        let lan_tx = ipv4_frame(Ipv4Addr::new(192, 168, 1, 2), Ipv4Addr::new(192, 168, 1, 1));
        safe.transmit(&lan_tx).unwrap();
        assert_eq!(safe.transmit(&lan_tx), Err(NetFault::QuotaExceeded));
        assert_eq!(safe.tx_frames(), 1);
        assert_eq!(safe.tx_bytes(), lan_tx.len() as u64);
    }
}
