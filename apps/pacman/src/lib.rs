//! # `badger-pacman`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap arcade Pac-Man application for Badger OS:
//! - Classic 19×21 symmetric arcade maze with horizontal warp tunnel, 4 power pellets, bonus cherry,
//!   and bitset pellet tracking ([`MazeLayout`], [`PelletField`]).
//! - Four classic ghosts (`Blinky`, `Pinky`, `Inky`, `Clyde`) behind a narrow polymorphic
//!   [`GhostPersonality`] contract (`Scatter` / `Chase` / `Frightened` / `Eyes`).
//! - Authentic 3-voice integer Namco-style wavetable synthesizer ([`PacmanSynth`]) implementing
//!   [`badger_abi::AudioSource`].
//! - Zero-framebuffer-RAM procedural [`badger_compositor::MediaSurfaceSource`] renderer + ADR-001
//!   declarative [`PacmanUi`] (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod engine;
mod ghost;
mod maze;
mod render;
mod sound;
mod ui;

pub use engine::{
    BonusFruit, GamePhase, PacmanSession, PlayMode, StatusKind, ACTION_NEW_GAME,
    ACTION_TOGGLE_MUTE, ACTION_TOGGLE_PAUSE, EXTRA_LIFE_SCORE, INITIAL_LIVES, MAX_LIVES,
    STEP_INTERVAL_MS,
};
pub use ghost::{
    BlinkyPersonality, ChaseContext, ClydePersonality, FakePersonality, Ghost, GhostKind,
    GhostMode, GhostPersonality, InkyPersonality, LcgRng, PinkyPersonality, PowerState, WaveMode,
};
pub use maze::{
    Direction, EatenPellet, GateAccess, GridPos, MazeLayout, PelletField, SubPos, Tile, FRUIT_TILE,
    GHOST_EXIT, GHOST_GATE, GHOST_HOME, MAZE_COLS, MAZE_ROWS, PACMAN_SPAWN, SURFACE_HEIGHT,
    SURFACE_WIDTH, TILE_SIZE, TUNNEL_ROW,
};
pub use render::PACMAN_SURFACE_ID;
pub use sound::{AmbienceMode, PacmanSynth, SoundEffect, SoundToggle};
pub use ui::{PacmanStrings, PacmanUi};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, CardUiLayout, Color, MediaSurfaceSource, Rect, ResponsiveSplitLayout,
        SurfaceGrant, TextScale, UiFault, UiGeometry, UiLayout, UiLimits, UiNode, UiScale,
        UiTreeSource, ValidatedUiTree,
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

        visited[PACMAN_SPAWN.row() as usize][PACMAN_SPAWN.col() as usize] = true;
        queue[tail] = PACMAN_SPAWN;
        tail += 1;

        while head < tail {
            let cur = queue[head];
            head += 1;
            for dir in Direction::ALL {
                if let Some(next) = cur.step_wrapped(dir) {
                    let nc = next.col() as usize;
                    let nr = next.row() as usize;
                    if !visited[nr][nc] && layout.is_passable_for_pacman(next) {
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
        let mut game = PacmanSession::new();
        assert!(matches!(game.phase(), GamePhase::Ready { .. }));
        let initial_pellets = game.pellets().remaining();

        assert!(game.handle_input(AppInput::ArrowLeft));
        assert_eq!(game.phase(), GamePhase::Playing);

        for _ in 0..8 {
            assert!(game.step_tick());
        }
        assert_eq!(game.pacman_pos().tile(), GridPos::new(8, 15));
        assert_eq!(game.score(), 10);
        assert_eq!(game.high_score(), 10);
        assert_eq!(game.pellets().remaining(), initial_pellets - 1);
    }

    #[test]
    fn pause_and_resume_halt_simulation_and_preserve_state() {
        let mut game = PacmanSession::new();
        game.handle_input(AppInput::ArrowLeft);
        assert!(game.tick_at(100));
        let pos_before = game.pacman_pos();

        assert!(game.handle_input(AppInput::Char('p')));
        assert_eq!(game.phase(), GamePhase::Paused);
        assert!(!game.tick_at(500));
        assert_eq!(game.pacman_pos(), pos_before);

        assert!(game.handle_input(AppInput::Action(ACTION_TOGGLE_PAUSE)));
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(game.tick_at(525));
        assert_ne!(game.pacman_pos(), pos_before);
    }

    #[test]
    fn restart_preserves_high_score_language_and_mute_state() {
        let mut game = PacmanSession::with_language(LanguageTag::DE);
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
        let mut game = PacmanSession::new();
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
        let game = PacmanSession::with_language(LanguageTag::DE);
        let granted = ValidatedUiTree::new(
            PacmanUi::new(&game),
            UiLimits::compositor_default(),
            SurfaceGrant::Media,
        )
        .ui_tree();
        assert!(granted.is_ok());

        let denied = ValidatedUiTree::new(
            PacmanUi::new(&game),
            UiLimits::compositor_default(),
            SurfaceGrant::DeclarativeOnly,
        )
        .ui_tree();
        assert_eq!(
            denied,
            Err(UiFault::MediaSurfaceDenied {
                surface_id: PACMAN_SURFACE_ID
            })
        );
    }

    #[test]
    fn procedural_media_surface_renders_pacman_walls_and_ghosts() {
        let game = PacmanSession::new();
        let pac = game.sample(
            PACMAN_SURFACE_ID,
            game.pacman_pos().x() as u32,
            game.pacman_pos().y() as u32,
        );
        assert_eq!(pac, Color::rgb(255, 218, 10));

        let wall = game.sample(PACMAN_SURFACE_ID, 0, 0);
        assert_eq!(wall, Color::rgb(42, 104, 255));

        let dot = game.sample(PACMAN_SURFACE_ID, 16 + 7, 16 + 7);
        assert_eq!(dot, Color::rgb(255, 224, 178));

        let blinky = game.ghosts()[0].pos();
        let red = game.sample(
            PACMAN_SURFACE_ID,
            blinky.x() as u32,
            (blinky.y() - 5) as u32,
        );
        assert_eq!(red, GhostKind::Blinky.color());
    }

    #[test]
    fn eating_power_pellet_frightens_active_ghosts_and_awards_50_points() {
        let mut game = PacmanSession::new();
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..40 {
            game.step_tick();
        }
        assert_eq!(game.pacman_pos().tile(), GridPos::new(4, 15));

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
        assert_eq!(game.pacman_pos().tile(), GridPos::new(1, 15));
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
        let mut game = PacmanSession::new();
        let en = game.ui_tree().expect("en tree");
        let en_node = en.get(0).unwrap().node();
        assert!(en_node.text_str().contains("SCORE"));
        assert!(en_node.text_str().contains("LIVES"));

        game.set_language(LanguageTag::DE);
        let de = game.ui_tree().expect("de tree");
        let de_node = de.get(0).unwrap().node();
        assert!(de_node.text_str().contains("PUNKTE"));
        assert!(de_node.text_str().contains("LEBEN"));
    }

    #[test]
    fn text_scale_grows_pacman_media_surface_preserving_aspect_ratio() {
        let game = PacmanSession::new();
        let tree = game.ui_tree().expect("tree");
        let body = Rect::new(0, 0, 1400, 960);

        let rect_for = |text_scale: TextScale| {
            let scale = UiScale::from_text(text_scale);
            let base = UiLayout::with_ui_scale(&tree, body, scale);
            let split = ResponsiveSplitLayout::with_ui_scale(base, &tree, body, scale);
            split.rects().get(1).expect("media surface rect")
        };

        let std_rect = rect_for(TextScale::Standard);
        let lg_rect = rect_for(TextScale::Large);
        let xl_rect = rect_for(TextScale::ExtraLarge);

        assert_eq!(std_rect.width(), u32::from(SURFACE_WIDTH));
        assert_eq!(std_rect.height(), u32::from(SURFACE_HEIGHT));
        assert_eq!(lg_rect.width(), u32::from(SURFACE_WIDTH) * 2);
        assert_eq!(lg_rect.height(), u32::from(SURFACE_HEIGHT) * 2);
        assert!(xl_rect.width() > lg_rect.width());
        assert!(xl_rect.height() > lg_rect.height());
        let lhs = u64::from(xl_rect.width()) * u64::from(SURFACE_HEIGHT);
        let rhs = u64::from(xl_rect.height()) * u64::from(SURFACE_WIDTH);
        assert!(lhs.abs_diff(rhs) <= u64::from(SURFACE_HEIGHT));
    }

    #[test]
    fn synth_generates_intro_waka_pcm_and_respects_mute_and_pause() {
        let mut game = PacmanSession::new();
        let mut buf = [[0i16; 2]; 128];
        game.mix_stereo_i16(&mut buf);
        assert!(
            buf.iter().any(|&[l, _]| l != 0),
            "expected non-zero PCM samples during Pac-Man intro melody"
        );

        game.handle_input(AppInput::Char('p'));
        game.mix_stereo_i16(&mut buf);
        assert!(buf.iter().all(|&f| f == [0, 0]));

        game.handle_input(AppInput::Char('p'));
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
        let mut game = PacmanSession::new();
        game.handle_input(AppInput::ArrowLeft);
        for _ in 0..8 {
            game.step_tick();
        }
        assert_eq!(game.pacman_pos(), GridPos::new(8, 15).center_px());

        // Cross 2 ticks (4 px = 50 ms) PAST the exact intersection center before pressing W / Up.
        game.step_tick();
        game.step_tick();
        assert_eq!(game.pacman_pos().tile(), GridPos::new(8, 15));
        assert_eq!(
            game.pacman_pos().x(),
            GridPos::new(8, 15).center_px().x() - 4
        );

        assert!(game.handle_input(AppInput::Char('w')));
        game.step_tick();
        assert_eq!(game.pacman_dir(), Direction::Up);
        assert_eq!(game.pacman_pos().x(), GridPos::new(8, 15).center_px().x());
        assert_eq!(
            game.pacman_pos().y(),
            GridPos::new(8, 15).center_px().y() - 2
        );

        // 7 more ticks land cleanly on exact tile center (8, 14) and eat its dot.
        let score_before = game.score();
        for _ in 0..7 {
            game.step_tick();
        }
        assert_eq!(game.pacman_pos(), GridPos::new(8, 14).center_px());
        assert_eq!(game.score(), score_before + 10);
    }

    #[test]
    fn tick_effect_reports_media_only_between_pellets_and_full_viewport_on_score_change() {
        let mut game = PacmanSession::new();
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
    fn wide_card_places_all_pacman_details_right_of_maze_without_status_clip() {
        let game = PacmanSession::with_language(LanguageTag::DE);
        let tree = game.ui_tree().expect("tree");

        let heading_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::Heading(_)))
            .expect("score heading");
        let media_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::MediaSurface { .. }))
            .expect("pacman media surface");
        let status_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::StatusBar(_)))
            .expect("status bar");

        let scale = UiScale::new(2);
        let body = Rect::new(20, 40, 1680, 620);
        let layout = CardUiLayout::with_ui_scale(&tree, body, scale);
        let div_x = layout
            .split_divider_x()
            .expect("wide card enables 2-column split");
        let rects = layout.rects();

        let heading = rects.get(heading_idx).expect("heading rect");
        let media = rects.get(media_idx).expect("media rect");
        let status = rects.get(status_idx).expect("status rect");

        assert_eq!(media.y(), body.y() + scale.body_padding());
        assert!(media.right() < div_x);
        assert!(media.bottom() <= status.y());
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
    fn narrow_card_keeps_pacman_score_heading_stacked_above_maze() {
        let game = PacmanSession::with_language(LanguageTag::DE);
        let tree = game.ui_tree().expect("tree");

        let heading_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::Heading(_)))
            .expect("score heading");
        let media_idx = tree
            .elements()
            .position(|el| matches!(el.node(), UiNode::MediaSurface { .. }))
            .expect("pacman media surface");

        let body = Rect::new(0, 0, 360, 560);
        let layout = CardUiLayout::with_ui_scale(&tree, body, UiScale::standard());
        assert_eq!(layout.split_divider_x(), None);
        let rects = layout.rects();
        assert!(rects.get(media_idx).unwrap().y() >= rects.get(heading_idx).unwrap().bottom());
    }
}
