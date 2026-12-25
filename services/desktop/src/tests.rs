//! Deterministic host unit tests verifying the unified hardware-blind `badger-desktop`
//! runtime end-to-end (`R16`).

use core::cell::RefCell;

use badger_abi::LanguageTag;
use badger_compositor::{
    FakeFramebuffer, InputEvent, KeyCode, NavFocus, RealmGateStatus, SearchVisibility,
    StatusTelemetry, ThemeMode,
};
use badger_core::{FakeMachinePower, PowerTransition};
use badger_storage::{
    ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault, RealmVault,
    SharedObjectStore, StoreContentIndex, StoreVersionedObjects,
};
use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
use badger_text::{NoteArchive, VersionedNoteArchive};
use badger_workspace::{SplitSlot, TaskKind, WorkspaceLayout};

use crate::{
    AccountName, AccountVault, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, KeyboardLayout,
    MountedDesktop, ScreenSize, WelcomeNote, NOTE_CATALOG_ROOT, NOTE_VERSION_ROOT,
};

type TestRamDisk = FakeRamDisk<256>;
type TestLogStore<'a> = LogStore<&'a mut dyn StoreBlockDevice, 256, 32, 32, 8>;
type TestVault<'a> =
    EncryptedRealmVault<TestLogStore<'a>, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;

const EEEPC_SCREEN: ScreenSize = ScreenSize::new(1024, 600);

