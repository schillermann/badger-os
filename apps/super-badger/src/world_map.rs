//! Super Mario World-style interactive Overworld Map graph, progression unlocking, branching
//! routes that reconverge, and smooth path-walking state (`#![no_std]`, zero-heap).

use crate::level::StageId;

/// Total number of courses on the Badger Land Overworld Map.
pub const MAP_NODE_COUNT: usize = 8;

/// Walking animation duration in simulation ticks when moving between two map nodes.
pub const MAP_WALK_TICKS: u8 = 14;

/// Cardinal direction on the Overworld Map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapDir {
    Left,
    Right,
    Up,
    Down,
}

/// Immutable Overworld Map node descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapNode {
    pub stage: StageId,
    pub x: i16,
    pub y: i16,
    /// Nodes unlocked upon clearing this stage.
    pub unlocks: [Option<u8>; 2],
    /// Directional neighbors for intuitive D-Pad traversal.
    pub left: Option<u8>,
    pub right: Option<u8>,
    pub up: Option<u8>,
    pub down: Option<u8>,
}

/// Undirected visual path edge connecting two nodes on the Overworld Map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapEdge {
    pub from: u8,
    pub to: u8,
}

/// Static 8-node Badger Land Overworld Map with two branching & reconverging routes:
/// - Branch 1 (after `1-1 Badger Island`):
///   - Upper route: `1-2A Skyway Hills` -> `1-3A Skyline Bridge`
///   - Lower route: `1-2B Donut Cavern` -> `1-3B Crystal Depths`
///   - Both merge back together at `1-4 Twin Peak Gate`!
/// - Branch 2 (after `1-4 Twin Peak Gate`):
///   - Upper bonus route: `1-5A Starlight Ridge` -> `1-6 King Spike Keep`
///   - Direct assault: `1-4 Twin Peak Gate` -> `1-6 King Spike Keep`
pub const MAP_NODES: [MapNode; MAP_NODE_COUNT] = [
    // 0: 1-1 Badger Island (Start)
    MapNode {
        stage: StageId::BadgerIsland,
        x: 36,
        y: 94,
        unlocks: [Some(1), Some(2)],
        left: None,
        right: Some(1),
        up: Some(1),
        down: Some(2),
    },
    // 1: 1-2A Skyway Hills (Upper branch 1)
    MapNode {
        stage: StageId::SkywayHills,
        x: 96,
        y: 54,
        unlocks: [Some(3), None],
        left: Some(0),
        right: Some(3),
        up: None,
        down: Some(0),
    },
    // 2: 1-2B Donut Cavern (Lower branch 1)
    MapNode {
        stage: StageId::DonutCavern,
        x: 96,
        y: 134,
        unlocks: [Some(4), None],
        left: Some(0),
        right: Some(4),
        up: Some(0),
        down: None,
    },
    // 3: 1-3A Skyline Bridge (Upper branch 2 -> merges into 1-4)
    MapNode {
        stage: StageId::SkylineBridge,
        x: 162,
        y: 54,
        unlocks: [Some(5), None],
        left: Some(1),
        right: Some(5),
        up: None,
        down: Some(5),
    },
    // 4: 1-3B Crystal Depths (Lower branch 2 -> merges into 1-4)
    MapNode {
        stage: StageId::CrystalDepths,
        x: 162,
        y: 134,
        unlocks: [Some(5), None],
        left: Some(2),
        right: Some(5),
        up: Some(5),
        down: None,
    },
    // 5: 1-4 Twin Peak Gate (Merge point + second fork!)
    MapNode {
        stage: StageId::TwinPeakGate,
        x: 218,
        y: 94,
        unlocks: [Some(6), Some(7)],
        left: Some(3),
        right: Some(7),
        up: Some(6),
        down: Some(4),
    },
    // 6: 1-5A Starlight Ridge (Optional upper ridge -> merges into Boss Castle)
    MapNode {
        stage: StageId::StarlightRidge,
        x: 256,
        y: 54,
        unlocks: [Some(7), None],
        left: Some(5),
        right: Some(7),
        up: None,
        down: Some(7),
    },
    // 7: 1-6 King Spike Keep (Final Boss Castle)
    MapNode {
        stage: StageId::BowserKeep,
        x: 280,
        y: 114,
        unlocks: [None, None],
        left: Some(5),
        right: None,
        up: Some(6),
        down: None,
    },
];

/// All path connections rendered as SNES stepping-stone trails on the Overworld Map.
pub const MAP_EDGES: [MapEdge; 9] = [
    MapEdge { from: 0, to: 1 },
    MapEdge { from: 0, to: 2 },
    MapEdge { from: 1, to: 3 },
    MapEdge { from: 2, to: 4 },
    MapEdge { from: 3, to: 5 },
    MapEdge { from: 4, to: 5 },
    MapEdge { from: 5, to: 6 },
    MapEdge { from: 5, to: 7 },
    MapEdge { from: 6, to: 7 },
];

/// Mutable progression and cursor state on the Badger Land Overworld Map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldMapState {
    current_node: u8,
    unlocked_mask: u16,
    cleared_mask: u16,
    walk_from: u8,
    walk_to: u8,
    walk_ticks_left: u8,
}

