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
fn status_bar_keyboard_trigger_cycles_keyboard_layout_without_changing_system_language() {
    use badger_compositor::DesktopLayoutMetrics;

    let mut disk = TestRamDisk::new();
    with_seeded_desktop(&mut disk, 0x1015_0014, |mut gated| {
        assert_eq!(gated.active_language(), LanguageTag::EN);
        assert_eq!(gated.active_keyboard(), KeyboardLayout::UsQwerty);

        // 1. Clicking the top-left status-bar keyboard badge toggles US-QWERTY -> DE-QWERTZ
        //    while keeping the system UI language at EN, and updates the rendered badge pixels.
        let metrics = DesktopLayoutMetrics::compute_with_ui_scale(
            EEEPC_SCREEN.width(),
            EEEPC_SCREEN.height(),
            gated.active_desktop().unwrap().workspace(),
            gated.active_visual().ui_scale(),
        );
        let kbd_btn = metrics
            .pill()
            .expect("pill")
            .keyboard_button()
            .expect("keyboard button");

        let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).expect("fb");
        let _ = gated.render_into(&mut fb, StatusTelemetry::without_date("12:00", false, 100));
        let hash_us = fb.checksum();

        assert!(gated.apply(
            InputEvent::click(
                kbd_btn.x() + kbd_btn.width() / 2,
                kbd_btn.y() + kbd_btn.height() / 2,
            ),
            EEEPC_SCREEN
        ));
        assert_eq!(gated.active_keyboard(), KeyboardLayout::DeQwertz);
        assert_eq!(
            gated.active_language(),
            LanguageTag::EN,
            "clicking the status-bar badge must not change the system language"
        );

        let _ = gated.render_into(&mut fb, StatusTelemetry::without_date("12:00", false, 100));
        assert_ne!(
            hash_us,
            fb.checksum(),
            "status-bar badge must visually reflect US vs DE keyboard layout"
        );

        // 2. Focusing the Status Pill (Alt+S) and pressing L toggles back to US-QWERTY while UI stays EN.
        assert!(gated.apply(InputEvent::alt('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('l'), EEEPC_SCREEN));
        assert_eq!(gated.active_keyboard(), KeyboardLayout::UsQwerty);
        assert_eq!(gated.active_language(), LanguageTag::EN);

        // 3. Stepping to the Keyboard trigger in Status Pill (Power -> Right -> Keyboard) + Enter
        //    also toggles ONLY keyboard layout even when system language is DE.
        assert!(gated.apply(InputEvent::alt(','), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(gated.active_language(), LanguageTag::DE);
        assert_eq!(gated.active_keyboard(), KeyboardLayout::DeQwertz);

        assert!(gated.apply(InputEvent::alt('s'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::typed('d'), EEEPC_SCREEN));
        assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
        assert_eq!(gated.active_keyboard(), KeyboardLayout::UsQwerty);
        assert_eq!(
            gated.active_language(),
            LanguageTag::DE,
            "confirming the status-bar keyboard trigger must keep German system language intact"
        );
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

#[test]
fn settings_record_and_decorator_stack_preserve_display_scale_and_suppress_redundant_saves() {
    use badger_abi::LanguageTag;
    use badger_compositor::{DisplayScale, TextScale, ThemeMode, VisualPreferences};

    use crate::{
        ChangedOnlySettingsStore, DisplayPreservingSettings, FakeSettingsStore, KeyboardLayout,
        MirroredSettingsStore, NullSettingsStore, SettingsItem, SettingsRecord, SettingsState,
        SettingsStore, SettingsStoreFault, SharedSettings, SETTINGS_WIRE_BYTES,
    };

    // 1. SettingsRecord round-trips every persistable preference cleanly across all themes.
    for theme in [
        ThemeMode::Light,
        ThemeMode::Dark,
        ThemeMode::HighContrast,
        ThemeMode::Commodore64,
    ] {
        let candidate = SettingsState::from_parts(
            VisualPreferences::with_display_scale(
                VisualPreferences::new(theme, TextScale::ExtraLarge),
                DisplayScale::new(2),
            ),
            LanguageTag::DE,
            KeyboardLayout::DeQwertz,
            SettingsItem::Language,
        );
        let rec = SettingsRecord::of(candidate);
        assert_eq!(rec.as_bytes().len(), SETTINGS_WIRE_BYTES);
        let parsed = SettingsRecord::parse(rec.as_bytes()).expect("valid record");
        assert!(parsed.to_settings().persisted_eq(candidate));
        // Hardware DisplayScale is never baked into the persisted record.
        assert_eq!(
            parsed.to_settings().visual().display_scale(),
            DisplayScale::native()
        );
    }
    let custom = SettingsState::from_parts(
        VisualPreferences::with_display_scale(
            VisualPreferences::new(ThemeMode::HighContrast, TextScale::ExtraLarge),
            DisplayScale::new(2),
        ),
        LanguageTag::DE,
        KeyboardLayout::DeQwertz,
        SettingsItem::Language,
    );
    let record = SettingsRecord::of(custom);

    // 2. Boundary validation strictly rejects corrupt magic, version, length, and discriminants.
    assert_eq!(
        SettingsRecord::parse(&record.as_bytes()[..10]),
        Err(SettingsStoreFault::CorruptRecord)
    );
    let mut bad_magic = *record.as_bytes();
    bad_magic[0] ^= 0xFF;
    assert_eq!(
        SettingsRecord::parse(&bad_magic),
        Err(SettingsStoreFault::CorruptRecord)
    );
    let mut bad_ver = *record.as_bytes();
    bad_ver[8] = 99;
    assert_eq!(
        SettingsRecord::parse(&bad_ver),
        Err(SettingsStoreFault::CorruptRecord)
    );
    let mut bad_theme = *record.as_bytes();
    bad_theme[10] = 4;
    assert_eq!(
        SettingsRecord::parse(&bad_theme),
        Err(SettingsStoreFault::CorruptRecord)
    );
    let mut bad_scale = *record.as_bytes();
    bad_scale[11] = 3;
    assert_eq!(
        SettingsRecord::parse(&bad_scale),
        Err(SettingsStoreFault::CorruptRecord)
    );
    let mut bad_lang = *record.as_bytes();
    bad_lang[12] = 4;
    assert_eq!(
        SettingsRecord::parse(&bad_lang),
        Err(SettingsStoreFault::CorruptRecord)
    );
    let mut bad_kb = *record.as_bytes();
    bad_kb[13] = 2;
    assert_eq!(
        SettingsRecord::parse(&bad_kb),
        Err(SettingsStoreFault::CorruptRecord)
    );

    // 3. Zero-tower &mut dyn SettingsStore decorators compose cleanly:
    //    ChangedOnlySettingsStore -> MirroredSettingsStore -> (primary, mirror)
    //    DisplayPreservingSettings -> FakeSettingsStore
    let mut primary = FakeSettingsStore::new();
    let mut mirror = FakeSettingsStore::new();
    let baseline = SettingsState::standard().with_display_scale(DisplayScale::new(2));
    {
        let mut mirrored = MirroredSettingsStore::new(&mut primary, &mut mirror);
        let mut guarded = ChangedOnlySettingsStore::new(&mut mirrored, baseline);
        // Transient cursor/selection changes must NOT trigger disk writes.
        let cursor_only = baseline.with_selected(SettingsItem::Keyboard);
        guarded.save(cursor_only).unwrap();
    }
    assert_eq!(primary.saves(), 0);
    assert_eq!(mirror.saves(), 0);

    {
        let mut mirrored = MirroredSettingsStore::new(&mut primary, &mut mirror);
        let mut guarded = ChangedOnlySettingsStore::new(&mut mirrored, baseline);
        // Actual user preference change writes once to both primary and mirror.
        guarded.save(custom).unwrap();
        // Saving the same persisted state again is suppressed.
        guarded
            .save(custom.with_selected(SettingsItem::Theme))
            .unwrap();
    }
    assert_eq!(primary.saves(), 1);
    assert_eq!(mirror.saves(), 1);

    // 4. DisplayPreservingSettings re-attaches live hardware DisplayScale on load.
    let restored = DisplayPreservingSettings::new(&mut primary, DisplayScale::new(2))
        .load()
        .unwrap()
        .expect("saved settings");
    assert!(restored.persisted_eq(custom));
    assert_eq!(restored.visual().display_scale(), DisplayScale::new(2));

    // 5. NullSettingsStore acts as a zero-write mirror (Live Demo mode).
    let mut null = NullSettingsStore::new();
    assert_eq!(null.load().unwrap(), None);
    null.save(custom).unwrap();
    assert_eq!(null.load().unwrap(), None);

    // 6. SharedSettings::reset() resets user preferences while preserving hardware DisplayScale.
    let shared = SharedSettings::new(custom);
    shared.reset();
    let after_reset = shared.get();
    assert_eq!(after_reset.visual().theme(), ThemeMode::Light);
    assert_eq!(after_reset.visual().text_scale(), TextScale::Standard);
    assert_eq!(after_reset.visual().display_scale(), DisplayScale::new(2));
}

#[test]
fn direct_touch_controls_tap_settings_rows_intent_proposals_and_rail_tiles() {
    use badger_abi::LanguageTag;
    use badger_compositor::{
        AppHost, DesktopLayoutMetrics, DisplayScale, Rect, ResponsiveSplitLayout, SearchVisibility,
        SoftWrappedLayout, StatusBarLayout, TextScale, ThemeMode, UiGeometry, UiLayout,
    };
    use badger_workspace::RailMode;

    let screen = ScreenSize::new(2160, 893);
    let mut disk = FakeRamDisk::<128>::new();
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let store = LogStore::<&mut dyn StoreBlockDevice, 128, 32, 32, 8>::format(dyn_disk, 6).unwrap();
    let vault_cell = RefCell::new(EncryptedRealmVault::<_, _, 8, 8, 4, 8, 1024, 1536>::open(
        store,
        ChaCha20Poly1305::new(),
        0x7007_0001,
    ));
    let demo = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision_live_demo(0x7007_0001)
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
        WelcomeNote::new("Touch Welcome", "Live", "Tap targets"),
    );
    gated.set_display_scale(DisplayScale::for_dimensions(2160, 1440));
    assert_eq!(gated.active_visual().ui_scale().factor(), 2);

    // 1. Open Settings via top-left gear icon tap.
    let metrics0 = DesktopLayoutMetrics::compute_with_ui_scale(
        screen.width(),
        screen.height(),
        gated.active_desktop().unwrap().workspace(),
        gated.active_visual().ui_scale(),
    );
    let gear = metrics0
        .pill()
        .expect("pill")
        .settings_button()
        .expect("settings button");
    assert!(gated.apply(
        InputEvent::click(gear.x() + gear.width() / 2, gear.y() + gear.height() / 2),
        screen
    ));
    let settings_id = gated
        .active_desktop()
        .unwrap()
        .workspace()
        .focused_id()
        .expect("settings task");

    // 2. Tap the Text Size row (row index 2, action 2) and Language row (action 3) directly —
    //    zero keyboard W/S stepping required!
    let ui_scale = gated.active_visual().ui_scale();
    let metrics1 = DesktopLayoutMetrics::compute_with_ui_scale(
        screen.width(),
        screen.height(),
        gated.active_desktop().unwrap().workspace(),
        ui_scale,
    );
    let primary1 = metrics1.stage().primary_card();
    let header_h1 = ui_scale.card_header_height();
    let body = Rect::new(
        primary1.x(),
        primary1.y().saturating_add(header_h1),
        primary1.width(),
        primary1.height().saturating_sub(header_h1),
    );
    let tree = gated.apps().ui_tree(settings_id).unwrap().unwrap();
    let base = UiLayout::with_ui_scale(&tree, body, ui_scale);
    let wrapped = SoftWrappedLayout::with_ui_scale(base, &tree, body, ui_scale);
    let split = ResponsiveSplitLayout::with_ui_scale(wrapped, &tree, body, ui_scale);
    let rects = StatusBarLayout::with_ui_scale(split, &tree, body, ui_scale).rects();
    let text_size_rect = rects.get(2).expect("Text Size action row");
    assert!(gated.apply(
        InputEvent::click(
            text_size_rect.x() + text_size_rect.width() / 2,
            text_size_rect.y() + text_size_rect.height() / 2,
        ),
        screen
    ));
    assert_eq!(gated.active_visual().text_scale(), TextScale::Large);
    assert_eq!(gated.active_visual().ui_scale().factor(), 3);

    // Recompute layout at the new UiScale=3 and tap Language row directly.
    let ui_scale_lg = gated.active_visual().ui_scale();
    let metrics2 = DesktopLayoutMetrics::compute_with_ui_scale(
        screen.width(),
        screen.height(),
        gated.active_desktop().unwrap().workspace(),
        ui_scale_lg,
    );
    let primary2 = metrics2.stage().primary_card();
    let header_h2 = ui_scale_lg.card_header_height();
    let body_lg = Rect::new(
        primary2.x(),
        primary2.y().saturating_add(header_h2),
        primary2.width(),
        primary2.height().saturating_sub(header_h2),
    );
    let tree_lg = gated.apps().ui_tree(settings_id).unwrap().unwrap();
    let base_lg = UiLayout::with_ui_scale(&tree_lg, body_lg, ui_scale_lg);
    let wrapped_lg = SoftWrappedLayout::with_ui_scale(base_lg, &tree_lg, body_lg, ui_scale_lg);
    let split_lg = ResponsiveSplitLayout::with_ui_scale(wrapped_lg, &tree_lg, body_lg, ui_scale_lg);
    let rects_lg = StatusBarLayout::with_ui_scale(split_lg, &tree_lg, body_lg, ui_scale_lg).rects();
    let lang_rect = rects_lg.get(3).expect("Language action row");
    assert!(gated.apply(
        InputEvent::click(
            lang_rect.x() + lang_rect.width() / 2,
            lang_rect.y() + lang_rect.height() / 2,
        ),
        screen
    ));
    assert_eq!(gated.active_language(), LanguageTag::DE);
    assert_eq!(gated.active_visual().theme(), ThemeMode::Light);

    // 3. Tap Search Bar to open overlay Intent Search, then tap outside -> dismisses cleanly!
    let search_bar = metrics2.top_bar().expect("top bar").search_bar();
    assert!(gated.apply(
        InputEvent::click(
            search_bar.x() + search_bar.width() / 2,
            search_bar.y() + search_bar.height() / 2,
        ),
        screen
    ));
    assert_eq!(
        gated.active_desktop().unwrap().search_visibility(),
        SearchVisibility::Open
    );
    // Tap bottom-right outside search panel and chrome triggers -> IntentPointerControls dismisses.
    assert!(gated.apply(
        InputEvent::click(screen.width() - 20, screen.height() - 120),
        screen
    ));
    assert_eq!(
        gated.active_desktop().unwrap().search_visibility(),
        SearchVisibility::Closed
    );

    // 4. Open Search again, type "2+2", tap proposal row 0 directly -> spawns Calculator!
    assert!(gated.apply(
        InputEvent::click(
            search_bar.x() + search_bar.width() / 2,
            search_bar.y() + search_bar.height() / 2,
        ),
        screen
    ));
    type_str(&mut gated, screen, "2+2");
    let intent_panel = metrics2.overlays().intent_panel();
    let row0_y = intent_panel.y() + ui_scale_lg.intent_row_height() / 2;
    let row0_x = intent_panel.x() + intent_panel.width() / 2;
    assert!(gated.apply(InputEvent::click(row0_x, row0_y), screen));
    assert_eq!(
        gated.active_desktop().unwrap().search_visibility(),
        SearchVisibility::Closed
    );
    let focused_after_proposal = gated
        .active_desktop()
        .unwrap()
        .workspace()
        .focused_id()
        .unwrap();
    assert_eq!(
        gated
            .active_desktop()
            .unwrap()
            .workspace()
            .task(focused_after_proposal)
            .unwrap()
            .kind(),
        badger_workspace::TaskKind::Calculator
    );

    // 5. Expand Active Tasks Rail (`Alt+R` -> `RailMode::Expanded`), tap tile 0 directly ->
    //    switches focus back to the first task via RailPointerControls!
    assert!(gated.apply(InputEvent::alt('r'), screen));
    assert_eq!(
        gated.active_desktop().unwrap().workspace().rail_mode(),
        RailMode::Expanded
    );
    let metrics_rail = DesktopLayoutMetrics::compute_with_ui_scale(
        screen.width(),
        screen.height(),
        gated.active_desktop().unwrap().workspace(),
        ui_scale_lg,
    );
    let rail = metrics_rail.stage().rail().expect("expanded rail");
    let tile0_x = rail.x() + rail.width() / 2;
    let tile0_y =
        rail.y() + ui_scale_lg.rail_tiles_top_offset() + ui_scale_lg.rail_tile_height() / 2;
    assert!(gated.apply(InputEvent::click(tile0_x, tile0_y), screen));
    let switched_id = gated
        .active_desktop()
        .unwrap()
        .workspace()
        .focused_id()
        .unwrap();
    assert_ne!(switched_id, focused_after_proposal);
    assert_eq!(
        gated
            .active_desktop()
            .unwrap()
            .workspace()
            .task(switched_id)
            .unwrap()
            .kind(),
        badger_workspace::TaskKind::Note
    );
}

#[test]
fn system_settings_ui_emits_only_heading_and_four_setting_actions() {
    use badger_compositor::{UiNode, UiTreeSource};

    use crate::settings::{AccessibilitySettingsUi, SettingsState};

    for lang in [LanguageTag::EN, LanguageTag::DE] {
        let state = SettingsState::standard().with_language(lang);
        let tree = AccessibilitySettingsUi::new(state)
            .ui_tree()
            .expect("settings ui tree");
        assert_eq!(tree.len(), 5);
        assert_eq!(tree.max_depth(), 0);
        assert!(matches!(
            tree.get(0).map(|e| e.node()),
            Some(UiNode::Heading(_))
        ));
        for action_id in 1u16..=4 {
            assert!(matches!(
                tree.get(usize::from(action_id)).map(|e| e.node()),
                Some(UiNode::Action { action, .. }) if action == action_id
            ));
        }
    }
}

#[test]
fn badger_maze_launches_via_intent_search_ticks_and_renders_media_surface() {
    use badger_compositor::{Color, Framebuffer, Rect};

    struct ColorProbe {
        width: u32,
        height: u32,
        badger_pixels: u32,
        saw_wall: bool,
        saw_dot: bool,
        saw_blinky: bool,
    }

    impl ColorProbe {
        const fn new(width: u32, height: u32) -> Self {
            Self {
                width,
                height,
                badger_pixels: 0,
                saw_wall: false,
                saw_dot: false,
                saw_blinky: false,
            }
        }
    }

    impl Framebuffer for ColorProbe {
        fn width(&self) -> u32 {
            self.width
        }

        fn height(&self) -> u32 {
            self.height
        }

        fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
            if x >= self.width || y >= self.height {
                return;
            }
            if color == Color::rgb(246, 248, 252) {
                self.badger_pixels = self.badger_pixels.saturating_add(1);
            } else if color == Color::rgb(42, 104, 255) {
                self.saw_wall = true;
            } else if color == Color::rgb(255, 224, 178) {
                self.saw_dot = true;
            } else if color == Color::rgb(255, 59, 48) {
                self.saw_blinky = true;
            }
        }

        fn fill_rect(&mut self, _rect: Rect, _color: Color) {}

        fn get_pixel(&self, _x: u32, _y: u32) -> Color {
            Color::TRANSPARENT
        }
    }

    let mut disk = TestRamDisk::new();
    with_welcome_desktop(
        &mut disk,
        0x5041_434D,
        "Welcome",
        "Test",
        "Hello",
        |mut gated| {
            // Open Intent Search (`Alt+Space`), type "badger maze", confirm with Enter.
            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            for ch in "badger maze".chars() {
                assert!(gated.apply(InputEvent::typed(ch), EEEPC_SCREEN));
            }
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));

            let focused_id = gated
                .active_desktop()
                .unwrap()
                .workspace()
                .focused_id()
                .expect("badger maze task focused");
            assert_eq!(
                gated
                    .active_desktop()
                    .unwrap()
                    .workspace()
                    .task(focused_id)
                    .unwrap()
                    .kind(),
                TaskKind::BadgerMaze
            );

            // Send ArrowLeft to start moving and advance real monotonic ticks.
            assert!(gated.apply(InputEvent::plain(KeyCode::ArrowLeft), EEEPC_SCREEN));
            assert!(gated.observe_tick(1_000));
            assert!(gated.observe_tick(1_025));

            // Render at real 1024x600 screen resolution and verify Badger Maze, maze walls, dots,
            // and Blinky all render inside the capability-gated MediaSurface!
            let mut probe = ColorProbe::new(EEEPC_SCREEN.width(), EEEPC_SCREEN.height());
            let dirty = gated.render_into(
                &mut probe,
                StatusTelemetry::without_date("12:00", false, 100),
            );
            assert!(dirty.is_some());
            assert!(
                probe.badger_pixels > 50,
                "expected Badger hero white fur in MediaSurface"
            );
            assert!(probe.saw_wall, "expected neon blue walls in MediaSurface");
            assert!(probe.saw_dot, "expected pellets in MediaSurface");
            assert!(probe.saw_blinky, "expected Blinky red bug in MediaSurface");

            // Collapsing the docked virtual keyboard expands the viewport height; Badger Maze must
            // scale up to use the full available height of the app window!
            let expanded_vp = badger_compositor::KeyboardDock::for_screen_with(
                2160,
                1440,
                badger_compositor::KeyboardVisibility::Expanded,
            )
            .viewport();
            let collapsed_vp = badger_compositor::KeyboardDock::for_screen_with(
                2160,
                1440,
                badger_compositor::KeyboardVisibility::Collapsed,
            )
            .viewport();
            let mut kbd_expanded = ColorProbe::new(expanded_vp.width(), expanded_vp.height());
            let _ = gated.render_into(
                &mut kbd_expanded,
                StatusTelemetry::without_date("12:00", false, 100),
            );
            let mut kbd_collapsed = ColorProbe::new(collapsed_vp.width(), collapsed_vp.height());
            let _ = gated.render_into(
                &mut kbd_collapsed,
                StatusTelemetry::without_date("12:00", false, 100),
            );
            assert!(
                kbd_collapsed.badger_pixels > kbd_expanded.badger_pixels * 2,
                "expected collapsing virtual keyboard to scale Badger Maze up to fill full card height ({} vs {})",
                kbd_collapsed.badger_pixels,
                kbd_expanded.badger_pixels,
            );

            // Cycling Text Size (`Standard` -> `Large` in System Settings `Alt+,`) continues to
            // render Badger Maze cleanly at full card height on a 1920x1080 viewport.
            let hd_screen = ScreenSize::new(1920, 1080);
            assert!(gated.apply(InputEvent::alt(','), hd_screen));
            assert!(gated.apply(InputEvent::plain(KeyCode::ArrowDown), hd_screen));
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), hd_screen));
            assert_eq!(
                gated.active_visual().text_scale(),
                badger_compositor::TextScale::Large
            );
            // Close Settings (`Alt+Q`) to return directly to Badger Maze.
            assert!(gated.apply(InputEvent::alt('q'), hd_screen));
            let mut large_hd = ColorProbe::new(1920, 1080);
            let _ = gated.render_into(
                &mut large_hd,
                StatusTelemetry::without_date("12:00", false, 100),
            );
            assert!(
                large_hd.badger_pixels > probe.badger_pixels * 2,
                "expected 1920x1080 Badger Maze to scale well above 1024x600 ({} vs {})",
                large_hd.badger_pixels,
                probe.badger_pixels,
            );

            // Active Badger Maze emits live 48 kHz stereo PCM through GatedDesktop's AudioSource!
            use badger_abi::AudioSource;
            let mut pcm = [[0i16; 2]; 64];
            gated.mix_stereo_i16(&mut pcm);
            assert!(
                pcm.iter().any(|&[l, _]| l != 0),
                "expected active Badger Maze audio PCM output through GatedDesktop"
            );

            // Opening Intent Search (`Alt+Space`) must pause game ticks & silence audio until dismissed.
            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            assert!(!gated.observe_tick(1_050));
            assert!(!gated.observe_tick(1_100));
            gated.mix_stereo_i16(&mut pcm);
            assert!(
                pcm.iter().all(|&f| f == [0, 0]),
                "expected silence while Intent Search overlay covers Badger Maze"
            );

            // Dismissing search resumes live gameplay ticks & audio immediately.
            assert!(gated.apply(InputEvent::plain(KeyCode::Escape), EEEPC_SCREEN));
            assert_eq!(
                gated.observe_tick_effect(1_125),
                badger_compositor::TickEffect::MediaOnly
            );
            gated.mix_stereo_i16(&mut pcm);
            assert!(pcm.iter().any(|&[l, _]| l != 0));

            // Return TextScale to Standard (`Large -> ExtraLarge -> Standard`) so the 520x420
            // card body renders a non-empty Badger Maze MediaSurface, then verify MediaOnly matches
            // full render_into bit-for-bit (and actually modifies pixels!).
            assert!(gated.apply(InputEvent::alt('+'), EEEPC_SCREEN));
            assert!(gated.apply(InputEvent::alt('+'), EEEPC_SCREEN));
            assert_eq!(
                gated.active_visual().text_scale(),
                badger_compositor::TextScale::Standard
            );
            use badger_compositor::{PixelChecksum, SliceFramebuffer};
            let telemetry = StatusTelemetry::without_date("12:00", false, 100);
            for (w, h, tick_ms) in [(520u32, 420u32, 1_150u64), (420, 320, 1_175)] {
                let mut pixels = [0u32; 520 * 420];
                let count = (w * h) as usize;
                {
                    let mut fb = SliceFramebuffer::new(&mut pixels[..count], w, h).unwrap();
                    let _ = gated.render_into(&mut fb, telemetry);
                }
                let before_checksum = PixelChecksum::new(&pixels[..count]).value();
                assert_eq!(
                    gated.observe_tick_effect(tick_ms),
                    badger_compositor::TickEffect::MediaOnly
                );
                {
                    let mut fb = SliceFramebuffer::new(&mut pixels[..count], w, h).unwrap();
                    let media_rect = gated.render_media_only(&mut fb).expect("media rect");
                    assert!(media_rect.width() > 50 && media_rect.height() > 50);
                    assert!(media_rect.width() < w && media_rect.height() < h);
                }
                let incremental_checksum = PixelChecksum::new(&pixels[..count]).value();
                assert_ne!(incremental_checksum, before_checksum);
                pixels[..count].fill(0);
                {
                    let mut fb = SliceFramebuffer::new(&mut pixels[..count], w, h).unwrap();
                    let _ = gated.render_into(&mut fb, telemetry);
                }
                assert_eq!(
                    incremental_checksum,
                    PixelChecksum::new(&pixels[..count]).value()
                );
            }
            let mut tiny = [0u32; 240 * 180];
            let mut tiny_fb = SliceFramebuffer::new(&mut tiny, 240, 180).unwrap();
            assert_eq!(gated.render_media_only(&mut tiny_fb), None);
        },
    );
}

#[test]
fn volume_keys_and_intent_quick_actions_adjust_master_audio_volume_and_mute() {
    use badger_abi::AudioVolume;

    let mut disk = TestRamDisk::new();
    with_welcome_desktop(
        &mut disk,
        0x564F_4C01,
        "Audio Test",
        "Test",
        "Hello",
        |mut gated| {
            // Default audio starts unmuted at AudioVolume::DEFAULT (75%).
            assert_eq!(gated.active_audio_volume(), AudioVolume::DEFAULT);
            assert!(!gated.is_audio_muted());

            // Hardware volume keys adjust volume in 10% steps and clamp cleanly at 100%.
            assert!(gated.apply(InputEvent::plain(KeyCode::VolumeUp), EEEPC_SCREEN));
            assert_eq!(gated.active_audio_volume().percent(), 85);
            assert!(gated.apply(InputEvent::plain(KeyCode::VolumeUp), EEEPC_SCREEN));
            assert_eq!(gated.active_audio_volume().percent(), 95);
            assert!(gated.apply(InputEvent::plain(KeyCode::VolumeUp), EEEPC_SCREEN));
            assert_eq!(gated.active_audio_volume().percent(), 100);
            assert!(!gated.apply(InputEvent::plain(KeyCode::VolumeUp), EEEPC_SCREEN));
            assert_eq!(gated.active_audio_volume().percent(), 100);

            // Mute toggle preserves volume level; VolumeUp unmutes automatically.
            assert!(gated.apply(InputEvent::plain(KeyCode::VolumeMute), EEEPC_SCREEN));
            assert!(gated.is_audio_muted());
            assert_eq!(gated.active_audio_volume().percent(), 100);
            assert!(gated.apply(InputEvent::plain(KeyCode::VolumeDown), EEEPC_SCREEN));
            assert!(gated.is_audio_muted());
            assert_eq!(gated.active_audio_volume().percent(), 90);
            assert!(gated.apply(InputEvent::plain(KeyCode::VolumeUp), EEEPC_SCREEN));
            assert!(!gated.is_audio_muted());
            assert_eq!(gated.active_audio_volume().percent(), 100);

            // Intent Search quick actions ("volume down", "mute", "volume up") drive the same master state.
            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            type_str(&mut gated, EEEPC_SCREEN, "volume down");
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
            assert_eq!(gated.active_audio_volume().percent(), 90);
            assert!(!gated.is_audio_muted());

            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            type_str(&mut gated, EEEPC_SCREEN, "mute");
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
            assert!(gated.is_audio_muted());
            assert_eq!(gated.active_audio_volume().percent(), 90);

            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            type_str(&mut gated, EEEPC_SCREEN, "volume up");
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
            assert!(!gated.is_audio_muted());
            assert_eq!(gated.active_audio_volume().percent(), 100);
        },
    );
}

#[test]
fn bomber_badger_launches_via_intent_search_assigns_controllers_and_renders_arena() {
    use badger_compositor::{Color, Framebuffer, GamepadState, Rect, TickEffect};

    struct ArenaColorProbe {
        width: u32,
        height: u32,
        grass_pixels: u32,
        brick_pixels: u32,
        pillar_pixels: u32,
    }

    impl ArenaColorProbe {
        const fn new(width: u32, height: u32) -> Self {
            Self {
                width,
                height,
                grass_pixels: 0,
                brick_pixels: 0,
                pillar_pixels: 0,
            }
        }
    }

    impl Framebuffer for ArenaColorProbe {
        fn width(&self) -> u32 {
            self.width
        }

        fn height(&self) -> u32 {
            self.height
        }

        fn put_pixel(&mut self, _x: u32, _y: u32, color: Color) {
            if color == Color::rgb(0x46, 0xA8, 0x48) || color == Color::rgb(0x3B, 0x96, 0x3D) {
                self.grass_pixels += 1;
            } else if color == Color::rgb(0xC8, 0x74, 0x3C) {
                self.brick_pixels += 1;
            } else if color == Color::rgb(0x98, 0xA2, 0xAE) {
                self.pillar_pixels += 1;
            }
        }

        fn fill_rect(&mut self, _rect: Rect, _color: Color) {}

        fn get_pixel(&self, _x: u32, _y: u32) -> Color {
            Color::TRANSPARENT
        }
    }

    let mut disk = TestRamDisk::new();
    with_welcome_desktop(
        &mut disk,
        0x424F_4D42,
        "Welcome",
        "Test",
        "Hello",
        |mut gated| {
            // Simulate 2 connected Hama USB controllers (P1 + P2 human, P3 + P4 CPU).
            gated.set_connected_gamepads(0b0011);

            // Launch Bomber Badger via Intent Search ("bomber badger").
            assert!(gated.apply(InputEvent::alt(' '), EEEPC_SCREEN));
            type_str(&mut gated, EEEPC_SCREEN, "bomber badger");
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));

            let focused_id = gated
                .active_desktop()
                .unwrap()
                .workspace()
                .focused_id()
                .expect("bomber badger task focused");
            assert_eq!(
                gated
                    .active_desktop()
                    .unwrap()
                    .workspace()
                    .task(focused_id)
                    .unwrap()
                    .kind(),
                TaskKind::BomberBadger
            );

            // Confirm pre-match setup modal (single Enter press starts the match).
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));

            // Pad 0 holds Right and Pad 1 drops a bomb during active play (false -> no
            // full-viewport HiDPI stutter, MediaOnly ticks draw it).
            assert!(!gated.apply(
                InputEvent::gamepad(GamepadState::new(0, GamepadState::DIR_RIGHT, 0)),
                EEEPC_SCREEN,
            ));
            assert!(!gated.apply(
                InputEvent::gamepad(GamepadState::new(1, GamepadState::DIR_LEFT, 1 << 2)),
                EEEPC_SCREEN,
            ));

            // Advance monotonic ticks and verify fast MediaOnly partial redraws occur.
            let mut saw_media_only = false;
            for step in 1..=10u64 {
                if gated.observe_tick_effect(1_000 + step * 25) == TickEffect::MediaOnly {
                    saw_media_only = true;
                }
            }
            assert!(saw_media_only, "expected MediaOnly fast-path redraws");

            // Render into framebuffer and verify SNES grass, hard pillars, and brick soft blocks.
            let mut probe = ArenaColorProbe::new(EEEPC_SCREEN.width(), EEEPC_SCREEN.height());
            let dirty = gated.render_into(
                &mut probe,
                StatusTelemetry::without_date("12:00", false, 100),
            );
            assert!(dirty.is_some());
            assert!(probe.grass_pixels > 200, "expected SNES grass floor pixels");
            assert!(
                probe.brick_pixels > 200,
                "expected destructible brick pixels"
            );
            assert!(probe.pillar_pixels > 100, "expected hard pillar pixels");
        },
    );
}

