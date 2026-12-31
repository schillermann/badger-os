//! Immutable polyomino value objects, 4-way rotation tables, jewel palette, and deterministic
//! 7-bag randomizer for Badger Fall (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

/// Total number of distinct 4-cell polyomino shapes in Badger Fall.
pub const PIECE_KIND_COUNT: usize = 7;

/// One of the 7 geometric 4-cell polyomino shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PieceKind {
    /// 4×1 straight bar.
    Bar,
    /// 2×2 solid square.
    Square,
    /// 3-wide T-junction.
    Tee,
    /// S-shaped step.
    StepS,
    /// Z-shaped step.
    StepZ,
    /// Left-handed hook (J).
    HookJ,
    /// Right-handed hook (L).
    HookL,
}

impl PieceKind {
    /// Canonical ordered list of all 7 shapes.
    pub const ALL: [Self; PIECE_KIND_COUNT] = [
        Self::Bar,
        Self::Square,
        Self::Tee,
        Self::StepS,
        Self::StepZ,
        Self::HookJ,
        Self::HookL,
    ];

    /// Jewel-toned 3D tile shading palette `(base, highlight, shadow)` for this shape.
    #[must_use]
    pub const fn palette(self) -> TilePalette {
        match self {
            Self::Bar => TilePalette::new(
                Color::rgb(0x22, 0xD2, 0xEE),
                Color::rgb(0x98, 0xF4, 0xFF),
                Color::rgb(0x0C, 0x7A, 0x98),
            ),
            Self::Square => TilePalette::new(
                Color::rgb(0xFA, 0xCE, 0x24),
                Color::rgb(0xFF, 0xF0, 0x98),
                Color::rgb(0xAE, 0x7E, 0x0A),
            ),
            Self::Tee => TilePalette::new(
                Color::rgb(0xB4, 0x4E, 0xF6),
                Color::rgb(0xDF, 0xA4, 0xFF),
                Color::rgb(0x6C, 0x20, 0xA8),
            ),
            Self::StepS => TilePalette::new(
                Color::rgb(0x36, 0xD8, 0x62),
                Color::rgb(0x9E, 0xF6, 0xB4),
                Color::rgb(0x16, 0x84, 0x34),
            ),
            Self::StepZ => TilePalette::new(
                Color::rgb(0xF2, 0x44, 0x54),
                Color::rgb(0xFF, 0x9C, 0xA4),
                Color::rgb(0x9E, 0x1A, 0x26),
            ),
            Self::HookJ => TilePalette::new(
                Color::rgb(0x3E, 0x7A, 0xFA),
                Color::rgb(0x9E, 0xC2, 0xFF),
                Color::rgb(0x1A, 0x42, 0xA8),
            ),
            Self::HookL => TilePalette::new(
                Color::rgb(0xFA, 0x86, 0x26),
                Color::rgb(0xFF, 0xC6, 0x88),
                Color::rgb(0xAA, 0x4A, 0x0C),
            ),
        }
    }

