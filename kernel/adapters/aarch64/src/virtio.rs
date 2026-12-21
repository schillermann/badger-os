use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use badger_core::{Console, Kernel, Scribe, TaggedConsole};
use badger_dma::CoherentCache;
use badger_virtio::{
    reg, BlockDevice, BoundedBlock, CountedBlock, CountedNetDevice, IpClass, Ipv4Addr, Ipv6Addr,
    LinearOffsetMap, MmioRegisterBus, NetCap, NetCapDevice, NetDenyReason, NetDevice, NetFault,
    NetScope, ReadOnlyBlock, SectorId, VirtioBlkMemory, VirtioBlock, VirtioDeviceKind,
    VirtioMmioTransport, VirtioNet, VirtioNetMemory, ETHERTYPE_IPV4, ETHERTYPE_IPV6, SECTOR_SIZE,
};

use crate::fdt::VirtioBusDevice;
use crate::mmio::MmioRegion;

pub(crate) const KERNEL_VA_OFFSET: u64 = 0xffff_0000_0000_0000;

/// Single-owner static DMA backing slot in `.bss` (guarantees pinned physical addresses).
pub(crate) struct OnceDmaSlot<T> {
    taken: AtomicBool,
    cell: UnsafeCell<T>,
}

// SAFETY: `OnceDmaSlot::take` permits at most one mutable borrow via atomic `swap`.
unsafe impl<T> Sync for OnceDmaSlot<T> {}

impl<T> OnceDmaSlot<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            taken: AtomicBool::new(false),
            cell: UnsafeCell::new(value),
        }
    }

    #[allow(clippy::mut_from_ref)]
    pub(crate) fn take(&self) -> &'static mut T
    where
        T: 'static,
    {
        assert!(
            !self.taken.swap(true, Ordering::AcqRel),
            "OnceDmaSlot already borrowed"
        );
        // SAFETY: Atomic `swap` guarantees exclusive mutable access for the remainder of boot.
        unsafe { &mut *self.cell.get() }
    }
}

static VIRTIO_BLK_MEM: OnceDmaSlot<VirtioBlkMemory> = OnceDmaSlot::new(VirtioBlkMemory::new());
static VIRTIO_NET_MEM: OnceDmaSlot<VirtioNetMemory> = OnceDmaSlot::new(VirtioNetMemory::new());

/// Hardware [`MmioRegisterBus`] adapter targeting a single FDT-discovered VirtIO MMIO slot.
pub(crate) struct Aarch64VirtioBus {
    region: MmioRegion,
}

impl Aarch64VirtioBus {
    /// Code-free primary constructor binding a single higher-half VirtIO MMIO slot `region`.
    pub(crate) const fn new(region: MmioRegion) -> Self {
        Self { region }
    }
}

/// FDT-backed VirtIO MMIO bus probing slots mapped in `TTBR1_EL1`.
#[derive(Clone, Copy)]
pub(crate) struct FdtVirtioBus {
    bus: VirtioBusDevice,
}

impl FdtVirtioBus {
    /// Code-free primary constructor binding the FDT-discovered [`VirtioBusDevice`].
    pub(crate) const fn new(bus: VirtioBusDevice) -> Self {
        Self { bus }
    }

    /// Returns an [`Aarch64VirtioBus`] targeting slot `index`.
    pub(crate) fn slot(self, index: usize) -> Aarch64VirtioBus {
        Aarch64VirtioBus::new(self.bus.slot_region(index))
    }

    /// Scans all FDT-discovered VirtIO MMIO v2 slots for the first device matching `kind`.
    pub(crate) fn find_slot(self, kind: VirtioDeviceKind) -> Option<usize> {
        let mut idx = 0;
        while idx < self.bus.slot_count() {
            let probe = VirtioMmioTransport::new(self.slot(idx));
            if probe.probe_device() == Ok(kind) {
                return Some(idx);
            }
            idx += 1;
        }
        None
    }
}

impl MmioRegisterBus for Aarch64VirtioBus {
    fn read_u32(&self, offset: usize) -> u32 {
        // SAFETY: `MappedApertureMmu` maps the FDT-discovered VirtIO MMIO aperture as
        // `PageAccess::DeviceMmio` in `TTBR1_EL1`, and `MmioRegion` enforces slot bounds.
        unsafe { self.region.read_u32(offset) }
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        // SAFETY: Same `TTBR1_EL1` `DeviceMmio` mapping and bounds-checked slot aperture.
        unsafe { self.region.write_u32(offset, value) }
    }

