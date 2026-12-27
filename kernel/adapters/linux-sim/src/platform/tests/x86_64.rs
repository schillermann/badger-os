use super::super::*;
use badger_core::{
    CpuQuota, FakeConsole, FrameSpan, ProcessBlueprint, ProcessMemoryOp, ProcessQuota, ProcessSpec,
    RamQuota, SafeProcessSpace, SandboxProfile,
};

#[test]
fn x86_64_adapter_runs_unmodified_badger_core_microkernel_with_pcid_iommu_and_uefi_esp() {
    use badger_abi::WireFrame;
    use badger_core::{
        AsidCompensatedPlatform, CounterFrequency, DmaAccess, DmaStreamId, DriverAdmissionPolicy,
        HardwareSubstrate, IoVirtualPage, IommuMapping, Kernel, Microkernel, PageAccess, Platform,
        TaskBootstrap, TlbDiscipline,
    };
    use badger_x86_64::{
        ApicIrqChip, ApicTimer, AuditedX86Iommu, AuditedX86Platform, BootableUefiDisk,
        CanonicalContextBank, CountedContextBank, CountedIrqChip, CountedMmu, EspImageSource,
        FakeMmioBus, FakeTlbFence, FakeTsc, FakeX86CpuControl, IommuEnforcedPlatform, IommuVendor,
        MonotonicTsc, RingTrapQueue, SafeApicIrqChip, SafeX86Mmu, VendorTaggedIommu,
        X86ContextBank, X86Iommu, X86Mmu, X86PageTable, X86SyscallAbi, X86TrapFrame, X86TrapVector,
        X86_64Cpu, X86_64Platform,
    };

    let mut page_table_pool = [X86PageTable::empty(); 16];
    let mmu = CountedMmu::new(SafeX86Mmu::new(X86Mmu::<FakeTlbFence, 8>::new(
        FakeTlbFence::new(),
        0x0010_0000,
        &mut page_table_pool,
    )));
    let mut apic = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
    apic.initialize();
    let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
    let freq = CounterFrequency::new(1_000_000).unwrap();
    let timer = ApicTimer::new(
        FakeMmioBus::<256>::new(),
        MonotonicTsc::new(FakeTsc::new(0), 0),
        freq,
        0,
    );
    let contexts = CountedContextBank::new(CanonicalContextBank::new(X86ContextBank::<16>::new()));
    let substrate = HardwareSubstrate::with_contexts(mmu, irq_chip, timer, contexts);
    let iommu = AuditedX86Iommu::<_, 16>::new(VendorTaggedIommu::new(
        X86Iommu::<32>::new(),
        IommuVendor::IntelVtd,
    ));
    let cpu = X86_64Cpu::classic_pc_vtd(FakeX86CpuControl::new());

    let mut traps = RingTrapQueue::<16>::new();
    let dom = DomainId::new(2);
    let wire = WireFrame::from_raw([10, 20, 30, 40, 50, 60], 0, 0);
    let mut trap_frame = X86TrapFrame::user_initial(0x0040_0000, 0x0080_0000);
    trap_frame.rdi = wire.words()[0];
    trap_frame.rsi = wire.words()[1];
    trap_frame.rdx = wire.words()[2];
    trap_frame.r8 = wire.words()[3];
    trap_frame.r9 = wire.words()[4];
    trap_frame.r10 = wire.words()[5];
    trap_frame.rax = wire.control_reg();
    trap_frame.r12 = wire.slots_reg();
    let syscall_event = X86TrapVector::Syscall.to_kernel_event(&trap_frame);
    assert!(traps.push(syscall_event));

    let mut raw_platform = X86_64Platform::new(cpu, traps, substrate, iommu);
    let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
    let mut audited_platform = AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
    let mut platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);
    assert_eq!(
        platform.capabilities().tlb_discipline(),
        TlbDiscipline::HardwareTagged
    );
    assert_eq!(
        platform.capabilities().bus_master_policy(),
        DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
    );

    // Exercise 4-level W^X paging + PCID + Ring-3 spawn + Intel VT-d IOMMU intents.
    let page = VirtualPage::from_aligned(0x0040_0000).unwrap();
    let frame = FrameAddress::from_aligned(0x0020_0000).unwrap();
    platform
        .apply(KernelIntent::SpawnTask(
            TaskBootstrap::new(dom, 0x0040_0000, 0x0080_0000, 99).unwrap(),
        ))
        .unwrap();
    platform.apply(KernelIntent::ActivateDomain(dom)).unwrap();
    platform
        .apply(KernelIntent::MapPage {
            domain: dom,
            page,
            frame,
            access: PageAccess::ReadExecute,
        })
        .unwrap();

    let stream = DmaStreamId::new(0x0010);
    let iova = IoVirtualPage::from_aligned(0x2000_0000).unwrap();
    platform
        .apply(KernelIntent::MapIommu(IommuMapping::new(
            stream,
            iova,
            frame,
            DmaAccess::DeviceReadWrite,
        )))
        .unwrap();
    platform
        .apply(KernelIntent::PurgeIommuStream(stream))
        .unwrap();

    // Boot unmodified badger-core Microkernel on the x86_64 Platform!
    let mut console = FakeConsole::<512>::new();
    let _live = Microkernel::new(platform).boot(&mut console);
    let boot_log = console.text().unwrap();
    assert!(boot_log.contains("[x86_64] Architecture: x86_64 Long Mode"));
    assert!(boot_log.contains("Intel VT-d (DMAR)"));

    // Verify ABI round-trip matches WireFrame bit-for-bit.
    assert_eq!(
        X86SyscallAbi::from_frame(&trap_frame).to_payload().words(),
        wire.words()
    );

    // Verify UEFI MBR-partitioned FAT32 ESP image generation for Classic PC / VirtualBox boot.
    let esp = BootableUefiDisk::compact(b"MZ\x90\x00BADGER-X86_64");
    let mut img = vec![0u8; esp.image_bytes()];
    let written = esp.write_into(&mut img).unwrap();
    assert_eq!(written, img.len());
}

/// Shared deterministic ACPI table synthesizer populating `FakeAcpiMemory` with valid
/// checksummed `RSDP v2`, `XSDT`, `MADT`, and `DMAR` tables for `x86_64` host tests.
struct FakeAcpiRom {
    memory: badger_x86_64::FakeAcpiMemory<4096>,
}

impl FakeAcpiRom {
    const fn new(base_phys: u64) -> Self {
        Self {
            memory: badger_x86_64::FakeAcpiMemory::new(base_phys),
        }
    }

    const fn memory(&self) -> &badger_x86_64::FakeAcpiMemory<4096> {
        &self.memory
    }

    fn write_rsdp(&mut self, phys: u64, xsdt_phys: u64) {
        use badger_x86_64::{AcpiChecksum, RSDP_SIGNATURE, RSDP_V1_LEN, RSDP_V2_LEN};
        let mut raw = [0u8; RSDP_V2_LEN];
        raw[0..8].copy_from_slice(&RSDP_SIGNATURE);
        raw[9..15].copy_from_slice(b"BADGER");
        raw[15] = 2;
        raw[8] = AcpiChecksum::of_bytes(&raw[..RSDP_V1_LEN]).complement();
        raw[20..24].copy_from_slice(&(RSDP_V2_LEN as u32).to_le_bytes());
        raw[24..32].copy_from_slice(&xsdt_phys.to_le_bytes());
        raw[32] = AcpiChecksum::of_bytes(&raw).complement();
        self.memory.write_bytes(phys, &raw).unwrap();
    }

    fn write_sdt(&mut self, phys: u64, sig: [u8; 4], rev: u8, body: &[u8]) {
        use badger_x86_64::{AcpiChecksum, SDT_HEADER_LEN};
        let total = SDT_HEADER_LEN + body.len();
        let mut hdr = [0u8; SDT_HEADER_LEN];
        hdr[0..4].copy_from_slice(&sig);
        hdr[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        hdr[8] = rev;
        hdr[10..16].copy_from_slice(b"BADGER");
        let h_sum = AcpiChecksum::of_bytes(&hdr).complement();
        let b_sum = AcpiChecksum::of_bytes(body).complement();
        hdr[9] = h_sum.wrapping_add(b_sum);
        self.memory.write_bytes(phys, &hdr).unwrap();
        self.memory
            .write_bytes(phys + SDT_HEADER_LEN as u64, body)
            .unwrap();
    }
}

#[test]
fn x86_64_uefi_acpi_discovery_boots_microkernel_and_renders_gop_desktop_snapshot() {
    use badger_abi::TaskStatus;
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopTheme, Framebuffer, IntentOverlay,
        NavFocus, Rect, SearchVisibility, SliceFramebuffer, StatusTelemetry, ThemeMode,
    };
    use badger_core::{
        AsidCompensatedPlatform, CounterFrequency, DriverAdmissionPolicy, HardwareSubstrate,
        Kernel, Microkernel, Platform, TlbDiscipline,
    };
    use badger_intent::{IntentLookup, Intents};
    use badger_workspace::{TaskKind, Workspace};
    use badger_x86_64::{
        AcpiAuditEvent, AcpiDiscovery, AcpiTables, ApicIrqChip, ApicTimer, AuditedAcpi,
        AuditedX86Platform, BgrSwizzledFramebuffer, BoundedAcpiMemory, ChecksumVerifiedAcpi,
        ClippedGopFramebuffer, CountedGopFramebuffer, CountedIrqChip, FakeMmioBus, FakeTlbFence,
        FakeTsc, FakeX86CpuControl, GopFramebuffer, GopPixelFormat, GopSnapshotHash,
        IoApicDescriptor, IommuEnforcedPlatform, IommuUnit, IommuVendor, MonotonicTsc,
        RingTrapQueue, SafeApicIrqChip, SafeX86Mmu, UefiBoot, UefiFramebuffer, UefiMemoryKind,
        UefiMemoryRegion, VendorTaggedIommu, X86ContextBank, X86Iommu, X86Mmu, X86PageTable,
        X86_64Cpu, X86_64Platform, DMAR_SIGNATURE, MADT_SIGNATURE, XSDT_SIGNATURE,
    };

    // 1. Synthesize real checksummed RSDP v2 -> XSDT -> MADT + DMAR tables in FakeAcpiRom.
    let acpi_base = 0x000E_0000u64;
    let rsdp_phys = acpi_base;
    let xsdt_phys = acpi_base + 0x100;
    let madt_phys = acpi_base + 0x200;
    let dmar_phys = acpi_base + 0x400;

    let mut fw = FakeAcpiRom::new(acpi_base);
    fw.write_rsdp(rsdp_phys, xsdt_phys);

    let mut xsdt_entries = [0u8; 16];
    xsdt_entries[0..8].copy_from_slice(&madt_phys.to_le_bytes());
    xsdt_entries[8..16].copy_from_slice(&dmar_phys.to_le_bytes());
    fw.write_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_entries);

    // MADT: LAPIC 0xFEE0_0000, 4 enabled CPUs, I/O APIC 0xFEC0_0000 (GSI 0), ISA IRQ0 -> GSI2.
    let mut madt = [0u8; 8 + 4 * 8 + 12 + 10];
    madt[0..4].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
    madt[4..8].copy_from_slice(&1u32.to_le_bytes());
    for cpu in 0..4usize {
        let off = 8 + cpu * 8;
        madt[off] = 0; // Processor Local APIC
        madt[off + 1] = 8;
        madt[off + 2] = cpu as u8;
        madt[off + 3] = cpu as u8;
        madt[off + 4..off + 8].copy_from_slice(&1u32.to_le_bytes());
    }
    let ioapic_off = 8 + 4 * 8;
    madt[ioapic_off] = 1; // I/O APIC
    madt[ioapic_off + 1] = 12;
    madt[ioapic_off + 2] = 0;
    madt[ioapic_off + 4..ioapic_off + 8].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
    madt[ioapic_off + 8..ioapic_off + 12].copy_from_slice(&0u32.to_le_bytes());
    let ov_off = ioapic_off + 12;
    madt[ov_off] = 2; // Interrupt Source Override
    madt[ov_off + 1] = 10;
    madt[ov_off + 2] = 0; // ISA bus
    madt[ov_off + 3] = 0; // IRQ 0 (PIT)
    madt[ov_off + 4..ov_off + 8].copy_from_slice(&2u32.to_le_bytes()); // GSI 2
    madt[ov_off + 8..ov_off + 10].copy_from_slice(&0b0101u16.to_le_bytes());
    fw.write_sdt(madt_phys, MADT_SIGNATURE, 4, &madt);

    // DMAR: Intel VT-d DRHD at 0xFED9_0000 (PCI segment 0).
    let mut dmar = [0u8; 12 + 16];
    dmar[0] = 38;
    dmar[12..14].copy_from_slice(&0u16.to_le_bytes());
    dmar[14..16].copy_from_slice(&16u16.to_le_bytes());
    dmar[18..20].copy_from_slice(&0u16.to_le_bytes());
    dmar[20..28].copy_from_slice(&0xFED9_0000u64.to_le_bytes());
    fw.write_sdt(dmar_phys, DMAR_SIGNATURE, 1, &dmar);

    // 2. Build UEFI handoff descriptor with non-trivial GOP row stride (352 > 320).
    let gop_info =
        UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Bgrx8888);
    let boot_info =
        UefiBoot::<4>::new(rsdp_phys, Some(gop_info)).with_region(UefiMemoryRegion::new(
            FrameAddress::from_aligned(0x0010_0000).unwrap(),
            512,
            UefiMemoryKind::ConventionalRam,
        ));

    // 3. Discover AcpiBoardTopology through Bounded + ChecksumVerified + Audited decorators.
    let bounded = BoundedAcpiMemory::new(fw.memory(), acpi_base, acpi_base + 4096);
    let verified = ChecksumVerifiedAcpi::new(AcpiTables::new(&bounded), &bounded);
    let mut audited = AuditedAcpi::<_, 4>::new(verified);
    let topology = audited.discover(boot_info.rsdp_phys()).unwrap();

    assert_eq!(topology.local_apic_phys(), 0xFEE0_0000);
    assert_eq!(topology.processor_count(), 4);
    assert_eq!(
        topology.primary_io_apic(),
        Some(IoApicDescriptor::new(0, 0xFEC0_0000, 0))
    );
    assert_eq!(topology.resolve_isa_gsi(0), 2);
    assert_eq!(
        topology.primary_iommu(),
        Some(IommuUnit::new(IommuVendor::IntelVtd, 0xFED9_0000, 0))
    );
    assert_eq!(
        audited.event(0),
        Some(AcpiAuditEvent::Discovered {
            rsdp_phys,
            local_apic_phys: 0xFEE0_0000,
            io_apic_count: 1,
            iommu_count: 1,
        })
    );

    // 4. Initialize X86_64Platform from AcpiBoardTopology and boot unmodified Microkernel.
    let mut page_table_pool = [X86PageTable::empty(); 16];
    let mmu = SafeX86Mmu::new(X86Mmu::<FakeTlbFence, 8>::new(
        FakeTlbFence::new(),
        0x0010_0000,
        &mut page_table_pool,
    ));
    let mut apic = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
    apic.initialize();
    let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
    let timer = ApicTimer::new(
        FakeMmioBus::<256>::new(),
        MonotonicTsc::new(FakeTsc::new(0), 0),
        CounterFrequency::new(1_000_000).unwrap(),
        0,
    );
    let substrate =
        HardwareSubstrate::with_contexts(mmu, irq_chip, timer, X86ContextBank::<16>::new());
    let iommu = VendorTaggedIommu::new(
        X86Iommu::<32>::new(),
        topology.iommu_vendor().expect("DMAR IOMMU vendor"),
    );
    let cpu = X86_64Cpu::from_acpi_topology(FakeX86CpuControl::new(), 12, &topology);
    let mut raw_platform = X86_64Platform::new(cpu, RingTrapQueue::<16>::new(), substrate, iommu);
    let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
    let mut audited_platform = AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
    let platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);
    assert_eq!(
        platform.capabilities().tlb_discipline(),
        TlbDiscipline::HardwareTagged
    );
    assert_eq!(
        platform.capabilities().bus_master_policy(),
        DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
    );

    let mut console = FakeConsole::<512>::new();
    let _live = Microkernel::new(platform).boot(&mut console);
    let log = console.text().unwrap();
    assert!(log.contains("[x86_64] Architecture: x86_64 Long Mode"));
    assert!(log.contains("Intel VT-d (DMAR)"));

    // 5. Render a complete DesktopScene (badger-workspace + badger-intent + badger-compositor)
    //    through the UEFI GOP framebuffer adapter + decorators and verify pixel snapshots.
    let mut workspace = Workspace::new();
    workspace
        .open_task(
            TaskKind::Spreadsheet,
            "Budget 2026",
            "Offline",
            TaskStatus::Idle,
            true,
        )
        .unwrap();
    workspace
        .open_task(
            TaskKind::BackgroundJob,
            "Backup Sync",
            "Step 3/5",
            TaskStatus::InProgress { done: 3, total: 5 },
            false,
        )
        .unwrap();
    let engine = Intents::new();
    let proposals = engine.resolve("neue tabelle");
    let scene = DesktopScene::new(
        &workspace,
        IntentOverlay::new(proposals, "neue tabelle", SearchVisibility::Open, 0),
        Chrome::basic(
            NavFocus::Typing,
            StatusTelemetry::new("10:15", "UEFI GOP", true, 92),
        ),
        DesktopTheme::for_mode(ThemeMode::Light),
        None,
    );
    let compositor = DesktopCompositor::new();

    // Reference tight-stride SliceFramebuffer render.
    let mut ref_pixels = vec![0u32; 320 * 200];
    let mut ref_fb = SliceFramebuffer::new(&mut ref_pixels, 320, 200).unwrap();
    compositor.render(&scene, &mut ref_fb);
    let ref_hash = GopSnapshotHash::of_framebuffer(&ref_fb);

    // Strided UEFI GOP Bgrx8888 render with sentinel padding + Clipped + Counted decorators.
    let sentinel = 0xCAFE_BABEu32;
    let mut bgrx_pixels = vec![sentinel; 352 * 200];
    let mut raw_gop =
        GopFramebuffer::new(boot_info.framebuffer().unwrap(), &mut bgrx_pixels).unwrap();
    let (pixels_written, rects_filled) = {
        let mut clipped = ClippedGopFramebuffer::new(
            &mut raw_gop as &mut dyn badger_compositor::Framebuffer,
            Rect::new(0, 0, 320, 200),
        );
        let mut counted =
            CountedGopFramebuffer::new(&mut clipped as &mut dyn badger_compositor::Framebuffer);
        compositor.render(&scene, &mut counted);
        (counted.pixels_written(), counted.rects_filled())
    };
    assert!(pixels_written > 0 || rects_filled > 0);
    assert_eq!(raw_gop.snapshot_hash(), ref_hash);
    // Verify stride padding columns [320..352) were never corrupted.
    for y in 0..200usize {
        for pad_x in 320..352usize {
            assert_eq!(raw_gop.pixels()[y * 352 + pad_x], sentinel);
        }
    }

    // UEFI GOP Rgbx8888 render through BgrSwizzledFramebuffer produces identical logical snapshot.
    let rgbx_info =
        UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Rgbx8888);
    let mut rgbx_pixels = vec![0u32; 352 * 200];
    let mut swizzled =
        BgrSwizzledFramebuffer::new(GopFramebuffer::new(rgbx_info, &mut rgbx_pixels).unwrap());
    compositor.render(&scene, &mut swizzled);
    assert_eq!(GopSnapshotHash::of_framebuffer(&swizzled), ref_hash);
    // Logical pixel equals reference, while raw hardware word is R↔B swizzled.
    let sample = ref_fb.get_pixel(10, 10);
    assert_eq!(swizzled.get_pixel(10, 10), sample);
    assert_eq!(
        swizzled.inner().get_pixel(10, 10).raw(),
        badger_x86_64::SwizzledColor::new(sample).swapped().raw()
    );
}

