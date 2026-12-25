use super::super::*;

#[test]
fn linux_sim_badger_store_crash_injection_merkle_gc_and_virtio_bridge() {
    use badger_store::{
        BlockDevice as StoreBlockDevice, BlockId, BootTarget, CountedDevice, CrashInjectedDevice,
        CrashPolicy, DeviceFault, LogStore, ObjectStore, RootId, StoreFault, BLOCK_SIZE,
    };
    use badger_virtio::{BlockDevice as VirtioBlockDevice, BlockFault, FakeBlockDevice, SectorId};

    /// Thin adapter bridging `badger-virtio::BlockDevice` into `badger-store::BlockDevice`.
    struct VirtioStoreBridge<B>(B);

    fn snapshot_virtio(
        src: &mut VirtioStoreBridge<FakeBlockDevice<48>>,
    ) -> VirtioStoreBridge<FakeBlockDevice<48>> {
        let mut dst = VirtioStoreBridge(FakeBlockDevice::<48>::new());
        let mut buf = [0u8; BLOCK_SIZE];
        for idx in 0..src.block_count() {
            src.read_block(BlockId::new(idx), &mut buf).unwrap();
            dst.write_block(BlockId::new(idx), &buf).unwrap();
        }
        dst.flush().unwrap();
        dst
    }

    impl<B: VirtioBlockDevice> StoreBlockDevice for VirtioStoreBridge<B> {
        fn block_count(&self) -> u64 {
            self.0.sector_count()
        }

        fn read_block(
            &mut self,
            id: BlockId,
            buf: &mut [u8; BLOCK_SIZE],
        ) -> Result<(), DeviceFault> {
            self.0
                .read_sector(SectorId::new(id.raw()), buf)
                .map_err(|e| match e {
                    BlockFault::OutOfBounds { limit, .. } => {
                        DeviceFault::OutOfBounds { block: id, limit }
                    }
                    BlockFault::ReadOnly => DeviceFault::ReadOnly,
                    _ => DeviceFault::IoError,
                })
        }

        fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
            self.0
                .write_sector(SectorId::new(id.raw()), buf)
                .map_err(|e| match e {
                    BlockFault::OutOfBounds { limit, .. } => {
                        DeviceFault::OutOfBounds { block: id, limit }
                    }
                    BlockFault::ReadOnly => DeviceFault::ReadOnly,
                    _ => DeviceFault::IoError,
                })
        }

        fn flush(&mut self) -> Result<(), DeviceFault> {
            self.0.flush().map_err(|_| DeviceFault::IoError)
        }
    }

    // 1. Format on top of VirtIO block bridge + CountedDevice + CrashInjectedDevice
    let mut raw_virtio = VirtioStoreBridge(FakeBlockDevice::<48>::new());
    let mut crash_dev = CrashInjectedDevice::<_, 16>::new(&mut raw_virtio, CrashPolicy::Healthy);
    let mut counted = CountedDevice::new(&mut crash_dev);
    let (bundle_bytes, bundle_root, data_v1, sys_v1) = {
        let mut store = LogStore::<_, 46, 16>::format(&mut counted, 6).unwrap();
        store.device_mut().reset_counters();

        // 2. Batched group commit: multi-chunk Merkle bundle + app data + system root v1
        let mut bundle_bytes = [0u8; 2_400];
        for (i, b) in bundle_bytes.iter_mut().enumerate() {
            *b = ((i * 17) ^ 0x5a) as u8;
        }
        let bundle_root = store.put_object(&bundle_bytes).unwrap();
        let data_v1 = store.put_object(b"app-state-v1").unwrap();
        let sys_v1 = store.put_object(b"badger-system-v1").unwrap();
        store.set_root(RootId::new(10), bundle_root).unwrap();
        store.set_root(RootId::new(11), data_v1).unwrap();
        store.pin_root(data_v1).unwrap();
        store.stage_system_root(sys_v1).unwrap();

        // Zero writes until group commit!
        assert_eq!(store.device().writes(), 0);
        let receipt = store.commit().unwrap();
        assert!(receipt.superblock_flipped());
        assert_eq!(store.device().superblock_writes(), 1);

        // Confirm system root v1 on healthy boot
        assert_eq!(store.begin_boot().unwrap(), BootTarget::Pending(sys_v1));
        store.confirm_system_root().unwrap();
        store.commit().unwrap();
        assert_eq!(store.begin_boot().unwrap(), BootTarget::Confirmed(sys_v1));
        (bundle_bytes, bundle_root, data_v1, sys_v1)
    };

    // 3. Exhaustive crash-injection matrix across every write # during a commit (including torn superblock)
    for fail_write in 1..=4 {
        for torn_bytes in [0usize, 64, 256, 480] {
            let mut clone_disk = snapshot_virtio(&mut raw_virtio);
            let mut sim_dev =
                CrashInjectedDevice::<_, 16>::new(&mut clone_disk, CrashPolicy::Healthy);
            let (data_v2, commit_res) = {
                let mut s = LogStore::<_, 46, 16>::mount(&mut sim_dev).unwrap();
                let data_v2 = s.put_object(b"app-state-v2-crashed").unwrap();
                s.set_root(RootId::new(11), data_v2).unwrap();
                s.device_mut().arm(CrashPolicy::FailOnWrite {
                    write_number: fail_write,
                    torn_bytes,
                });
                (data_v2, s.commit())
            };
            sim_dev.power_cycle();

            let mut recovered = LogStore::<_, 46, 16>::mount(&mut sim_dev).unwrap();
            let mut check_bundle = [0u8; 2_400];
            let n = recovered
                .read_object(bundle_root, &mut check_bundle)
                .unwrap();
            assert_eq!(n, 2_400);
            assert_eq!(check_bundle, bundle_bytes);

            let resolved = recovered.resolve_root(RootId::new(11)).unwrap();
            if commit_res.is_ok() {
                assert_eq!(resolved, data_v2);
            } else {
                assert_eq!(resolved, data_v1);
            }
        }
    }

    // 4. Pending system update crash -> automatic fallback to confirmed v1
    let mut crash_dev = CrashInjectedDevice::<_, 16>::new(&mut raw_virtio, CrashPolicy::Healthy);
    {
        let mut s = LogStore::<_, 46, 16>::mount(&mut crash_dev).unwrap();
        let sys_v2 = s.put_object(b"badger-system-v2-panic").unwrap();
        s.stage_system_root(sys_v2).unwrap();
        s.commit().unwrap();
        assert_eq!(s.begin_boot().unwrap(), BootTarget::Pending(sys_v2));
    }

    // Simulate abrupt reboot before confirm_system_root()
    crash_dev.power_cycle();
    let before_gc_used = {
        let mut fallback = LogStore::<_, 46, 16>::mount(&mut crash_dev).unwrap();
        assert_eq!(
            fallback.begin_boot().unwrap(),
            BootTarget::Confirmed(sys_v1)
        );

        // 5. Drop container + unpin + GC with crash injection mid-GC, then recover & complete GC
        let before_gc_used = fallback.stats().log_used();
        fallback.remove_root(RootId::new(10)).unwrap();
        fallback.remove_root(RootId::new(11)).unwrap();
        fallback.unpin_root(data_v1).unwrap();
        fallback.commit().unwrap();

        fallback
            .device_mut()
            .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
        assert!(fallback.collect_garbage().is_err());
        before_gc_used
    };

    crash_dev.power_cycle();
    let mut clean = LogStore::<_, 46, 16>::mount(&mut crash_dev).unwrap();
    let report = clean.collect_garbage().unwrap();
    assert!(report.reclaimed_blocks() > 0);
    assert!(clean.stats().log_used() < before_gc_used);

    // Confirmed system root v1 is still intact and readable after GC!
    let mut sys_buf = [0u8; 32];
    let sys_len = clean.read_object(sys_v1, &mut sys_buf).unwrap();
    assert_eq!(&sys_buf[..sys_len], b"badger-system-v1");

    // Verify reserve exhaustion rejects over-allocation cleanly
    let mut filled = false;
    for i in 0u8..48 {
        let blob = [i; 128];
        let _ = clean.put_object(&blob);
        if clean.commit() == Err(StoreFault::ReserveExhausted) {
            clean.discard_batch();
            filled = true;
            break;
        }
    }
    assert!(
        filled,
        "store must enforce free-space reserve on full medium"
    );
}

