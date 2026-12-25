//! Deterministic host unit tests verifying the unified hardware-blind `badger-desktop`
//! runtime end-to-end (`R16`).

use core::cell::RefCell;

use badger_abi::LanguageTag;
use badger_compositor::{
    FakeFramebuffer, InputEvent, KeyCode, NavFocus, RealmGateStatus, SearchVisibility,
    StatusTelemetry, ThemeMode,
};
use badger_core::{FakeMachinePower, PowerTransition};
use badger_storage::{ObjectStore, SharedObjectStore, StoreContentIndex, StoreVersionedObjects};
use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
use badger_text::{NoteArchive, VersionedNoteArchive};
use badger_workspace::{SplitSlot, TaskKind, WorkspaceLayout};

use crate::{
    DesktopAccount, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, KeyboardLayout,
    MountedDesktop, ProvisionedAuthority, ScreenSize, NOTE_CATALOG_ROOT, NOTE_VERSION_ROOT,
};

type TestRamDisk = FakeRamDisk<64>;
type TestLogStore<'a> = LogStore<&'a mut dyn StoreBlockDevice, 64, 32, 4, 8>;

const EEEPC_SCREEN: ScreenSize = ScreenSize::new(1024, 600);

fn with_mounted<F>(disk: &mut TestRamDisk, f: F)
where
    F: FnOnce(MountedDesktop<'_>),
{
    let dyn_disk: &mut dyn StoreBlockDevice = disk;
    let store = RefCell::new(TestLogStore::format(dyn_disk, 6).expect("format store"));
    let dyn_store: &RefCell<dyn ObjectStore + '_> = &store;
    let mut storage = DesktopStorageSlots::new();
    let mut host_slot = DesktopHostSlot::new();
    let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).expect("mount");
    f(mounted);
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
    with_mounted(&mut disk, |mounted| {
        let mut gated = GatedDesktop::bootstrap_welcome(
            mounted,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0x1015_0001).into_authority(),
            DesktopAccount::mario(),
            b"password",
            "Welcome to Badger OS",
            "Asus Eee PC 1015PX",
            "Hello",
        );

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
    });
}

#[test]
fn navigation_split_picker_and_direct_region_shortcuts_match_spec() {
    let mut disk = TestRamDisk::new();
    with_mounted(&mut disk, |mounted| {
        let mut gated = GatedDesktop::bootstrap_active(
            mounted,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0x1015_0002).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );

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
    with_mounted(&mut disk, |mounted| {
        let mut gated = GatedDesktop::bootstrap_active(
            mounted,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0x1015_0003).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );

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
    with_mounted(&mut disk, |mounted| {
        let mut gated = GatedDesktop::bootstrap_active(
            mounted,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0x1015_0004).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );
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
    with_mounted(&mut disk, |mounted| {
        let mut gated = GatedDesktop::bootstrap_welcome(
            mounted,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0x1015_0005).into_authority(),
            DesktopAccount::mario(),
            b"password",
            "Welcome",
            "Live Note",
            "Initial",
        );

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
    });

    // Simulated cold reboot: remount raw disk blocks with zero RAM state and verify persisted note.
    let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
    let remounted = RefCell::new(TestLogStore::mount(dyn_disk).expect("remount store"));
    let objects =
        StoreVersionedObjects::open(SharedObjectStore::new(&remounted), NOTE_VERSION_ROOT)
            .expect("reopen versions");
    let index = StoreContentIndex::new(SharedObjectStore::new(&remounted), NOTE_CATALOG_ROOT);
    let mut archive = VersionedNoteArchive::open(objects, index).expect("reopen archive");
    assert_eq!(archive.catalog().len(), 1);
    let rec = archive.catalog().records().next().expect("saved record");
    let mut buf = [0u8; 128];
    let len = archive
        .load_note_bytes(rec.hash(), &mut buf)
        .expect("load note");
    assert_eq!(core::str::from_utf8(&buf[..len]), Ok("Hello Badger"));
}
