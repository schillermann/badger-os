mod common;

use badger_abi::AudioVolume;
use badger_console::{
    ConsoleGameStore, ConsoleInput, ConsoleModal, ConsoleMode, ConsoleSession, ConsoleSettings,
    GameId, HighScoreEntry, HighScoreTable, PlayerName,
};
use badger_store::{FakeRamDisk, LogStore};

use common::{tap, PAD_CONFIRM, PAD_RIGHT, PAD_SELECT};

#[test]
fn badger_maze_high_scores_persist_across_launcher_roundtrip_and_flag_sd_save() {
    let mut session = ConsoleSession::new();
    let mut initial = HighScoreTable::empty();
    initial.insert(HighScoreEntry::new(
        PlayerName::from_str_lossy("ADA"),
        500,
        2,
    ));
    session.set_badger_maze_high_scores(initial);
    assert_eq!(session.badger_maze_high_scores().top_score(), 500);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    let _ = session.handle_input(ConsoleInput::Left);
    for t in 1..=12_000u64 {
        let _ = session.tick(t * 25);
    }
    assert!(session.handle_input(ConsoleInput::Confirm));
    let updated = session
        .take_dirty_badger_maze_scores()
        .expect("committing a high score must emit an SD persistence snapshot");
    assert_eq!(updated.count(), 2);
    assert!(session.take_dirty_badger_maze_scores().is_none());

    session.return_to_launcher();
    assert_eq!(session.badger_maze_high_scores(), updated);
    session.launch_selected();
    assert_eq!(session.badger_maze_high_scores(), updated);
}

#[test]
fn badger_store_isolates_per_game_data_and_survives_remount_and_gc() {
    let disk = FakeRamDisk::<64>::new();
    let mut store = LogStore::<_, 64, 8, 8, 4>::format(disk, 8).expect("format badger-store");

    let mut scores = HighScoreTable::empty();
    scores.insert(HighScoreEntry::new(
        PlayerName::from_str_lossy("MAX"),
        2_400,
        4,
    ));
    {
        let mut game_store = ConsoleGameStore::new(&mut store);
        game_store
            .save_badger_maze_scores(scores)
            .expect("save badger maze");
        game_store
            .save_game_data(GameId::BomberBadger, b"BOMBER-SAVE-V1")
            .expect("save bomber badger");
    }

    for run in 1..=20u32 {
        let mut next = scores;
        next.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("EVA"),
            100 * run,
            1,
        ));
        ConsoleGameStore::new(&mut store)
            .save_badger_maze_scores(next)
            .expect("auto-gc save");
        scores = next;
    }

    let raw_disk = store.into_device();
    let mut remounted = LogStore::<_, 64, 8, 8, 4>::mount(raw_disk).expect("remount");
    let mut game_store = ConsoleGameStore::new(&mut remounted);

    let loaded_scores = game_store
        .load_badger_maze_scores()
        .expect("load badger maze");
    assert_eq!(loaded_scores, scores);

    let mut bomber_buf = [0u8; 32];
    let bomber_len = game_store
        .load_game_data(GameId::BomberBadger, &mut bomber_buf)
        .expect("load bomber badger")
        .expect("bomber badger data present");
    assert_eq!(&bomber_buf[..bomber_len], b"BOMBER-SAVE-V1");
}

#[test]
fn console_settings_wire_codec_roundtrips_and_rejects_corrupt_payloads() {
    let encoded = ConsoleSettings::new(AudioVolume::clamped(35)).encode();
    assert_eq!(
        ConsoleSettings::decode(&encoded),
        Some(ConsoleSettings::new(AudioVolume::clamped(35)))
    );

    let mut corrupt = encoded;
    corrupt[0] = b'X';
    assert_eq!(ConsoleSettings::decode(&corrupt), None);

    let mut out_of_range = encoded;
    out_of_range[10] = 101;
    assert_eq!(ConsoleSettings::decode(&out_of_range), None);
}