#[test]
fn x86_64_full_uefi_boot_chain_from_firmware_exit_boot_services_to_gop_desktop_snapshot() {
    use badger_abi::TaskStatus;
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopTheme, IntentOverlay, NavFocus, Rect,
        SearchVisibility, SliceFramebuffer, StatusTelemetry, ThemeMode,
    };
    use badger_core::{
        AsidCompensatedPlatform, CounterFrequency, DriverAdmissionPolicy, HardwareSubstrate,
        Kernel, Microkernel, Platform, TlbDiscipline,
    };
    use badger_intent::{IntentLookup, Intents};
    use badger_workspace::{TaskKind, Workspace};
    use badger_x86_64::{
        AcpiDiscovery, AcpiTables, ApicIrqChip, ApicTimer, AuditedAcpi, AuditedUefiBoot,
        AuditedX86Platform, BootServicesState, BoundedAcpiMemory, ChecksumVerifiedAcpi,
        ClippedGopFramebuffer, CountedGopFramebuffer, CountedIrqChip, ExitBootServicesStatus,
        FakeMmioBus, FakeTlbFence, FakeTsc, FakeUefiFirmware, FakeX86CpuControl, GopFramebuffer,
        GopModeDescriptor, GopModeList, GopPixelFormat, GopSnapshotHash, IommuEnforcedPlatform,
        IommuUnit, IommuVendor, MonotonicTsc, PreferredResolutionGop, RawUefiMemoryDescriptor,
        RingTrapQueue, SafeApicIrqChip, SafeX86Mmu, UefiBoot, UefiBootAuditEvent, UefiBootSequence,
        UefiBootStage, UefiFirmware, UefiFramebuffer, UefiMapKey, UefiMemoryKind, UefiMemoryMap,
        UefiMemoryType, ValidatedAcpiHandoff, VendorTaggedIommu, X86ContextBank, X86Iommu, X86Mmu,
        X86PageTable, X86_64Cpu, X86_64Platform, DMAR_SIGNATURE, MADT_SIGNATURE, XSDT_SIGNATURE,
    };

    // 1. Synthesize RSDP v2 -> XSDT -> MADT (2 CPUs + I/O APIC) + DMAR (Intel VT-d).
    let acpi_base = 0x000E_0000u64;
    let rsdp_phys = acpi_base;
    let xsdt_phys = acpi_base + 0x100;
    let madt_phys = acpi_base + 0x200;
    let dmar_phys = acpi_base + 0x400;

    let mut rom = FakeAcpiRom::new(acpi_base);
    rom.write_rsdp(rsdp_phys, xsdt_phys);
    let mut xsdt_entries = [0u8; 16];
    xsdt_entries[0..8].copy_from_slice(&madt_phys.to_le_bytes());
    xsdt_entries[8..16].copy_from_slice(&dmar_phys.to_le_bytes());
    rom.write_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_entries);

    let mut madt = [0u8; 8 + 2 * 8 + 12];
    madt[0..4].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
    madt[4..8].copy_from_slice(&1u32.to_le_bytes());
    for cpu in 0..2usize {
        let off = 8 + cpu * 8;
        madt[off] = 0;
        madt[off + 1] = 8;
        madt[off + 2] = cpu as u8;
        madt[off + 3] = cpu as u8;
        madt[off + 4..off + 8].copy_from_slice(&1u32.to_le_bytes());
    }
    let ioapic_off = 8 + 2 * 8;
    madt[ioapic_off] = 1;
    madt[ioapic_off + 1] = 12;
    madt[ioapic_off + 4..ioapic_off + 8].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
    rom.write_sdt(madt_phys, MADT_SIGNATURE, 4, &madt);

    let mut dmar = [0u8; 12 + 16];
    dmar[0] = 38;
    dmar[14..16].copy_from_slice(&16u16.to_le_bytes());
    dmar[20..28].copy_from_slice(&0xFED9_0000u64.to_le_bytes());
    rom.write_sdt(dmar_phys, DMAR_SIGNATURE, 1, &dmar);

    // 2. Configure FakeUefiFirmware with multiple GOP modes, UEFI memory map & 2 stale MapKey retries.
    let gop_modes = GopModeList::empty()
        .with_mode(GopModeDescriptor::new(
            0,
            UefiFramebuffer::with_format(0xE000_0000, 640, 480, 640, GopPixelFormat::Rgbx8888),
        ))
        .with_mode(GopModeDescriptor::new(
            1,
            UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Rgbx8888),
        ))
        .with_mode(GopModeDescriptor::new(
            2,
            UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Bgrx8888),
        ));

    let mem_map = UefiMemoryMap::empty(UefiMapKey::new(100))
        .with_descriptor(RawUefiMemoryDescriptor::new(
            UefiMemoryType::ConventionalMemory,
            0x0010_0000,
            512,
            0,
        ))
        .with_descriptor(RawUefiMemoryDescriptor::new(
            UefiMemoryType::BootServicesData,
            0x0040_0000,
            128,
            0,
        ))
        .with_descriptor(RawUefiMemoryDescriptor::new(
            UefiMemoryType::AcpiReclaimMemory,
            acpi_base,
            4,
            0,
        ))
        .with_descriptor(RawUefiMemoryDescriptor::new(
            UefiMemoryType::MemoryMappedIo,
            0xFEE0_0000,
            1,
            0,
        ));

    let mut fk_fw = FakeUefiFirmware::new(rsdp_phys, gop_modes, mem_map).with_stale_exits(2);
    let bounded_acpi = BoundedAcpiMemory::new(rom.memory(), acpi_base, acpi_base + 4096);

    // 3. Compose PreferredResolutionGop -> ValidatedAcpiHandoff -> AuditedUefiBoot -> UefiBootStage flat (`R15`).
    let (boot_info, event_4, event_8) = {
        let mut preferred =
            PreferredResolutionGop::new(&mut fk_fw as &mut dyn UefiFirmware, 320, 200);
        let mut validated =
            ValidatedAcpiHandoff::new(&mut preferred as &mut dyn UefiFirmware, &bounded_acpi);
        let mut audited = AuditedUefiBoot::<_, 16>::new(&mut validated as &mut dyn UefiFirmware);
        let mut loader = UefiBootStage::desktop(&mut audited as &mut dyn UefiFirmware);
        let info: UefiBoot<16> = loader.prepare_handoff().unwrap();
        (info, audited.event(4), audited.event(8))
    };

    // Verify loader selected the 320x200 Bgrx8888 mode, normalized memory, and retried ExitBootServices.
    let fb_info = boot_info.framebuffer().expect("desktop GOP handoff");
    assert_eq!(fb_info.width(), 320);
    assert_eq!(fb_info.height(), 200);
    assert_eq!(fb_info.stride_pixels(), 352);
    assert_eq!(fb_info.format(), GopPixelFormat::Bgrx8888);
    assert_eq!(boot_info.conventional_pages(), 640);
    assert_eq!(boot_info.pages_of_kind(UefiMemoryKind::AcpiTable), 4);
    assert_eq!(boot_info.pages_of_kind(UefiMemoryKind::Reserved), 1);

    assert_eq!(fk_fw.state(), BootServicesState::Exited);
    assert_eq!(fk_fw.exit_attempts(), 3);
    assert_eq!(
        event_4,
        Some(UefiBootAuditEvent::ExitBootServicesAttempt {
            map_key: 100,
            status: ExitBootServicesStatus::StaleMapKey,
        })
    );
    assert_eq!(
        event_8,
        Some(UefiBootAuditEvent::ExitBootServicesAttempt {
            map_key: 102,
            status: ExitBootServicesStatus::Exited,
        })
    );

    // Verify ADR-005 headless loader produces graphics-free handoff.
    let headless_fw = FakeUefiFirmware::from_parts(Some(rsdp_phys), None, Some(mem_map), 10, 0);
    let headless_info: UefiBoot<16> =
        UefiBootStage::headless(ValidatedAcpiHandoff::new(headless_fw, &bounded_acpi))
            .prepare_handoff()
            .unwrap();
    assert_eq!(headless_info.framebuffer(), None);

    // 4. UefiBoot -> AcpiBoardTopology -> X86_64Platform -> unmodified Microkernel.
    let verified_acpi = ChecksumVerifiedAcpi::new(AcpiTables::new(&bounded_acpi), &bounded_acpi);
    let mut audited_acpi = AuditedAcpi::<_, 4>::new(verified_acpi);
    let topology = audited_acpi.discover(boot_info.rsdp_phys()).unwrap();
    assert_eq!(topology.processor_count(), 2);
    assert_eq!(
        topology.primary_iommu(),
        Some(IommuUnit::new(IommuVendor::IntelVtd, 0xFED9_0000, 0))
    );

    let mut page_table_pool = [X86PageTable::empty(); 16];
    let mmu = SafeX86Mmu::new(X86Mmu::<FakeTlbFence, 8>::new(
        FakeTlbFence::new(),
        0x0010_0000,
        &mut page_table_pool,
    ));
    let mut apic = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
    apic.initialize();
    let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
    let timer = ApicTimer::new(
        FakeMmioBus::<256>::new(),
        MonotonicTsc::new(FakeTsc::new(0), 0),
        CounterFrequency::new(1_000_000).unwrap(),
        0,
    );
    let substrate =
        HardwareSubstrate::with_contexts(mmu, irq_chip, timer, X86ContextBank::<16>::new());
    let iommu = VendorTaggedIommu::new(
        X86Iommu::<32>::new(),
        topology.iommu_vendor().expect("Intel VT-d vendor"),
    );
    let cpu = X86_64Cpu::from_acpi_topology(FakeX86CpuControl::new(), 12, &topology);
    let mut raw_platform = X86_64Platform::new(cpu, RingTrapQueue::<16>::new(), substrate, iommu);
    let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
    let mut audited_platform = AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
    let platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);
    assert_eq!(
        platform.capabilities().tlb_discipline(),
        TlbDiscipline::HardwareTagged
    );
    assert_eq!(
        platform.capabilities().bus_master_policy(),
        DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
    );

    let mut console = FakeConsole::<512>::new();
    let _live = Microkernel::new(platform).boot(&mut console);
    let boot_log = console.text().unwrap();
    assert!(boot_log.contains("[x86_64] Architecture: x86_64 Long Mode"));
    assert!(boot_log.contains("Intel VT-d (DMAR)"));

    // 5. Render full DesktopScene through GopFramebuffer and assert pixel snapshot equality.
    let mut workspace = Workspace::new();
    workspace
        .open_task(
            TaskKind::Note,
            "UEFI Boot Verified",
            "Offline",
            TaskStatus::Done,
            true,
        )
        .unwrap();
    let proposals = Intents::new().resolve("neue tabelle");
    let scene = DesktopScene::new(
        &workspace,
        IntentOverlay::new(proposals, "neue tabelle", SearchVisibility::Open, 0),
        Chrome::basic(
            NavFocus::Typing,
            StatusTelemetry::new("10:30", "UEFI PE32+", false, 100),
        ),
        DesktopTheme::for_mode(ThemeMode::Light),
        None,
    );
    let compositor = DesktopCompositor::new();

    let mut ref_pixels = vec![0u32; 320 * 200];
    let mut ref_fb = SliceFramebuffer::new(&mut ref_pixels, 320, 200).unwrap();
    compositor.render(&scene, &mut ref_fb);
    let expected_hash = GopSnapshotHash::of_framebuffer(&ref_fb);

    let sentinel = 0xDEAD_BEEFu32;
    let mut gop_pixels = vec![sentinel; 352 * 200];
    let mut raw_gop = GopFramebuffer::new(fb_info, &mut gop_pixels).unwrap();
    {
        let mut clipped = ClippedGopFramebuffer::new(
            &mut raw_gop as &mut dyn badger_compositor::Framebuffer,
            Rect::new(0, 0, 320, 200),
        );
        let mut counted =
            CountedGopFramebuffer::new(&mut clipped as &mut dyn badger_compositor::Framebuffer);
        compositor.render(&scene, &mut counted);
    }
    assert_eq!(raw_gop.snapshot_hash(), expected_hash);
    for y in 0..200usize {
        for pad_x in 320..352usize {
            assert_eq!(raw_gop.pixels()[y * 352 + pad_x], sentinel);
        }
    }
}