    /// Returns the 4 local cell offsets within a 4×4 bounding box for `rotation`.
    #[must_use]
    pub const fn cells(self, rotation: Rotation) -> [CellOffset; 4] {
        match (self, rotation) {
            // Bar (4x4 box)
            (Self::Bar, Rotation::R0) => offsets([(0, 1), (1, 1), (2, 1), (3, 1)]),
            (Self::Bar, Rotation::R90) => offsets([(2, 0), (2, 1), (2, 2), (2, 3)]),
            (Self::Bar, Rotation::R180) => offsets([(0, 2), (1, 2), (2, 2), (3, 2)]),
            (Self::Bar, Rotation::R270) => offsets([(1, 0), (1, 1), (1, 2), (1, 3)]),

            // Square (invariant under rotation)
            (Self::Square, _) => offsets([(1, 0), (2, 0), (1, 1), (2, 1)]),

            // Tee (3x3 box)
            (Self::Tee, Rotation::R0) => offsets([(1, 0), (0, 1), (1, 1), (2, 1)]),
            (Self::Tee, Rotation::R90) => offsets([(1, 0), (1, 1), (2, 1), (1, 2)]),
            (Self::Tee, Rotation::R180) => offsets([(0, 1), (1, 1), (2, 1), (1, 2)]),
            (Self::Tee, Rotation::R270) => offsets([(1, 0), (0, 1), (1, 1), (1, 2)]),

            // StepS (3x3 box)
            (Self::StepS, Rotation::R0) => offsets([(1, 0), (2, 0), (0, 1), (1, 1)]),
            (Self::StepS, Rotation::R90) => offsets([(1, 0), (1, 1), (2, 1), (2, 2)]),
            (Self::StepS, Rotation::R180) => offsets([(1, 1), (2, 1), (0, 2), (1, 2)]),
            (Self::StepS, Rotation::R270) => offsets([(0, 0), (0, 1), (1, 1), (1, 2)]),

            // StepZ (3x3 box)
            (Self::StepZ, Rotation::R0) => offsets([(0, 0), (1, 0), (1, 1), (2, 1)]),
            (Self::StepZ, Rotation::R90) => offsets([(2, 0), (1, 1), (2, 1), (1, 2)]),
            (Self::StepZ, Rotation::R180) => offsets([(0, 1), (1, 1), (1, 2), (2, 2)]),
            (Self::StepZ, Rotation::R270) => offsets([(1, 0), (0, 1), (1, 1), (0, 2)]),

            // HookJ (3x3 box)
            (Self::HookJ, Rotation::R0) => offsets([(0, 0), (0, 1), (1, 1), (2, 1)]),
            (Self::HookJ, Rotation::R90) => offsets([(1, 0), (2, 0), (1, 1), (1, 2)]),
            (Self::HookJ, Rotation::R180) => offsets([(0, 1), (1, 1), (2, 1), (2, 2)]),
            (Self::HookJ, Rotation::R270) => offsets([(1, 0), (1, 1), (0, 2), (1, 2)]),

            // HookL (3x3 box)
            (Self::HookL, Rotation::R0) => offsets([(2, 0), (0, 1), (1, 1), (2, 1)]),
            (Self::HookL, Rotation::R90) => offsets([(1, 0), (1, 1), (1, 2), (2, 2)]),
            (Self::HookL, Rotation::R180) => offsets([(0, 1), (1, 1), (2, 1), (0, 2)]),
            (Self::HookL, Rotation::R270) => offsets([(0, 0), (1, 0), (1, 1), (1, 2)]),
        }
    }
}

/// Immutable 3-color beveled tile shading specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePalette {
    base: Color,
    highlight: Color,
    shadow: Color,
}

impl TilePalette {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(base: Color, highlight: Color, shadow: Color) -> Self {
        Self {
            base,
            highlight,
            shadow,
        }
    }

    /// Primary tile body fill color.
    #[must_use]
    pub const fn base(self) -> Color {
        self.base
    }

    /// Top/left specular bevel color.
    #[must_use]
    pub const fn highlight(self) -> Color {
        self.highlight
    }

    /// Bottom/right shadow bevel color.
    #[must_use]
    pub const fn shadow(self) -> Color {
        self.shadow
    }

    /// Samples one pixel of a 3D beveled `size × size` block with `seam` outer separation.
    #[must_use]
    pub const fn bevel_pixel(self, lx: u32, ly: u32, size: u32, seam: Color) -> Color {
        if lx + 1 == size || ly + 1 == size {
            return seam;
        }
        if lx < 2 || ly < 2 {
            return self.highlight;
        }
        if lx + 3 >= size || ly + 3 >= size {
            return self.shadow;
        }
        if size >= 12 && lx == 3 && ly == 3 {
            return self.highlight;
        }
        self.base
    }
}

/// Quarter-turn orientation of a falling polyomino.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rotation {
    R0,
    R90,
    R180,
    R270,
}

impl Rotation {
    /// Returns the orientation rotated 90 degrees clockwise.
    #[must_use]
    pub const fn cw(self) -> Self {
        match self {
            Self::R0 => Self::R90,
            Self::R90 => Self::R180,
            Self::R180 => Self::R270,
            Self::R270 => Self::R0,
        }
    }

    /// Returns the orientation rotated 90 degrees counter-clockwise.
    #[must_use]
    pub const fn ccw(self) -> Self {
        match self {
            Self::R0 => Self::R270,
            Self::R90 => Self::R0,
            Self::R180 => Self::R90,
            Self::R270 => Self::R180,
        }
    }
}

/// Signed cell offset relative to a piece origin or well coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellOffset {
    col: i8,
    row: i8,
}

impl CellOffset {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(col: i8, row: i8) -> Self {
        Self { col, row }
    }

    /// Column coordinate or delta.
    #[must_use]
    pub const fn col(self) -> i8 {
        self.col
    }