fn with_welcome_desktop<F>(
    disk: &mut TestRamDisk,
    seed: u64,
    title: &str,
    detail: &str,
    body: &str,
    f: F,
) where
    F: FnOnce(GatedDesktop<'_, FakeMachinePower>),
{
    let dyn_disk: &mut dyn StoreBlockDevice = disk;
    let store = TestLogStore::format(dyn_disk, 8).expect("format store");
    let vault_cell = RefCell::new(TestVault::open(store, ChaCha20Poly1305::new(), seed));
    let owner_name = AccountName::parse("Owner").expect("owner name");
    let (accounts, authority, session) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision(seed, owner_name, b"password")
        .expect("provision owner");
    let obj_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let realm_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(obj_store, &mut storage, &mut host_slot).expect("mount");
    let gated = GatedDesktop::unlocked_owner_welcome(
        mounted,
        FakeMachinePower::new(),
        authority,
        accounts,
        realm_vault,
        session,
        WelcomeNote::new(title, detail, body),
    );
    f(gated);
}

fn with_seeded_desktop<F>(disk: &mut TestRamDisk, seed: u64, f: F)
where
    F: FnOnce(GatedDesktop<'_, FakeMachinePower>),
{
    let dyn_disk: &mut dyn StoreBlockDevice = disk;
    let store = TestLogStore::format(dyn_disk, 8).expect("format store");
    let vault_cell = RefCell::new(TestVault::open(store, ChaCha20Poly1305::new(), seed));
    let owner_name = AccountName::parse("Owner").expect("owner name");
    let (accounts, authority, session) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision(seed, owner_name, b"password")
        .expect("provision owner");
    let obj_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let realm_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(obj_store, &mut storage, &mut host_slot).expect("mount");
    let gated = GatedDesktop::unlocked_seeded(
        mounted,
        FakeMachinePower::new(),
        authority,
        accounts,
        realm_vault,
        session,
    );
    f(gated);
}

fn type_str<P: badger_core::MachinePower>(
    gated: &mut GatedDesktop<'_, P>,
    screen: ScreenSize,
    text: &str,
) {
    for ch in text.chars() {
        assert!(gated.apply(InputEvent::typed(ch), screen));
    }
}

#[test]
fn alt_space_intent_search_types_h_w_s_f_t_into_query_without_triggering_nav_shortcuts() {
    let mut disk = TestRamDisk::new();
    with_welcome_desktop(
        &mut disk,
        0x1015_0001,
        "Welcome to Badger OS",
        "Asus Eee PC 1015PX",
        "Hello",
        |mut gated| {
            let desktop = gated.active_desktop().expect("active desktop");
            assert_eq!(desktop.nav_focus(), NavFocus::Typing);
            assert_eq!(desktop.search_visibility(), SearchVisibility::Closed);
            assert_eq!(desktop.visual().theme(), ThemeMode::Light);

            // Press Alt+Space -> Intent Search opens in Typing mode.
            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            let desktop = gated.active_desktop().expect("active desktop");
            assert_eq!(desktop.nav_focus(), NavFocus::Typing);
            assert_eq!(desktop.search_visibility(), SearchVisibility::Open);
            assert_eq!(desktop.search_query(), "");

            // Typing `h` (and `w`, `s`, `f`, `t`, `p`, space, etc.) MUST enter the Intent input field
            // and MUST NOT cycle theme, toggle fullscreen/split, or open Power modal.
            type_str(&mut gated, EEEPC_SCREEN, "h wsftp");
            let desktop = gated.active_desktop().expect("active desktop");
            assert_eq!(desktop.search_query(), "h wsftp");
            assert_eq!(desktop.visual().theme(), ThemeMode::Light);
            assert!(matches!(desktop.layout(), WorkspaceLayout::SingleFocus(_)));
            assert_eq!(desktop.search_visibility(), SearchVisibility::Open);

            // Explicit Alt+H still cycles theme modelessly while Intent Search is open, preserving query.
            assert!(gated.apply(InputEvent::alt('h'), EEEPC_SCREEN));
            let desktop = gated.active_desktop().expect("active desktop");
            assert_eq!(desktop.visual().theme(), ThemeMode::Dark);
            assert_eq!(desktop.search_query(), "h wsftp");

            // ArrowUp / ArrowDown step proposals without mutating the query.
            let _ = gated.apply(InputEvent::plain(KeyCode::ArrowDown), EEEPC_SCREEN);
            assert_eq!(
                gated.active_desktop().expect("active").search_query(),
                "h wsftp"
            );

            // Backspace deletes from the query; Escape dismisses Intent Search cleanly.
            assert!(gated.apply(InputEvent::plain(KeyCode::Backspace), EEEPC_SCREEN));
            assert_eq!(
                gated.active_desktop().expect("active").search_query(),
                "h wsft"
            );
            assert!(gated.apply(InputEvent::plain(KeyCode::Escape), EEEPC_SCREEN));
            let desktop = gated.active_desktop().expect("active desktop");
            assert_eq!(desktop.search_visibility(), SearchVisibility::Closed);
            assert_eq!(desktop.nav_focus(), NavFocus::Typing);

            // Pressing Escape inside the Note app must NOT leave the desktop in a stale nav mode where
            // pressing `h` cycles the theme.
            let _ = gated.apply(InputEvent::plain(KeyCode::Escape), EEEPC_SCREEN);
            let _ = gated.apply(InputEvent::typed('h'), EEEPC_SCREEN);
            let desktop = gated.active_desktop().expect("active desktop");
            assert_eq!(desktop.nav_focus(), NavFocus::Typing);
            assert_eq!(desktop.visual().theme(), ThemeMode::Dark);
        },
    );
}

#[test]
fn navigation_split_picker_and_direct_region_shortcuts_match_spec() {
    let mut disk = TestRamDisk::new();
    with_seeded_desktop(&mut disk, 0x1015_0002, |mut gated| {
        // Alt+T starts Live-Split-Picker; Enter commits split with Left active.
        assert!(gated.apply(InputEvent::alt('t'), EEEPC_SCREEN));
        assert_eq!(
            gated.active_desktop().expect("active").nav_focus(),
            NavFocus::NavTasks
        );
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(
            gated
                .active_desktop()
                .expect("active")
                .layout()
                .active_split_slot(),
            Some(SplitSlot::Left)
        );

        // Alt+S focuses Status Pill (where bare `h` DOES cycle theme); Alt+R focuses Task Rail.
        assert!(gated.apply(InputEvent::alt('s'), EEEPC_SCREEN));
        assert_eq!(
            gated.active_desktop().expect("active").nav_focus(),
            NavFocus::NavStatus
        );
        assert!(gated.apply(InputEvent::typed('h'), EEEPC_SCREEN));
        assert_eq!(
            gated.active_desktop().expect("active").visual().theme(),
            ThemeMode::Dark
        );

        assert!(gated.apply(InputEvent::alt('r'), EEEPC_SCREEN));
        assert_eq!(
            gated.active_desktop().expect("active").nav_focus(),
            NavFocus::NavTasks
        );
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::alt('a'), EEEPC_SCREEN));
        assert_eq!(
            gated.active_desktop().expect("active").nav_focus(),
            NavFocus::Typing
        );

        // Alt+Tab switches split half; ignored while Search is open.
        assert!(gated.apply(InputEvent::alt_code(KeyCode::Tab), EEEPC_SCREEN));
        assert_eq!(
            gated
                .active_desktop()
                .expect("active")
                .layout()
                .active_split_slot(),
            Some(SplitSlot::Left)
        );
        assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
        assert!(!gated.apply(InputEvent::alt_code(KeyCode::Tab), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::alt('a'), EEEPC_SCREEN));
        assert_eq!(
            gated.active_desktop().expect("active").search_visibility(),
            SearchVisibility::Closed
        );
    });
}