#[test]
fn linux_sim_capability_storage_service_realms_portals_quotas_and_crash_safety() {
    use badger_storage::{
        AccessMode, AppId, ChaCha20Poly1305, ContainerArchive, CountedStorage, PathFault,
        PortalFault, PortalRights, QuotaFault, QuotaLimit, RealmId, RealmKey, RealmStorage,
        ScopedPath, Storage, StorageFault,
    };
    use badger_store::{CrashInjectedDevice, CrashPolicy, FakeRamDisk, LogStore};

    // 1. Mount CrashInjectedDevice -> LogStore -> RealmStorage -> CountedStorage
    let disk = FakeRamDisk::<128>::new();
    let crash_dev = CrashInjectedDevice::<_, 32>::new(disk, CrashPolicy::Healthy);
    let store = LogStore::<_, 128, 32, 16, 4>::format(crash_dev, 8).unwrap();
    let (svc, owner) = RealmStorage::<_, _, 4, 8, 8, 8, 1024, 1600>::bootstrap(
        store,
        ChaCha20Poly1305::new(),
        0x5402_A6E0_0000_0001,
    );
    let mut storage = CountedStorage::new(svc);

    let alice = RealmId::new(1).unwrap();
    let bob = RealmId::new(2).unwrap();
    let notes = AppId::new(10).unwrap();
    let viewer = AppId::new(20).unwrap();

    let alice_key =
        RealmKey::derive_from_passphrase(b"alice-passphrase", b"alice-salt", 8).unwrap();
    let bob_key = RealmKey::derive_from_passphrase(b"bob-passphrase", b"bob-salt", 8).unwrap();

    storage
        .inner_mut()
        .create_realm(&owner, alice, QuotaLimit::new(512, 10))
        .unwrap();
    storage
        .inner_mut()
        .create_realm(&owner, bob, QuotaLimit::new(512, 10))
        .unwrap();

    let alice_cap = storage.inner_mut().unlock_realm(alice, alice_key).unwrap();
    let bob_cap = storage.inner_mut().unlock_realm(bob, bob_key).unwrap();

    // 2. Confined path traversal is impossible by construction
    assert_eq!(ScopedPath::parse("../escape"), Err(PathFault::DotSegment));
    assert_eq!(
        ScopedPath::parse("/etc/shadow"),
        Err(PathFault::AbsolutePath)
    );

    // 3. Install confined notes app (bundle/ + data/) in Alice's encrypted realm
    let mut bundle = ContainerArchive::<8, 1024>::new();
    let elf_path = ScopedPath::parse("bin/notes.elf").unwrap();
    bundle.put(elf_path, b"ELF-NOTES-V1").unwrap();
    bundle
        .put(ScopedPath::parse("manifest.toml").unwrap(), b"net=offline")
        .unwrap();

    let rec = storage
        .inner_mut()
        .install_package(&alice_cap, notes, 1, &bundle, QuotaLimit::new(128, 6))
        .unwrap();

    let doc_path = ScopedPath::parse("docs/plan.md").unwrap();
    storage
        .write_data_entry(&rec.data_cap(), &doc_path, b"v1-committed-secret")
        .unwrap();

    // 4. Crash injection during write_data_entry rolls back cleanly without corrupting v1
    storage
        .inner_mut()
        .store_mut()
        .device_mut()
        .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
    assert!(storage
        .write_data_entry(&rec.data_cap(), &doc_path, b"v2-crashed-mid-flush")
        .is_err());
    storage
        .inner_mut()
        .store_mut()
        .device_mut()
        .arm(CrashPolicy::Healthy);

    let mut buf = [0u8; 64];
    let n = storage
        .read_data_entry(&rec.data_cap(), &doc_path, &mut buf)
        .unwrap();
    assert_eq!(&buf[..n], b"v1-committed-secret");

    // 5. Quota enforcement rejects oversized write without altering state
    assert!(matches!(
        storage.write_data_entry(&rec.data_cap(), &doc_path, &[0x55; 120]),
        Err(StorageFault::Quota(
            QuotaFault::ContainerBytesExceeded { .. }
        ))
    ));

    // 6. Single-file File Picker Portal grant with monotonic attenuation + revocation
    let portal_rw = storage
        .inner_mut()
        .issue_portal(&alice_cap, notes, doc_path, viewer, PortalRights::ReadWrite)
        .unwrap();
    let portal_ro = portal_rw.attenuate(PortalRights::ReadOnly).unwrap();
    assert_eq!(
        storage.write_portal(&portal_ro, b"denied"),
        Err(StorageFault::Portal(PortalFault::ReadOnlyPortal))
    );
    storage.write_portal(&portal_rw, b"v2-portal-edit").unwrap();
    let m = storage.read_portal(&portal_ro, &mut buf).unwrap();
    assert_eq!(&buf[..m], b"v2-portal-edit");

    // 7. Local ReadOnly container sharing via attenuated DataCap
    let shared_ro = rec.data_cap().attenuate(AccessMode::ReadOnly).unwrap();
    assert_eq!(
        storage.write_data_entry(&shared_ro, &doc_path, b"nope"),
        Err(StorageFault::DataReadOnly)
    );

    // 8. Crypto-shred Alice's realm -> irreversible erasure; Bob's realm remains intact
    storage.inner_mut().crypto_shred_realm(alice_cap).unwrap();
    assert_eq!(
        storage.read_data_entry(&rec.data_cap(), &doc_path, &mut buf),
        Err(StorageFault::RealmShredded(alice))
    );
    assert_eq!(
        storage.read_portal(&portal_ro, &mut buf),
        Err(StorageFault::Portal(PortalFault::RevokedOrNotFound(
            portal_ro.id()
        )))
    );
    assert!(
        storage
            .inner_mut()
            .collect_garbage()
            .unwrap()
            .reclaimed_blocks()
            > 0
    );

    let bob_rec = storage
        .inner_mut()
        .install_package(&bob_cap, notes, 1, &bundle, QuotaLimit::new(128, 6))
        .unwrap();
    storage
        .write_data_entry(&bob_rec.data_cap(), &doc_path, b"bob-isolated-ok")
        .unwrap();
    let b_len = storage
        .read_data_entry(&bob_rec.data_cap(), &doc_path, &mut buf)
        .unwrap();
    assert_eq!(&buf[..b_len], b"bob-isolated-ok");
}