#[test]
fn audio_volume_flags_dirty_only_when_confirmed_with_button_3() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.take_dirty_audio_volume(), None);
    session.restore_audio_volume(AudioVolume::clamped(40));
    assert_eq!(session.audio_volume().percent(), 40);
    assert_eq!(session.take_dirty_audio_volume(), None);

    // Adjust 40 -> 50 -> 60 without confirming: live audio updates, but SD save is not flagged.
    assert!(tap(&mut session, PAD_SELECT));
    assert!(tap(&mut session, PAD_RIGHT));
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.audio_volume().percent(), 60);
    assert_eq!(session.take_dirty_audio_volume(), None);

    // Closing via MenuBack without confirming does not trigger SD save.
    assert!(session.handle_input(ConsoleInput::MenuBack));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_dirty_audio_volume(), None);

    // Confirming with Button 3 flags SD save once.
    assert!(tap(&mut session, PAD_SELECT));
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(
        session.take_dirty_audio_volume(),
        Some(AudioVolume::clamped(60))
    );
    assert_eq!(session.take_dirty_audio_volume(), None);

    // Re-confirming unchanged volume must not re-save.
    assert!(tap(&mut session, PAD_SELECT));
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.take_dirty_audio_volume(), None);
}

#[test]
fn console_settings_survive_gc_and_remount_alongside_game_data() {
    let disk = FakeRamDisk::<64>::new();
    let mut store = LogStore::<_, 64, 8, 8, 4>::format(disk, 8).expect("format badger-store");

    assert_eq!(
        ConsoleGameStore::new(&mut store)
            .load_console_settings()
            .expect("load default settings"),
        ConsoleSettings::default()
    );

    let mut scores = HighScoreTable::empty();
    scores.insert(HighScoreEntry::new(
        PlayerName::from_str_lossy("VOL"),
        1234,
        1,
    ));
    {
        let mut game_store = ConsoleGameStore::new(&mut store);
        game_store
            .save_badger_maze_scores(scores)
            .expect("save badger maze");
        for step in (0..=100).step_by(10) {
            game_store
                .save_console_settings(ConsoleSettings::new(AudioVolume::clamped(step)))
                .expect("save console settings with auto-gc");
        }
        game_store
            .save_console_settings(ConsoleSettings::new(AudioVolume::clamped(30)))
            .expect("save final volume");
    }

    let raw_disk = store.into_device();
    let mut remounted = LogStore::<_, 64, 8, 8, 4>::mount(raw_disk).expect("remount");
    let mut game_store = ConsoleGameStore::new(&mut remounted);
    let loaded_settings = game_store
        .load_console_settings()
        .expect("load console settings");
    assert_eq!(loaded_settings.audio_volume().percent(), 30);
    let loaded_scores = game_store
        .load_badger_maze_scores()
        .expect("load badger maze scores");
    assert_eq!(loaded_scores, scores);
}

#[test]
fn burnt_badger_campaign_progress_persists_across_remount() {
    let disk = FakeRamDisk::<64>::new();
    let mut store = LogStore::<_, 64, 8, 8, 4>::format(disk, 8).expect("format badger-store");

    let mut progress = badger_console::CampaignProgress::new();
    assert!(progress.record_result(0, 3, 240));
    assert!(progress.record_result(1, 2, 185));

    {
        let mut game_store = ConsoleGameStore::new(&mut store);
        game_store
            .save_burnt_badger_progress(progress)
            .expect("save burnt badger progress");
    }

    let raw_disk = store.into_device();
    let mut remounted = LogStore::<_, 64, 8, 8, 4>::mount(raw_disk).expect("remount");
    let mut game_store = ConsoleGameStore::new(&mut remounted);
    let loaded = game_store
        .load_burnt_badger_progress()
        .expect("load burnt badger progress");
    assert_eq!(loaded, progress);
    assert_eq!(loaded.total_stars(), 5);
}