#[test]
fn tab_cycles_options_in_regions_and_non_writing_apps_but_not_in_text_writing_mode() {
    let mut disk = TestRamDisk::new();
    with_welcome_desktop(
        &mut disk,
        0x5441_4201,
        "Welcome",
        "Test",
        "Hello",
        |mut gated| {
            // 1. Writing mode inside Note app: Tab does NOT hijack focus or cycle options.
            assert!(gated.apply(InputEvent::typed('i'), EEEPC_SCREEN));
            assert!(!gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));

            // 2. Open Settings (Alt+,) so we have 2 tasks and a non-writing app focused.
            assert!(gated.apply(InputEvent::alt(','), EEEPC_SCREEN));
            // Tab cycles through Settings rows (Theme -> TextSize -> ...); Enter toggles TextSize.
            assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));
            let before_scale = gated.active_desktop().unwrap().visual().text_scale();
            assert!(gated.apply(InputEvent::plain(KeyCode::Enter), EEEPC_SCREEN));
            let after_scale = gated.active_desktop().unwrap().visual().text_scale();
            assert_ne!(
                before_scale, after_scale,
                "Tab in Settings must step from Theme to Text Size"
            );

            // 3. Status Pill (Alt+S): Tab cycles triggers instead of leaving Status Pill.
            assert!(gated.apply(InputEvent::alt('s'), EEEPC_SCREEN));
            assert_eq!(
                gated.active_desktop().unwrap().nav_focus(),
                NavFocus::NavStatus
            );
            assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));
            assert_eq!(
                gated.active_desktop().unwrap().nav_focus(),
                NavFocus::NavStatus
            );

            // 4. Active Tasks Rail (Alt+R): Tab cycles between active tasks instead of leaving rail.
            assert!(gated.apply(InputEvent::alt('r'), EEEPC_SCREEN));
            assert_eq!(
                gated.active_desktop().unwrap().nav_focus(),
                NavFocus::NavTasks
            );
            let before_focused = gated.active_desktop().unwrap().workspace().focused_id();
            assert!(gated.apply(InputEvent::plain(KeyCode::Tab), EEEPC_SCREEN));
            assert_eq!(
                gated.active_desktop().unwrap().nav_focus(),
                NavFocus::NavTasks
            );
            let after_focused = gated.active_desktop().unwrap().workspace().focused_id();
            assert_ne!(
                before_focused, after_focused,
                "Tab in Active Tasks rail must preview the next task"
            );
        },
    );
}