#[test]
fn privacy_services_end_to_end_trusted_path_settings_clipboard_and_media() {
    use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
    use badger_privacy::{
        AuditedClipboard, AuditedConsole, AuditedMediaGate, AuditedSettings, ClipboardChannel,
        ClipboardFault, CompositorInput, DriverCapProfile, FakeSensor, GestureClipboard,
        GestureKind, HardwareMuteSwitch, LockoutConsole, MediaFault, MediaGate, NetworkBlindSensor,
        OperatorConsole, RingAuditLog, SameRealmClipboard, SecureAttentionKey, Sensor, SensorKind,
        SessionAuthority, SessionMediaGate, SettingKey, SettingValue, SettingsCatalog,
        SettingsVault, SingleConsumeClipboard, Theme, UserId, WindowId,
    };
    use badger_storage::{AccessMode, AppId, ChaCha20Poly1305, QuotaLimit, RealmId, RealmStorage};
    use badger_store::{ContentHash, FakeRamDisk, LogStore};

    // 1. Sudo-free Multi-User Login & Trusted Path Operator Console
    let owner = UserId::new(1).unwrap();
    let owner_realm = RealmId::new(1).unwrap();
    let alice = UserId::new(2).unwrap();
    let alice_realm = RealmId::new(2).unwrap();
    let bob = UserId::new(3).unwrap();
    let bob_realm = RealmId::new(3).unwrap();

    let mut sak = SecureAttentionKey::new(0x7001);
    let base_console: OperatorConsole = OperatorConsole::bootstrap(
        0x7001,
        owner,
        owner_realm,
        b"owner-trusted-pass",
        QuotaLimit::new(4096, 32),
    )
    .unwrap();
    let mut console = AuditedConsole::new(
        LockoutConsole::new(base_console, 3),
        RingAuditLog::<32>::new(),
    );

    let admin = console
        .enter_operator_console(sak.press(), b"owner-trusted-pass")
        .unwrap();
    console
        .create_user(
            &admin,
            alice,
            alice_realm,
            b"alice-pass",
            QuotaLimit::new(2048, 16),
        )
        .unwrap();
    console
        .create_user(
            &admin,
            bob,
            bob_realm,
            b"bob-pass",
            QuotaLimit::new(2048, 16),
        )
        .unwrap();
    console
        .stage_os_update(&admin, 1, ContentHash::from_bytes([0x42; 32]))
        .unwrap();
    assert_eq!(console.confirm_os_update(&admin), Ok(1));
    console.exit_operator_console(admin).unwrap();

    let alice_session = console
        .login_user(alice, b"alice-pass", ChannelHandle::new(CapSlot::new(10)))
        .unwrap();
    let call_app = AppId::new(50).unwrap();
    let share = console
        .share_container(
            &alice_session,
            bob_realm,
            call_app,
            AccessMode::ReadOnly,
            ChannelHandle::new(CapSlot::new(11)),
        )
        .unwrap();
    assert_eq!(share.mode(), AccessMode::ReadOnly);

    // 2. Protected System Settings Service: app proposal requires Trusted Path confirmation
    let settings_page = FrozenPage::new(CapSlot::new(20));
    let mut settings = AuditedSettings::new(
        SettingsVault::<8>::new(0x7001, settings_page),
        RingAuditLog::<16>::new(),
    );
    let pid = settings
        .propose(
            call_app,
            SettingKey::Theme,
            SettingValue::Theme(Theme::Dark),
        )
        .unwrap();
    assert_eq!(settings.snapshot().theme(), Theme::Light);
    let snap = settings.confirm(sak.press(), pid).unwrap();
    assert_eq!(snap.theme(), Theme::Dark);
    assert_eq!(snap.revision(), 2);

    // 3. Gesture-Only Compositor Clipboard with same-realm & single-consume decorators
    let mut input = CompositorInput::new(0x9001);
    let mut gesture_clip = GestureClipboard::new(0x9001);
    let mut same_realm = SameRealmClipboard::new(&mut gesture_clip as &mut dyn ClipboardChannel);
    let mut single = SingleConsumeClipboard::new(&mut same_realm as &mut dyn ClipboardChannel);
    let mut clipboard = AuditedClipboard::new(
        &mut single as &mut dyn ClipboardChannel,
        RingAuditLog::<16>::new(),
    );
    let win_a1 = WindowId::new(1).unwrap();
    let win_a2 = WindowId::new(2).unwrap();
    let win_b1 = WindowId::new(3).unwrap();
    let clip_page = FrozenPage::new(CapSlot::new(30));

    clipboard
        .stage(
            input.emit(GestureKind::Copy, win_a1, alice_realm),
            clip_page,
            256,
        )
        .unwrap();
    assert_eq!(
        clipboard.transfer(input.emit(GestureKind::Paste, win_b1, bob_realm)),
        Err(ClipboardFault::CrossRealmDenied {
            source: alice_realm,
            target: bob_realm
        })
    );
    let delivery = clipboard
        .transfer(input.emit(GestureKind::Paste, win_a2, alice_realm))
        .unwrap();
    assert_eq!(delivery.page(), clip_page);
    assert!(!clipboard.has_staged());

    // 4. Media/Sensor Broker: network-blind drivers, consent, indicator & DMA cut-off
    let mic = NetworkBlindSensor::new(FakeSensor::new(
        SensorKind::Microphone,
        DriverCapProfile::isolated_hardware(1, 1, 1),
        100,
    ));
    let cam = NetworkBlindSensor::new(FakeSensor::new(
        SensorKind::Camera,
        DriverCapProfile::isolated_hardware(1, 1, 1),
        200,
    ));
    let mut media = AuditedMediaGate::new(
        HardwareMuteSwitch::new(SessionMediaGate::<_, _, 4>::new(0x7001, mic, cam).unwrap()),
        RingAuditLog::<16>::new(),
    );
    let mic_cap = media
        .open_session(
            sak.press(),
            SensorKind::Microphone,
            call_app,
            win_a1,
            ChannelHandle::new(CapSlot::new(40)),
        )
        .unwrap();
    assert!(media.indicator().mic_active());
    assert_eq!(media.deliver_frame(&mic_cap).unwrap().slot().index(), 100);
    assert_eq!(media.inner_mut().mute(SensorKind::Microphone), 1);
    assert!(!media.indicator().mic_active());
    assert!(!media.inner().inner().mic_driver().inner().is_dma_active());
    assert_eq!(
        media.deliver_frame(&mic_cap),
        Err(MediaFault::HardwareMuted(SensorKind::Microphone))
    );

    // 5. Owner deletes Alice from Operator Console and purges her encrypted realm without decrypting
    console.logout_user(alice_session).unwrap();
    let disk = FakeRamDisk::<64>::new();
    let store = LogStore::<_, 64, 16, 8, 4>::format(disk, 4).unwrap();
    let (mut storage, owner_storage_cap) = RealmStorage::<_, _, 4, 4, 8, 8, 512, 1024>::bootstrap(
        store,
        ChaCha20Poly1305::new(),
        0x7001,
    );
    storage
        .create_realm(&owner_storage_cap, alice_realm, QuotaLimit::new(2048, 16))
        .unwrap();

    let admin2 = console
        .enter_operator_console(sak.press(), b"owner-trusted-pass")
        .unwrap();
    let purged_realm = console.delete_user(&admin2, alice).unwrap();
    assert_eq!(purged_realm, alice_realm);
    storage
        .purge_realm(&owner_storage_cap, purged_realm)
        .unwrap();
    console.exit_operator_console(admin2).unwrap();
}