#[test]
fn linux_sim_x86_double_buffered_intent_typing_eliminates_frontbuffer_flicker() {
    use core::cell::{Cell, RefCell};

    use badger_compositor::{
        Color, Framebuffer, InputEvent, KeyCap, KeyCode, KeyStroke, Modifiers, Rect,
        SliceFramebuffer, StatusTelemetry,
    };
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountName, AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop,
        MountedDesktop, ScreenSize, WelcomeNote,
    };
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
    use badger_x86_64::{
        DoubleBufferedFramebuffer, GopFramebuffer, GopPixelFormat, GopSnapshotHash, UefiFramebuffer,
    };

    /// Test-only write-counting [`Framebuffer`] decorator avoiding any `inner()` getter on
    /// [`DoubleBufferedFramebuffer`].
    struct SpyFront<'a, F> {
        origin: F,
        writes: &'a Cell<u64>,
    }

    impl<'a, F> SpyFront<'a, F> {
        const fn new(origin: F, writes: &'a Cell<u64>) -> Self {
            Self { origin, writes }
        }
    }

    impl<F: Framebuffer> Framebuffer for SpyFront<'_, F> {
        fn width(&self) -> u32 {
            self.origin.width()
        }

        fn height(&self) -> u32 {
            self.origin.height()
        }

        fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
            self.origin.put_pixel(x, y, color);
            self.writes.set(self.writes.get().saturating_add(1));
        }

        fn get_pixel(&self, x: u32, y: u32) -> Color {
            self.origin.get_pixel(x, y)
        }

        fn fill_rect(&mut self, rect: Rect, color: Color) {
            let bounds = Rect::new(0, 0, self.width(), self.height()).intersect(rect);
            self.origin.fill_rect(bounds, color);
            let area = u64::from(bounds.width()).saturating_mul(u64::from(bounds.height()));
            self.writes.set(self.writes.get().saturating_add(area));
        }

        fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
            if y < self.height() && x < self.width() && !pixels.is_empty() {
                let count = pixels.len().min((self.width() - x) as usize);
                self.origin.blit_row(x, y, &pixels[..count]);
                self.writes
                    .set(self.writes.get().saturating_add(count as u64));
            }
        }
    }

    // Exact Asus Eee PC 1015PX 1024x600 linear framebuffer geometry.
    let width = 1024u32;
    let height = 600u32;
    let total_pixels = (width as u64) * (height as u64);
    let screen = ScreenSize::new(width, height);
    let fb_info =
        UefiFramebuffer::with_format(0xD000_0000, width, height, width, GopPixelFormat::Bgrx8888);

    let mut ram_disk = FakeRamDisk::<128>::new();
    let disk_ref: &mut dyn StoreBlockDevice = &mut ram_disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(disk_ref, 6)
        .expect("format ram store");
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x1015_0001,
    ));
    let owner_name = AccountName::parse("Owner").expect("owner name");
    let (accounts, authority, session) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision(0x1015_0001, owner_name, b"password")
        .expect("provision owner");
    let store_ref: &RefCell<dyn ObjectStore> = &vault_cell;
    let vault_ref: &RefCell<dyn PersistentRealmVault> = &vault_cell;
    let mut storage_slots = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(store_ref, &mut storage_slots, &mut host_slot)
        .expect("mount desktop");
    let mut gated = GatedDesktop::unlocked_owner_welcome(
        mounted,
        FakeMachinePower::new(),
        authority,
        accounts,
        vault_ref,
        session,
        WelcomeNote::new(
            "Welcome to Badger OS",
            "Asus Eee PC 1015PX",
            "# Badger OS (x86_64)\nNative desktop",
        ),
    );

    let mut vram = vec![0u32; total_pixels as usize];
    let mut back = vec![0u32; total_pixels as usize];
    let mut presented = vec![0u32; total_pixels as usize];
    let vram_writes = Cell::new(0u64);
    let spy_front = SpyFront::new(
        GopFramebuffer::new(fb_info, &mut vram).unwrap(),
        &vram_writes,
    );
    let mut db = DoubleBufferedFramebuffer::new(spy_front, &mut back, &mut presented)
        .expect("double buffered gop");
    let telemetry = StatusTelemetry::new("12:00", "DE", false, 100);

    // Initial desktop frame syncs once.
    let _ = gated.render_into(&mut db, telemetry);
    assert_eq!(vram_writes.get(), 0);
    let boot_report = db.present();
    assert_eq!(boot_report.pixels_flushed(), total_pixels);

    // Open Intent overlay (Alt+Space) and sync.
    let alt_space = InputEvent::Key(KeyStroke::new(
        KeyCode::Char(KeyCap::uniform(' ')),
        Modifiers::new(false, false, true, false),
        None,
    ));
    assert!(gated.apply(alt_space, screen));
    let _ = gated.render_into(&mut db, telemetry);
    let _ = db.present();

    // Type into Intent: every render must leave hardware VRAM untouched until present(),
    // and present() must flush strictly a small diff fraction (< 10% of 1024x600).
    for ch in ['r', 'e', 'c', 'h', 'n', 'e', 'r'] {
        assert!(gated.apply(InputEvent::typed(ch), screen));
        let before_render = vram_writes.get();
        let _ = gated.render_into(&mut db, telemetry);
        assert_eq!(
            vram_writes.get(),
            before_render,
            "intermediate compositor passes must never touch live VRAM directly"
        );
        let report = db.present();
        assert!(report.pixels_flushed() > 0);
        assert!(
            report.pixels_flushed() < total_pixels / 10,
            "typing '{ch}' flushed {} / {total_pixels} pixels (>= 10%)",
            report.pixels_flushed()
        );
    }

    // Hardware VRAM snapshot must match a clean reference render bit-for-bit.
    let mut ref_pixels = vec![0u32; total_pixels as usize];
    let mut ref_fb = SliceFramebuffer::new(&mut ref_pixels, width, height).unwrap();
    let _ = gated.render_into(&mut ref_fb, telemetry);
    assert_eq!(
        db.front_snapshot_hash(),
        GopSnapshotHash::of_framebuffer(&ref_fb)
    );
}

#[test]
fn x86_64_consumer_hardware_without_pcid_iommu_or_com1_boots_microkernel_on_1024x600() {
    use badger_abi::TaskStatus;
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopTheme, Framebuffer, IntentOverlay,
        NavFocus, StatusTelemetry, ThemeMode,
    };
    use badger_core::{
        AbsentIommu, AsidCompensatedPlatform, CounterFrequency, DriverAdmissionPolicy, FakeConsole,
        HardwareSubstrate, Iommu, IrqChip, Kernel, LoggedKernel, Microkernel, MirroredConsole, Mmu,
        Platform, Timer, TlbDiscipline,
    };
    use badger_intent::ProposalList;
    use badger_workspace::{TaskKind, Workspace};
    use badger_x86_64::{
        AcpiBoardTopology, ApicIrqChip, ApicTimer, AuditedX86Platform, BoundedMmio, BoundedPortBus,
        CountedIrqChip, FakeCpuid, FakeMmioBus, FakePortBus, FakeTsc, FakeX86CpuControl,
        FramebufferConsole, GopFramebuffer, IoApicDescriptor, IommuEnforcedPlatform,
        LegacyPicSilencer, MonotonicTsc, PcidMode, PortBus, RingTrapQueue, SafeApicIrqChip,
        SafeX86Mmu, UefiFramebuffer, X86ContextBank, X86Mmu, X86PageTable, X86_64Cpu,
        X86_64Platform, APIC_MMIO_SPAN, IOAPIC_DEFAULT_PHYS, LAPIC_DEFAULT_PHYS, PIC1_DATA_PORT,
        PIC2_DATA_PORT, PIC_MASK_ALL,
    };

    // 1. Model Asus Eee PC 1015PX (Atom N570: no PCID, no DMAR/IVRS IOMMU, 4 logical CPUs,
    //    IOAPIC @ 0xFEC00000, 1024x600 linear framebuffer, no COM1).
    let topology = AcpiBoardTopology::<4, 4, 4>::new(LAPIC_DEFAULT_PHYS)
        .with_processor()
        .with_processor()
        .with_processor()
        .with_processor()
        .with_io_apic(IoApicDescriptor::new(0, IOAPIC_DEFAULT_PHYS, 0))
        .unwrap();
    let cpuid = FakeCpuid::without_pcid();
    let cpu = X86_64Cpu::from_hardware_probe(FakeX86CpuControl::new(), &cpuid, &topology);
    assert_eq!(cpu.pcid_mode(), PcidMode::Disabled);
    assert_eq!(
        cpu.capabilities().tlb_discipline(),
        TlbDiscipline::FlushOnDomainSwitch
    );
    assert_eq!(
        cpu.capabilities().bus_master_policy(),
        DriverAdmissionPolicy::RequireVerifiedSafeRust
    );

    // 2. One-shot legacy 8259A PIC masking before APIC bring-up.
    let mut pic1_ports = FakePortBus::<4>::new();
    let mut pic2_ports = FakePortBus::<4>::new();
    {
        let mut silencer = LegacyPicSilencer::new(
            BoundedPortBus::new(&mut pic1_ports, PIC1_DATA_PORT, 1),
            BoundedPortBus::new(&mut pic2_ports, PIC2_DATA_PORT, 1),
        );
        silencer.mask_all().unwrap();
    }
    assert_eq!(pic1_ports.read_u8(PIC1_DATA_PORT).unwrap(), PIC_MASK_ALL);
    assert_eq!(pic2_ports.read_u8(PIC2_DATA_PORT).unwrap(), PIC_MASK_ALL);

    // 3. Boot unmodified Microkernel with AbsentIommu + PCID-disabled X86Mmu, mirroring
    //    boot diagnostics directly onto the 1024x600 FramebufferConsole.
    let fb_info = UefiFramebuffer::new(0xE000_0000, 1024, 600, 1024);
    let mut pixels = vec![0u32; 1024 * 600];

    let mut log = FakeConsole::<1024>::new();
    let lines_painted = {
        let mut gop = GopFramebuffer::new(fb_info, &mut pixels).unwrap();
        let mut screen = FramebufferConsole::new(&mut gop as &mut dyn Framebuffer);
        screen.clear();

        let mut pool = [X86PageTable::empty(); 16];
        let mut mmu = SafeX86Mmu::new(X86Mmu::<badger_x86_64::FakeTlbFence, 8>::with_pcid(
            badger_x86_64::FakeTlbFence::new(),
            0x0010_0000,
            cpu.pcid_mode(),
            &mut pool,
        ));
        let lapic = BoundedMmio::new(FakeMmioBus::<256>::new(), APIC_MMIO_SPAN);
        let ioapic = BoundedMmio::new(FakeMmioBus::<64>::new(), 256);
        let mut safe_irq = SafeApicIrqChip::new(ApicIrqChip::new(lapic, ioapic));
        let mut irq_chip = CountedIrqChip::new(&mut safe_irq as &mut dyn IrqChip);
        let freq = CounterFrequency::new(1_000_000).unwrap();
        let mut timer = ApicTimer::new(
            BoundedMmio::new(FakeMmioBus::<256>::new(), APIC_MMIO_SPAN),
            MonotonicTsc::new(FakeTsc::new(0), 0),
            freq,
            0,
        );
        let substrate = HardwareSubstrate::with_contexts(
            &mut mmu as &mut dyn Mmu,
            &mut irq_chip as &mut dyn IrqChip,
            &mut timer as &mut dyn Timer,
            X86ContextBank::<16>::new(),
        );
        let mut absent = AbsentIommu::new();
        let mut raw = X86_64Platform::new(
            cpu,
            RingTrapQueue::<16>::new(),
            substrate,
            &mut absent as &mut dyn Iommu,
        );
        let mut iommu_guard = IommuEnforcedPlatform::new(&mut raw as &mut dyn Platform);
        let mut audited = AuditedX86Platform::new(&mut iommu_guard as &mut dyn Platform);
        let platform = AsidCompensatedPlatform::new(&mut audited as &mut dyn Platform);

        let mut mirrored = MirroredConsole::new(&mut log, &mut screen);
        let _live = LoggedKernel::new(Microkernel::new(platform)).boot(&mut mirrored);
        screen.lines_written()
    };

    let boot_text = log.text().unwrap();
    assert!(boot_text.contains("[x86_64] IOMMU: absent"));
    assert!(boot_text.contains("ASID: absent (software flush)"));
    assert!(boot_text.contains("DMA policy: forbid(unsafe_code)"));
    assert!(boot_text.contains("[OK  ] Kernel up and running"));
    assert!(lines_painted >= 4);

    // 4. Render the 1024x600 Intent-First Desktop frame cleanly onto the same framebuffer.
    let mut ws = Workspace::new();
    ws.open_task(
        TaskKind::Note,
        "Welcome to Badger OS",
        "Offline",
        TaskStatus::Idle,
        true,
    )
    .unwrap();
    let scene = DesktopScene::new(
        &ws,
        IntentOverlay::closed(ProposalList::empty()),
        Chrome::basic(
            NavFocus::Typing,
            StatusTelemetry::new("12:00", "1015PX", false, 100),
        ),
        DesktopTheme::for_mode(ThemeMode::Light),
        None,
    );
    let mut gop = GopFramebuffer::new(fb_info, &mut pixels).unwrap();
    let before = gop.snapshot_hash();
    let _ = DesktopCompositor::new().render(&scene, &mut gop);
    let after = gop.snapshot_hash();
    assert_ne!(before, after);
}