    /// Row coordinate or delta.
    #[must_use]
    pub const fn row(self) -> i8 {
        self.row
    }
}

const fn offsets(raw: [(i8, i8); 4]) -> [CellOffset; 4] {
    [
        CellOffset::new(raw[0].0, raw[0].1),
        CellOffset::new(raw[1].0, raw[1].1),
        CellOffset::new(raw[2].0, raw[2].1),
        CellOffset::new(raw[3].0, raw[3].1),
    ]
}

/// Immutable value object representing the currently falling polyomino in well coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivePiece {
    kind: PieceKind,
    rotation: Rotation,
    col: i8,
    row: i8,
}

impl ActivePiece {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(kind: PieceKind, rotation: Rotation, col: i8, row: i8) -> Self {
        Self {
            kind,
            rotation,
            col,
            row,
        }
    }

    /// Spawns `kind` centered horizontally at the top of a 10-column well.
    #[must_use]
    pub const fn spawn(kind: PieceKind) -> Self {
        let start_row = match kind {
            PieceKind::Bar => -1,
            _ => 0,
        };
        Self::new(kind, Rotation::R0, 3, start_row)
    }

    /// Shape of this active piece.
    #[must_use]
    pub const fn kind(self) -> PieceKind {
        self.kind
    }

    /// Current quarter-turn rotation.
    #[must_use]
    pub const fn rotation(self) -> Rotation {
        self.rotation
    }

    /// Left origin column in well coordinates.
    #[must_use]
    pub const fn col(self) -> i8 {
        self.col
    }

    /// Top origin row in well coordinates.
    #[must_use]
    pub const fn row(self) -> i8 {
        self.row
    }

    /// Returns a copy shifted by `(d_col, d_row)`.
    #[must_use]
    pub const fn shifted(self, d_col: i8, d_row: i8) -> Self {
        Self {
            col: self.col.saturating_add(d_col),
            row: self.row.saturating_add(d_row),
            ..self
        }
    }

    /// Returns a copy rotated to `rotation`.
    #[must_use]
    pub const fn rotated(self, rotation: Rotation) -> Self {
        Self { rotation, ..self }
    }

    /// Returns the 4 occupied well-space cell coordinates for this piece.
    #[must_use]
    pub const fn cells(self) -> [CellOffset; 4] {
        let local = self.kind.cells(self.rotation);
        [
            CellOffset::new(
                self.col.saturating_add(local[0].col()),
                self.row.saturating_add(local[0].row()),
            ),
            CellOffset::new(
                self.col.saturating_add(local[1].col()),
                self.row.saturating_add(local[1].row()),
            ),
            CellOffset::new(
                self.col.saturating_add(local[2].col()),
                self.row.saturating_add(local[2].row()),
            ),
            CellOffset::new(
                self.col.saturating_add(local[3].col()),
                self.row.saturating_add(local[3].row()),
            ),
        ]
    }
}

/// Deterministic zero-heap LCG pseudo-random generator used by [`BagRandomizer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LcgRng {
    state: u32,
}

impl LcgRng {
    const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0xBAD6_E411 } else { seed },
        }
    }

    fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        self.state
    }
}

/// Fair 7-bag piece generator guaranteeing every shape appears once per 7 draws.
#[derive(Clone, Copy, Debug)]
pub struct BagRandomizer {
    rng: LcgRng,
    bag: [PieceKind; PIECE_KIND_COUNT],
    index: usize,
}

impl BagRandomizer {
    /// Code-free primary constructor; lazily shuffles its first 7-bag on the first draw.
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            rng: LcgRng::new(seed),
            bag: PieceKind::ALL,
            index: PIECE_KIND_COUNT,
        }
    }

    /// Draws the next [`PieceKind`], reshuffling a new 7-bag automatically when exhausted.
    pub fn next_piece(&mut self) -> PieceKind {
        if self.index >= PIECE_KIND_COUNT {
            self.refill();
        }
        let kind = self.bag[self.index];
        self.index += 1;
        kind
    }

    fn refill(&mut self) {
        self.bag = PieceKind::ALL;
        // Fisher-Yates shuffle over the 7 shapes.
        let mut i = PIECE_KIND_COUNT - 1;
        while i > 0 {
            let j = (self.rng.next_u32() as usize) % (i + 1);
            self.bag.swap(i, j);
            i -= 1;
        }
        self.index = 0;
    }
}
