#![forbid(unsafe_code)]

use badger_core::{
    AsidSupport, BoardInventory, BootManifest, BootSequence, CapGrantSpec, ChannelRights, Console,
    ContiguousFramePool, DeviceKind, EndpointId, FakePlatform, FrameAddress, FrameSpan,
    HardwareCapabilities, InitFault, IommuSupport, Kernel, OwnedPageSpace, PacSupport,
    ProcessMemoryOp, ProcessMemoryOutcome, ProcessSpace, ProcessTable, RootAuthority,
    RoundRobinSchedule, SafeRootAuthority, Scribe, ServiceLabel, ServiceManifest,
    TableRootAuthority, TaggedConsole, VirtualPage,
};

const BOOT_MANIFEST: &str = r#"
# Badger OS AArch64 declarative boot manifest
[service]
name = "pl011-uart"
role = "mmio-driver"
entry = 0x400000
stack = 0x501000
cpu_budget_us = 2000
cpu_period_us = 10000
ram_pages = 8
cap_quota = 8
grant = "mmio:pl011:0"
grant = "irq:pl011:0"
grant = "channel:1:rw"

[service]
name = "ipc-server"
role = "application"
entry = 0x400000
stack = 0x501000
cpu_budget_us = 2000
cpu_period_us = 10000
ram_pages = 8
cap_quota = 8
grant = "channel:2:rw"
grant = "timer:read:1000"

[service]
name = "ipc-client"
role = "pure-app"
entry = 0x400000
stack = 0x501000
cpu_budget_us = 1000
cpu_period_us = 10000
ram_pages = 4
cap_quota = 4
grant = "channel:2:send"
"#;

/// Boot-time [`Kernel`] decorator verifying `init` / [`RootAuthority`] declarative manifest
/// parsing, dynamic FDT peripheral resolution, least-privilege `CapTable` grants, and post-boot
/// authority sealing against the live QEMU/board [`BoardInventory`].
pub struct VerifiedInit<K> {
    inventory: BoardInventory,
    origin: K,
}

impl<K> VerifiedInit<K> {
    /// Primary code-free constructor binding live FDT `inventory` and `origin`.
    #[must_use]
    pub const fn new(inventory: BoardInventory, origin: K) -> Self {
        Self { inventory, origin }
    }

    #[inline(never)]
    fn verify_root_authority(inventory: BoardInventory, console: &mut dyn Console) {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let bundle = BootManifest::<4>::parse(BOOT_MANIFEST)
            .expect("boot manifest failed declarative validation");
        assert_eq!(bundle.len(), 3);

        let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4300_0000).expect("aligned probe frame"),
            32,
        ));
        let pages = OwnedPageSpace::<ContiguousFramePool<1>, 32>::new(pool);
        let mut processes = ProcessTable::<
            RoundRobinSchedule<8>,
            OwnedPageSpace<ContiguousFramePool<1>, 32>,
            8,
            16,
        >::new(RoundRobinSchedule::<8>::new(), pages);
        let mut platform = FakePlatform::<8, 64>::new("aarch64-init-probe", "EL1", caps);

        let authority = SafeRootAuthority::new(4, TableRootAuthority::<4>::new(inventory, caps));
        let mut launcher = BootSequence::new(authority);
        let receipts = launcher
            .launch(&bundle, &mut processes, &mut platform)
            .expect("root authority failed to launch boot manifest");
        assert_eq!(receipts.len(), 3);

        let uart_receipt = receipts
            .find(ServiceLabel::new("pl011-uart").expect("valid label"))
            .expect("missing pl011-uart receipt");
        let mmio_slot = uart_receipt
            .slot_for(CapGrantSpec::DeviceMmio {
                kind: DeviceKind::Pl011Uart,
                index: 0,
            })
            .expect("missing FDT-resolved PL011 MmioCap slot");
        let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).expect("aligned mmio vpage");
        let mapped = processes
            .apply_memory(
                uart_receipt.domain(),
                ProcessMemoryOp::MapMmio {
                    slot: mmio_slot,
                    frame_offset: 0,
                    vpage: mmio_vpage,
                },
                &mut platform,
            )
            .expect("pl011-uart failed to map FDT-resolved MMIO");
        assert!(matches!(mapped, ProcessMemoryOutcome::Mapped(_)));

        let client_receipt = receipts
            .find(ServiceLabel::new("ipc-client").expect("valid label"))
            .expect("missing ipc-client receipt");
        assert!(client_receipt
            .slot_for(CapGrantSpec::Channel {
                endpoint: EndpointId::new(2),
                rights: ChannelRights::SendOnly,
            })
            .is_some());

        // Seal authority after boot completes and prove post-boot lockdown.
        let authority = launcher.inner_mut();
        authority.seal();
        let extra = ServiceManifest::parse(
            r#"
            [service]
            name = "post-boot-rogue"
            role = "pure-app"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            "#,
        )
        .expect("valid manifest");
        assert_eq!(
            authority.admit(&extra, &mut processes, &mut platform),
            Err(InitFault::AuthoritySealed)
        );

        Scribe::new(TaggedConsole::new(console, "[INIT ] ")).println(
            "Root Capability Authority verified (3 services from declarative manifest, sealed)",
        );
    }
}

impl<K: Kernel> Kernel for VerifiedInit<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        Self::verify_root_authority(self.inventory, console);
        self.origin.boot(console)
    }
}