#[test]
fn x86_64_ring3_elf64_ipc_move_freeze_and_page_fault_isolation() {
    use badger_core::{
        AccessAttempt, CapTransfer, Capability, ChannelCap, ChannelRights, CoreReaction, ElfFault,
        ElfImage, ElfMachine, EndpointId, FakeProcessSpace, FaultKind, IpcReaction, IpcVerb,
        PageFaultRecord, PageMapping, ProcessCapOp, ProcessCapOutcome, ProcessMemoryOutcome,
        Reaction, RendezvousEndpointBank, SafeEndpointBank, SyscallPayload,
    };
    use badger_x86_64::{
        ring3_selectors_match_star, CanonicalContextBank, GdtTable, PcidMode, SyscallMsrConfig,
        TaskStateSegment, X86ContextBank, X86Mmu, X86PageTable, X86SyscallAbi, X86TrapFrame,
        X86TrapVector, EFER_NXE, EFER_SCE, PTE_NO_EXECUTE, PTE_USER, PTE_WRITABLE,
    };

    fn build_x86_64_elf(text_flags: u32) -> Vec<u8> {
        let mut img = vec![0u8; 0x3000];
        // ELF64 little-endian ET_EXEC EM_X86_64 (62) header
        img[0..4].copy_from_slice(b"\x7fELF");
        img[4] = 2; // ELFCLASS64
        img[5] = 1; // ELFDATA2LSB
        img[6] = 1; // EV_CURRENT
        img[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        img[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
        img[20..24].copy_from_slice(&1u32.to_le_bytes());
        img[24..32].copy_from_slice(&0x0040_0000u64.to_le_bytes()); // e_entry
        img[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        img[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        img[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        img[56..58].copy_from_slice(&3u16.to_le_bytes()); // e_phnum

        let write_phdr = |buf: &mut [u8], idx: usize, flags: u32, off: u64, va: u64| {
            let p = 64 + idx * 56;
            buf[p..p + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
            buf[p + 4..p + 8].copy_from_slice(&flags.to_le_bytes());
            buf[p + 8..p + 16].copy_from_slice(&off.to_le_bytes());
            buf[p + 16..p + 24].copy_from_slice(&va.to_le_bytes());
            buf[p + 24..p + 32].copy_from_slice(&va.to_le_bytes());
            buf[p + 32..p + 40].copy_from_slice(&0x100u64.to_le_bytes());
            buf[p + 40..p + 48].copy_from_slice(&0x100u64.to_le_bytes());
            buf[p + 48..p + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        };
        write_phdr(&mut img, 0, text_flags, 0x1000, 0x0040_0000); // .text
        write_phdr(&mut img, 1, 4, 0x2000, 0x0040_1000); // .rodata (R--)
        write_phdr(&mut img, 2, 6, 0x2100, 0x0040_2000); // .data   (RW-)
        img
    }

    // 1. Verify W^X rejection on W+X ELF64 and clean acceptance of strict x86_64 ELF64.
    let wx_bad = build_x86_64_elf(7); // PF_R | PF_W | PF_X
    assert_eq!(
        ElfImage::parse(&wx_bad, ElfMachine::X86_64).err(),
        Some(ElfFault::WriteExecuteViolation)
    );
    let valid_elf = build_x86_64_elf(5); // PF_R | PF_X
    let parsed = ElfImage::parse(&valid_elf, ElfMachine::X86_64).unwrap();
    assert_eq!(parsed.entry_point(), 0x0040_0000);
    assert_eq!(parsed.total_pages(), 3);

    // 2. Verify GDT + TSS.RSP0 + syscall/sysret MSR invariants match X86TrapFrame selectors.
    let tss = TaskStateSegment::new(0xFFFF_FFFF_8020_0000);
    let gdt = GdtTable::for_tss_address(0xFFFF_FFFF_8010_0000);
    let msrs = SyscallMsrConfig::new(0xFFFF_FFFF_8000_4000).unwrap();
    assert_eq!(tss.iomap_base(), 104);
    assert_eq!(gdt.tss_base(), 0xFFFF_FFFF_8010_0000);
    assert!(ring3_selectors_match_star(msrs));
    assert_eq!(msrs.efer_bits(), EFER_SCE | EFER_NXE);

    // 3. Map ELF64 segments into real 4-level X86Mmu (PCID disabled, Atom N570) and verify
    //    strict hardware W^X (NX on .rodata/.data, RO on .text/.rodata, User bit on all).
    let mut pool = [X86PageTable::empty(); 16];
    let mut mmu = X86Mmu::<badger_x86_64::FakeTlbFence, 8>::with_pcid(
        badger_x86_64::FakeTlbFence::new(),
        0x0010_0000,
        PcidMode::Disabled,
        &mut pool,
    );
    let dom1 = DomainId::new(1);
    let dom2 = DomainId::new(2);
    let mut next_frame = 0x2000_0000u64;
    for dom in [dom1, dom2] {
        for seg in parsed.segments() {
            for page in seg.pages() {
                let frame = FrameAddress::from_aligned(next_frame).unwrap();
                next_frame += 4096;
                mmu.map(PageMapping::new(dom, page.vpage(), frame, seg.access()))
                    .unwrap();
            }
        }
    }
    let text_pte = mmu
        .lookup(dom1, VirtualPage::from_aligned(0x0040_0000).unwrap())
        .unwrap();
    let ro_pte = mmu
        .lookup(dom1, VirtualPage::from_aligned(0x0040_1000).unwrap())
        .unwrap();
    let rw_pte = mmu
        .lookup(dom1, VirtualPage::from_aligned(0x0040_2000).unwrap())
        .unwrap();
    assert_ne!(text_pte.raw() & PTE_USER, 0);
    assert_eq!(text_pte.raw() & PTE_WRITABLE, 0);
    assert_eq!(text_pte.raw() & PTE_NO_EXECUTE, 0);
    assert_eq!(ro_pte.raw() & PTE_WRITABLE, 0);
    assert_ne!(ro_pte.raw() & PTE_NO_EXECUTE, 0);
    assert_ne!(rw_pte.raw() & PTE_WRITABLE, 0);
    assert_ne!(rw_pte.raw() & PTE_NO_EXECUTE, 0);

    // 4. Boot two isolated Ring-3 domains over LinuxSimPlatform + badger-core IpcReaction
    //    and drive 8-register X86SyscallAbi RPC + zero-copy Move + zero-copy Freeze.
    let mut sim = LinuxSimPlatform::new();
    let mut contexts = CanonicalContextBank::new(X86ContextBank::<16>::new());
    let ten_ms = TimerQuantum::from_millis(10).unwrap();
    let fifty_ms = TimerQuantum::from_millis(50).unwrap();
    let quota = ProcessQuota::new(
        ten_ms,
        CpuQuota::unbounded(fifty_ms),
        RamQuota::from_pages(8).unwrap(),
    )
    .unwrap();
    let span = FrameSpan::new(FrameAddress::from_aligned(0x7100_0000).unwrap(), 16);
    let processes = SafeProcessSpace::new(16, 4, FakeProcessSpace::<4, 8, 16>::new(span));
    let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
    let mut ipc = IpcReaction::new(processes, endpoints, CoreReaction::new());
    let ep = EndpointId::new(1);
    let epoch = ipc.open_endpoint(ep).unwrap();

    for (dom, arg) in [(dom1, 1u64), (dom2, 2u64)] {
        let boot = TaskBootstrap::new(dom, parsed.entry_point(), 0x0080_0000, arg).unwrap();
        contexts.spawn(boot).unwrap();
        ipc.spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(boot, quota),
            ),
            &mut sim,
        )
        .unwrap();
    }
    let ProcessCapOutcome::Granted(ch1) = ipc
        .apply_capability(
            ProcessCapOp::Grant {
                domain: dom1,
                cap: Capability::Channel(ChannelCap::with_epoch(
                    ep,
                    ChannelRights::Bidirectional,
                    epoch,
                )),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted ch1");
    };
    let ProcessCapOutcome::Granted(ch2) = ipc
        .apply_capability(
            ProcessCapOp::Grant {
                domain: dom2,
                cap: Capability::Channel(ChannelCap::with_epoch(
                    ep,
                    ChannelRights::Bidirectional,
                    epoch,
                )),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted ch2");
    };

    let move_va = VirtualPage::from_aligned(0x0090_0000).unwrap();
    let freeze_va = VirtualPage::from_aligned(0x0090_1000).unwrap();
    let ProcessMemoryOutcome::Allocated(move_page) = ipc
        .apply_memory(
            dom1,
            ProcessMemoryOp::AllocateAndMap {
                vpage: move_va,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated move_page");
    };
    let ProcessMemoryOutcome::Allocated(freeze_page) = ipc
        .apply_memory(
            dom1,
            ProcessMemoryOp::AllocateAndMap {
                vpage: freeze_va,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated freeze_page");
    };

    // Round-trip 6-word + 2-meta IPC through X86TrapFrame / X86SyscallAbi (zero memory copy).
    let mut call_frame = *contexts.inner().frame(dom1).unwrap();
    X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
        IpcVerb::Call,
        ch1,
        [0x100, 11, 22, 33, 44, 55],
        CapTransfer::Move(move_page.slot()),
    ))
    .write_into(&mut call_frame);
    let call_event = X86TrapVector::Syscall.to_kernel_event(&call_frame);

    let mut recv_frame = *contexts.inner().frame(dom2).unwrap();
    X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
        IpcVerb::Receive,
        ch2,
        [0; 6],
        CapTransfer::None,
    ))
    .write_into(&mut recv_frame);
    let recv_event = X86TrapVector::Syscall.to_kernel_event(&recv_frame);

    sim.enqueue_domain_trap(dom1, call_event);
    sim.enqueue_domain_trap(dom2, recv_event);

    // dom1 Calls + Moves `move_page` -> blocks and switches to dom2; dom2 Receives.
    let ev1 = sim.next_event();
    ipc.react(ev1, &mut sim);
    assert_eq!(sim.active_domain(), dom2);
    let ev2 = sim.next_event();
    ipc.react(ev2, &mut sim);
    assert!(
        sim.mapping_at(dom1, move_va).is_none(),
        "zero-copy Move unmapped sender's Exclusive page"
    );

    // dom2 Replies back so dom1 resumes cleanly, then dom1 sends Freeze(freeze_page).
    let mut reply_frame = X86TrapFrame::user_initial(0x40_0020, 0x80_0000);
    X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
        IpcVerb::Reply,
        ch2,
        [0x101, 165, 39, 5, 0, 0],
        CapTransfer::None,
    ))
    .write_into(&mut reply_frame);
    sim.enqueue_domain_trap(dom2, X86TrapVector::Syscall.to_kernel_event(&reply_frame));
    let ev3 = sim.next_event();
    ipc.react(ev3, &mut sim);

    let mut freeze_frame = X86TrapFrame::user_initial(0x40_0040, 0x80_0000);
    X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
        IpcVerb::Send,
        ch1,
        [0x200, 4096, 0, 0, 0, 0],
        CapTransfer::Freeze(freeze_page.slot()),
    ))
    .write_into(&mut freeze_frame);
    sim.enqueue_domain_trap(dom1, X86TrapVector::Syscall.to_kernel_event(&freeze_frame));
    sim.enqueue_domain_trap(dom2, recv_event);
    let ev4 = sim.next_event();
    ipc.react(ev4, &mut sim);
    let ev5 = sim.next_event();
    ipc.react(ev5, &mut sim);
    assert_eq!(
        sim.mapping_at(dom1, freeze_va).map(|(_, acc)| acc),
        Some(PageAccess::ReadOnly),
        "zero-copy Freeze downgraded sender's page to immutable ReadOnly"
    );

    // 5. Verify hardware #PF decoding for both W^X NX fetch and Frozen write violations,
    //    and prove Fault isolation terminates ONLY dom1 while healthy dom2 survives.
    let nx_pf = X86TrapVector::decode(14, (1 << 4) | (1 << 2) | 1, 0x0040_2000)
        .to_kernel_event(&call_frame);
    assert_eq!(
        nx_pf,
        KernelEvent::PageFault(PageFaultRecord::new(
            0x0040_2000,
            AccessAttempt::InstructionFetch,
            FaultKind::PermissionDenied,
        ))
    );

    let frozen_write_pf = X86TrapVector::decode(14, (1 << 2) | (1 << 1) | 1, freeze_va.raw())
        .to_kernel_event(&call_frame);
    assert_eq!(
        frozen_write_pf,
        KernelEvent::PageFault(PageFaultRecord::new(
            freeze_va.raw(),
            AccessAttempt::Write,
            FaultKind::PermissionDenied,
        ))
    );

    // Deliver dom1's Frozen-page write #PF to badger-core -> dom1 is terminated & cleaned up,
    // while dom2 remains active and healthy!
    ipc.apply_memory(
        dom2,
        ProcessMemoryOp::AllocateAndMap {
            vpage: VirtualPage::from_aligned(0x0091_0000).unwrap(),
            access: PageAccess::ReadWrite,
        },
        &mut sim,
    )
    .unwrap();
    sim.enqueue_domain_trap(dom1, frozen_write_pf);
    // Ensure dom1 is active when its #PF fires
    sim.apply(KernelIntent::ActivateDomain(dom1)).unwrap();
    let fault_ev = sim.next_event();
    ipc.react(fault_ev, &mut sim);

    assert!(
        sim.mapping_at(dom1, freeze_va).is_none(),
        "faulting Ring-3 domain dom1 had all mappings purged on #PF isolation"
    );
    assert!(
        sim.mapping_at(dom2, VirtualPage::from_aligned(0x0091_0000).unwrap())
            .is_some(),
        "healthy peer domain dom2 remained completely isolated and unaffected"
    );
    assert_eq!(sim.active_domain(), dom2);
}

#[test]
fn eeepc_1015px_mcfg_ahci_badger_store_encrypted_realm_power_loss_and_dma_quarantine() {
    use badger_abi::{CapSlot, DmaHandle, ExclusivePage};
    use badger_ahci::{
        AhciFault, AhciPort, AhciPortDmaLayout, FakeAhciDescriptors, FakeAhciMmio, FakeNanoClock,
        PartitionedBlockDevice, PX_CMD_FRE, PX_CMD_ST, PX_TFD_BSY,
    };
    use badger_dma::{DeviceResetProof, DmaAddress, DmaBuf, DmaPage, FakeDma, SafeDma};
    use badger_storage::{
        AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, RealmStorage,
        ScopedPath, Storage,
    };
    use badger_store::{
        BlockDevice, BlockId, CrashInjectedDevice, CrashPolicy, DeviceFault, FakeRamDisk, LogStore,
        ObjectStore, BLOCK_SIZE,
    };
    use badger_x86_64::{
        FakePciConfigSpace, McfgSegment, PciBdf, PciEcamScanner, PCI_CLASS_MASS_STORAGE,
        PCI_CMD_BUS_MASTER, PCI_CMD_MEMORY_SPACE, PCI_DEVICE_ICH7M_AHCI, PCI_PROGIF_AHCI,
        PCI_SUBCLASS_SATA, PCI_VENDOR_INTEL,
    };

    // 1. PCIe ECAM scan (from ACPI MCFG) finds Asus Eee PC 1015PX ICH7-M AHCI at 00:1f.2 (8086:27c1)
    let mcfg = McfgSegment::new(0xE000_0000, 0, 0, 63);
    let mut pci = FakePciConfigSpace::<8>::new();
    assert!(pci.insert_device(
        PciBdf::new(0, 0x1f, 0).unwrap(),
        PCI_VENDOR_INTEL,
        0x27BC,
        0x06,
        0x01,
        0x00,
        0x02,
        true,
        0,
    ));
    assert!(pci.insert_device(
        PciBdf::new(0, 0x1f, 2).unwrap(),
        PCI_VENDOR_INTEL,
        PCI_DEVICE_ICH7M_AHCI,
        PCI_CLASS_MASS_STORAGE,
        PCI_SUBCLASS_SATA,
        PCI_PROGIF_AHCI,
        0x02,
        false,
        0xF7EB_C000,
    ));
    let mut scanner = PciEcamScanner::new(pci, mcfg.start_bus(), mcfg.start_bus());
    let ahci_dev = scanner.find_ahci_controller().unwrap().unwrap();
    assert!(ahci_dev.is_ich7m_ahci());
    assert_eq!(ahci_dev.bar5_phys(), 0xF7EB_C000);
    let cmd = scanner.enable_bus_master_mmio(ahci_dev.bdf()).unwrap();
    assert_ne!(cmd & (PCI_CMD_MEMORY_SPACE | PCI_CMD_BUS_MASTER), 0);

    // 2. Initialize pure forbid(unsafe_code) AHCI 1.1 driver over badger-dma and verify R3 quarantine
    let layout = AhciPortDmaLayout::new(
        DmaAddress::new(0x0010_0000),
        DmaAddress::new(0x0010_0400),
        DmaAddress::new(0x0010_0800),
    )
    .unwrap();
    let buf = DmaBuf::new(
        DmaPage::zeroed(),
        ExclusivePage::new(CapSlot::new(1)),
        DmaAddress::new(0x0020_0000),
    );
    let dma_handle = DmaHandle::new(CapSlot::new(2));
    let ahci_clock = FakeNanoClock::stepping(0, 1_000_000_000);
    let mut ahci_mmio = FakeAhciMmio::with_active_sata_port(0);
    ahci_mmio.inject_command_hang(true);
    let mut ahci_port = AhciPort::probe_and_init(
        ahci_mmio,
        FakeAhciDescriptors::new(),
        SafeDma::new(FakeDma::<16>::new()),
        &ahci_clock,
        dma_handle,
        layout,
        buf,
        256,
    )
    .unwrap();

    assert_eq!(
        ahci_port.write_block(BlockId::new(1), &[0x77u8; BLOCK_SIZE]),
        Err(DeviceFault::Timeout)
    );
    assert!(ahci_port.is_quarantined());
    assert_eq!(ahci_port.comreset_count(), 1);
    assert_eq!(
        ahci_port.last_fault(),
        Some(AhciFault::Timeout {
            ci: 1,
            tfd: PX_TFD_BSY,
            is: 0,
            ssts: 0x103,
        })
    );
    assert_eq!(ahci_port.mmio().px_cmd() & (PX_CMD_ST | PX_CMD_FRE), 0);
    let wrong_proof = DeviceResetProof::new(DmaHandle::new(CapSlot::new(99)), 2);
    assert_eq!(
        ahci_port.recover_after_reset(&wrong_proof),
        Err(AhciFault::Quarantined)
    );

    // 3. Confine badger-store strictly to a dedicated partition slice (start LBA 8, 64 blocks)
    //    so host Linux sectors 0..8 remain untouched, then verify CoW Merkle + A/B Superblock +
    //    ChaCha20-Poly1305 encrypted User-Realm + sudden power-loss recovery without fsck.
    let mut physical_disk = FakeRamDisk::<72>::new();
    let host_linux_mbr = [0xAAu8; BLOCK_SIZE];
    physical_disk
        .write_block(BlockId::new(0), &host_linux_mbr)
        .unwrap();

    let user_realm = RealmId::new(1).unwrap();
    let notes_app = AppId::new(10).unwrap();
    let key = RealmKey::derive_from_passphrase(b"eeepc-1015px-secret", b"badger-salt", 8).unwrap();
    let note_path = ScopedPath::parse("eeepc_note.txt").unwrap();

    let (mut recovered_part, committed_root) = {
        let partition = PartitionedBlockDevice::new(physical_disk, 8, 64).unwrap();
        let crash_dev = CrashInjectedDevice::<_, 16>::new(partition, CrashPolicy::Healthy);
        let store = LogStore::<_, 64, 16, 8, 4>::format(crash_dev, 8).unwrap();
        let (mut storage, owner) = RealmStorage::<_, _, 2, 4, 4, 4, 256, 512>::bootstrap(
            store,
            ChaCha20Poly1305::new(),
            0x1015_BEEF_0000_0001,
        );
        storage
            .create_realm(&owner, user_realm, QuotaLimit::new(256, 8))
            .unwrap();
        let realm_cap = storage.unlock_realm(user_realm, key).unwrap();

        let mut bundle = ContainerArchive::<4, 256>::new();
        bundle
            .put(ScopedPath::parse("manifest").unwrap(), b"app=notes")
            .unwrap();
        let installed = storage
            .install_package(&realm_cap, notes_app, 1, &bundle, QuotaLimit::new(128, 4))
            .unwrap();

        storage
            .write_data_entry(&installed.data_cap(), &note_path, b"Badger OS 1015PX ok!")
            .unwrap();
        let root = storage
            .store()
            .resolve_root(badger_storage::root_id_for(
                user_realm,
                notes_app,
                badger_storage::ContainerSpace::Data,
            ))
            .expect("committed encrypted data root");

        // Inject sudden power loss during a second write -> uncommitted write fails, disk stays consistent!
        storage
            .store_mut()
            .device_mut()
            .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
        assert!(storage
            .write_data_entry(&installed.data_cap(), &note_path, b"partial-uncommitted")
            .is_err());

        (storage.into_store().into_device().into_durable(), root)
    };

    // Verify PartitionedBlockDevice protected host LBA 0 from all Badger OS writes.
    let mut check_mbr = [0u8; BLOCK_SIZE];
    recovered_part
        .inner_mut()
        .read_block(BlockId::new(0), &mut check_mbr)
        .unwrap();
    assert_eq!(
        check_mbr, host_linux_mbr,
        "PartitionedBlockDevice protected host LBA 0 from all Badger OS writes"
    );

    // Cold-boot remount from the raw physical disk partition with zero fsck:
    let mut remounted_store = LogStore::<_, 64, 16, 8, 4>::mount(recovered_part).unwrap();
    assert_eq!(
        remounted_store.resolve_root(badger_storage::root_id_for(
            user_realm,
            notes_app,
            badger_storage::ContainerSpace::Data,
        )),
        Some(committed_root),
        "CoW Merkle A/B superblock recovered exact committed encrypted realm root without fsck"
    );
    // Verify the ciphertext blob on disk is non-empty and encrypted (ChaCha20-Poly1305 AEAD).
    let mut ciphertext = [0u8; 512];
    let ct_len = remounted_store
        .read_object(committed_root, &mut ciphertext)
        .unwrap();
    assert!(ct_len > 0);
    // Plaintext note must NOT appear in cleartext on disk (ChaCha20-Poly1305 AEAD enforced).
    assert!(!ciphertext[..ct_len]
        .windows(b"Badger OS 1015PX ok!".len())
        .any(|w| w == b"Badger OS 1015PX ok!"));
}

#[test]
fn eeepc_1015px_ps2_alt_space_intent_typing_over_shared_badger_desktop() {
    use core::cell::RefCell;

    use badger_compositor::{NavFocus, SearchVisibility, ThemeMode};
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountName, AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop,
        MountedDesktop, ScreenSize, WelcomeNote,
    };
    use badger_ps2::Ps2Keyboard;
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};

    let mut disk = FakeRamDisk::<128>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x1015_00FF,
    ));
    let owner_name = AccountName::parse("Owner").unwrap();
    let (accounts, authority, session) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision(0x1015_00FF, owner_name, b"password")
        .unwrap();
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let dyn_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();

    let mut gated = GatedDesktop::unlocked_owner_welcome(
        mounted,
        FakeMachinePower::new(),
        authority,
        accounts,
        dyn_vault,
        session,
        WelcomeNote::new("Welcome to Badger OS", "Asus Eee PC 1015PX", "Hello"),
    );

    let screen = ScreenSize::new(1024, 600);
    let mut ps2 = Ps2Keyboard::new();

    // Feed real AT Set-1 scancodes: Left Alt down (0x38), Space down (0x39), Space up (0xB9),
    // Left Alt up (0xB8), then 'h' down (0x23), 'h' up (0xA3).
    for scancode in [0x38u8, 0x39, 0xB9, 0xB8, 0x23, 0xA3] {
        if let Some(ev) = ps2.feed_scancode(scancode) {
            assert!(gated.apply(ev, screen));
        }
    }

    let desktop = gated.active_desktop().expect("active desktop");
    assert_eq!(desktop.search_visibility(), SearchVisibility::Open);
    assert_eq!(desktop.nav_focus(), NavFocus::Typing);
    assert_eq!(desktop.search_query(), "h");
    assert_eq!(
        desktop.visual().theme(),
        ThemeMode::Light,
        "typing 'h' in Intent Search must type 'h' and never toggle theme"
    );
}