#[test]
fn dynamic_elf_loader_and_interactive_shell_end_to_end_from_storage_bundles() {
    use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
    use badger_loader::{
        AppLaunch, AuditedLaunch, BundleElfSource, DynamicAppLaunch, ElfArch, FakePageCanvas,
        LoaderAuditEvent, PagePerm, RingLoaderLog, SlidingAslrBias, SyntheticElf,
        DEFAULT_BUNDLE_ELF_PATH,
    };
    use badger_privacy::{
        OperatorConsole, SecureAttentionKey, SessionAuthority, SettingsCatalog, SettingsVault,
        UserId,
    };
    use badger_shell::{
        BufferedTerminal, InteractiveShell, PromptedTerminal, RealmShellEnv, ShellEnv,
        TranscriptTerminal,
    };
    use badger_storage::{
        AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, RealmStorage,
        ScopedPath,
    };
    use badger_store::{FakeRamDisk, LogStore, Sha256};

    // 1. Provision encrypted user realm in badger-storage and install two PIE demo app bundles
    let disk = FakeRamDisk::<32>::new();
    let store = LogStore::<_, 32, 16, 8, 4>::format(disk, 4).unwrap();
    let (mut storage, owner_cap) = RealmStorage::<_, _, 2, 4, 4, 4, 1536, 2048>::bootstrap(
        store,
        ChaCha20Poly1305::new(),
        0x8001,
    );

    let alice_realm = RealmId::new(2).unwrap();
    let demo_calc = AppId::new(100).unwrap();
    let demo_echo = AppId::new(101).unwrap();
    storage
        .create_realm(&owner_cap, alice_realm, QuotaLimit::new(8192, 32))
        .unwrap();
    let alice_key = RealmKey::derive_from_passphrase(b"alice-realm-key", b"salt-2", 8).unwrap();
    let alice_realm_cap = storage.unlock_realm(alice_realm, alice_key).unwrap();

    let elf_path = ScopedPath::parse(DEFAULT_BUNDLE_ELF_PATH).unwrap();

    let mut calc_elf = [0u8; 0x600];
    let calc_len = SyntheticElf::aarch64_pie(0x1200)
        .write_into(&mut calc_elf)
        .unwrap();
    let mut calc_hasher = Sha256::new();
    calc_hasher.update(&calc_elf[..calc_len]);
    let calc_digest = calc_hasher.finalize();
    let mut calc_bundle = ContainerArchive::<4, 1536>::new();
    calc_bundle.put(elf_path, &calc_elf[..calc_len]).unwrap();
    let calc_rec = storage
        .install_package(
            &alice_realm_cap,
            demo_calc,
            1,
            &calc_bundle,
            QuotaLimit::new(2048, 8),
        )
        .unwrap();

    let mut echo_elf = [0u8; 0x600];
    let echo_len = SyntheticElf::aarch64_pie(0x1200)
        .write_into(&mut echo_elf)
        .unwrap();
    let mut echo_hasher = Sha256::new();
    echo_hasher.update(&echo_elf[..echo_len]);
    let echo_digest = echo_hasher.finalize();
    let mut echo_bundle = ContainerArchive::<4, 1536>::new();
    echo_bundle.put(elf_path, &echo_elf[..echo_len]).unwrap();
    let echo_rec = storage
        .install_package(
            &alice_realm_cap,
            demo_echo,
            1,
            &echo_bundle,
            QuotaLimit::new(2048, 8),
        )
        .unwrap();

    // 2. Wire BundleElfSource -> SizeBoundedSource -> DigestVerifiedSource
    let mut bundle_source = BundleElfSource::<_, 4>::new(storage).unwrap();
    bundle_source
        .register_bundle(calc_rec.bundle_cap())
        .unwrap();
    bundle_source
        .register_bundle(echo_rec.bundle_cap())
        .unwrap();
    let mut verified_source = badger_loader::VerifiedElfSource::<_, 4>::new(bundle_source, 2048);
    verified_source.pin(demo_calc, calc_digest).unwrap();
    verified_source.pin(demo_echo, echo_digest).unwrap();

    // 3. Compose DynamicAppLaunch -> HardenedAppLaunch -> AuditedLaunch via &mut dyn AppLaunch
    let mut core_loader = DynamicAppLaunch::<_, _, 4>::new(
        SlidingAslrBias::default_user_window(0xbad6_e205),
        FakePageCanvas::<8>::new(),
    );
    let bias2 = {
        let mut hardened = badger_loader::HardenedAppLaunch::new(
            &mut core_loader as &mut dyn badger_loader::AppLaunch,
            ElfArch::Aarch64,
            4,
            8,
        );
        let loader = AuditedLaunch::new(
            &mut hardened as &mut dyn badger_loader::AppLaunch,
            RingLoaderLog::<16>::new(),
        );

        // 4. Authenticate unprivileged Alice session via Trusted Path OperatorConsole
        let owner_user = UserId::new(1).unwrap();
        let owner_realm = RealmId::new(1).unwrap();
        let alice_user = UserId::new(2).unwrap();
        let mut op = OperatorConsole::<4, 4>::bootstrap(
            0x8002,
            owner_user,
            owner_realm,
            b"owner-pass",
            QuotaLimit::new(16384, 32),
        )
        .unwrap();
        let mut sak = SecureAttentionKey::new(0x8002);
        let admin = op
            .enter_operator_console(sak.press(), b"owner-pass")
            .unwrap();
        op.create_user(
            &admin,
            alice_user,
            alice_realm,
            b"alice-pass",
            QuotaLimit::new(16384, 32),
        )
        .unwrap();
        op.exit_operator_console(admin).unwrap();
        let alice_session = op
            .login_user(
                alice_user,
                b"alice-pass",
                ChannelHandle::new(CapSlot::new(1)),
            )
            .unwrap();

        let settings = SettingsVault::<4>::new(0x8002, FrozenPage::new(CapSlot::new(2))).snapshot();
        let mut env = RealmShellEnv::<_, _, 2048>::new(
            Some(alice_session),
            &mut verified_source as &mut dyn badger_loader::ElfSource,
            loader,
            settings,
        );
        assert!(env.register_alias("demo-calc", demo_calc));
        assert!(env.register_alias("demo-echo", demo_echo));

        // 5. Run InteractiveShell through PromptedTerminal + TranscriptTerminal
        let mut mem_term = BufferedTerminal::<32, 128>::new();
        for line in [
            "whoami",
            "apps",
            "run demo-calc",
            "run demo-echo",
            "ps",
            "sudo kill 1",
            "kill 1",
            "ps",
            "exit",
        ] {
            mem_term.push_input(line).unwrap();
        }
        let mut term = TranscriptTerminal::<_, 32, 128>::new(PromptedTerminal::new(
            mem_term,
            "badger[alice]> ",
        ));

        let mut shell = InteractiveShell::new(env, &mut term as &mut dyn badger_shell::Terminal);
        let steps = shell.run_until_exit().unwrap();
        assert_eq!(steps, 9);
        assert!(shell.env().is_exiting());

        // Verify loader audit trail recorded 2 loads + 1 unload
        let loader_log = shell.env().loader().sink();
        assert_eq!(loader_log.len(), 3);
        assert!(matches!(
            loader_log.get(0),
            Some(LoaderAuditEvent::AppLoaded { app, .. }) if app == demo_calc
        ));
        assert!(matches!(
            loader_log.get(1),
            Some(LoaderAuditEvent::AppLoaded { app, .. }) if app == demo_echo
        ));
        assert!(matches!(
            loader_log.get(2),
            Some(LoaderAuditEvent::AppUnloaded { .. })
        ));

        // Verify demo-echo (inst#2) remains mapped with W^X + RELRO frozen and relocated pointer
        let inst2 = shell
            .env()
            .loader()
            .instance(badger_loader::InstanceId::new(2))
            .expect("inst#2 active");
        inst2.image().bias().raw()
    };
    let canvas = core_loader.canvas();
    assert_eq!(
        canvas.page_perm(2, bias2 + 0x1000),
        Some(PagePerm::ReadExecute)
    );
    assert_eq!(
        canvas.page_perm(2, bias2 + 0x2000),
        Some(PagePerm::ReadOnly)
    );
    assert_eq!(canvas.read_u64(2, bias2 + 0x2000), Some(bias2 + 0x1200));
}