#[test]
fn trusted_path_power_modal_logout_realm_gate_and_reboot_work_end_to_end() {
    let mut disk = TestRamDisk::new();
    with_seeded_desktop(&mut disk, 0x1015_0003, |mut gated| {
        // Open Power modal via Alt+P, confirm first option (LogOut) -> locks into RealmGate.
        assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(gated.is_locked());
        assert_eq!(gated.gate_status(), Some(RealmGateStatus::Ready));

        // Wrong passphrase is rejected; valid passphrase unlocks into fresh active session.
        type_str(&mut gated, EEEPC_SCREEN, "wrong");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(gated.is_locked());
        assert_eq!(gated.gate_status(), Some(RealmGateStatus::Rejected));

        type_str(&mut gated, EEEPC_SCREEN, "password");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(!gated.is_locked());

        // Open Power modal -> step down to Restart -> triggers MachinePower::transition(Restart).
        assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(
            gated.power_machine().last_transition(),
            Some(PowerTransition::Restart)
        );
    });
}

#[test]
fn language_and_keyboard_layout_switch_independently_in_settings() {
    let mut disk = TestRamDisk::new();
    with_seeded_desktop(&mut disk, 0x1015_0004, |mut gated| {
        assert_eq!(gated.active_language(), LanguageTag::EN);
        assert_eq!(gated.active_keyboard(), KeyboardLayout::UsQwerty);

        // Open Settings via Alt+, and step down twice (Theme -> TextSize -> Language), toggle -> DE + DE-QWERTZ.
        assert!(gated.apply(InputEvent::alt(','), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(gated.active_language(), LanguageTag::DE);
        assert_eq!(gated.active_keyboard(), KeyboardLayout::DeQwertz);

        // Step down once more to Keyboard row -> toggle back to US-QWERTY while UI stays DE.
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(gated.active_language(), LanguageTag::DE);
        assert_eq!(gated.active_keyboard(), KeyboardLayout::UsQwerty);
    });
}

#[test]
fn note_auto_save_survives_cold_reboot_remount_and_renders_clean_frame() {
    let mut disk = TestRamDisk::new();
    with_welcome_desktop(
        &mut disk,
        0x1015_0005,
        "Welcome",
        "Live Note",
        "Initial",
        |mut gated| {
            // Create a fresh note via Intent Search (`Alt+Space` -> "note" -> Enter).
            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            type_str(&mut gated, EEEPC_SCREEN, "note");
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
            let focused = gated
                .active_desktop()
                .expect("active")
                .workspace()
                .focused_id()
                .expect("focused note");
            assert_eq!(
                gated
                    .active_desktop()
                    .expect("active")
                    .workspace()
                    .task(focused)
                    .map(|t| t.kind()),
                Some(TaskKind::Note)
            );

            // Type into the note and advance monotonic clock past the 3s auto-save debounce window.
            type_str(&mut gated, EEEPC_SCREEN, "Hello Badger");
            assert!(gated.observe_tick(4_000));
            assert!(gated.apps().content_hash(focused).is_some());

            // Render smoke check into a small hardware-blind framebuffer.
            let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).expect("fb");
            let dirty = gated.render_into(&mut fb, StatusTelemetry::new("12:34", "US", false, 100));
            assert!(dirty.is_some());
        },
    );

    // Simulated cold reboot: remount encrypted vault, unlock Owner realm, and verify persisted note.
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let remounted_store = TestLogStore::mount(dyn_disk).expect("remount store");
    let vault_cell = RefCell::new(TestVault::open(
        remounted_store,
        ChaCha20Poly1305::new(),
        0x1015_0006,
    ));
    {
        let mut vault = vault_cell.borrow_mut();
        let (accounts, _authority) = AccountVault::new(&mut *vault)
            .restore()
            .expect("restore")
            .expect("accounts");
        let owner = *accounts.get(0).expect("owner");
        let key = owner.derive_realm_key(b"password").expect("key");
        vault.unlock_realm(owner.realm(), key).expect("unlock");
    }
    let obj_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let objects = StoreVersionedObjects::open(SharedObjectStore::new(obj_store), NOTE_VERSION_ROOT)
        .expect("reopen versions");
    let index = StoreContentIndex::new(SharedObjectStore::new(obj_store), NOTE_CATALOG_ROOT);
    let mut archive = VersionedNoteArchive::open(objects, index).expect("reopen archive");
    assert_eq!(archive.catalog().len(), 1);
    let rec = archive.catalog().records().next().expect("saved record");
    let mut buf = [0u8; 128];
    let len = archive
        .load_note_bytes(rec.hash(), &mut buf)
        .expect("load note");
    assert_eq!(core::str::from_utf8(&buf[..len]), Ok("Hello Badger"));
}

#[test]
fn first_boot_setup_encrypted_realm_multi_user_login_and_operator_console_lifecycle() {
    use badger_compositor::{SetupStatus, VisualPreferences};
    use badger_storage::{ChaCha20Poly1305, EncryptedRealmVault, PersistentRealmVault, RealmVault};
    use badger_store::{BlockId, SuperblockPair, BLOCK_SIZE};

    use crate::{
        AccountRegistry, DesktopAuthority, FirstBootGate, FirstBootOutcome, SessionAuth,
        DEFAULT_REALM_QUOTA,
    };

    type MultiDisk = FakeRamDisk<256>;
    type MultiStore<'a> = LogStore<&'a mut dyn StoreBlockDevice, 256, 32, 32, 8>;
    type MultiVault<'a> =
        EncryptedRealmVault<MultiStore<'a>, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;

    fn assert_disk_lacks_bytes(disk: &mut MultiDisk, needle: &[u8]) {
        let mut block = [0u8; BLOCK_SIZE];
        for idx in 0..disk.block_count() {
            disk.read_block(BlockId::new(idx), &mut block).unwrap();
            assert!(
                !block.windows(needle.len()).any(|w| w == needle),
                "plaintext leaked onto raw disk block {idx}"
            );
        }
    }

    let mut disk = MultiDisk::new();
    // 1. Fresh partition has no valid superblock -> triggers First-Boot Setup.
    assert!(SuperblockPair::new(&mut disk).load().is_err());

    // 2. Drive FirstBootGate: reject empty name, reject mismatched passwords, then succeed.
    let mut setup = FirstBootGate::new("SATA AHCI PARTITION 4", VisualPreferences::standard());
    assert!(matches!(
        setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN),
        FirstBootOutcome::Changed
    ));
    // Advancing from empty name to passphrase, then confirming empty submits -> EmptyName.
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN);
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN);
    assert_eq!(setup.status(), SetupStatus::EmptyName);

    // Type owner name ("Owner"), Enter -> Password ("owner-sec"), Enter -> Confirm ("wrong"), Enter.
    for ch in "Owner".chars() {
        let _ = setup.apply(InputEvent::typed(ch), EEEPC_SCREEN);
    }
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN);
    for ch in "owner-sec".chars() {
        let _ = setup.apply(InputEvent::typed(ch), EEEPC_SCREEN);
    }
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN);
    for ch in "wrong".chars() {
        let _ = setup.apply(InputEvent::typed(ch), EEEPC_SCREEN);
    }
    let _ = setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN);
    assert_eq!(setup.status(), SetupStatus::PassphraseMismatch);

    // Re-enter matching confirmation password -> yields FirstBootCredentials.
    for ch in "owner-sec".chars() {
        let _ = setup.apply(InputEvent::typed(ch), EEEPC_SCREEN);
    }
    let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).expect("fb");
    assert!(setup.render_into(&mut fb).is_some());
    let creds = match setup.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN) {
        FirstBootOutcome::Submitted(c) => c,
        _ => panic!("expected FirstBootOutcome::Submitted"),
    };
    assert_eq!(creds.owner_name().as_str(), "Owner");

    // 3. Boot #1: Format badger-store + encrypted RealmStorage, persist Owner, create note,
    //    and open Operator Console (Alt+O) to create second user "Alice".
    {
        let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
        let store = MultiStore::format(dyn_disk, 8).expect("format store");
        let vault_cell = RefCell::new(MultiVault::open(
            store,
            ChaCha20Poly1305::new(),
            0xBEEF_0001,
        ));
        let (accounts, op) =
            AccountRegistry::bootstrap_owner(0x1015_CAFE, creds.owner_name(), creds.passphrase())
                .expect("bootstrap owner");
        let mut authority = DesktopAuthority::from_operator_console(op);
        let owner_entry = *accounts.get(0).expect("owner entry");
        let owner_key = owner_entry
            .derive_realm_key(creds.passphrase())
            .expect("owner realm key");
        {
            let mut v = vault_cell.borrow_mut();
            v.create_realm(owner_entry.realm(), DEFAULT_REALM_QUOTA)
                .expect("create owner realm");
            AccountVault::new(&mut *v)
                .save(&accounts)
                .expect("persist owner account");
            v.unlock_realm(owner_entry.realm(), owner_key)
                .expect("unlock owner realm");
        }
        let owner_session = authority
            .login(
                owner_entry.user(),
                creds.passphrase(),
                owner_entry.channel(),
            )
            .expect("login owner");

        let obj_ref: &RefCell<dyn ObjectStore + '_> = &vault_cell;
        let vault_ref: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
        let mut storage = DesktopStorageSlots::new();
        let mut host_slot = DesktopHostSlot::new();
        let mounted = MountedDesktop::mount(obj_ref, &mut storage, &mut host_slot).expect("mount");
        let mut gated = GatedDesktop::unlocked_owner_welcome(
            mounted,
            FakeMachinePower::new(),
            authority,
            accounts,
            vault_ref,
            owner_session,
            WelcomeNote::new("Welcome", owner_entry.label(), "OwnerTopSecret123"),
        );

        // Save Owner's encrypted note.
        assert!(gated.apply(InputEvent::typed('!'), EEEPC_SCREEN));
        assert!(gated.observe_tick(4_000));
        assert_eq!(gated.apps().catalog().len(), 1);

        // Open Operator Console card via Alt+O -> must start locked (Trusted Path required!).
        assert!(gated.apply(InputEvent::alt('o'), EEEPC_SCREEN));
        let op_task = gated
            .active_desktop()
            .expect("active")
            .workspace()
            .focused_id()
            .expect("focused op");
        assert_eq!(
            gated
                .active_desktop()
                .expect("active")
                .workspace()
                .task(op_task)
                .map(|t| t.kind()),
            Some(TaskKind::OperatorConsole)
        );
        // Unlock Operator Console with Owner's password.
        type_str(&mut gated, EEEPC_SCREEN, "owner-sec");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        // Create user "Alice" with password "alice-pwd" (`n` -> "Alice" -> Tab -> "alice-pwd" -> Enter).
        assert!(gated.apply(InputEvent::typed('n'), EEEPC_SCREEN));
        type_str(&mut gated, EEEPC_SCREEN, "Alice");
        assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));
        type_str(&mut gated, EEEPC_SCREEN, "alice-pwd");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(gated.accounts().len(), 2);

        // Render Operator Console card cleanly into framebuffer.
        assert!(gated
            .render_into(&mut fb, StatusTelemetry::new("14:00", "US", false, 100))
            .is_some());
    }

    // 4. Verify ZERO plaintext note or passwords exist anywhere on raw disk blocks!
    assert_disk_lacks_bytes(&mut disk, b"OwnerTopSecret123");
    assert_disk_lacks_bytes(&mut disk, b"owner-sec");
    assert_disk_lacks_bytes(&mut disk, b"alice-pwd");

    // 5. Simulated Cold Reboot #1 -> boots directly into real Login Screen (NO auto-login!).
    {
        let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
        let store = MultiStore::mount(dyn_disk).expect("remount store");
        let vault_cell = RefCell::new(MultiVault::open(
            store,
            ChaCha20Poly1305::new(),
            0xBEEF_0002,
        ));
        let (accounts, authority) = AccountVault::new(&mut *vault_cell.borrow_mut())
            .restore()
            .expect("restore accounts")
            .expect("persisted accounts");
        assert_eq!(accounts.len(), 2);
        let obj_ref: &RefCell<dyn ObjectStore + '_> = &vault_cell;
        let vault_ref: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
        let mut storage = DesktopStorageSlots::new();
        let mut host_slot = DesktopHostSlot::new();
        let mounted = MountedDesktop::mount(obj_ref, &mut storage, &mut host_slot).expect("mount");
        let mut gated = GatedDesktop::locked(
            mounted,
            FakeMachinePower::new(),
            authority,
            accounts,
            vault_ref,
        );

        assert!(gated.is_locked(), "must boot locked on real Login Screen");
        assert_eq!(gated.gate_user_label(), Some("Owner"));
        assert_eq!(gated.apps().catalog().len(), 0);

        // Switch Login Screen to "Alice" via ArrowDown, reject wrong password, then sign in.
        assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), EEEPC_SCREEN));
        assert_eq!(gated.gate_user_label(), Some("Alice"));
        type_str(&mut gated, EEEPC_SCREEN, "wrong-pwd");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(gated.gate_status(), Some(RealmGateStatus::Rejected));

        type_str(&mut gated, EEEPC_SCREEN, "alice-pwd");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(!gated.is_locked());
        // Alice MUST NOT see Owner's encrypted notes!
        assert_eq!(gated.apps().catalog().len(), 0);

        // Alice creates her own encrypted note and saves it.
        type_str(&mut gated, EEEPC_SCREEN, "note");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        type_str(&mut gated, EEEPC_SCREEN, "AlicePrivateMemo");
        assert!(gated.observe_tick(4_000));
        assert_eq!(gated.apps().catalog().len(), 1);

        // Alice logs out (`Alt+P` -> Enter on Log Out).
        assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(gated.is_locked());
        assert_eq!(
            gated.apps().catalog().len(),
            0,
            "logout must wipe in-RAM catalog"
        );

        // Owner signs in -> sees Owner's decrypted note (NOT Alice's!).
        assert_eq!(gated.gate_user_label(), Some("Owner"));
        type_str(&mut gated, EEEPC_SCREEN, "owner-sec");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(!gated.is_locked());
        assert_eq!(gated.apps().catalog().len(), 1);

        // Owner opens Operator Console (`Alt+O`), unlocks, attempts to delete Owner (blocked),
        // then selects Alice and deletes her (crypto-shreds her realm + updates Partition 4).
        assert!(gated.apply(InputEvent::alt('o'), EEEPC_SCREEN));
        type_str(&mut gated, EEEPC_SCREEN, "owner-sec");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Delete), EEEPC_SCREEN));
        assert_eq!(gated.accounts().len(), 2, "owner cannot be deleted");

        assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Delete), EEEPC_SCREEN));
        assert_eq!(gated.accounts().len(), 1, "Alice must be deleted");
    }

    assert_disk_lacks_bytes(&mut disk, b"AlicePrivateMemo");

    // 6. Simulated Cold Reboot #2 -> only Owner remains on Login Screen, Owner's note survives!
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = MultiStore::mount(dyn_disk).expect("remount after delete");
    let mut vault = MultiVault::open(store, ChaCha20Poly1305::new(), 0xBEEF_0003);
    let accounts = AccountVault::new(&mut vault)
        .load()
        .expect("load accounts")
        .expect("accounts present");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts.get(0).expect("owner").label(), "Owner");
}