impl WorldMapState {
    /// Creates a fresh campaign starting at `1-1 Badger Island` with only node 0 unlocked.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            current_node: 0,
            unlocked_mask: 1 << 0,
            cleared_mask: 0,
            walk_from: 0,
            walk_to: 0,
            walk_ticks_left: 0,
        }
    }

    #[must_use]
    pub const fn current_node_index(&self) -> usize {
        self.current_node as usize
    }

    #[must_use]
    pub const fn current_stage(&self) -> StageId {
        MAP_NODES[self.current_node as usize].stage
    }

    #[must_use]
    pub const fn is_walking(&self) -> bool {
        self.walk_ticks_left > 0
    }

    #[must_use]
    pub const fn is_unlocked(&self, node: usize) -> bool {
        node < MAP_NODE_COUNT && (self.unlocked_mask & (1u16 << node)) != 0
    }

    #[must_use]
    pub const fn is_cleared(&self, node: usize) -> bool {
        node < MAP_NODE_COUNT && (self.cleared_mask & (1u16 << node)) != 0
    }

    /// Returns `true` when the visual path between `a` and `b` is unlocked for travel.
    #[must_use]
    pub const fn is_edge_unlocked(&self, a: usize, b: usize) -> bool {
        self.is_unlocked(a) && self.is_unlocked(b)
    }

    /// Total number of cleared courses (`0..=8`).
    #[must_use]
    pub const fn cleared_count(&self) -> u32 {
        self.cleared_mask.count_ones()
    }

    /// Current pixel `(x, y)` of the Super Badger sprite on the Overworld Map (interpolated
    /// smoothly while walking between nodes).
    #[must_use]
    pub const fn cursor_pos(&self) -> (i32, i32) {
        if self.walk_ticks_left == 0 {
            let n = MAP_NODES[self.current_node as usize];
            return (n.x as i32, n.y as i32);
        }
        let a = MAP_NODES[self.walk_from as usize];
        let b = MAP_NODES[self.walk_to as usize];
        let done = (MAP_WALK_TICKS - self.walk_ticks_left) as i32;
        let total = MAP_WALK_TICKS as i32;
        let x = (a.x as i32) + ((b.x as i32 - a.x as i32) * done) / total;
        let y = (a.y as i32) + ((b.y as i32 - a.y as i32) * done) / total;
        (x, y)
    }

    /// Marks `stage` as cleared and unlocks all outgoing connected courses.
    pub fn mark_stage_cleared(&mut self, stage: StageId) {
        let idx = stage.index();
        if idx >= MAP_NODE_COUNT {
            return;
        }
        self.unlocked_mask |= 1u16 << idx;
        self.cleared_mask |= 1u16 << idx;
        self.current_node = idx as u8;
        self.walk_ticks_left = 0;

        for next in MAP_NODES[idx].unlocks.into_iter().flatten() {
            self.unlocked_mask |= 1u16 << next;
        }
    }

    /// Moves the map cursor directly onto `stage` (unlocking it if needed; used for immediate
    /// stage previews and tests).
    pub fn focus_stage(&mut self, stage: StageId) {
        let idx = stage.index();
        if idx < MAP_NODE_COUNT {
            self.unlocked_mask |= 1u16 << idx;
            self.current_node = idx as u8;
            self.walk_ticks_left = 0;
        }
    }

    /// Attempts to walk one node in `dir` along an unlocked path; returns `true` if movement
    /// started.
    pub fn try_move(&mut self, dir: MapDir) -> bool {
        if self.walk_ticks_left > 0 {
            return false;
        }
        let cur = self.current_node as usize;
        let node = MAP_NODES[cur];

        // Primary neighbor for this direction, plus smart fallback at merge/fork junctions!
        let primary = match dir {
            MapDir::Left => node.left,
            MapDir::Right => node.right,
            MapDir::Up => node.up,
            MapDir::Down => node.down,
        };
        let fallback = match (cur, dir) {
            // At 1-1 fork, Right can take lower route if upper isn't chosen/unlocked
            (0, MapDir::Right) => Some(2),
            // At 1-4 merge point, Left falls back to lower branch 1-3B if 1-3A isn't unlocked
            (5, MapDir::Left) => Some(4),
            // At 1-6 Castle, Left falls back to 1-5A if 1-4 wasn't direct
            (7, MapDir::Left) => Some(6),
            _ => None,
        };

        let target = primary
            .filter(|&t| self.is_edge_unlocked(cur, t as usize))
            .or_else(|| fallback.filter(|&t| self.is_edge_unlocked(cur, t as usize)));

        let Some(next) = target else {
            return false;
        };

        self.walk_from = self.current_node;
        self.walk_to = next;
        self.walk_ticks_left = MAP_WALK_TICKS;
        true
    }

    /// Advances smooth map-walking interpolation by one tick.
    pub fn tick(&mut self) {
        if self.walk_ticks_left > 0 {
            self.walk_ticks_left -= 1;
            if self.walk_ticks_left == 0 {
                self.current_node = self.walk_to;
            }
        }
    }
}

impl Default for WorldMapState {
    fn default() -> Self {
        Self::new()
    }
}