#[test]
fn raspberry_pi_gpio_mailbox_dma_and_sd_emmc_store_end_to_end() {
    use badger_rpi::{
        BcmEmmc, BcmGpio, BoardProfile, BoundedBusMap, BusAddressMap, ClockId, CountedMailbox,
        DirectBusMap, DmaChannelId, DmaTransferRequest, Dreq, FakeEmmcBus, FakeMailbox,
        FakeMmioBus, FakeSocDma, FirmwareQueries, GpioBank, GpioFault, GpioPin, IommuSupport,
        MailboxFault, PinFunction, PinLevel, PinMask, PinPull, PowerDeviceId, PowerState,
        PropertyMailbox, PropertyTag, ReadOnlySd, RetriedMailbox, Rp1Gpio, RpiDmaFault, RpiModel,
        SafeGpio, SafeSd, SafeSocDma, SdBlockDevice, SdFault, SocDma, TagFilteredMailbox,
        TransferMode, SD_SECTOR_BYTES,
    };
    use badger_store::{
        BlockDevice as StoreBlockDevice, BlockId, DeviceFault, BLOCK_SIZE as STORE_BLOCK_BYTES,
    };

    /// Adapter bridging `badger-rpi::SdBlockDevice` (512B sectors) to `badger-store::BlockDevice` (4 KiB blocks).
    struct RpiSdStoreBridge<S> {
        sd: S,
    }

    impl<S> RpiSdStoreBridge<S> {
        const fn new(sd: S) -> Self {
            Self { sd }
        }
    }

    impl<S: SdBlockDevice> StoreBlockDevice for RpiSdStoreBridge<S> {
        fn block_count(&self) -> u64 {
            self.sd.sector_count()
        }

        fn read_block(
            &mut self,
            id: BlockId,
            dst: &mut [u8; STORE_BLOCK_BYTES],
        ) -> Result<(), DeviceFault> {
            self.sd
                .read_sector(id.raw(), dst)
                .map_err(|_| DeviceFault::IoError)
        }

        fn write_block(
            &mut self,
            id: BlockId,
            src: &[u8; STORE_BLOCK_BYTES],
        ) -> Result<(), DeviceFault> {
            self.sd
                .write_sector(id.raw(), src)
                .map_err(|_| DeviceFault::IoError)
        }

        fn flush(&mut self) -> Result<(), DeviceFault> {
            self.sd.flush().map_err(|_| DeviceFault::IoError)
        }
    }

    // 1. Verify Pi 3 / Pi 4 / Pi 5 profiles & bus maps
    let pi3 = BoardProfile::for_model(RpiModel::Pi3B);
    let pi4 = BoardProfile::for_model(RpiModel::Pi4B);
    let pi5 = BoardProfile::for_model(RpiModel::Pi5);
    assert_eq!(pi3.iommu(), IommuSupport::Absent);
    assert_eq!(pi4.iommu(), IommuSupport::Absent);
    assert_eq!(pi5.iommu(), IommuSupport::Present);
    assert_eq!(
        BoundedBusMap::new(DirectBusMap::new(), 0x0, 0x2_0000_0000)
            .to_bus_addr(0x1_0000_0000, 32)
            .unwrap()
            .raw(),
        0x1_0000_0000
    );

    // 2. Confined Pi 4 GPIO (UART0 pins 14/15 + LED pin 42) & Pi 5 RP1 GPIO
    let p14 = GpioPin::new(14).unwrap();
    let p15 = GpioPin::new(15).unwrap();
    let p42 = GpioPin::new(42).unwrap();
    let p18 = GpioPin::new(18).unwrap();
    let allowed = PinMask::single(p14)
        .union(PinMask::single(p15))
        .union(PinMask::single(p42));
    let mut gpio = SafeGpio::new(BcmGpio::pi4(FakeMmioBus::<64>::new()), allowed);
    gpio.set_function(p14, PinFunction::Alt0).unwrap();
    gpio.set_pull(p15, PinPull::PullUp).unwrap();
    gpio.set_function(p42, PinFunction::Output).unwrap();
    gpio.write_level(p42, PinLevel::High).unwrap();
    assert_eq!(
        gpio.write_level(p18, PinLevel::High),
        Err(GpioFault::PinNotAllowed(18))
    );
    assert_eq!(gpio.metrics().denied_ops(), 1);

    let mut rp1 = Rp1Gpio::pi5_bank0(FakeMmioBus::<256>::new());
    let p4 = GpioPin::new(4).unwrap();
    rp1.set_function(p4, PinFunction::Output).unwrap();
    rp1.write_level(p4, PinLevel::High).unwrap();

    // 3. VideoCore Property Mailbox with tag allowlist + retry + telemetry
    let mut filtered_mbox = TagFilteredMailbox::new(
        FakeMailbox::new(0x00c0_3114, 0x3b40_0000, 200_000_000, 47_500, 1),
        [
            PropertyTag::GetBoardRevision,
            PropertyTag::SetPowerState,
            PropertyTag::GetClockRate,
        ],
    );
    let mut retried_mbox = RetriedMailbox::new(&mut filtered_mbox as &mut dyn PropertyMailbox, 2);
    let mbox = CountedMailbox::new(&mut retried_mbox as &mut dyn PropertyMailbox);
    let mut fw = FirmwareQueries::new(mbox, 0x0010_0000);
    assert_eq!(fw.board_revision().unwrap(), 0x00c0_3114);
    assert_eq!(
        fw.set_power_state(PowerDeviceId::SdCard, PowerState::On)
            .unwrap(),
        1
    );
    assert_eq!(fw.clock_rate_hz(ClockId::Emmc2).unwrap(), 200_000_000);
    assert_eq!(
        fw.temperature_millic(),
        Err(MailboxFault::TagNotAllowed(
            PropertyTag::GetTemperature.id()
        ))
    );

    // 4. Central SoC DMA with channel confinement, byte quota & DMA Quarantine quiesce()
    let ch4 = DmaChannelId::new(4).unwrap();
    let ch6 = DmaChannelId::new(6).unwrap();
    let mut dma = SafeSocDma::new(FakeSocDma::new(), ch4, 4096);
    let receipt = dma
        .submit(DmaTransferRequest::new(
            ch4,
            0x0010_0000,
            0x0020_0000,
            0x0030_0000,
            512,
            TransferMode::PeripheralToMemory(Dreq::Emmc),
        ))
        .unwrap();
    assert_eq!(receipt.bytes_transferred(), 512);
    assert_eq!(
        dma.submit(DmaTransferRequest::new(
            ch6,
            0x0010_0000,
            0x0020_0000,
            0x0030_0000,
            512,
            TransferMode::MemoryToMemory,
        )),
        Err(RpiDmaFault::ChannelNotAllowed {
            expected: 4,
            actual: 6
        })
    );
    dma.quiesce(ch4).unwrap();
    assert_eq!(dma.metrics().quiesces(), 1);

    // 5. SD/EMMC2 controller init + partition confinement + ReadOnlySd + badger-store bridge
    let emmc = BcmEmmc::init(FakeEmmcBus::<64>::new(), 64, 32).unwrap();
    let mut part = SafeSd::new(emmc, 8, 32);
    let mut sec = [0_u8; SD_SECTOR_BYTES];
    sec[0..11].copy_from_slice(b"RPI-BADGER!");
    part.write_sector(0, &sec).unwrap();
    let mut readback = [0_u8; SD_SECTOR_BYTES];
    part.read_sector(0, &mut readback).unwrap();
    assert_eq!(readback, sec);

    // Verify ReadOnlySd decorator blocks writes
    let mut ro = ReadOnlySd::new(part);
    assert_eq!(ro.write_sector(0, &sec), Err(SdFault::ReadOnly));

    // Verify RpiSdStoreBridge reads/writes 512B badger-store blocks cleanly over EMMC2
    let emmc_store = BcmEmmc::init(FakeEmmcBus::<64>::new(), 64, 32).unwrap();
    let mut bridge = RpiSdStoreBridge::new(SafeSd::new(emmc_store, 0, 64));
    assert_eq!(bridge.block_count(), 64);
    let block = [0xa5_u8; STORE_BLOCK_BYTES];
    bridge.write_block(BlockId::new(1), &block).unwrap();
    bridge.flush().unwrap();
    let mut got_block = [0_u8; STORE_BLOCK_BYTES];
    bridge.read_block(BlockId::new(1), &mut got_block).unwrap();
    assert_eq!(got_block, block);
}