#[test]
fn live_demo_boots_to_desktop_resumes_passwordlessly_on_lockscreen_and_authenticates_added_users() {
    let mut disk = TestRamDisk::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = TestLogStore::format(dyn_disk, 8).expect("format live-demo RAM store");
    let vault_cell = RefCell::new(TestVault::open(store, ChaCha20Poly1305::new(), 0xDE00_0001));
    let demo = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision_live_demo(0xDE00_0001)
        .expect("provision volatile live demo");
    let obj_store: &RefCell<dyn ObjectStore + '_> = &vault_cell;
    let realm_vault: &RefCell<dyn PersistentRealmVault + '_> = &vault_cell;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(obj_store, &mut storage, &mut host_slot).expect("mount");
    let mut gated = GatedDesktop::live_demo_welcome(
        mounted,
        FakeMachinePower::new(),
        realm_vault,
        demo,
        WelcomeNote::new("Badger OS Live-Demo", "RAM", "Demo"),
    );

    assert!(gated.is_live_demo());
    assert!(!gated.is_locked());
    assert_eq!(
        gated
            .active_desktop()
            .expect("active demo desktop")
            .workspace()
            .tasks()
            .count(),
        1
    );

    // Open a second note via Intent Search and auto-save it into Demo's volatile RAM realm.
    assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
    type_str(&mut gated, EEEPC_SCREEN, "note");
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    type_str(&mut gated, EEEPC_SCREEN, "LiveDemoScratch");
    assert!(gated.observe_tick(3_000));
    assert_eq!(gated.apps().catalog().len(), 1);

    // Choosing Log Out (`Alt+P` -> Enter) in Live-Demo opens the real `RealmGate` Lockscreen
    // with residue-free realm lock and passwordless `RESUME LIVE-DEMO` focused immediately.
    assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(
        gated.is_locked(),
        "live demo logout should display the real RealmGate Lockscreen"
    );
    assert!(gated.is_live_demo());
    assert_eq!(gated.gate_user_label(), Some(crate::LIVE_DEMO_OWNER_NAME));
    assert_eq!(gated.gate_status(), Some(RealmGateStatus::Ready));
    assert!(
        gated.apps().catalog().is_empty(),
        "cached note metadata must be cleared when locking the Live-Demo realm"
    );

    // Render passwordless Live-Demo Lockscreen cleanly into framebuffer.
    let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).expect("fb");
    assert!(gated
        .render_into(&mut fb, StatusTelemetry::without_date("12:00", false, 100))
        .is_some());

    // Typing characters on the passwordless `Demo` card is cleanly ignored; Tab toggles directly
    // between `RESUME LIVE-DEMO` and `POWER` without focusing a nonexistent password box.
    assert!(!gated.apply(InputEvent::typed('x'), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));

    // Pressing Enter resumes Demo immediately with zero fake password.
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(!gated.is_locked());
    assert_eq!(gated.apps().catalog().len(), 1);

    // Operator Console (`Alt+O`) in Live-Demo opens via single Trusted-Path Enter confirmation
    // (no fake owner password) and creates a real password-authenticated user `Alice`.
    assert!(gated.apply(InputEvent::alt('o'), EEEPC_SCREEN));
    assert!(gated
        .render_into(&mut fb, StatusTelemetry::without_date("12:01", false, 100))
        .is_some());
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::typed('n'), EEEPC_SCREEN));
    type_str(&mut gated, EEEPC_SCREEN, "Alice");
    assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));
    type_str(&mut gated, EEEPC_SCREEN, "alice-demo");
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert_eq!(gated.accounts().len(), 2);

    // Log out -> switch from passwordless `Demo` to password-protected `Alice` with ArrowDown.
    assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(gated.is_locked());
    assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), EEEPC_SCREEN));
    assert_eq!(gated.gate_user_label(), Some("Alice"));

    // Wrong passwords for Alice are rejected cleanly without ever locking out the Live-Demo.
    for _ in 0..5 {
        type_str(&mut gated, EEEPC_SCREEN, "wrong");
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert!(gated.is_locked());
        assert_eq!(gated.gate_status(), Some(RealmGateStatus::Rejected));
    }

    // Correct password unlocks Alice's isolated empty RAM realm.
    type_str(&mut gated, EEEPC_SCREEN, "alice-demo");
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(!gated.is_locked());
    assert!(
        gated.apps().catalog().is_empty(),
        "Alice's volatile RAM realm must remain isolated from Demo's notes"
    );

    // Log out from Alice, switch back to Demo (ArrowUp), press Enter -> resumes Demo's note!
    assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(gated.is_locked());
    assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), EEEPC_SCREEN));
    assert_eq!(gated.gate_user_label(), Some("Alice"));
    assert!(gated.apply(InputEvent::plain(KeyCode::ArrowUp), EEEPC_SCREEN));
    assert_eq!(gated.gate_user_label(), Some(crate::LIVE_DEMO_OWNER_NAME));
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert!(!gated.is_locked());
    assert_eq!(gated.apps().catalog().len(), 1);

    // Restart from Power modal still delegates cleanly to MachinePower.
    assert!(gated.apply(InputEvent::alt('p'), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), EEEPC_SCREEN));
    assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
    assert_eq!(
        gated.power_machine().last_transition(),
        Some(PowerTransition::Restart)
    );
}