#[test]
fn eeepc_1015px_usb_limine_module_installs_and_updates_gpt_ab_without_touching_badger_store() {
    use badger_ahci::PartitionedBlockDevice;
    use badger_storage::ObjectStore;
    use badger_store::{
        BlockDevice as StoreBlockDevice, BlockId, CrashInjectedDevice, CrashPolicy, FakeRamDisk,
        LogStore, RootId, BLOCK_SIZE,
    };
    use badger_x86_64::{
        BootSlot, DiskUpdater, GptDiskLayout, GptTableCodec, LimineBootSnapshot,
        NullUpdateProgress, OsVersion, RawLimineModule, UpdateMode, UpdatePackage,
        UpdatePackageEncoder, MBR_BOOTCODE_BYTES,
    };

    fn make_pkg(ver: OsVersion, slot_fill: u8) -> Vec<u8> {
        let mbr = [0x90u8; MBR_BOOTCODE_BYTES];
        let stage2 = [0x5Au8; 1024];
        let slot = [slot_fill; 4 * BLOCK_SIZE];
        let enc = UpdatePackageEncoder::new(ver, &mbr, &stage2, &slot);
        let mut out = vec![0u8; enc.encoded_bytes()];
        enc.encode_into(&mut out).unwrap();
        out
    }

    // 1. Limine handoff carries the USB update package module cleanly.
    let raw_v1 = make_pkg(OsVersion::new(0, 1, 0), 0xA1);
    let snap = LimineBootSnapshot::<8>::new(0xFFFF_8000_0000_0000).with_update_module(
        RawLimineModule::new(0xFFFF_8000_0400_0000, raw_v1.len() as u64),
    );
    assert_eq!(
        snap.update_module().map(RawLimineModule::size),
        Some(raw_v1.len() as u64)
    );

    // 2. Fresh GPT A/B installation onto an empty 160-sector disk -> Slot A active,
    //    Partition 4 reserved for badger-store.
    let layout = GptDiskLayout::compact(160, 4, 8).unwrap();
    let updater = DiskUpdater::with_fresh_layout(layout);
    let mut disk = FakeRamDisk::<160>::new();
    let mut progress = NullUpdateProgress::new();

    let pkg_v1 = UpdatePackage::parse_and_verify(&raw_v1).unwrap();
    let out1 = updater.apply(&mut disk, &pkg_v1, &mut progress).unwrap();
    assert_eq!(out1.mode(), UpdateMode::FreshInstall);
    assert_eq!(out1.active_slot(), BootSlot::SlotA);

    // 3. Format and persist real user data inside Partition 4 (`badger-store`) via PartitionedBlockDevice.
    let store_start = layout.store_start();
    let store_sectors = layout.store_sectors();
    let note_root_id = RootId::new(42);
    let note_hash = {
        let part = PartitionedBlockDevice::new(&mut disk, store_start, store_sectors).unwrap();
        let mut store = LogStore::<_, 128, 16, 8, 4>::format(part, 6).unwrap();
        let hash = store
            .put_object(b"Eee PC 1015PX user note survives USB A/B OS update!")
            .unwrap();
        store.set_root(note_root_id, hash).unwrap();
        store.commit().unwrap();
        hash
    };

    // 4. Boot newer USB stick (v0.2.0) -> updates standby Slot B and flips GPT active slot A -> B.
    let raw_v2 = make_pkg(OsVersion::new(0, 2, 0), 0xB2);
    let pkg_v2 = UpdatePackage::parse_and_verify(&raw_v2).unwrap();
    let out2 = updater.apply(&mut disk, &pkg_v2, &mut progress).unwrap();
    assert_eq!(
        out2.mode(),
        UpdateMode::SlotUpdate {
            from: BootSlot::SlotA,
            to: BootSlot::SlotB,
        }
    );
    assert_eq!(out2.active_slot(), BootSlot::SlotB);

    // Verify Slot A still holds v1 (manual Limine fallback), Slot B holds v2.
    let mut sec = [0u8; BLOCK_SIZE];
    disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotA)), &mut sec)
        .unwrap();
    assert_eq!(sec, [0xA1u8; BLOCK_SIZE]);
    disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotB)), &mut sec)
        .unwrap();
    assert_eq!(sec, [0xB2u8; BLOCK_SIZE]);

    // 5. Simulate sudden power loss during a v0.3.0 update (Slot B -> Slot A): active slot MUST stay Slot B!
    let raw_v3 = make_pkg(OsVersion::new(0, 3, 0), 0xC3);
    let pkg_v3 = UpdatePackage::parse_and_verify(&raw_v3).unwrap();
    let mut crash_disk =
        CrashInjectedDevice::<_, 16>::new(disk, CrashPolicy::FailOnFlush { flush_number: 1 });
    assert!(updater
        .apply(&mut crash_disk, &pkg_v3, &mut progress)
        .is_err());
    let mut recovered_disk = crash_disk.into_durable();
    assert_eq!(
        GptTableCodec::detect_installed(&mut recovered_disk).unwrap(),
        Some((BootSlot::SlotB, layout))
    );

    // 6. Cold-remount Partition 4 (`badger-store`) after both OS updates -> user data intact!
    let part = PartitionedBlockDevice::new(recovered_disk, store_start, store_sectors).unwrap();
    let mut remounted = LogStore::<_, 128, 16, 8, 4>::mount(part).unwrap();
    assert_eq!(remounted.resolve_root(note_root_id), Some(note_hash));
    let mut read_buf = [0u8; 128];
    let n = remounted.read_object(note_hash, &mut read_buf).unwrap();
    assert_eq!(
        &read_buf[..n],
        b"Eee PC 1015PX user note survives USB A/B OS update!"
    );
}