    fn read_config_u8(&self, config_offset: usize) -> u8 {
        let aligned = (reg::CONFIG_BASE + config_offset) & !3;
        let shift = ((reg::CONFIG_BASE + config_offset) & 3) * 8;
        ((self.read_u32(aligned) >> shift) & 0xff) as u8
    }

    fn read_config_u32(&self, config_offset: usize) -> u32 {
        self.read_u32(reg::CONFIG_BASE + config_offset)
    }
}

fn build_ipv4_eth(src: Ipv4Addr, dst: Ipv4Addr) -> [u8; 60] {
    let mut frame = [0_u8; 60];
    frame[0..6].copy_from_slice(&[0xff; 6]);
    frame[6..12].copy_from_slice(&[0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
    frame[12] = (ETHERTYPE_IPV4 >> 8) as u8;
    frame[13] = ETHERTYPE_IPV4 as u8;
    frame[14] = 0x45;
    frame[17] = 20;
    frame[26..30].copy_from_slice(&src.octets());
    frame[30..34].copy_from_slice(&dst.octets());
    frame
}

fn build_ipv6_eth(src: Ipv6Addr, dst: Ipv6Addr) -> [u8; 60] {
    let mut frame = [0_u8; 60];
    frame[0..6].copy_from_slice(&[0xff; 6]);
    frame[6..12].copy_from_slice(&[0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
    frame[12] = (ETHERTYPE_IPV6 >> 8) as u8;
    frame[13] = ETHERTYPE_IPV6 as u8;
    frame[14] = 0x60;
    frame[22..38].copy_from_slice(&src.octets());
    frame[38..54].copy_from_slice(&dst.octets());
    frame
}

/// Self-contained VirtIO-Blk & VirtIO-Net DMA + 3-tier `NetCap` verification suite.
struct VirtioSelfTest {
    virtio: VirtioBusDevice,
}

impl VirtioSelfTest {
    const fn new(virtio: VirtioBusDevice) -> Self {
        Self { virtio }
    }

    #[inline(never)]
    fn verify(self, console: &mut dyn Console) {
        let bus = FdtVirtioBus::new(self.virtio);
        let translator = LinearOffsetMap::new(KERNEL_VA_OFFSET);

        // 1. Discover and drive real QEMU `virtio-blk-device` over VirtIO MMIO v2 + Split Virtqueue.
        let blk_slot = bus
            .find_slot(VirtioDeviceKind::Block)
            .expect("no VirtIO-Blk MMIO v2 device found on FDT VirtIO bus");
        let blk_driver = VirtioBlock::initialize(
            VirtioMmioTransport::new(bus.slot(blk_slot)),
            VIRTIO_BLK_MEM.take(),
            CoherentCache::new(),
            translator,
        )
        .expect("VirtIO-Blk initialization failed");
        let total_sectors = blk_driver.sector_count();
        assert!(total_sectors >= 16, "VirtIO-Blk disk too small");

        // Exercise BoundedBlock + CountedBlock on the final scratch sector so sectors
        // `0..total_sectors - 1` remain untouched for durable `badger-store::LogStore` persistence.
        let scratch_sector = total_sectors - 1;
        let mut blk = CountedBlock::new(BoundedBlock::new(blk_driver, scratch_sector, 1));
        let mut tx_sector = [0_u8; SECTOR_SIZE];
        tx_sector[..16].copy_from_slice(b"BADGER-VIRTIO-OK");
        tx_sector[504..512].copy_from_slice(&0xbad6_e205_cafe_babe_u64.to_le_bytes());
        blk.write_sector(SectorId::new(0), &tx_sector)
            .expect("VirtIO-Blk scratch sector write failed");
        blk.flush().expect("VirtIO-Blk flush failed");

        let mut rx_sector = [0_u8; SECTOR_SIZE];
        blk.read_sector(SectorId::new(0), &mut rx_sector)
            .expect("VirtIO-Blk scratch sector read failed");
        assert_eq!(rx_sector, tx_sector, "VirtIO-Blk DMA read-back mismatch");
        assert_eq!(blk.writes(), 1);
        assert_eq!(blk.reads(), 1);

        // Verify ReadOnlyBlock confinement prevents writes.
        let mut ro_blk = ReadOnlyBlock::new(blk);
        assert_eq!(
            ro_blk.write_sector(SectorId::new(0), &tx_sector),
            Err(badger_virtio::BlockFault::ReadOnly)
        );

        // 2. Discover and drive real QEMU `virtio-net-device` with 3-tier `NetCap` enforcement.
        let net_slot = bus
            .find_slot(VirtioDeviceKind::Network)
            .expect("no VirtIO-Net MMIO v2 device found on FDT VirtIO bus");
        let raw_nic = VirtioNet::initialize(
            VirtioMmioTransport::new(bus.slot(net_slot)),
            VIRTIO_NET_MEM.take(),
            CoherentCache::new(),
            translator,
        )
        .expect("VirtIO-Net initialization failed");
        let mac = raw_nic.mac_address();

        let lan_frame = build_ipv4_eth(
            Ipv4Addr::new(192, 168, 1, 10),
            Ipv4Addr::new(192, 168, 1, 1),
        );
        let web_frame =
            build_ipv4_eth(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(93, 184, 216, 34));
        let rebind_v6 = build_ipv6_eth(
            Ipv6Addr::from_octets([0x26, 0x06, 0x28, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
            Ipv6Addr::from_octets([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 168, 1, 1]),
        );

        // Tier 1: Offline denies both LAN and Internet.
        let mut offline = NetCapDevice::new(raw_nic, NetCap::offline());
        assert_eq!(
            offline.transmit(&lan_frame),
            Err(NetFault::PolicyDenied(NetDenyReason::OfflineScope))
        );
        assert_eq!(
            offline.transmit(&web_frame),
            Err(NetFault::PolicyDenied(NetDenyReason::OfflineScope))
        );
        let raw_nic = offline.into_inner();

        // Tier 2: LAN-Only transmits private LAN frame via live QEMU VirtIO-Net DMA, blocks public IP.
        let mut lan_only = NetCapDevice::new(raw_nic, NetCap::lan_only());
        lan_only
            .transmit(&lan_frame)
            .expect("LAN-Only NetCap should allow private LAN TX");
        assert_eq!(
            lan_only.transmit(&web_frame),
            Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
                scope: NetScope::LanOnly,
                class: IpClass::PublicInternet,
            }))
        );
        let raw_nic = lan_only.into_inner();

        // Tier 3: Internet-Only transmits public IP frame via live QEMU VirtIO-Net DMA, blocks LAN & ::ffff:192.168.1.1.
        let mut internet_only =
            CountedNetDevice::new(NetCapDevice::new(raw_nic, NetCap::internet_only()));
        internet_only
            .transmit(&web_frame)
            .expect("Internet-Only NetCap should allow public internet TX");
        assert_eq!(
            internet_only.transmit(&lan_frame),
            Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
                scope: NetScope::InternetOnly,
                class: IpClass::PrivateLan,
            }))
        );
        assert_eq!(
            internet_only.transmit(&rebind_v6),
            Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
                scope: NetScope::InternetOnly,
                class: IpClass::PrivateLan,
            }))
        );
        assert_eq!(internet_only.tx_frames(), 1);

        // Quiesce both VirtIO devices cleanly after verification.
        VirtioMmioTransport::new(bus.slot(blk_slot)).reset();
        VirtioMmioTransport::new(bus.slot(net_slot)).reset();

        Scribe::new(TaggedConsole::new(console, "[VIRTIO] ")).inscribe_line(format_args!(
            "Self-test ok: VirtIO-Blk ({total_sectors} sectors R/W) & VirtIO-Net ({mac}) + 3-tier NetCap verified"
        ));
    }
}

/// Post-MMU [`Kernel`] decorator probing live VirtIO MMIO v2 Block & Network devices over real
/// DMA under the final 4-level `W^X` `TTBR1_EL1` page tables and verifying 3-tier `NetCap`.
pub struct VerifiedVirtio<K> {
    virtio: VirtioBusDevice,
    origin: K,
}

impl<K> VerifiedVirtio<K> {
    /// Primary code-free constructor wrapping `origin` with the FDT-discovered `virtio` bus.
    #[must_use]
    pub const fn new(virtio: VirtioBusDevice, origin: K) -> Self {
        Self { virtio, origin }
    }
}

impl<K: Kernel> Kernel for VerifiedVirtio<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let Self { virtio, origin } = self;
        let live = origin.boot(console);
        VirtioSelfTest::new(virtio).verify(console);
        live
    }
}