#[test]
fn riscv64_adapter_runs_unmodified_badger_core_microkernel_and_matches_badger_abi() {
    use badger_abi::WireFrame;
    use badger_core::{
        BannerKernel, CapSlot, CapTransfer, Console, DriverAdmissionPolicy, FakeConsole,
        FakeIrqChip, HardwareSubstrate, IpcVerb, Kernel, KernelEvent, KernelIntent, LiveKernel,
        Microkernel, SyscallPayload,
    };
    use badger_riscv64::{
        AuditedPlatform, CanonicalContextBank, CountedConsole, CountedContextBank, CountedMmu,
        CrlfConsole, FakeCpuControl, FakeTimebase, FakeTlbFence, MonotonicTimebase,
        PrefixedConsole, RingTrapQueue, Riscv64Cpu, Riscv64Platform, RiscvContextBank,
        RiscvSyscallAbi, RiscvTimer, SafeSv39Mmu, Sv39Mmu, TrapFrame,
    };

    // 1. Verify badger-abi WireFrame matches RiscvSyscallAbi (a0..a7) bit-for-bit
    let wire = WireFrame::request(
        badger_abi::IpcVerb::Call,
        badger_abi::CapSlot::new(3),
        [10, 20, 30, 40, 50, 60],
        badger_abi::CapTransfer::Freeze(badger_abi::CapSlot::new(7)),
    );
    let mut frame = TrapFrame::for_user(0x0040_0000, 0x0080_0000, 0);
    frame.regs_mut()[10..16].copy_from_slice(wire.words());
    frame.regs_mut()[16] = wire.control_reg();
    frame.regs_mut()[17] = wire.slots_reg();
    frame.record_cause(8, 0); // U-mode ecall
    let expected = SyscallPayload::ipc_request(
        IpcVerb::Call,
        CapSlot::new(3),
        [10, 20, 30, 40, 50, 60],
        CapTransfer::Freeze(CapSlot::new(7)),
    );
    assert_eq!(
        frame.to_kernel_event(),
        Some(KernelEvent::Syscall(expected))
    );
    assert_eq!(
        RiscvSyscallAbi::from_regs(frame.regs()).to_payload(),
        expected
    );

    // 2. Compose full RISC-V 64 platform with Yegor decorators and boot unmodified Microkernel
    let mmu = CountedMmu::new(SafeSv39Mmu::new(
        Sv39Mmu::<FakeTlbFence, 8, 16>::new(FakeTlbFence::new(), 0x8040_0000),
        7,
    ));
    let irq = FakeIrqChip::<16, 8>::new();
    let timer = RiscvTimer::virt(MonotonicTimebase::new(FakeTimebase::new(0)));
    let ctx = CountedContextBank::new(CanonicalContextBank::new(RiscvContextBank::<4>::new()));
    let substrate = HardwareSubstrate::with_contexts(mmu, irq, timer, ctx);

    let mut traps = RingTrapQueue::<4>::new();
    assert!(traps.push(KernelEvent::Syscall(expected)));
    let mut platform = AuditedPlatform::new(Riscv64Platform::new(
        Riscv64Cpu::qemu_virt(FakeCpuControl::new()),
        traps,
        substrate,
    ));
    assert_eq!(
        platform.capabilities().bus_master_policy(),
        DriverAdmissionPolicy::RequireVerifiedSafeRust
    );
    platform
        .apply(KernelIntent::MapPage {
            domain: DomainId::new(1),
            page: VirtualPage::from_aligned(0x0040_0000).unwrap(),
            frame: FrameAddress::from_aligned(0x8050_0000).unwrap(),
            access: PageAccess::ReadExecute,
        })
        .unwrap();

    let mut raw_console = FakeConsole::<512>::new();
    let (bytes, lines) = {
        let mut crlf = CrlfConsole::new(&mut raw_console as &mut dyn Console);
        let mut prefixed = PrefixedConsole::new("[rv64] ", &mut crlf as &mut dyn Console);
        let mut console = CountedConsole::new(&mut prefixed as &mut dyn Console);
        let mut live = BannerKernel::new("Badger OS - RISC-V 64 Test", Microkernel::new(platform))
            .boot(&mut console);
        live.step();
        live.step();
        (console.bytes(), console.lines())
    };

    assert!(bytes > 0);
    assert!(lines >= 2);
    let log = raw_console.text().unwrap();
    assert!(log.contains("Badger OS - RISC-V 64 Test"));
    assert!(log.contains("RV64GC"));
}