#[test]
fn eeepc_1015px_partition4_first_boot_setup_encrypted_realms_and_operator_console() {
    use core::cell::RefCell;

    use badger_ahci::PartitionedBlockDevice;
    use badger_compositor::{InputEvent, KeyCode, VisualPreferences};
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountVault, DesktopHostSlot, DesktopStorageSlots, FirstBootGate, FirstBootOutcome,
        GatedDesktop, MountedDesktop, ScreenSize, WelcomeNote,
    };
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{
        BlockDevice as StoreBlockDevice, BlockId, FakeRamDisk, LogStore, SuperblockPair, BLOCK_SIZE,
    };
    use badger_x86_64::{
        BootSlot, DiskUpdater, GptDiskLayout, GptTableCodec, NullUpdateProgress, OsVersion,
        UpdatePackage, UpdatePackageEncoder, MBR_BOOTCODE_BYTES,
    };

    const SCREEN: ScreenSize = ScreenSize::new(1024, 600);
    type PartStore<'a> = LogStore<PartitionedBlockDevice<&'a mut FakeRamDisk<320>>, 256, 32, 32, 8>;
    type PartVault<'a> =
        EncryptedRealmVault<PartStore<'a>, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;

    // 1. Fresh GPT A/B disk with Partition 1 (BIOS), Partition 2 (Slot A), Partition 3 (Slot B),
    //    and an empty Partition 4 (`badger-store`).
    let layout = GptDiskLayout::compact(320, 4, 8).unwrap();
    let mut disk = FakeRamDisk::<320>::new();
    let mbr = [0x90u8; MBR_BOOTCODE_BYTES];
    let stage2 = [0x5Au8; 1024];
    let slot_img = [0xA1u8; 4 * BLOCK_SIZE];
    let enc = UpdatePackageEncoder::new(OsVersion::new(0, 1, 0), &mbr, &stage2, &slot_img);
    let mut raw_pkg = vec![0u8; enc.encoded_bytes()];
    enc.encode_into(&mut raw_pkg).unwrap();
    let pkg = UpdatePackage::parse_and_verify(&raw_pkg).unwrap();
    let mut progress = NullUpdateProgress::new();
    DiskUpdater::with_fresh_layout(layout)
        .apply(&mut disk, &pkg, &mut progress)
        .unwrap();

    // 2. Detect GPT Partition 4 and confirm it is unformatted -> First-Boot Setup runs once.
    let (active_slot, detected) = GptTableCodec::detect_installed(&mut disk)
        .unwrap()
        .expect("installed Badger GPT");
    assert_eq!(active_slot, BootSlot::SlotA);
    assert_eq!(detected.store_start(), layout.store_start());
    assert_eq!(detected.store_sectors(), layout.store_sectors());

    {
        let mut p4 = PartitionedBlockDevice::new(
            &mut disk,
            detected.store_start(),
            detected.store_sectors(),
        )
        .unwrap();
        assert!(SuperblockPair::new(&mut p4).load().is_err());
    }

    let mut setup = FirstBootGate::new("SATA AHCI PARTITION 4", VisualPreferences::standard());
    for ch in "EeeOwner".chars() {
        let _ = setup.apply(InputEvent::typed(ch), SCREEN);
    }
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), SCREEN);
    for ch in "eeepc-secret".chars() {
        let _ = setup.apply(InputEvent::typed(ch), SCREEN);
    }
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), SCREEN);
    for ch in "eeepc-secret".chars() {
        let _ = setup.apply(InputEvent::typed(ch), SCREEN);
    }
    let creds = match setup.apply(InputEvent::plain(KeyCode::Enter), SCREEN) {
        FirstBootOutcome::Submitted(c) => c,
        _ => panic!("expected FirstBootOutcome::Submitted"),
    };

    // 3. Format Partition 4, initialize encrypted RealmStorage, persist Owner + create user Bob.
    {
        let p4 = PartitionedBlockDevice::new(
            &mut disk,
            detected.store_start(),
            detected.store_sectors(),
        )
        .unwrap();
        let store = PartStore::format(p4, 8).unwrap();
        let vault_cell = RefCell::new(PartVault::open(store, ChaCha20Poly1305::new(), 0x1015_0001));
        let (accounts, authority, session) = AccountVault::new(&mut *vault_cell.borrow_mut())
            .provision(0x1015_5EED, creds.owner_name(), creds.passphrase())
            .unwrap();
        let owner = *accounts.get(0).unwrap();
        let obj_ref: &RefCell<dyn ObjectStore + '_> = &vault_cell;
        let vault_ref: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
        let mut storage = DesktopStorageSlots::new();
        let mut host_slot = DesktopHostSlot::new();
        let mounted = MountedDesktop::mount(obj_ref, &mut storage, &mut host_slot).unwrap();
        let mut gated = GatedDesktop::unlocked_owner_welcome(
            mounted,
            FakeMachinePower::new(),
            authority,
            accounts,
            vault_ref,
            session,
            WelcomeNote::new("Welcome", owner.label(), "EncryptedPartition4Data"),
        );
        assert!(gated.apply(InputEvent::typed('!'), SCREEN));
        assert!(gated.observe_tick(4_000));

        // Open Operator Console via Alt+O, unlock, add user "Bob".
        assert!(gated.apply(InputEvent::alt('o'), SCREEN));
        for ch in "eeepc-secret".chars() {
            assert!(gated.apply(InputEvent::typed(ch), SCREEN));
        }
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), SCREEN));
        assert!(gated.apply(InputEvent::typed('n'), SCREEN));
        for ch in "Bob".chars() {
            assert!(gated.apply(InputEvent::typed(ch), SCREEN));
        }
        assert!(gated.apply(InputEvent::plain(KeyCode::Tab), SCREEN));
        for ch in "bob-pass".chars() {
            assert!(gated.apply(InputEvent::typed(ch), SCREEN));
        }
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), SCREEN));
        assert_eq!(gated.accounts().len(), 2);
    }

    // 4. Verify Partition 1..3 (GPT + Boot Slot A) were NEVER overwritten by Partition 4 writes.
    assert_eq!(
        GptTableCodec::detect_installed(&mut disk).unwrap(),
        Some((BootSlot::SlotA, layout))
    );
    let mut sec = [0u8; BLOCK_SIZE];
    disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotA)), &mut sec)
        .unwrap();
    assert_eq!(sec, [0xA1u8; BLOCK_SIZE]);

    // 5. Cold reboot -> Partition 4 mounts directly into Multi-User Login Screen (EeeOwner & Bob).
    let p4 =
        PartitionedBlockDevice::new(&mut disk, detected.store_start(), detected.store_sectors())
            .unwrap();
    let store = PartStore::mount(p4).unwrap();
    let vault_cell = RefCell::new(PartVault::open(store, ChaCha20Poly1305::new(), 0x1015_0002));
    let (accounts, authority) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .restore()
        .unwrap()
        .unwrap();
    let obj_ref: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let vault_ref: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(obj_ref, &mut storage, &mut host_slot).unwrap();
    let mut gated = GatedDesktop::locked(
        mounted,
        FakeMachinePower::new(),
        authority,
        accounts,
        vault_ref,
    );
    assert!(gated.is_locked());
    assert_eq!(gated.gate_user_label(), Some("EeeOwner"));
    assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), SCREEN));
    assert_eq!(gated.gate_user_label(), Some("Bob"));
    for ch in "bob-pass".chars() {
        assert!(gated.apply(InputEvent::typed(ch), SCREEN));
    }
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), SCREEN));
    assert!(!gated.is_locked());
    assert_eq!(gated.apps().catalog().len(), 0);
}

