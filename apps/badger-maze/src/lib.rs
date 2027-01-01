//! # `badger-maze`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap arcade Badger Maze application for Badger OS:
//! - Classic 19×21 symmetric arcade maze with horizontal warp tunnel, 4 power pellets, bonus cherry,
//!   and bitset pellet tracking ([`MazeLayout`], [`PelletField`]).
//! - Four classic ghosts (`Blinky`, `Pinky`, `Inky`, `Clyde`) behind a narrow polymorphic
//!   [`GhostPersonality`] contract (`Scatter` / `Chase` / `Frightened` / `Eyes`).
//! - Authentic 3-voice integer Namco-style wavetable synthesizer ([`BadgerMazeSynth`]) implementing
//!   [`badger_abi::AudioSource`].
//! - Zero-framebuffer-RAM procedural [`badger_compositor::MediaSurfaceSource`] renderer + ADR-001
//!   declarative [`BadgerMazeUi`] (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod engine;
mod gamepad_sketch;
mod ghost;
mod highscore;
mod hud;
mod maze;
mod sound;
mod surface;
mod ui;

pub use engine::{
    BadgerMazeSession, BonusFruit, GamePhase, PlayMode, StatusKind, ACTION_NEW_GAME,
    ACTION_TOGGLE_MUTE, EXTRA_LIFE_SCORE, INITIAL_LIVES, MAX_LIVES, STEP_INTERVAL_MS,
};
pub use gamepad_sketch::{
    GamepadSketch, GAMEPAD_SURFACE_HEIGHT, GAMEPAD_SURFACE_ID, GAMEPAD_SURFACE_WIDTH,
};
pub use ghost::{
    BlinkyPersonality, ChaseContext, ClydePersonality, FakePersonality, Ghost, GhostKind,
    GhostMode, GhostPersonality, InkyPersonality, LcgRng, PinkyPersonality, PowerState, WaveMode,
};
pub use highscore::{
    HighScoreEntry, HighScoreTable, LiveLeaderboard, LiveScoreRow, NameEntryState, PlayerName,
    HIGH_SCORE_SLOTS, HIGH_SCORE_WIRE_BYTES, LIVE_SCORE_SLOTS, MAX_PLAYER_NAME_LEN,
};
pub use maze::{
    Direction, EatenPellet, GateAccess, GridPos, MazeLayout, PelletField, SubPos, Tile, FRUIT_TILE,
    GHOST_EXIT, GHOST_GATE, GHOST_HOME, MAZE_COLS, MAZE_HEIGHT, MAZE_ROWS, PLAYER_SPAWN,
    SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE, TUNNEL_ROW,
};
pub use sound::{AmbienceMode, BadgerMazeSynth, SoundEffect, SoundToggle};
pub use surface::BADGER_MAZE_SURFACE_ID;
pub use ui::{BadgerMazeStrings, BadgerMazeUi};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, CardUiLayout, Color, MediaSurfaceSource, Rect, SurfaceGrant, UiFault, UiGeometry,
        UiLimits, UiNode, UiScale, UiTreeSource, ValidatedUiTree,
    };

    use super::*;

    #[test]
    fn maze_is_horizontally_symmetric_and_every_pellet_is_reachable() {
        let layout = MazeLayout::new();
        for r in 0..MAZE_ROWS {
            for c in 0..MAZE_COLS {
                let left = layout.tile_at(c, r);
                let right = layout.tile_at(MAZE_COLS - 1 - c, r);
                assert_eq!(left, right, "asymmetry at ({c}, {r})");
            }
        }

        let mut visited = [[false; MAZE_COLS]; MAZE_ROWS];
        let mut queue = [GridPos::new(0, 0); MAZE_COLS * MAZE_ROWS];
        let mut head = 0usize;
        let mut tail = 0usize;

        visited[PLAYER_SPAWN.row() as usize][PLAYER_SPAWN.col() as usize] = true;
        queue[tail] = PLAYER_SPAWN;
        tail += 1;

        while head < tail {
            let cur = queue[head];
            head += 1;
            for dir in Direction::ALL {
                if let Some(next) = cur.step_wrapped(dir) {
                    let nc = next.col() as usize;
                    let nr = next.row() as usize;
                    if !visited[nr][nc] && layout.is_passable_for_player(next) {
                        visited[nr][nc] = true;
                        queue[tail] = next;
                        tail += 1;
                    }
                }
            }
        }

        let pellets = PelletField::initial();
        assert!(pellets.remaining() > 140);
        for (r, row) in visited.iter().enumerate() {
            for (c, &was_visited) in row.iter().enumerate() {
                if pellets.has_dot(c, r) || pellets.has_power(c, r) {
                    assert!(was_visited, "unreachable pellet at ({c}, {r})");
                }
            }
        }
    }

    #[test]
    fn horizontal_warp_tunnel_wraps_seamlessly_in_both_directions() {
        let left_edge = GridPos::new(0, TUNNEL_ROW);
        let right_edge = GridPos::new((MAZE_COLS - 1) as u8, TUNNEL_ROW);
        assert_eq!(left_edge.step_wrapped(Direction::Left), Some(right_edge));
        assert_eq!(right_edge.step_wrapped(Direction::Right), Some(left_edge));

        let px = SubPos::new(0, left_edge.center_px().y());
        assert_eq!(
            px.advance(Direction::Left, 2).x(),
            (SURFACE_WIDTH as i16) - 2
        );
    }

    #[test]
    fn directional_input_starts_game_and_eats_dots_for_score() {
        let mut game = BadgerMazeSession::new();
        assert!(matches!(game.phase(), GamePhase::Ready { .. }));
        let initial_pellets = game.pellets().remaining();

        assert!(game.handle_input(AppInput::ArrowLeft));
        assert_eq!(game.phase(), GamePhase::Playing);

        for _ in 0..8 {
            assert!(game.step_tick());
        }
        assert_eq!(game.player_pos().tile(), GridPos::new(8, 15));
        assert_eq!(game.score(), 10);
        assert_eq!(game.high_score(), 10);
        assert_eq!(game.pellets().remaining(), initial_pellets - 1);
    }

    #[test]
    fn pause_keys_and_gamepad_b2_do_not_pause_badger_maze() {
        use badger_compositor::GamepadState;

        let mut game = BadgerMazeSession::new();
        game.handle_input(AppInput::ArrowLeft);
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(game.tick_at(100));
        let pos_before = game.player_pos();

        assert!(!game.handle_input(AppInput::Char('p')));
        assert!(!game.handle_input(AppInput::Char('P')));
        assert!(!game.handle_input(AppInput::Char(' ')));
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 1))));
        assert_eq!(game.phase(), GamePhase::Playing);

        assert!(game.tick_at(125));
        assert_ne!(game.player_pos(), pos_before);
    }

    #[test]
    fn restart_preserves_high_score_language_and_mute_state() {
        let mut game = BadgerMazeSession::with_language(LanguageTag::DE);
        game.handle_input(AppInput::Char('m'));
        game.handle_input(AppInput::ArrowRight);
        for _ in 0..16 {
            game.step_tick();
        }
        let earned = game.score();
        assert!(earned >= 20);

        assert!(game.handle_input(AppInput::Action(ACTION_NEW_GAME)));
        assert_eq!(game.score(), 0);
        assert_eq!(game.high_score(), earned);
        assert_eq!(game.language(), LanguageTag::DE);
        assert!(game.is_sound_muted());
        assert_eq!(game.lives(), INITIAL_LIVES);
    }

    #[test]
    fn ghost_personalities_and_fake_personality_compute_expected_targets() {
        let ctx = ChaseContext::new(GridPos::new(9, 10), Direction::Right, GridPos::new(7, 10));
        assert_eq!(
            BlinkyPersonality.chase_target(&ctx, GridPos::new(7, 10)),
            GridPos::new(9, 10)
        );
        assert_eq!(
            PinkyPersonality.chase_target(&ctx, GridPos::new(5, 5)),
            GridPos::new(13, 10)
        );
        assert_eq!(
            InkyPersonality.chase_target(&ctx, GridPos::new(5, 5)),
            GridPos::new(15, 10)
        );
        assert_eq!(
            ClydePersonality.chase_target(&ctx, GridPos::new(1, 1)),
            GridPos::new(9, 10)
        );
        assert_eq!(
            ClydePersonality.chase_target(&ctx, GridPos::new(8, 10)),
            ClydePersonality.scatter_corner()
        );
        let fake = FakePersonality::new(GridPos::new(3, 4), GridPos::new(1, 2));
        assert_eq!(
            fake.chase_target(&ctx, GridPos::new(0, 0)),
            GridPos::new(3, 4)
        );
        assert_eq!(fake.scatter_corner(), GridPos::new(1, 2));
    }

    #[test]
    fn ghosts_exit_house_and_never_enter_walls() {
        let mut game = BadgerMazeSession::new();
        game.handle_input(AppInput::ArrowLeft);
        let layout = MazeLayout::new();
        for _ in 0..400 {
            game.step_tick();
            for ghost in game.ghosts() {
                let tile = ghost.pos().tile();
                assert!(
                    !layout.is_wall(tile.col() as usize, tile.row() as usize),
                    "ghost {:?} entered wall at {:?}",
                    ghost.kind(),
                    tile
                );
            }
        }
        assert!(game
            .ghosts()
            .iter()
            .all(|g| !matches!(g.mode(), GhostMode::InHouse { .. })));
    }

    #[test]
    fn ui_tree_passes_adr001_media_grant_and_rejects_declarative_only() {
        let game = BadgerMazeSession::with_language(LanguageTag::DE);
        let granted = ValidatedUiTree::new(
            BadgerMazeUi::new(&game),
            UiLimits::compositor_default(),
            SurfaceGrant::Media,
        )
        .ui_tree();
        assert!(granted.is_ok());

        let denied = ValidatedUiTree::new(
            BadgerMazeUi::new(&game),
            UiLimits::compositor_default(),
            SurfaceGrant::DeclarativeOnly,
        )
        .ui_tree();
        assert_eq!(
            denied,
            Err(UiFault::MediaSurfaceDenied {
                surface_id: BADGER_MAZE_SURFACE_ID
            })
        );
    }

    #[test]
    fn procedural_media_surface_renders_badger_maze_walls_and_bugs() {
        let game = BadgerMazeSession::new();
        let badger = game.sample(
            BADGER_MAZE_SURFACE_ID,
            game.player_pos().x() as u32,
            game.player_pos().y() as u32,
        );
        assert_eq!(badger, Color::rgb(246, 248, 252));

        let wall = game.sample(BADGER_MAZE_SURFACE_ID, 0, 0);
        assert_eq!(wall, Color::rgb(42, 104, 255));

        let dot = game.sample(BADGER_MAZE_SURFACE_ID, 16 + 7, 16 + 7);
        assert_eq!(dot, Color::rgb(255, 224, 178));

        let blinky = game.ghosts()[0].pos();
        let red = game.sample(
            BADGER_MAZE_SURFACE_ID,
            (blinky.x() + 2) as u32,
            (blinky.y() + 3) as u32,
        );
        assert_eq!(red, GhostKind::Blinky.color());
    }

    #[test]
    fn eating_power_pellet_frightens_active_ghosts_and_awards_50_points() {
        let mut game = BadgerMazeSession::new();
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..40 {
            game.step_tick();
        }
        assert_eq!(game.player_pos().tile(), GridPos::new(4, 15));

        game.handle_input(AppInput::ArrowDown);
        for _ in 0..16 {
            game.step_tick();
        }
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..16 {
            game.step_tick();
        }
        game.handle_input(AppInput::ArrowUp);
        for _ in 0..16 {
            game.step_tick();
        }
        let score_before = game.score();
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..8 {
            game.step_tick();
        }
        assert_eq!(game.player_pos().tile(), GridPos::new(1, 15));
        assert_eq!(game.score(), score_before + 50);
        assert!(game.frightened_ticks() > 0);
        assert_eq!(game.play_mode(), PlayMode::Power);
        assert!(game
            .ghosts()
            .iter()
            .any(|g| g.mode() == GhostMode::Frightened));
    }

    #[test]
    fn bilingual_ui_switches_between_english_and_german_live() {
        let mut game = BadgerMazeSession::new();
        let en = game.ui_tree().expect("en tree");
        assert!(en
            .elements()
            .any(|el| el.node().text_str().contains("New Game")));
        assert!(en
            .elements()
            .any(|el| el.node().text_str().contains("Dots left")));

        game.set_language(LanguageTag::DE);
        let de = game.ui_tree().expect("de tree");
        assert!(de
            .elements()
            .any(|el| el.node().text_str().contains("Neues Spiel")));
        assert!(de
            .elements()
            .any(|el| el.node().text_str().contains("Punkte offen")));
    }

    #[test]
    fn wide_card_scales_badger_maze_to_full_card_height_preserving_aspect_ratio() {
        let game = BadgerMazeSession::new();
        let tree = game.ui_tree().expect("tree");

        let scale = UiScale::new(2);
        let pad = scale.body_padding();
        // Compare typical Surface Pro 3 card body height with virtual keyboard expanded vs collapsed.
        let expanded_body = Rect::new(20, 60, 1720, 690);
        let collapsed_body = Rect::new(20, 60, 1720, 1240);

        let expanded_rect = CardUiLayout::with_ui_scale(&tree, expanded_body, scale)
            .rects()
            .get(1)
            .expect("expanded media surface rect");
        let collapsed_rect = CardUiLayout::with_ui_scale(&tree, collapsed_body, scale)
            .rects()
            .get(1)
            .expect("collapsed media surface rect");

        assert_eq!(expanded_rect.height(), expanded_body.height() - pad * 2);
        assert_eq!(collapsed_rect.height(), collapsed_body.height() - pad * 2);
        assert!(collapsed_rect.height() > u32::from(SURFACE_HEIGHT) * 3);
        assert!(collapsed_rect.width() > expanded_rect.width());

        for rect in [expanded_rect, collapsed_rect] {
            let lhs = u64::from(rect.width()) * u64::from(SURFACE_HEIGHT);
            let rhs = u64::from(rect.height()) * u64::from(SURFACE_WIDTH);
            assert!(lhs.abs_diff(rhs) <= u64::from(SURFACE_HEIGHT));
        }
    }

    #[test]
    fn synth_generates_intro_waka_pcm_and_respects_mute() {
        let mut game = BadgerMazeSession::new();
        let mut buf = [[0i16; 2]; 128];
        game.mix_stereo_i16(&mut buf);
        assert!(
            buf.iter().any(|&[l, _]| l != 0),
            "expected non-zero PCM samples during Badger Maze intro melody"
        );

        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..8 {
            game.step_tick();
        }
        game.mix_stereo_i16(&mut buf);
        assert!(buf.iter().any(|&[l, _]| l != 0));

        assert!(game.handle_input(AppInput::Action(ACTION_TOGGLE_MUTE)));
        assert!(game.is_sound_muted());
        game.mix_stereo_i16(&mut buf);
        assert!(buf.iter().all(|&f| f == [0, 0]));

        // UI card must never duplicate keyboard shortcut hints owned by the bottom command bar.
        let tree = game.ui_tree().expect("tree");
        for element in tree.elements() {
            let node = element.node();
            let text = node.text_str();
            assert!(
                !text.contains("WASD"),
                "duplicate shortcut text in card: {text}"
            );
            assert!(
                !text.contains("Space"),
                "duplicate shortcut text in card: {text}"
            );
            assert!(
                !text.contains("Leertaste"),
                "duplicate shortcut text in card: {text}"
            );
        }
    }

    #[test]
    fn late_perpendicular_turn_within_corner_window_snaps_cleanly_into_corridor() {
        // Move Left 1 tile (8 ticks) from spawn (9, 15) to intersection (8, 15) where Up (8, 14) is open.
        let mut game = BadgerMazeSession::new();
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..8 {
            game.step_tick();
        }
        assert_eq!(game.player_pos(), GridPos::new(8, 15).center_px());

        // Cross 2 ticks (4 px = 50 ms) PAST the exact intersection center before pressing W / Up.
        game.step_tick();
        game.step_tick();
        assert_eq!(game.player_pos().tile(), GridPos::new(8, 15));
        assert_eq!(
            game.player_pos().x(),
            GridPos::new(8, 15).center_px().x() - 4
        );

        assert!(game.handle_input(AppInput::Char('w')));
        game.step_tick();
        assert_eq!(game.player_dir(), Direction::Up);
        assert_eq!(game.player_pos().x(), GridPos::new(8, 15).center_px().x());
        assert_eq!(
            game.player_pos().y(),
            GridPos::new(8, 15).center_px().y() - 2
        );

        // 7 more ticks land cleanly on exact tile center (8, 14) and eat its dot.
        let score_before = game.score();
        for _ in 0..7 {
            game.step_tick();
        }
        assert_eq!(game.player_pos(), GridPos::new(8, 14).center_px());
        assert_eq!(game.score(), score_before + 10);
    }

    #[test]
    fn tick_effect_reports_media_only_between_pellets_and_full_viewport_on_score_change() {
        let mut game = BadgerMazeSession::new();
        game.handle_input(AppInput::ArrowLeft);
        // First 7 steps move across tile without eating a pellet -> MediaOnly.
        assert_eq!(
            game.tick_effect(100),
            badger_compositor::TickEffect::MediaOnly
        );
        assert_eq!(game.tick_effect(110), badger_compositor::TickEffect::Idle);
        for step in 1..7 {
            assert_eq!(
                game.tick_effect(100 + step * STEP_INTERVAL_MS),
                badger_compositor::TickEffect::MediaOnly
            );
        }
        // Step 8 reaches (8, 15) center and eats a dot -> score/dots changed -> FullViewport.
        assert_eq!(
            game.tick_effect(100 + 7 * STEP_INTERVAL_MS),
            badger_compositor::TickEffect::FullViewport
        );
    }

    #[test]
    fn wide_card_places_all_badger_maze_details_right_of_maze_with_full_height() {
        let game = BadgerMazeSession::with_language(LanguageTag::DE);
        let tree = game.ui_tree().expect("tree");

        let heading_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::Heading(_)))
            .expect("score heading");
        let media_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::MediaSurface { .. }))
            .expect("badger maze media surface");
        assert!(
            tree.elements()
                .all(|el| !matches!(el.node(), UiNode::StatusBar(_))),
            "Badger Maze card must not reserve a bottom StatusBar beneath the maze"
        );

        let scale = UiScale::new(2);
        let pad = scale.body_padding();
        let body = Rect::new(20, 40, 1680, 1200);
        let layout = CardUiLayout::with_ui_scale(&tree, body, scale);
        let div_x = layout
            .split_divider_x()
            .expect("wide card enables 2-column split");
        let rects = layout.rects();

        let heading = rects.get(heading_idx).expect("heading rect");
        let media = rects.get(media_idx).expect("media rect");

        assert_eq!(media.y(), body.y() + pad);
        assert_eq!(media.bottom(), body.bottom() - pad);
        assert!(media.right() < div_x);
        assert!(heading.x() > div_x);
        assert_eq!(heading.y(), media.y());

        let mut prev_bottom = 0u32;
        for (idx, element) in tree.elements().enumerate() {
            if idx == media_idx || element.node().is_chrome_slot() {
                continue;
            }
            let r = rects.get(idx).expect("detail rect");
            assert!(r.x() > div_x, "detail node {idx} should sit right of maze");
            assert!(r.y() >= prev_bottom, "detail node {idx} overlaps sibling");
            prev_bottom = r.bottom();
        }
    }

    #[test]
    fn game_over_publishes_declarative_native_overlay_and_not_below_game() {
        use badger_compositor::HudOverlay;

        // Drive simulation until ghosts exhaust all 3 lives.
        let mut game = BadgerMazeSession::with_language(LanguageTag::DE);
        game.handle_input(AppInput::Enter);
        assert_eq!(game.phase(), GamePhase::Playing);
        for _ in 0..8_000 {
            if matches!(game.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
                break;
            }
            game.step_tick();
        }
        if game.phase() == GamePhase::NameEntry {
            assert!(game.handle_input(AppInput::Enter));
        }
        assert_eq!(game.phase(), GamePhase::GameOver);
        let over_tree = game.ui_tree().expect("game over tree");
        for el in over_tree.elements() {
            assert!(!matches!(el.node(), UiNode::StatusBar(_)));
            assert!(!el.node().text_str().contains("GAME OVER"));
        }
        let over_hud = game.game_hud(BADGER_MAZE_SURFACE_ID).expect("over hud");
        match over_hud.overlay() {
            Some(HudOverlay::Banner { title, accent }) => {
                assert_eq!(title.as_str(), "GAME OVER");
                assert_eq!(*accent, Color::rgb(255, 68, 68));
            }
            Some(HudOverlay::Leaderboard(board)) => {
                assert_eq!(board.title(), "GAME OVER");
                assert_eq!(board.accent(), Color::rgb(255, 68, 68));
            }
            other => panic!("expected Game Over overlay, got {other:?}"),
        }

        // Restart clears the declarative overlay.
        assert!(game.handle_input(AppInput::Enter));
        let restarted = game
            .game_hud(BADGER_MAZE_SURFACE_ID)
            .expect("restarted hud");
        assert!(restarted.overlay().is_none());
    }

    #[test]
    fn narrow_card_keeps_badger_maze_score_heading_stacked_above_maze() {
        let game = BadgerMazeSession::with_language(LanguageTag::DE);
        let tree = game.ui_tree().expect("tree");

        let heading_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::Heading(_)))
            .expect("score heading");
        let media_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::MediaSurface { .. }))
            .expect("badger maze media surface");

        let body = Rect::new(0, 0, 360, 560);
        let layout = CardUiLayout::with_ui_scale(&tree, body, UiScale::standard());
        assert_eq!(layout.split_divider_x(), None);
        let rects = layout.rects();
        assert!(rects.get(media_idx).unwrap().y() >= rects.get(heading_idx).unwrap().bottom());
    }

    #[test]
    fn gamepad_sketch_renders_hama_controls_in_right_sidebar() {
        let game = BadgerMazeSession::with_language(LanguageTag::DE);
        let tree = game.ui_tree().expect("tree");

        let pad_idx = tree
            .elements()
            .position(|el| {
                matches!(
                    el.node(),
                    UiNode::MediaSurface {
                        surface_id: GAMEPAD_SURFACE_ID,
                        ..
                    }
                )
            })
            .expect("gamepad sketch media surface in sidebar");

        let body = Rect::new(20, 40, 1680, 1200);
        let layout = CardUiLayout::with_ui_scale(&tree, body, UiScale::new(2));
        let div_x = layout.split_divider_x().expect("2-column split");
        let pad_rect = layout.rects().get(pad_idx).expect("gamepad sketch rect");
        assert!(pad_rect.x() > div_x);
        assert!(pad_rect.width() >= 200);
        assert!(pad_rect.height() >= 100);

        // Background corners and interior are transparent (zero background box).
        assert_eq!(game.sample(GAMEPAD_SURFACE_ID, 0, 0), Color::TRANSPARENT);
        assert_eq!(game.sample(GAMEPAD_SURFACE_ID, 130, 44), Color::TRANSPARENT);
        // Active wireframe controls: D-Pad border, B10 ▶ Start triangle, B9 Reset border.
        let line_ink = Color::rgb(104, 114, 130);
        assert_eq!(game.sample(GAMEPAD_SURFACE_ID, 70, 36), line_ink);
        assert_eq!(game.sample(GAMEPAD_SURFACE_ID, 146, 42), line_ink);
        assert_eq!(game.sample(GAMEPAD_SURFACE_ID, 105, 39), line_ink);
    }

    #[test]
    fn sidebar_hud_publishes_score_level_and_lives_right_of_map_without_duplicate_high_score() {
        let mut table = HighScoreTable::empty();
        table.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("MAX"),
            1_250,
            3,
        ));
        let mut game = BadgerMazeSession::with_language_and_high_scores(LanguageTag::DE, table);
        assert_eq!(game.high_score(), 1_250);

        let before = game.game_hud(BADGER_MAZE_SURFACE_ID).expect("initial hud");
        assert!(before.metric(0).is_none());
        assert!(before.lives().is_none());
        let side_before = before.sidebar().expect("right-side HUD board");
        assert_eq!(side_before.metric(0).unwrap().label(), "PUNKTE");
        assert_eq!(side_before.metric(0).unwrap().value(), "000000");
        assert_eq!(side_before.metric(1).unwrap().label(), "LVL");
        assert_eq!(side_before.metric(1).unwrap().value(), "01");
        assert!(side_before.metric(2).is_none());
        assert_eq!(side_before.lives().unwrap().count(), 3);

        let tree_before = game.ui_tree().expect("desktop ui tree");
        assert!(tree_before
            .elements()
            .any(|el| el.node().text_str() == "PUNKTE: 000000"));
        assert!(tree_before
            .elements()
            .all(|el| !el.node().text_str().starts_with("HIGH SCORE:")));
        assert!(tree_before
            .elements()
            .any(|el| el.node().text_str() == "LVL: 01  LEBEN: 3"));

        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..8 {
            game.step_tick();
        }
        assert_eq!(game.score(), 10);
        let after = game.game_hud(BADGER_MAZE_SURFACE_ID).expect("updated hud");
        let side_after = after.sidebar().expect("updated right-side HUD board");
        assert_eq!(side_after.metric(0).unwrap().value(), "000010");
        assert_ne!(
            before, after,
            "eating a dot must update the declarative sidebar HUD score"
        );
    }

    #[test]
    fn qualifying_game_over_opens_name_entry_and_commits_to_hall_of_fame() {
        use badger_compositor::GamepadState;

        // 1. Earn points (> 0), then let ghosts exhaust all 3 lives -> enters GamePhase::NameEntry.
        let mut game = BadgerMazeSession::with_language(LanguageTag::DE);
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..12_000 {
            if matches!(game.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
                break;
            }
            game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::NameEntry);
        let earned = game.score();
        assert!(earned >= 20);

        // Verify sample_row matches sample bit-for-bit during NameEntry.
        let mut row_buf = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in (0..u32::from(SURFACE_HEIGHT)).step_by(5) {
            game.sample_row(BADGER_MAZE_SURFACE_ID, 0, y, &mut row_buf);
            for (x, &got) in row_buf.iter().enumerate() {
                assert_eq!(got, game.sample(BADGER_MAZE_SURFACE_ID, x as u32, y));
            }
        }

        // 2. Type player name via keyboard (letters like 'r'/'m' must NOT reset/mute!).
        assert!(game.handle_input(AppInput::Char('p')));
        assert!(game.handle_input(AppInput::Char('r')));
        assert!(game.handle_input(AppInput::Char('o')));
        assert_eq!(game.phase(), GamePhase::NameEntry);
        assert!(game.handle_input(AppInput::Enter));
        assert_eq!(game.phase(), GamePhase::GameOver);
        assert_eq!(game.last_high_score_rank(), Some(0));

        let dirty = game
            .take_dirty_high_scores()
            .expect("committing a high score must produce a persistence snapshot");
        assert_eq!(dirty.count(), 1);
        assert_eq!(dirty.top_entry().unwrap().name().as_str(), "PRO");
        assert_eq!(dirty.top_entry().unwrap().score(), earned);
        assert!(game.take_dirty_high_scores().is_none());

        // 3. Second run remembers "PRO" automatically; editing via Gamepad D-pad + B4 works cleanly.
        assert!(game.handle_input(AppInput::Enter));
        assert!(matches!(game.phase(), GamePhase::Ready { .. }));
        game.handle_input(AppInput::ArrowRight);
        for _ in 0..12_000 {
            if matches!(game.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
                break;
            }
            game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::NameEntry);
        assert_eq!(game.name_entry().chars(), b"PRO   ");
        assert_eq!(game.name_entry().cursor(), 3);
        let second_score = game.score();
        assert!(second_score > 0);
        assert_eq!(
            BadgerMazeStrings::EN.entry_hint(),
            "B3/ENTER: OK  B2: CANCEL"
        );
        assert_eq!(
            BadgerMazeStrings::DE.entry_hint(),
            "B3/ENTER: OK  B2: ABBRECHEN"
        );

        let idle = GamepadState::new(0, 0, 0);
        let up = GamepadState::new(0, GamepadState::DIR_UP, 0);
        let start = GamepadState::new(0, 0, 1 << 9);
        let b1 = GamepadState::new(0, 0, 1 << 0);
        let cancel_b2 = GamepadState::new(0, 0, 1 << 1);
        let confirm_b3 = GamepadState::new(0, 0, 1 << 2);
        let _ = game.handle_input(AppInput::Gamepad(idle));
        assert!(game.handle_input(AppInput::Gamepad(up))); // slot 3: ' ' -> 'A' -> "PROA"

        // Start (B10) and B1 must NOT confirm or cancel the name; only B3 confirms.
        for ignored in [start, b1] {
            let _ = game.handle_input(AppInput::Gamepad(idle));
            assert!(!game.handle_input(AppInput::Gamepad(ignored)));
            assert_eq!(game.phase(), GamePhase::NameEntry);
        }
        let _ = game.handle_input(AppInput::Gamepad(idle));
        assert!(game.handle_input(AppInput::Gamepad(confirm_b3)));
        assert_eq!(game.phase(), GamePhase::GameOver);
        assert_eq!(game.high_scores().count(), 2);
        assert!(game
            .high_scores()
            .entries()
            .iter()
            .flatten()
            .any(|e| e.name().as_str() == "PROA" && e.score() == second_score));
        assert_eq!(
            game.last_player_name(),
            Some(PlayerName::from_str_lossy("PROA"))
        );
        let _ = game.take_dirty_high_scores();

        // 4. Verify Button 2 (B2) cancels name entry cleanly without saving or overwriting the remembered name.
        assert!(game.handle_input(AppInput::Enter));
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..12_000 {
            if matches!(game.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
                break;
            }
            game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::NameEntry);
        assert_eq!(game.name_entry().chars(), b"PROA  ");
        assert_eq!(game.name_entry().cursor(), 4);
        assert!(game.handle_input(AppInput::Backspace)); // edit buffer before canceling
        let _ = game.handle_input(AppInput::Gamepad(idle));
        assert!(game.handle_input(AppInput::Gamepad(cancel_b2)));
        assert_eq!(game.phase(), GamePhase::GameOver);
        assert_eq!(game.last_high_score_rank(), None);
        assert_eq!(game.high_scores().count(), 2);
        assert!(game.take_dirty_high_scores().is_none());
        assert_eq!(
            game.last_player_name(),
            Some(PlayerName::from_str_lossy("PROA"))
        );

        // 5. Next qualifying run immediately confirms the remembered "PROA" with a single Enter.
        assert!(game.handle_input(AppInput::Enter));
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..12_000 {
            if matches!(game.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
                break;
            }
            game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::NameEntry);
        assert_eq!(game.name_entry().chars(), b"PROA  ");
        let third_score = game.score();
        assert!(game.handle_input(AppInput::Enter));
        assert_eq!(game.phase(), GamePhase::GameOver);
        assert_eq!(game.high_scores().count(), 3);
        assert_eq!(
            game.high_scores()
                .entries()
                .iter()
                .flatten()
                .filter(|e| e.name().as_str() == "PROA")
                .count(),
            2
        );
        assert!(game
            .high_scores()
            .entries()
            .iter()
            .flatten()
            .any(|e| e.name().as_str() == "PROA" && e.score() == third_score));
    }

    #[test]
    fn high_score_table_sorts_caps_top_ten_evicts_bottom_and_roundtrips_wire_payload() {
        let mut table = HighScoreTable::empty();
        for (name, score, lvl) in [
            ("LEO", 150, 1),
            ("MAX", 900, 3),
            ("ADA", 450, 2),
            ("TIM", 1200, 4),
            ("EVA", 300, 1),
            ("ZOE", 600, 2),
            ("PIA", 1100, 4),
            ("JAN", 800, 3),
            ("MIA", 700, 2),
            ("BEN", 500, 2),
            ("NOA", 200, 1),
            ("KAI", 1000, 3),
        ] {
            let _ = table.insert(HighScoreEntry::new(
                PlayerName::from_str_lossy(name),
                score,
                lvl,
            ));
        }
        assert_eq!(HIGH_SCORE_SLOTS, 10);
        assert_eq!(table.count(), HIGH_SCORE_SLOTS);
        assert_eq!(table.entries()[0].unwrap().name().as_str(), "TIM");
        assert_eq!(table.entries()[0].unwrap().score(), 1200);
        assert_eq!(table.entries()[9].unwrap().name().as_str(), "EVA");
        assert_eq!(table.entries()[9].unwrap().score(), 300);
        // Players pushed past rank 10 (NOA = 200, LEO = 150) are evicted from the table.
        assert!(table
            .entries()
            .iter()
            .flatten()
            .all(|e| e.name().as_str() != "LEO" && e.name().as_str() != "NOA"));
        assert!(!table.qualifies(300));
        assert!(table.qualifies(301));

        // Inserting a new qualifying score pushes EVA (rank 10) off the bottom of the list.
        let new_rank = table.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("SAM"),
            350,
            2,
        ));
        assert_eq!(new_rank, Some(9));
        assert_eq!(table.entries()[9].unwrap().name().as_str(), "SAM");
        assert!(table
            .entries()
            .iter()
            .flatten()
            .all(|e| e.name().as_str() != "EVA"));

        let mut wire = table.encode();
        let decoded = HighScoreTable::decode(&wire).expect("valid wire payload");
        assert_eq!(decoded, table);

        // Legacy 96-byte Top-5 wire payloads decode seamlessly.
        let mut small = HighScoreTable::empty();
        let _ = small.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("MAX"),
            900,
            3,
        ));
        let legacy_96 = &small.encode()[..96];
        assert_eq!(HighScoreTable::decode(legacy_96), Some(small));

        // Truncated or bad-magic payload is rejected cleanly.
        assert_eq!(HighScoreTable::decode(&wire[..10]), None);
        assert_eq!(HighScoreTable::decode(&wire[..32]), None);
        wire[0] ^= 0xFF;
        assert_eq!(HighScoreTable::decode(&wire), None);
    }

    #[test]
    fn live_leaderboard_tracks_player_position_and_caps_at_ten_rows() {
        let mut table = HighScoreTable::empty();
        for (name, score, lvl) in [
            ("TIM", 1200, 4),
            ("PIA", 1100, 4),
            ("KAI", 1000, 3),
            ("MAX", 900, 3),
            ("JAN", 800, 3),
            ("MIA", 700, 2),
            ("ZOE", 600, 2),
            ("BEN", 500, 2),
            ("ADA", 450, 2),
            ("EVA", 300, 1),
        ] {
            let _ = table.insert(HighScoreEntry::new(
                PlayerName::from_str_lossy(name),
                score,
                lvl,
            ));
        }

        let you = PlayerName::from_str_lossy("YOU");
        // With 10 saved players, a non-qualifying score does not exceed 10 listed players.
        let at_zero = table.live_ranking(you, 0, 1, None);
        assert_eq!(at_zero.rows().iter().flatten().count(), 10);
        assert_eq!(at_zero.player_rank(), None);
        assert_eq!(at_zero.rows()[9].unwrap().name().as_str(), "EVA");

        // Tying #10 does not overtake EVA yet.
        assert_eq!(table.live_ranking(you, 300, 1, None).player_rank(), None);

        // Overtaking EVA (300) moves YOU to #10 and removes EVA from the list.
        let passed_eva = table.live_ranking(you, 310, 1, None);
        assert_eq!(passed_eva.rows().iter().flatten().count(), 10);
        assert_eq!(passed_eva.player_rank(), Some(10));
        assert_eq!(passed_eva.rows()[9].unwrap().name().as_str(), "YOU");
        assert!(passed_eva
            .rows()
            .iter()
            .flatten()
            .all(|r| r.name().as_str() != "EVA"));

        // Overtaking TIM (1200) places YOU at #1, shifts #1..#9 down, and drops EVA off the list.
        let leader = table.live_ranking(you, 1500, 5, None);
        assert_eq!(leader.rows().iter().flatten().count(), 10);
        assert_eq!(leader.player_rank(), Some(1));
        assert_eq!(leader.rows()[0].unwrap().name().as_str(), "YOU");
        assert_eq!(leader.rows()[1].unwrap().name().as_str(), "TIM");
        assert_eq!(leader.rows()[9].unwrap().name().as_str(), "ADA");
        assert!(leader
            .rows()
            .iter()
            .flatten()
            .all(|r| r.name().as_str() != "EVA"));

        // Live session updates both declarative GameHud sidebar and Desktop UiTree on overtake.
        let mut small = HighScoreTable::empty();
        let _ = small.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("EVA"),
            15,
            1,
        ));
        let mut game = BadgerMazeSession::with_language_and_high_scores(LanguageTag::DE, small);
        let hud0 = game.game_hud(BADGER_MAZE_SURFACE_ID).expect("initial hud");
        let side0 = hud0.sidebar().expect("live high score sidebar");
        assert_eq!(side0.title(), "HIGH SCORES");
        assert_eq!(side0.rows()[0].unwrap().name(), "EVA");
        assert!(!side0.rows()[0].unwrap().is_highlighted());
        assert_eq!(side0.rows()[1].unwrap().name(), "DU");
        assert!(side0.rows()[1].unwrap().is_highlighted());
        assert_eq!(side0.rows()[1].unwrap().rank(), 2);

        // Eat 2 dots (20 pts > 15) -> overtake EVA to #1!
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..16 {
            game.step_tick();
        }
        assert_eq!(game.score(), 20);
        let hud1 = game.game_hud(BADGER_MAZE_SURFACE_ID).expect("updated hud");
        let side1 = hud1.sidebar().expect("updated sidebar");
        assert_eq!(side1.rows()[0].unwrap().name(), "DU");
        assert!(side1.rows()[0].unwrap().is_highlighted());
        assert_eq!(side1.rows()[0].unwrap().rank(), 1);
        assert_eq!(side1.rows()[1].unwrap().name(), "EVA");
        assert_eq!(side1.rows()[1].unwrap().rank(), 2);

        let tree = game.ui_tree().expect("desktop ui tree");
        assert!(tree
            .elements()
            .any(|el| el.node().text_str().contains("HIGH SCORES")));
        assert!(tree
            .elements()
            .any(|el| el.node().text_str().contains("> 1. DU")));
        assert!(tree
            .elements()
            .any(|el| el.node().text_str().contains("2. EVA")));
    }
}