#[test]
fn build_and_loader_verification_policies_follow_negotiated_hardware_capabilities() {
    use badger_core::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use badger_loader::{
        AppLaunch, AuditedLaunch, BoardSecurityPolicy, BoardSecurityProfile, BuildAttestation,
        DmaCrateGuarantee, DriverClass, DynamicAppLaunch, ElfArch, ElfKind, FakePageCanvas,
        FakeProvenanceSource, HardenedAppLaunch, IommuPresence, LaunchRequest, LoaderAuditEvent,
        LoaderFault, PacHardening, PacPresence, PolicyGatedLaunch, PolicyViolation, RingLoaderLog,
        SlidingAslrBias, SyntheticElf, UnsafeCodeGuarantee,
    };
    use badger_storage::{AppId, RealmId};
    use badger_store::Sha256;

    let map_profile = |caps: HardwareCapabilities| {
        let iommu = match caps.bus_master_policy() {
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu => {
                IommuPresence::HardwareIsolated
            }
            DriverAdmissionPolicy::RequireVerifiedSafeRust => IommuPresence::Absent,
        };
        let pac = match caps.bus_master_policy() {
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu => PacPresence::Hardware,
            DriverAdmissionPolicy::RequireVerifiedSafeRust => PacPresence::Absent,
        };
        BoardSecurityProfile::new(iommu, pac)
    };

    let realm = RealmId::new(1).expect("realm");
    let raw_nvme = AppId::new(300).expect("app");
    let unsafe_nvme = AppId::new(301).expect("app");
    let safe_nvme = AppId::new(302).expect("app");

    let mut elf_buf = [0u8; 0x600];
    let elf_len = SyntheticElf::new(ElfArch::Aarch64, ElfKind::Pie, true, 0x1200)
        .write_into(&mut elf_buf)
        .expect("pie elf");
    let elf = &elf_buf[..elf_len];

    let mut hasher = Sha256::new();
    hasher.update(elf);
    let digest = hasher.finalize();

    // 1. IOMMU-less board (Raspberry Pi 3/4 or QEMU virt without SMMU)
    let iommu_less_caps = HardwareCapabilities::new(
        AsidSupport::Absent,
        IommuSupport::Absent,
        PacSupport::Absent,
    );
    assert_eq!(
        iommu_less_caps.bus_master_policy(),
        DriverAdmissionPolicy::RequireVerifiedSafeRust
    );

    let mut provenance = FakeProvenanceSource::<8>::new();
    provenance
        .register(
            LaunchRequest::new(realm, unsafe_nvme),
            BuildAttestation::new(
                digest,
                DriverClass::BusMasterDriver,
                UnsafeCodeGuarantee::Unverified,
                DmaCrateGuarantee::VerifiedBadgerDma,
                PacHardening::SoftwareCfiHardened,
            ),
        )
        .expect("register unsafe nvme");
    provenance
        .register(
            LaunchRequest::new(realm, safe_nvme),
            BuildAttestation::verified_safe_bus_master(elf),
        )
        .expect("register safe nvme");

    let mut dynamic = DynamicAppLaunch::<_, _, 8>::new(
        SlidingAslrBias::default_user_window(19),
        FakePageCanvas::<16>::new(),
    );
    let mut hardened = HardenedAppLaunch::new(
        &mut dynamic as &mut dyn badger_loader::AppLaunch,
        ElfArch::Aarch64,
        4,
        16,
    );
    let mut gated = PolicyGatedLaunch::new(
        &mut hardened as &mut dyn badger_loader::AppLaunch,
        BoardSecurityPolicy::from_profile(map_profile(iommu_less_caps)),
        provenance,
    );
    let mut strict_loader = AuditedLaunch::new(
        &mut gated as &mut dyn badger_loader::AppLaunch,
        RingLoaderLog::<16>::new(),
    );

    // Unattested binary bus-master driver is rejected fail-closed.
    assert_eq!(
        strict_loader
            .load(LaunchRequest::new(realm, raw_nvme), elf)
            .unwrap_err(),
        LoaderFault::Policy(PolicyViolation::UntrustedBusMasterRejected)
    );
    // Bus-master driver without #![forbid(unsafe_code)] is rejected.
    assert_eq!(
        strict_loader
            .load(LaunchRequest::new(realm, unsafe_nvme), elf)
            .unwrap_err(),
        LoaderFault::Policy(PolicyViolation::UnsafeCodeForbidden)
    );
    // Verified safe-Rust bus-master driver (#![forbid(unsafe_code)] + badger-dma + CFI + RELRO) loads cleanly.
    let admitted = strict_loader
        .load(LaunchRequest::new(realm, safe_nvme), elf)
        .expect("verified safe-Rust bus-master driver must load");
    assert_eq!(admitted.app(), safe_nvme);
    assert_eq!(strict_loader.sink().len(), 3);
    assert!(matches!(
        strict_loader.sink().get(2),
        Some(LoaderAuditEvent::AppLoaded { app, .. }) if app == safe_nvme
    ));

    // 2. IOMMU-isolated board admits untrusted RELRO binary bus-master drivers
    let iommu_caps = HardwareCapabilities::new(
        AsidSupport::Hardware { bits: 16 },
        IommuSupport::HardwareIsolated,
        PacSupport::Hardware,
    );
    assert_eq!(
        iommu_caps.bus_master_policy(),
        DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
    );
    let mut iommu_loader = PolicyGatedLaunch::new(
        DynamicAppLaunch::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(23),
            FakePageCanvas::<16>::new(),
        ),
        BoardSecurityPolicy::from_profile(map_profile(iommu_caps)),
        FakeProvenanceSource::<4>::new(),
    );
    let binary_drv = iommu_loader
        .load(LaunchRequest::new(realm, raw_nvme), elf)
        .expect("iommu-isolated board admits untrusted binary bus-master driver");
    assert_eq!(binary_drv.app(), raw_nvme);
}