#[test]
fn x86_64_graphical_installer_wizard_drives_gpt_ab_fresh_install_and_slot_update() {
    use badger_abi::LanguageTag;
    use badger_compositor::{
        InputEvent, InstallerMode, InstallerPhase, InstallerProgress, InstallerTarget,
        InstallerVersion, KeyCode, PixelChecksum, SliceFramebuffer, VisualPreferences,
    };
    use badger_core::PowerTransition;
    use badger_desktop::{
        InstallerOutcome, InstallerProbe, InstallerWizard, KeyboardLayout, ScreenSize,
    };
    use badger_store::{FakeRamDisk, BLOCK_SIZE};
    use badger_x86_64::{
        BootSlot, DiskUpdater, GptDiskLayout, GptTableCodec, OsVersion, UpdateMode, UpdatePackage,
        UpdatePackageEncoder, UpdateProgress, UpdateStage, MBR_BOOTCODE_BYTES,
    };

    const SCREEN: ScreenSize = ScreenSize::new(1024, 600);
    let layout = GptDiskLayout::compact(320, 4, 8).unwrap();
    let mut disk = FakeRamDisk::<320>::new();

    // Helper mapping DiskUpdater stages into InstallerWizard progress + pixel frames.
    struct WizardProgress<'a> {
        wizard: &'a mut InstallerWizard,
        frames: usize,
    }
    impl UpdateProgress for WizardProgress<'_> {
        fn on_stage(&mut self, stage: UpdateStage) {
            let phase = match stage {
                UpdateStage::WritingBootloader => InstallerPhase::PreparingBootloader,
                UpdateStage::WritingSlot { .. } => InstallerPhase::WritingSystem,
                UpdateStage::VerifyingSlot { .. } => InstallerPhase::VerifyingIntegrity,
                UpdateStage::SwitchingActiveSlot { .. } | UpdateStage::Completed { .. } => {
                    InstallerPhase::ActivatingSlot
                }
            };
            let next = InstallerProgress::new(phase, stage.weighted_percent());
            if self.wizard.update_progress(next) {
                self.frames += 1;
            }
        }
    }

    // 1. Fresh Install v0.1.0 with user selecting Deutsch (DE · QWERTZ) on Step 1.
    let mbr = [0x90u8; MBR_BOOTCODE_BYTES];
    let stage2 = [0x5Au8; 1024];
    let slot_v1 = [0xA1u8; 4 * BLOCK_SIZE];
    let enc1 = UpdatePackageEncoder::new(OsVersion::new(0, 1, 0), &mbr, &stage2, &slot_v1);
    let mut raw_pkg1 = vec![0u8; enc1.encoded_bytes()];
    enc1.encode_into(&mut raw_pkg1).unwrap();
    let pkg1 = UpdatePackage::parse_and_verify(&raw_pkg1).unwrap();
    let updater = DiskUpdater::with_fresh_layout(layout);
    let plan1 = updater.inspect(&mut disk, &pkg1).unwrap();
    assert_eq!(plan1.mode(), UpdateMode::FreshInstall);

    let mut wizard = InstallerWizard::new(
        InstallerProbe::Ready(InstallerTarget::new(
            InstallerVersion::new(0, 1, 0),
            244_198,
            244_068,
            InstallerMode::FreshInstall,
        )),
        VisualPreferences::standard(),
    );
    assert_eq!(wizard.language(), LanguageTag::EN);
    assert_eq!(wizard.keyboard_layout(), KeyboardLayout::UsQwerty);

    let mut pixels = vec![0u32; 520 * 360];
    let hash_en = {
        let mut fb = SliceFramebuffer::new(&mut pixels, 520, 360).unwrap();
        wizard.render_into(&mut fb);
        PixelChecksum::new(&pixels).value()
    };

    // ArrowDown focuses German without clobbering English; Enter selects German + QWERTZ.
    assert_eq!(
        wizard.apply(InputEvent::plain(KeyCode::ArrowDown), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(wizard.language(), LanguageTag::EN);
    assert_eq!(
        wizard.apply(InputEvent::plain(KeyCode::Enter), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(wizard.language(), LanguageTag::DE);
    assert_eq!(wizard.keyboard_layout(), KeyboardLayout::DeQwertz);
    let hash_de = {
        let mut fb = SliceFramebuffer::new(&mut pixels, 520, 360).unwrap();
        wizard.render_into(&mut fb);
        PixelChecksum::new(&pixels).value()
    };
    assert_ne!(hash_en, hash_de);

    // ArrowDown to Continue -> Enter -> Review -> Confirm -> StartInstall.
    assert_eq!(
        wizard.apply(InputEvent::plain(KeyCode::ArrowDown), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(
        wizard.apply(InputEvent::plain(KeyCode::Enter), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(
        wizard.apply(InputEvent::plain(KeyCode::Enter), SCREEN),
        InstallerOutcome::StartInstall
    );

    let mut prog = WizardProgress {
        wizard: &mut wizard,
        frames: 0,
    };
    let out1 = updater.apply(&mut disk, &pkg1, &mut prog).unwrap();
    assert!(prog.frames >= 4);
    assert_eq!(out1.active_slot(), BootSlot::SlotA);
    wizard.report_complete(out1.active_slot().label(), InstallerMode::FreshInstall);
    assert_eq!(
        wizard.apply(InputEvent::plain(KeyCode::Enter), SCREEN),
        InstallerOutcome::Power(PowerTransition::Restart)
    );

    // 2. Subsequent A/B Slot Update v0.1.1 (English default) writes Slot B cleanly.
    let slot_v2 = [0xB2u8; 4 * BLOCK_SIZE];
    let enc2 = UpdatePackageEncoder::new(OsVersion::new(0, 1, 1), &mbr, &stage2, &slot_v2);
    let mut raw_pkg2 = vec![0u8; enc2.encoded_bytes()];
    enc2.encode_into(&mut raw_pkg2).unwrap();
    let pkg2 = UpdatePackage::parse_and_verify(&raw_pkg2).unwrap();
    let plan2 = updater.inspect(&mut disk, &pkg2).unwrap();
    let (from, to) = match plan2.mode() {
        UpdateMode::SlotUpdate { from, to } => (from, to),
        UpdateMode::FreshInstall => panic!("expected SlotUpdate after fresh install"),
    };
    assert_eq!((from, to), (BootSlot::SlotA, BootSlot::SlotB));

    let mut wizard2 = InstallerWizard::new(
        InstallerProbe::Ready(InstallerTarget::new(
            InstallerVersion::new(0, 1, 1),
            244_198,
            244_068,
            InstallerMode::SlotUpdate {
                from_slot: from.label(),
                to_slot: to.label(),
            },
        )),
        VisualPreferences::standard(),
    );
    assert_eq!(
        wizard2.apply(InputEvent::plain(KeyCode::Tab), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(
        wizard2.apply(InputEvent::plain(KeyCode::Tab), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(
        wizard2.apply(InputEvent::plain(KeyCode::Enter), SCREEN),
        InstallerOutcome::Changed
    );
    assert_eq!(
        wizard2.apply(InputEvent::plain(KeyCode::Enter), SCREEN),
        InstallerOutcome::StartInstall
    );
    let mut prog2 = WizardProgress {
        wizard: &mut wizard2,
        frames: 0,
    };
    let out2 = updater.apply(&mut disk, &pkg2, &mut prog2).unwrap();
    assert_eq!(out2.active_slot(), BootSlot::SlotB);
    assert_eq!(
        GptTableCodec::detect_installed(&mut disk).unwrap(),
        Some((BootSlot::SlotB, layout))
    );
}

#[test]
fn surface_pro_3_xhci_hid_absent_ps2_and_pcie_discovery_drive_desktop() {
    use core::cell::RefCell;

    use badger_compositor::{InputEvent, SearchVisibility};
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, MountedDesktop,
        ScreenSize, WelcomeNote,
    };
    use badger_ps2::{
        I8042Controller, Ps2Fault, PS2_DATA_PORT, PS2_STATUS_CMD_PORT, STATUS_BUS_ABSENT,
    };
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
    use badger_usb_xhci::{HidLayout, UsbHidEvent, UsbHidKeyboard, UsbHidMouse};
    use badger_x86_64::{
        BoundedPortBus, FakePciConfigSpace, FakePortBus, PciBdf, PciClass, PciEcamScanner,
        PciIdentity, PCI_CLASS_MASS_STORAGE, PCI_CLASS_SERIAL_BUS, PCI_PROGIF_AHCI,
        PCI_PROGIF_XHCI, PCI_SUBCLASS_SATA, PCI_SUBCLASS_USB, PCI_VENDOR_INTEL,
    };

    // 1. Surface Pro 3 PCIe topology: 00:14.0 Intel 8 Series xHCI (64-bit BAR0) +
    //    00:1f.2 Intel 8 Series SATA AHCI (BAR5).
    let mut pci = FakePciConfigSpace::<8>::new();
    assert!(pci.insert_bar0_device(
        PciBdf::new(0, 0x14, 0).unwrap(),
        PciIdentity::new(PCI_VENDOR_INTEL, 0x9C31),
        PciClass::new(
            PCI_CLASS_SERIAL_BUS,
            PCI_SUBCLASS_USB,
            PCI_PROGIF_XHCI,
            0x04
        ),
        0x0000_0000_F7E0_0000,
    ));
    assert!(pci.insert_device(
        PciBdf::new(0, 0x1f, 0).unwrap(),
        PCI_VENDOR_INTEL,
        0x9C43,
        0x06,
        0x01,
        0x00,
        0x04,
        true,
        0,
    ));
    assert!(pci.insert_device(
        PciBdf::new(0, 0x1f, 2).unwrap(),
        PCI_VENDOR_INTEL,
        0x9C03,
        PCI_CLASS_MASS_STORAGE,
        PCI_SUBCLASS_SATA,
        PCI_PROGIF_AHCI,
        0x04,
        false,
        0xF7E1_2000,
    ));

    let scanner = PciEcamScanner::new(pci, 0, 0);
    let xhci = scanner.find_xhci_controller().unwrap().expect("xHCI found");
    assert_eq!(xhci.device_id(), 0x9C31);
    assert_eq!(xhci.bar0_phys(), 0x0000_0000_F7E0_0000);
    let ahci = scanner.find_ahci_controller().unwrap().expect("AHCI found");
    assert_eq!(ahci.device_id(), 0x9C03);
    assert_eq!(ahci.bar5_phys(), 0xF7E1_2000);

    // 2. PS/2 i8042 is absent on Surface Pro 3 (0xFF floating bus) -> fails fast & emits no ghost bytes.
    let mut ps2_data = FakePortBus::<4>::new();
    let mut ps2_cmd = FakePortBus::<4>::new();
    ps2_cmd.preload(PS2_STATUS_CMD_PORT, u32::from(STATUS_BUS_ABSENT));
    let mut i8042 = I8042Controller::new(
        BoundedPortBus::new(&mut ps2_data, PS2_DATA_PORT, 1),
        BoundedPortBus::new(&mut ps2_cmd, PS2_STATUS_CMD_PORT, 1),
    );
    assert_eq!(i8042.initialize(), Err(Ps2Fault::ControllerAbsent));
    assert_eq!(i8042.poll_byte().unwrap(), None);

    // 3. USB HID Boot Keyboard + Mouse drive the hardware-blind GatedDesktop on 2160x1440 Live Demo.
    let mut disk = FakeRamDisk::<128>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x5350_0003,
    ));
    let demo = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision_live_demo(0x5350_0003)
        .unwrap();
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let dyn_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();
    let mut gated = GatedDesktop::live_demo_welcome(
        mounted,
        FakeMachinePower::new(),
        dyn_vault,
        demo,
        WelcomeNote::new("Badger OS", "Surface Pro 3", "Live Demo"),
    );

    let screen = ScreenSize::new(2160, 1440);
    let mut kbd = UsbHidKeyboard::with_layout(HidLayout::EnUs);
    let mut mouse = UsbHidMouse::new(2160, 1440);
    let mut out = [InputEvent::typed(' '); 6];

    // Alt + Space opens Intent Search over USB HID Boot Protocol (Left Alt = 0x04, Space = 0x2C).
    let n = kbd.decode_report(&[0x04, 0, 0x2C, 0, 0, 0, 0, 0], &mut out);
    assert_eq!(n, 1);
    assert!(gated.apply(out[0], screen));

    // Release keys, then type "hi" (usage 0x0B='h', 0x0C='i').
    assert_eq!(kbd.decode_report(&[0; 8], &mut out), 0);
    let n = kbd.decode_report(&[0, 0, 0x0B, 0x0C, 0, 0, 0, 0], &mut out);
    assert_eq!(n, 2);
    assert!(gated.apply(out[0], screen));
    assert!(gated.apply(out[1], screen));

    let desktop = gated.active_desktop().expect("active desktop");
    assert_eq!(desktop.search_visibility(), SearchVisibility::Open);
    assert_eq!(desktop.search_query(), "hi");

    // USB mouse motion updates cursor cleanly inside 2160x1440 bounds.
    assert_eq!(
        mouse.decode_report(&[0, 10, 5]),
        Some(UsbHidEvent::PointerMoved { x: 1090, y: 725 })
    );
}

#[test]
fn surface_pro3_i2c_hid_touch_tap_opens_intent_search_on_gated_desktop() {
    use core::cell::RefCell;

    use badger_compositor::{DesktopLayoutMetrics, SearchVisibility};
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, MountedDesktop,
        ScreenSize, WelcomeNote,
    };
    use badger_i2c_hid::{FakeI2cBus, I2cAddress, I2cHidTouch, TouchEvent, I2C_HID_DESC_LEN};
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
    use badger_x86_64::FakeNanoClock;

    const SURFACE_W: u32 = 2160;
    const SURFACE_H: u32 = 1440;

    // 1. Initialize live-demo GatedDesktop at native Surface Pro 3 resolution (2160x1440).
    let mut disk = FakeRamDisk::<128>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x5350_3007,
    ));
    let demo = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision_live_demo(0x5350_3007)
        .unwrap();
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let dyn_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();
    let mut gated = GatedDesktop::live_demo_welcome(
        mounted,
        FakeMachinePower::new(),
        dyn_vault,
        demo,
        WelcomeNote::new("Badger OS", "Surface Pro 3", "I2C-HID Touch"),
    );

    // 2. Compute center pixel of the persistent top Intent Search bar on 2160x1440.
    let metrics = DesktopLayoutMetrics::compute(
        SURFACE_W,
        SURFACE_H,
        gated.active_desktop().expect("active desktop").workspace(),
    );
    let search_bar = metrics.search_bar().expect("persistent search bar rect");
    let tap_px_x = search_bar.x() + search_bar.width() / 2;
    let tap_px_y = search_bar.y() + search_bar.height() / 2;

    // Convert target framebuffer pixel into N-trig digitizer logical units (0..=9600, 0..=7200).
    let raw_x =
        ((u64::from(tap_px_x) * 9600 + u64::from(SURFACE_W - 2)) / u64::from(SURFACE_W - 1)) as u16;
    let raw_y =
        ((u64::from(tap_px_y) * 7200 + u64::from(SURFACE_H - 2)) / u64::from(SURFACE_H - 1)) as u16;

    // 3. Script full HID-over-I2C 1.0 handshake + N-trig Touch Screen report descriptor + tap frame.
    const NTRIG_TOUCH_DESC: &[u8] = &[
        0x05, 0x0D, 0x09, 0x04, 0xA1, 0x01, 0x85, 0x04, 0x09, 0x22, 0xA1, 0x02, 0x09, 0x42, 0x15,
        0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, 0x75, 0x07, 0x95, 0x01, 0x81, 0x03,
        0x05, 0x01, 0x09, 0x30, 0x15, 0x00, 0x26, 0x80, 0x25, 0x75, 0x10, 0x95, 0x01, 0x81, 0x02,
        0x09, 0x31, 0x26, 0x20, 0x1C, 0x75, 0x10, 0x95, 0x01, 0x81, 0x02, 0xC0, 0xC0,
    ];
    let mut hid_desc = [0u8; I2C_HID_DESC_LEN];
    hid_desc[0..2].copy_from_slice(&0x001Eu16.to_le_bytes());
    hid_desc[2..4].copy_from_slice(&0x0100u16.to_le_bytes());
    hid_desc[4..6].copy_from_slice(&(NTRIG_TOUCH_DESC.len() as u16).to_le_bytes());
    hid_desc[6..8].copy_from_slice(&0x0002u16.to_le_bytes());
    hid_desc[8..10].copy_from_slice(&0x0003u16.to_le_bytes());
    hid_desc[10..12].copy_from_slice(&96u16.to_le_bytes());
    hid_desc[16..18].copy_from_slice(&0x0005u16.to_le_bytes());
    hid_desc[20..22].copy_from_slice(&0x1B96u16.to_le_bytes());
    hid_desc[22..24].copy_from_slice(&0x1B05u16.to_le_bytes());

    let mut tap_frame = [0u8; 96];
    tap_frame[0..2].copy_from_slice(&8u16.to_le_bytes());
    tap_frame[2] = 0x04; // Touch Screen Report ID
    tap_frame[3] = 0x01; // Tip Switch = down
    tap_frame[4..6].copy_from_slice(&raw_x.to_le_bytes());
    tap_frame[6..8].copy_from_slice(&raw_y.to_le_bytes());

    let mut bus = FakeI2cBus::<8, 4>::new();
    bus.push_reply(&hid_desc);
    bus.push_reply(&[0x00, 0x00]); // Reset sentinel
    bus.push_reply(NTRIG_TOUCH_DESC);
    bus.push_reply(&tap_frame);

    let clock = FakeNanoClock::stepping(0, 1_000_000);
    let mut touch = I2cHidTouch::initialize(
        bus,
        I2cAddress::new(0x07).unwrap(),
        &clock,
        SURFACE_W,
        SURFACE_H,
    )
    .unwrap();

    // 4. Feed decoded TouchEvent::Tap into GatedDesktop and verify Intent Search opens!
    let ev = touch.poll().expect("expected decoded finger tap");
    assert!(matches!(ev, TouchEvent::Tap { .. }));
    let click = ev.into_click().expect("tap maps to PointerClick");
    let screen = ScreenSize::new(SURFACE_W, SURFACE_H);
    assert!(gated.apply(click, screen));
    let desktop = gated.active_desktop().expect("active desktop");
    assert_eq!(desktop.search_visibility(), SearchVisibility::Open);
}

#[test]
fn x86_64_surface_pro_3_docked_virtual_keyboard_types_and_toggles_text_editor_modes() {
    use core::cell::RefCell;

    use badger_compositor::{
        AppHost, Framebuffer, InputEvent, KeyCap, KeyCode, KeyboardDock, Rect, SearchVisibility,
        SliceFramebuffer, StatusTelemetry, ViewportFramebuffer, VirtualKeyInput, VirtualKeyOutcome,
        VirtualKeyQuery, VirtualKeyboard, VirtualKeyboardLayout,
    };
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, MountedDesktop,
        ScreenSize, WelcomeNote,
    };
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};

    const W: u32 = 1024;
    const H: u32 = 768;
    let dock = KeyboardDock::for_screen(W, H);
    let view_h = dock.viewport_height();
    let panel = dock.panel();
    let screen = ScreenSize::new(W, view_h);

    let mut disk = FakeRamDisk::<128>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x5350_3008,
    ));
    let demo = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision_live_demo(0x5350_3008)
        .unwrap();
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let dyn_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();
    let mut gated = GatedDesktop::live_demo_welcome(
        mounted,
        FakeMachinePower::new(),
        dyn_vault,
        demo,
        WelcomeNote::new("Touch Note", "Surface Pro 3", "hello"),
    );
    let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);

    // 1. Render split screen: desktop in top ViewportFramebuffer + docked VirtualKeyboard below.
    let mut pixels = vec![0u32; (W * H) as usize];
    let mut fb = SliceFramebuffer::new(&mut pixels, W, H).unwrap();
    {
        let mut viewport = ViewportFramebuffer::new(&mut fb, Rect::new(0, 0, W, view_h));
        let _ = gated.render_into(
            &mut viewport,
            StatusTelemetry::without_date("12:00", false, 100),
        );
    }
    kbd.draw_into(&mut fb, panel, gated.active_visual().resolved_theme());
    assert_ne!(fb.get_pixel(16, 16).raw(), 0);
    assert_ne!(fb.get_pixel(panel.x() + 24, panel.y() + 24).raw(), 0);

    // 2. Type "Hi" via sticky SHIFT + 'h', then 'i' into the focused text editor (Write mode).
    let (sx, sy) = kbd.key_center(panel, VirtualKeyQuery::Shift).unwrap();
    assert_eq!(
        kbd.handle(
            panel,
            VirtualKeyInput::Click {
                x: sx,
                y: sy,
                now_ms: 0
            }
        ),
        VirtualKeyOutcome::Repaint
    );

    let (hx, hy) = kbd
        .key_center(
            panel,
            VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('h'))),
        )
        .unwrap();
    let h_outcome = kbd.handle(
        panel,
        VirtualKeyInput::Click {
            x: hx,
            y: hy,
            now_ms: 10,
        },
    );
    assert!(h_outcome.needs_repaint());
    let h_stroke = h_outcome.stroke().expect("expected 'H' key stroke");
    assert!(gated.apply(InputEvent::Key(h_stroke), screen));

    let (ix, iy) = kbd
        .key_center(
            panel,
            VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('i'))),
        )
        .unwrap();
    let i_stroke = kbd
        .handle(
            panel,
            VirtualKeyInput::Click {
                x: ix,
                y: iy,
                now_ms: 20,
            },
        )
        .stroke()
        .expect("expected 'i' key stroke");
    assert!(gated.apply(InputEvent::Key(i_stroke), screen));

    let focused_id = gated
        .active_desktop()
        .expect("active desktop")
        .workspace()
        .focused_id()
        .expect("focused welcome note");
    assert_eq!(gated.apps().note_text(focused_id), Some("Hihello"));
    assert_eq!(
        gated
            .apps()
            .shortcut_sheet(focused_id)
            .expect("write shortcut sheet")
            .title(),
        "TEXT · WRITE"
    );

    // 3. Tap ESC on the virtual keyboard -> switches badger-text to Navigate mode.
    let (ex, ey) = kbd
        .key_center(panel, VirtualKeyQuery::Key(KeyCode::Escape))
        .unwrap();
    let esc_stroke = kbd
        .handle(
            panel,
            VirtualKeyInput::Click {
                x: ex,
                y: ey,
                now_ms: 30,
            },
        )
        .stroke()
        .expect("expected Escape key stroke");
    assert!(gated.apply(InputEvent::Key(esc_stroke), screen));
    assert_eq!(
        gated
            .apps()
            .shortcut_sheet(focused_id)
            .expect("navigate shortcut sheet")
            .title(),
        "TEXT · NAVI"
    );

    // 4. Tap sticky ALT + SPACE on the virtual keyboard -> opens Intent Search.
    let (ax, ay) = kbd.key_center(panel, VirtualKeyQuery::Alt).unwrap();
    assert_eq!(
        kbd.handle(
            panel,
            VirtualKeyInput::Click {
                x: ax,
                y: ay,
                now_ms: 40
            }
        ),
        VirtualKeyOutcome::Repaint
    );
    let (sp_x, sp_y) = kbd
        .key_center(
            panel,
            VirtualKeyQuery::Key(KeyCode::Char(KeyCap::uniform(' '))),
        )
        .unwrap();
    let alt_space = kbd
        .handle(
            panel,
            VirtualKeyInput::Click {
                x: sp_x,
                y: sp_y,
                now_ms: 50,
            },
        )
        .stroke()
        .expect("expected Alt+Space key stroke");
    assert!(gated.apply(InputEvent::Key(alt_space), screen));
    assert_eq!(
        gated
            .active_desktop()
            .expect("active desktop")
            .search_visibility(),
        SearchVisibility::Open
    );
}

