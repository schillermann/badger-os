//! Zero-allocation procedural synthwave [`MediaSurfaceSource`] surface and declarative
//! [`GameHud`] publisher for [`BadgerCyclesSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`).

mod backdrop;
mod cycle;
mod hud;

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, MediaSurfaceSource};

use crate::arena::{CellState, CELL_SIZE, SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::engine::BadgerCyclesSession;

use self::backdrop::{ArenaBorder, SynthwaveBackdrop, TrailCell};
use self::cycle::{CrashSpark, HumanBadge, LightCycle, SpawnBeacon};
use self::hud::{CyclesBanner, CyclesSidebar};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Cycles (`"BCYC"`).
pub const BADGER_CYCLES_SURFACE_ID: u32 = 0x4243_5943;

/// Duration in simulation ticks of the opening pulsing target beacon around human cycles.
const SPAWN_BEACON_TICKS: u16 = 40;

impl MediaSurfaceSource for BadgerCyclesSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_CYCLES_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return SynthwaveBackdrop.sample(0, 0);
        }

        // Bright neon arena border framing the 320×240 grid.
        if let Some(c) = ArenaBorder.sample(x, y) {
            return c;
        }

        let is_de = self.language() == LanguageTag::DE;
        let single_human = self.human_count() == 1;

        // Floating "DU" / "YOU" / "P1..P4" badges sit on top so players never lose track of their bike.
        for (i, cycle) in self.cycles().iter().enumerate() {
            if cycle.is_alive() && self.is_human(i) {
                if let Some(c) = HumanBadge::new(cycle, single_human, is_de).sample(x, y) {
                    return c;
                }
            }
        }

        // Animated crash spark bursts sit on top of trails.
        for cycle in self.cycles() {
            if let Some(spark) = CrashSpark::new(cycle).sample(x, y) {
                return spark;
            }
        }

        // Full top-down motorcycle + rider sprites (16×11 px) take priority over trails.
        for cycle in self.cycles() {
            if cycle.is_alive() {
                if let Some(c) = LightCycle::new(cycle).sample_sprite(x, y) {
                    return c;
                }
            }
        }

        // Opening pulsing lock-on beacon around human player cycle(s) at round start.
        if self.round_ticks() < SPAWN_BEACON_TICKS {
            for (i, cycle) in self.cycles().iter().enumerate() {
                if cycle.is_alive() && self.is_human(i) {
                    if let Some(c) = SpawnBeacon::new(cycle, self.round_ticks()).sample(x, y) {
                        return c;
                    }
                }
            }
        }

        let col = (x / CELL_SIZE) as usize;
        let row = (y / CELL_SIZE) as usize;
        let lx = x % CELL_SIZE;
        let ly = y % CELL_SIZE;

        // Glowing neon light trails with connected centerline cores.
        if let CellState::Trail(owner) = self.arena().cell(col, row) {
            return TrailCell::new(self.arena(), col, row, owner).sample(lx, ly);
        }

        // Subtle forward headlight beam cone on open floor ahead of alive motorcycles.
        for cycle in self.cycles() {
            if cycle.is_alive() {
                if let Some(c) = LightCycle::new(cycle).sample_headlight_beam(x, y) {
                    return c;
                }
            }
        }

        SynthwaveBackdrop.sample(x, y)
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_CYCLES_SURFACE_ID {
            return None;
        }

        let hud = GameHud::empty().with_sidebar(CyclesSidebar::new(self).board());
        let banner = CyclesBanner::new(self.phase(), self.language() == LanguageTag::DE);
        Some(match banner.overlay() {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        })
    }
}