#[test]
fn x86_64_surface_pro_3_2160x1440_double_buffered_selective_regions_avoid_full_redraws() {
    use core::cell::RefCell;

    use badger_compositor::{
        InputEvent, KeyCap, KeyCode, KeyboardDock, StatusTelemetry, ViewportFramebuffer,
        VirtualKeyInput, VirtualKeyOutcome, VirtualKeyQuery, VirtualKeyboard,
        VirtualKeyboardLayout,
    };
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, MountedDesktop,
        ScreenSize, WelcomeNote,
    };
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
    use badger_x86_64::{DoubleBufferedFramebuffer, GopFramebuffer, UefiFramebuffer};

    const W: u32 = 2160;
    const H: u32 = 1440;
    const PIXELS: usize = (W as usize) * (H as usize);
    let dock = KeyboardDock::for_screen(W, H);
    let view_h = dock.viewport_height();
    let viewport_rect = dock.viewport();
    let panel = dock.panel();
    let screen = ScreenSize::new(W, view_h);

    let mut disk = FakeRamDisk::<128>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x5350_3009,
    ));
    let demo = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision_live_demo(0x5350_3009)
        .unwrap();
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let dyn_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();
    let mut gated = GatedDesktop::live_demo_welcome(
        mounted,
        FakeMachinePower::new(),
        dyn_vault,
        demo,
        WelcomeNote::new("HiDPI Touch", "Surface Pro 3", "hello"),
    );
    let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);

    let mut front_pixels = vec![0u32; PIXELS];
    let mut back_pixels = vec![0u32; PIXELS];
    let mut presented_pixels = vec![0u32; PIXELS];
    let gop = GopFramebuffer::new(
        UefiFramebuffer::new(0xE000_0000, W, H, W),
        &mut front_pixels,
    )
    .unwrap();
    let mut db =
        DoubleBufferedFramebuffer::new(gop, &mut back_pixels, &mut presented_pixels).unwrap();

    // 1. Initial full-frame sync at native 2160×1440 (3,110,400 pixels > legacy 1920×1080 cap).
    {
        let mut viewport = ViewportFramebuffer::new(&mut db, viewport_rect);
        let _ = gated.render_into(
            &mut viewport,
            StatusTelemetry::without_date("12:00", false, 100),
        );
    }
    kbd.draw_into(&mut db, panel, gated.active_visual().resolved_theme());
    let initial = db.present();
    assert_eq!(initial.pixels_flushed(), PIXELS as u64);

    // 2. Typing a regular letter repaints & flushes ONLY inside the upper desktop viewport.
    let (ax, ay) = kbd
        .key_center(
            panel,
            VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('a'))),
        )
        .unwrap();
    let stroke = kbd
        .handle(
            panel,
            VirtualKeyInput::Click {
                x: ax,
                y: ay,
                now_ms: 0,
            },
        )
        .stroke()
        .expect("expected unmodified 'a' tap");
    assert!(gated.apply(InputEvent::Key(stroke), screen));
    {
        let mut viewport = ViewportFramebuffer::new(&mut db, viewport_rect);
        let _ = gated.render_into(
            &mut viewport,
            StatusTelemetry::without_date("12:00", false, 100),
        );
    }
    let typing_report = db.present_region(viewport_rect);
    let typing_dirty = typing_report.dirty().expect("typed glyph dirty rect");
    assert!(typing_dirty.bottom() <= view_h);
    assert!(typing_report.pixels_flushed() < (PIXELS as u64) / 20);

    // 3. Tapping sticky SHIFT repaints & flushes ONLY inside the bottom virtual keyboard panel.
    let (sx, sy) = kbd.key_center(panel, VirtualKeyQuery::Shift).unwrap();
    assert_eq!(
        kbd.handle(
            panel,
            VirtualKeyInput::Click {
                x: sx,
                y: sy,
                now_ms: 10
            }
        ),
        VirtualKeyOutcome::Repaint
    );
    kbd.draw_into(&mut db, panel, gated.active_visual().resolved_theme());
    let shift_report = db.present_region(panel);
    let shift_dirty = shift_report.dirty().expect("shift highlight dirty rect");
    assert!(shift_dirty.y() >= panel.y());
    assert!(shift_report.pixels_flushed() > 0);
}

#[test]
fn surface_pro3_hidpi_2x_display_scale_renders_crisp_ui_and_maps_touch_taps_and_global_text_scale()
{
    use core::cell::RefCell;

    use badger_abi::LanguageTag;
    use badger_compositor::{
        DesktopLayoutMetrics, DisplayScale, Framebuffer, InputEvent, KeyCap, KeyCode, KeyStroke,
        KeyboardDock, Modifiers, SearchVisibility, SliceFramebuffer, StatusTelemetry, TextScale,
        ThemeMode, ViewportFramebuffer, VirtualKeyboard, VirtualKeyboardLayout,
    };
    use badger_core::FakeMachinePower;
    use badger_desktop::{
        AccountName, AccountVault, DesktopAuthority, DesktopHostSlot, DesktopStorageSlots,
        GatedDesktop, MountedDesktop, ScreenSize, WelcomeNote,
    };
    use badger_storage::{
        ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault,
    };
    use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
    use badger_workspace::TaskKind;

    const SURFACE_W: u32 = 2160;
    const SURFACE_H: u32 = 1440;

    let type_text =
        |gated: &mut GatedDesktop<'_, FakeMachinePower>, screen: ScreenSize, s: &str| {
            for ch in s.chars() {
                assert!(gated.apply(InputEvent::typed(ch), screen));
            }
        };

    // 1. Surface Pro 3 (2160×1440) selects 2× HiDPI DisplayScale and renders NATIVELY into the
    //    full physical upper viewport (2160×893) above the permanently docked VirtualKeyboard.
    let display_scale = DisplayScale::for_dimensions(SURFACE_W, SURFACE_H);
    assert_eq!(display_scale.factor(), 2);
    let dock = KeyboardDock::for_screen(SURFACE_W, SURFACE_H);
    let viewport_rect = dock.viewport();
    let panel_rect = dock.panel();
    let native_screen = ScreenSize::new(viewport_rect.width(), viewport_rect.height());
    assert_eq!(native_screen.width(), 2160);
    assert_eq!(native_screen.height(), 893);

    let mut disk = FakeRamDisk::<256>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 256, 48, 48, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x5350_3010,
    ));
    let owner_name = AccountName::parse("Owner").unwrap();
    let (accounts, authority, owner_session) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision(0x5350_3010, owner_name, b"surface-secret")
        .unwrap();
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let dyn_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;

    let mut pixels = vec![0u32; (SURFACE_W as usize) * (SURFACE_H as usize)];
    {
        let mut storage = DesktopStorageSlots::new();
        let mut host_slot = DesktopHostSlot::new();
        let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();
        let mut gated = GatedDesktop::unlocked_owner_welcome(
            mounted,
            FakeMachinePower::new(),
            authority,
            accounts,
            dyn_vault,
            owner_session,
            WelcomeNote::new("Surface Pro 3", "HiDPI", "Ready"),
        );
        gated.set_display_scale(display_scale);
        assert_eq!(gated.active_visual().ui_scale().factor(), 2);

        // 2. Render natively at 2160×893 (UiScale = 2) + docked VirtualKeyboard below.
        let mut fb = SliceFramebuffer::new(&mut pixels, SURFACE_W, SURFACE_H).unwrap();
        let std_report = {
            let mut viewport = ViewportFramebuffer::new(&mut fb, viewport_rect);
            gated.render_into(
                &mut viewport,
                StatusTelemetry::without_date("14:32", true, 95),
            )
        };
        let kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);
        kbd.draw_into(&mut fb, panel_rect, gated.active_visual().resolved_theme());
        assert!(std_report.is_some());

        // Verify smooth anti-aliased HiDPI typography produces blended intermediate colors inside
        // the native 2× status pill (not only 2 flat binary pixel values).
        let std_metrics = DesktopLayoutMetrics::compute_with_ui_scale(
            native_screen.width(),
            native_screen.height(),
            gated.active_desktop().unwrap().workspace(),
            gated.active_visual().ui_scale(),
        );
        let std_pill = std_metrics.pill().expect("status pill");
        let mut unique_luma = [0u16; 16];
        let mut unique_count = 0usize;
        for py in std_pill.bounds().y()..std_pill.bounds().bottom() {
            for px in std_pill.bounds().x()..std_pill.bounds().right() {
                let c = fb.get_pixel(px, py);
                let luma = u16::from(c.red()) + u16::from(c.green()) + u16::from(c.blue());
                if !unique_luma[..unique_count].contains(&luma) && unique_count < unique_luma.len()
                {
                    unique_luma[unique_count] = luma;
                    unique_count += 1;
                }
            }
        }
        assert!(
            unique_count >= 5,
            "native HiDPI SmoothFont + SDF pill icons should produce anti-aliased luminance ramp, got {unique_count}"
        );

        // 3. Direct physical touch tap on the 2×-density Settings gear opens System Settings.
        let settings_btn = std_pill.settings_button().expect("settings button");
        assert!(gated.apply(
            InputEvent::click(
                settings_btn.x() + settings_btn.width() / 2,
                settings_btn.y() + settings_btn.height() / 2,
            ),
            native_screen
        ));
        let ws = gated.active_desktop().unwrap().workspace();
        let focused_kind = ws
            .focused_id()
            .and_then(|id| ws.task(id))
            .expect("focused task")
            .kind();
        assert_eq!(focused_kind, TaskKind::Settings);

        // 4. Cycling Theme (Enter on Settings Row 0 -> Dark), Text Size (Ctrl+= -> Large,
        //    UiScale=3), and Keyboard layout (DE-QWERTZ via status-bar pill, leaving UI language EN)
        //    scales ALL desktop chrome while keeping top bar side-by-side on native 2160×893, AND
        //    persists to both encrypted USER_SETTINGS_ROOT and lockscreen DEVICE_PREFS_ROOT!
        let ctrl_plus = KeyStroke::new(KeyCode::Char(KeyCap::uniform('=')), Modifiers::CTRL, None);
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), native_screen));
        assert!(gated.apply(InputEvent::Key(ctrl_plus), native_screen));
        // Tap top-left Keyboard layout trigger directly to switch keyboard to DE-QWERTZ without
        // changing the system UI language.
        let lg_metrics = DesktopLayoutMetrics::compute_with_ui_scale(
            native_screen.width(),
            native_screen.height(),
            gated.active_desktop().unwrap().workspace(),
            gated.active_visual().ui_scale(),
        );
        let lg_top = lg_metrics.top_bar().expect("top bar");
        assert!(
            !lg_top.is_stacked(),
            "Large text scale (UiScale=3) on Surface Pro 3 native 2160×893 must stay side-by-side"
        );
        assert!(lg_top.pill().unwrap().bounds().height() > std_pill.bounds().height());
        assert!(
            lg_metrics.overlays().command_bar().unwrap().height()
                > std_metrics.overlays().command_bar().unwrap().height()
        );
        let kbd_btn = lg_top
            .pill()
            .unwrap()
            .keyboard_button()
            .expect("keyboard button");
        assert!(gated.apply(
            InputEvent::click(
                kbd_btn.x() + kbd_btn.width() / 2,
                kbd_btn.y() + kbd_btn.height() / 2,
            ),
            native_screen
        ));
        assert_eq!(gated.active_visual().theme(), ThemeMode::Dark);
        assert_eq!(gated.active_visual().text_scale(), TextScale::Large);
        assert_eq!(gated.active_visual().ui_scale().factor(), 3);
        assert_eq!(gated.active_language(), LanguageTag::EN);
        assert_eq!(
            gated.active_keyboard(),
            badger_desktop::KeyboardLayout::DeQwertz
        );

        // 5. Physical touch tap on the scaled Search Bar opens Intent Search.
        let lg_search = lg_top.search_bar();
        assert!(gated.apply(
            InputEvent::click(
                lg_search.x() + lg_search.width() / 2,
                lg_search.y() + lg_search.height() / 2,
            ),
            native_screen
        ));
        assert_eq!(
            gated.active_desktop().unwrap().search_visibility(),
            SearchVisibility::Open
        );
        assert!(gated.apply(InputEvent::plain(KeyCode::Escape), native_screen));

        // 6. Create a second user "Alice" via Operator Console so we can verify per-realm isolation.
        assert!(gated.apply(InputEvent::alt('o'), native_screen));
        type_text(&mut gated, native_screen, "surface-secret");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), native_screen));
        assert!(gated.apply(InputEvent::typed('n'), native_screen));
        type_text(&mut gated, native_screen, "Alice");
        assert!(gated.apply(InputEvent::plain(KeyCode::Tab), native_screen));
        type_text(&mut gated, native_screen, "alice-secret");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), native_screen));
        assert_eq!(gated.accounts().len(), 2);

        // Log out -> RealmGate lockscreen retains Owner's Dark + Large + 2× DisplayScale!
        assert!(gated.apply(InputEvent::alt('p'), native_screen));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), native_screen));
        assert!(gated.is_locked());
        assert_eq!(gated.active_visual().theme(), ThemeMode::Dark);
        assert_eq!(gated.active_visual().text_scale(), TextScale::Large);
        assert_eq!(gated.active_visual().display_scale(), display_scale);
    }

    // 7. Simulated cold reboot: mount a fresh GatedDesktop::locked from the SAME EncryptedRealmVault!
    let reloaded_accounts = AccountVault::new(&mut *vault_cell.borrow_mut())
        .load()
        .unwrap()
        .expect("persisted accounts");
    let reloaded_auth =
        DesktopAuthority::from_operator_console(reloaded_accounts.into_operator_console().unwrap());
    let mut storage2 = DesktopStorageSlots::new();
    let mut host_slot2 = DesktopHostSlot::new();
    let mounted2 = MountedDesktop::mount(dyn_store, &mut storage2, &mut host_slot2).unwrap();
    let mut rebooted = GatedDesktop::locked(
        mounted2,
        FakeMachinePower::new(),
        reloaded_auth,
        reloaded_accounts,
        dyn_vault,
    );
    rebooted.set_display_scale(display_scale);

    // Lockscreen immediately restored Dark + Large from DEVICE_PREFS_ROOT + 2× hardware DisplayScale!
    assert!(rebooted.is_locked());
    assert_eq!(rebooted.active_visual().theme(), ThemeMode::Dark);
    assert_eq!(rebooted.active_visual().text_scale(), TextScale::Large);
    assert_eq!(rebooted.active_visual().ui_scale().factor(), 3);

    // Log back in as Owner -> encrypted RealmSettingsStore restores Dark + Large + DE-QWERTZ + EN + 2×!
    type_text(&mut rebooted, native_screen, "surface-secret");
    assert!(rebooted.apply(InputEvent::plain(KeyCode::Enter), native_screen));
    assert!(!rebooted.is_locked());
    assert_eq!(rebooted.active_visual().theme(), ThemeMode::Dark);
    assert_eq!(rebooted.active_visual().text_scale(), TextScale::Large);
    assert_eq!(rebooted.active_visual().ui_scale().factor(), 3);
    assert_eq!(rebooted.active_language(), LanguageTag::EN);
    assert_eq!(
        rebooted.active_keyboard(),
        badger_desktop::KeyboardLayout::DeQwertz
    );

    // Log out and log in as Alice -> strict per-user realm isolation (clean Light + Standard + EN + US-QWERTY)!
    assert!(rebooted.apply(InputEvent::alt('p'), native_screen));
    assert!(rebooted.apply(InputEvent::plain(KeyCode::Enter), native_screen));
    assert!(rebooted.is_locked());
    assert!(rebooted.apply(InputEvent::plain(KeyCode::ArrowDown), native_screen));
    assert_eq!(rebooted.gate_user_label(), Some("Alice"));
    type_text(&mut rebooted, native_screen, "alice-secret");
    assert!(rebooted.apply(InputEvent::plain(KeyCode::Enter), native_screen));
    assert!(!rebooted.is_locked());
    assert_eq!(rebooted.active_visual().theme(), ThemeMode::Light);
    assert_eq!(rebooted.active_visual().text_scale(), TextScale::Standard);
    assert_eq!(rebooted.active_visual().display_scale(), display_scale);
    assert_eq!(rebooted.active_visual().ui_scale().factor(), 2);
    assert_eq!(rebooted.active_language(), LanguageTag::EN);
    assert_eq!(
        rebooted.active_keyboard(),
        badger_desktop::KeyboardLayout::UsQwerty
    );
}
