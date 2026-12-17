//! ADR-001 hybrid UI model: immutable, zero-heap **declarative UI trees** published by sandboxed
//! apps plus a single capability-gated [`UiNode::MediaSurface`] exception, in Elegant Objects
//! style:
//! - Value objects: [`UiText`], [`UiNode`], [`UiElement`], [`UiTree`] (fixed-capacity pre-order
//!   arena with a stable, versioned binary wire encoding that fits a single frozen 4 KiB page).
//! - Contract [`UiTreeSource`] + [`WireUiTreeSource`] (decodes a frozen page) +
//!   [`FakeUiTreeSource`] (deterministic fake).
//! - Decorators: [`BoundedUiTree`] (max depth / node count / text bytes),
//!   [`CapabilityGatedUiTree`] (rejects `MediaSurface` without a [`SurfaceGrant`]),
//!   [`AuditedUiTree`] + [`RingUiLog`].
//! - Pure deterministic geometry: [`UiLayout`].
//! - Isolated pixel provider contract for granted media regions: [`MediaSurfaceSource`] +
//!   [`FakeMediaSurface`].
//!
//! Apps never receive a framebuffer: the trusted compositor interprets the tree and owns chrome,
//! focus, theming, and the uniform `CapsLock` + `WASD` navigation.

use core::fmt;

use crate::font::{BitmapFont, GLYPH_HEIGHT};
use crate::surface::{Color, Rect};
use crate::theme::TextScale;

/// Supported declarative UI tree wire format version.
pub const UI_TREE_FORMAT_VERSION: u16 = 1;

/// Two-byte magic prefix of an encoded [`UiTree`] page (`"UT"`).
pub const UI_TREE_MAGIC: [u8; 2] = *b"UT";

/// Hard structural capacity of the [`UiTree`] node arena.
pub const MAX_UI_NODES: usize = 32;

/// Maximum UTF-8 byte length of a single [`UiText`].
pub const MAX_UI_TEXT_BYTES: usize = 40;

/// Hard structural nesting limit (root elements live at depth `0`).
pub const MAX_UI_DEPTH: u8 = 4;

/// Maximum number of columns accepted for a [`UiNode::Table`].
pub const MAX_UI_TABLE_COLUMNS: u8 = 8;

/// Encoded header size: magic (2) + version (2) + node count (1).
pub const UI_WIRE_HEADER_BYTES: usize = 5;

/// Fixed encoded bytes per node: tag, depth, `p0: u16`, `p1: u16`, `p2: u32`, text length.
pub const UI_WIRE_NODE_FIXED_BYTES: usize = 11;

/// Worst-case encoded size of a [`UiTree`] (always fits one frozen 4 KiB page).
pub const MAX_UI_WIRE_BYTES: usize =
    UI_WIRE_HEADER_BYTES + MAX_UI_NODES * (UI_WIRE_NODE_FIXED_BYTES + MAX_UI_TEXT_BYTES);

const _: () = assert!(MAX_UI_WIRE_BYTES <= 4096);

/// Default capacity of [`RingUiLog`].
pub const DEFAULT_UI_AUDIT_CAP: usize = 16;

const TAG_HEADING: u8 = 1;
const TAG_TEXT: u8 = 2;
const TAG_ACTION: u8 = 3;
const TAG_INPUT: u8 = 4;
const TAG_PROGRESS: u8 = 5;
const TAG_LIST: u8 = 6;
const TAG_TABLE: u8 = 7;
const TAG_MEDIA: u8 = 8;
const TAG_ACTION_GRID: u8 = 9;
const TAG_STATUS_BAR: u8 = 10;

/// Typed failure produced while building, decoding, bounding, or gating a [`UiTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiFault {
    /// Encoded page ended before the declared content.
    Truncated,
    /// Encoded page did not start with [`UI_TREE_MAGIC`].
    BadMagic,
    /// Encoded page declared a version other than [`UI_TREE_FORMAT_VERSION`].
    UnsupportedVersion(u16),
    /// Unknown node tag in the encoded page.
    UnknownTag(u8),
    /// Encoded page contained bytes after the last declared node.
    TrailingBytes,
    /// Node text was not valid UTF-8.
    InvalidUtf8,
    /// Node text exceeded [`MAX_UI_TEXT_BYTES`].
    TextTooLong { len: usize },
    /// Node payload was out of range or non-canonical.
    InvalidPayload,
    /// Pre-order depth sequence did not describe a valid tree (e.g. child of a leaf).
    MalformedStructure,
    /// Tree exceeded the node limit (hard capacity or [`BoundedUiTree`] budget).
    TooManyNodes { count: usize, limit: usize },
    /// Tree exceeded the nesting limit (hard capacity or [`BoundedUiTree`] budget).
    TooDeep { depth: u8, limit: u8 },
    /// Tree exceeded the [`BoundedUiTree`] total text budget.
    TextBudgetExceeded { bytes: usize, limit: usize },
    /// Tree contained a [`UiNode::MediaSurface`] without a granted capability.
    MediaSurfaceDenied { surface_id: u32 },
    /// Output buffer was too small for [`UiTree::encode_into`].
    BufferTooSmall { required: usize, provided: usize },
    /// The app has not published any tree yet.
    Unavailable,
}

impl UiFault {
    /// Short uppercase label rendered by the trusted compositor inside a rejected card.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Truncated | Self::BadMagic | Self::TrailingBytes => "CORRUPT UI PAGE",
            Self::UnsupportedVersion(_) => "UNSUPPORTED UI VERSION",
            Self::UnknownTag(_) | Self::InvalidPayload | Self::MalformedStructure => {
                "MALFORMED UI TREE"
            }
            Self::InvalidUtf8 | Self::TextTooLong { .. } => "INVALID UI TEXT",
            Self::TooManyNodes { .. } => "TOO MANY UI NODES",
            Self::TooDeep { .. } => "UI TREE TOO DEEP",
            Self::TextBudgetExceeded { .. } => "UI TEXT BUDGET EXCEEDED",
            Self::MediaSurfaceDenied { .. } => "MEDIA SURFACE NOT GRANTED",
            Self::BufferTooSmall { .. } => "UI BUFFER TOO SMALL",
            Self::Unavailable => "NO UI PUBLISHED",
        }
    }
}

impl fmt::Display for UiFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(v) => write!(f, "unsupported ui tree version {v}"),
            Self::UnknownTag(tag) => write!(f, "unknown ui node tag {tag}"),
            Self::TextTooLong { len } => {
                write!(f, "ui text of {len} bytes exceeds {MAX_UI_TEXT_BYTES}")
            }
            Self::TooManyNodes { count, limit } => {
                write!(f, "ui tree has {count} nodes, limit is {limit}")
            }
            Self::TooDeep { depth, limit } => {
                write!(f, "ui tree depth {depth} exceeds limit {limit}")
            }
            Self::TextBudgetExceeded { bytes, limit } => {
                write!(f, "ui tree text of {bytes} bytes exceeds budget {limit}")
            }
            Self::MediaSurfaceDenied { surface_id } => {
                write!(
                    f,
                    "media surface {surface_id} requested without capability grant"
                )
            }
            Self::BufferTooSmall { required, provided } => {
                write!(f, "ui encode needs {required} bytes, got {provided}")
            }
            other => f.write_str(other.label()),
        }
    }
}

/// Immutable fixed-capacity UTF-8 text owned by a [`UiNode`] (never silently truncated).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UiText {
    bytes: [u8; MAX_UI_TEXT_BYTES],
    len: u8,
}

impl UiText {
    /// Empty text.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            bytes: [0; MAX_UI_TEXT_BYTES],
            len: 0,
        }
    }

    /// Copies `text`, rejecting anything longer than [`MAX_UI_TEXT_BYTES`].
    pub fn parse(text: &str) -> Result<Self, UiFault> {
        Self::from_utf8(text.as_bytes())
    }

    fn from_utf8(raw: &[u8]) -> Result<Self, UiFault> {
        if raw.len() > MAX_UI_TEXT_BYTES {
            return Err(UiFault::TextTooLong { len: raw.len() });
        }
        core::str::from_utf8(raw).map_err(|_| UiFault::InvalidUtf8)?;
        let mut out = Self::empty();
        out.bytes[..raw.len()].copy_from_slice(raw);
        // Bounded by MAX_UI_TEXT_BYTES (< 256) above.
        out.len = raw.len() as u8;
        Ok(out)
    }

    /// Borrowed UTF-8 text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    /// Raw UTF-8 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// Byte length.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for UiText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

/// Semantic, app-agnostic UI node. Apps describe *what* to show; the compositor decides *how*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiNode {
    /// Prominent section heading.
    Heading(UiText),
    /// Body text (also used for list items and table cells).
    Text(UiText),
    /// Triggerable action routed back to the app as `action` (never as raw key scancodes).
    Action { label: UiText, action: u16 },
    /// Single-line text input identified by `field`.
    Input { placeholder: UiText, field: u16 },
    /// Structured progress indicator (`done <= total`, `total > 0`).
    Progress { done: u16, total: u16 },
    /// Container whose children render as a bulleted list (`label` may be empty).
    List(UiText),
    /// Container whose [`UiNode::Text`] children fill a row-major grid of `columns`.
    Table { columns: u8 },
    /// Container whose [`UiNode::Action`] children render as tactile, spaced buttons in `columns`.
    ActionGrid { columns: u8 },
    /// Capability-gated isolated pixel region (`width × height` hint in pixels).
    MediaSurface {
        surface_id: u32,
        width: u16,
        height: u16,
    },
    /// Bottom-pinned app status/chrome footer line visually separated from document content.
    StatusBar(UiText),
}

impl UiNode {
    /// Secondary constructor for [`UiNode::Heading`].
    pub fn heading(text: &str) -> Result<Self, UiFault> {
        Ok(Self::Heading(UiText::parse(text)?))
    }

    /// Secondary constructor for [`UiNode::Text`].
    pub fn text(text: &str) -> Result<Self, UiFault> {
        Ok(Self::Text(UiText::parse(text)?))
    }

    /// Secondary constructor for [`UiNode::Action`].
    pub fn action(label: &str, action: u16) -> Result<Self, UiFault> {
        Ok(Self::Action {
            label: UiText::parse(label)?,
            action,
        })
    }

    /// Secondary constructor for [`UiNode::Input`].
    pub fn input(placeholder: &str, field: u16) -> Result<Self, UiFault> {
        Ok(Self::Input {
            placeholder: UiText::parse(placeholder)?,
            field,
        })
    }

    /// Secondary constructor for [`UiNode::List`].
    pub fn list(label: &str) -> Result<Self, UiFault> {
        Ok(Self::List(UiText::parse(label)?))
    }

    /// Secondary constructor for [`UiNode::StatusBar`].
    pub fn status_bar(text: &str) -> Result<Self, UiFault> {
        Ok(Self::StatusBar(UiText::parse(text)?))
    }

    /// Whether this node may own children.
    #[must_use]
    pub const fn is_container(&self) -> bool {
        matches!(
            self,
            Self::List(_) | Self::Table { .. } | Self::ActionGrid { .. }
        )
    }

    /// Text carried by this node (empty for text-less nodes).
    #[must_use]
    pub fn text_str(&self) -> &str {
        match self {
            Self::Heading(t) | Self::Text(t) | Self::List(t) | Self::StatusBar(t) => t.as_str(),
            Self::Action { label, .. } => label.as_str(),
            Self::Input { placeholder, .. } => placeholder.as_str(),
            Self::Progress { .. }
            | Self::Table { .. }
            | Self::ActionGrid { .. }
            | Self::MediaSurface { .. } => "",
        }
    }

    const fn tag(&self) -> u8 {
        match self {
            Self::Heading(_) => TAG_HEADING,
            Self::Text(_) => TAG_TEXT,
            Self::Action { .. } => TAG_ACTION,
            Self::Input { .. } => TAG_INPUT,
            Self::Progress { .. } => TAG_PROGRESS,
            Self::List(_) => TAG_LIST,
            Self::Table { .. } => TAG_TABLE,
            Self::ActionGrid { .. } => TAG_ACTION_GRID,
            Self::MediaSurface { .. } => TAG_MEDIA,
            Self::StatusBar(_) => TAG_STATUS_BAR,
        }
    }

    const fn payload(&self) -> (u16, u16, u32) {
        match *self {
            Self::Action { action, .. } => (action, 0, 0),
            Self::Input { field, .. } => (field, 0, 0),
            Self::Progress { done, total } => (done, total, 0),
            Self::Table { columns } | Self::ActionGrid { columns } => (columns as u16, 0, 0),
            Self::MediaSurface {
                surface_id,
                width,
                height,
            } => (width, height, surface_id),
            Self::Heading(_) | Self::Text(_) | Self::List(_) | Self::StatusBar(_) => (0, 0, 0),
        }
    }

    fn validate(&self) -> Result<(), UiFault> {
        let valid = match *self {
            Self::Progress { done, total } => total > 0 && done <= total,
            Self::Table { columns } | Self::ActionGrid { columns } => {
                columns > 0 && columns <= MAX_UI_TABLE_COLUMNS
            }
            Self::MediaSurface { width, height, .. } => width > 0 && height > 0,
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(UiFault::InvalidPayload)
        }
    }

    fn decode(tag: u8, p0: u16, p1: u16, p2: u32, text: UiText) -> Result<Self, UiFault> {
        let textless = text.is_empty();
        let node = match tag {
            TAG_HEADING if p0 == 0 && p1 == 0 && p2 == 0 => Self::Heading(text),
            TAG_TEXT if p0 == 0 && p1 == 0 && p2 == 0 => Self::Text(text),
            TAG_LIST if p0 == 0 && p1 == 0 && p2 == 0 => Self::List(text),
            TAG_ACTION if p1 == 0 && p2 == 0 => Self::Action {
                label: text,
                action: p0,
            },
            TAG_INPUT if p1 == 0 && p2 == 0 => Self::Input {
                placeholder: text,
                field: p0,
            },
            TAG_PROGRESS if p2 == 0 && textless => Self::Progress {
                done: p0,
                total: p1,
            },
            TAG_TABLE if p0 <= u16::from(u8::MAX) && p1 == 0 && p2 == 0 && textless => {
                Self::Table { columns: p0 as u8 }
            }
            TAG_ACTION_GRID if p0 <= u16::from(u8::MAX) && p1 == 0 && p2 == 0 && textless => {
                Self::ActionGrid { columns: p0 as u8 }
            }
            TAG_MEDIA if textless => Self::MediaSurface {
                surface_id: p2,
                width: p0,
                height: p1,
            },
            TAG_STATUS_BAR if p0 == 0 && p1 == 0 && p2 == 0 => Self::StatusBar(text),
            TAG_HEADING..=TAG_STATUS_BAR => return Err(UiFault::InvalidPayload),
            unknown => return Err(UiFault::UnknownTag(unknown)),
        };
        node.validate()?;
        Ok(node)
    }
}

/// One positioned arena entry: a [`UiNode`] at its pre-order nesting `depth`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiElement {
    node: UiNode,
    depth: u8,
}

impl UiElement {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(node: UiNode, depth: u8) -> Self {
        Self { node, depth }
    }

    /// Semantic node.
    #[must_use]
    pub const fn node(&self) -> UiNode {
        self.node
    }

    /// Pre-order nesting depth (`0` = root level).
    #[must_use]
    pub const fn depth(&self) -> u8 {
        self.depth
    }
}

/// Immutable, zero-heap declarative UI tree stored as a validated pre-order arena.
///
/// Every value is structurally valid by construction: each element is either a root
/// (`depth == 0`) or a child of the nearest preceding container one level up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiTree {
    elements: [Option<UiElement>; MAX_UI_NODES],
    len: usize,
}

impl UiTree {
    /// Empty tree.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            elements: [None; MAX_UI_NODES],
            len: 0,
        }
    }

    /// Returns a new tree with `node` appended at `depth` (pre-order), validating structure.
    pub fn with(self, depth: u8, node: UiNode) -> Result<Self, UiFault> {
        if self.len >= MAX_UI_NODES {
            return Err(UiFault::TooManyNodes {
                count: self.len + 1,
                limit: MAX_UI_NODES,
            });
        }
        if depth > MAX_UI_DEPTH {
            return Err(UiFault::TooDeep {
                depth,
                limit: MAX_UI_DEPTH,
            });
        }
        node.validate()?;
        if depth > 0 {
            let parent = self
                .container_at_tail(depth - 1)
                .ok_or(UiFault::MalformedStructure)?;
            if matches!(parent, UiNode::Table { .. }) && !matches!(node, UiNode::Text(_)) {
                return Err(UiFault::MalformedStructure);
            }
            if matches!(parent, UiNode::ActionGrid { .. }) && !matches!(node, UiNode::Action { .. })
            {
                return Err(UiFault::MalformedStructure);
            }
        }
        let mut next = self;
        next.elements[next.len] = Some(UiElement::new(node, depth));
        next.len += 1;
        Ok(next)
    }

    /// Nearest open container at `depth` reachable from the tail without closing it.
    fn container_at_tail(&self, depth: u8) -> Option<UiNode> {
        for element in self.elements[..self.len].iter().rev().flatten() {
            if element.depth < depth {
                return None;
            }
            if element.depth == depth {
                return element.node.is_container().then_some(element.node);
            }
        }
        None
    }

    /// Number of elements.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no element was published.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Element at `index` in pre-order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<UiElement> {
        self.elements[..self.len].get(index).copied().flatten()
    }

    /// Iterates over all elements in pre-order.
    pub fn elements(&self) -> impl Iterator<Item = UiElement> + '_ {
        self.elements[..self.len].iter().flatten().copied()
    }

    /// Index of the parent container of the element at `index`.
    #[must_use]
    pub fn parent_of(&self, index: usize) -> Option<usize> {
        let depth = self.get(index)?.depth;
        if depth == 0 {
            return None;
        }
        (0..index)
            .rev()
            .find(|&i| self.get(i).is_some_and(|e| e.depth == depth - 1))
    }

    /// Deepest nesting level used (`0` for flat or empty trees).
    #[must_use]
    pub fn max_depth(&self) -> u8 {
        self.elements().map(|e| e.depth).max().unwrap_or(0)
    }

    /// Total UTF-8 text bytes across all nodes.
    #[must_use]
    pub fn text_bytes(&self) -> usize {
        self.elements().map(|e| e.node.text_str().len()).sum()
    }

    /// First requested media surface id, if any.
    #[must_use]
    pub fn first_media_surface(&self) -> Option<u32> {
        self.elements().find_map(|e| match e.node {
            UiNode::MediaSurface { surface_id, .. } => Some(surface_id),
            _ => None,
        })
    }

    /// Number of [`UiNode::MediaSurface`] elements.
    #[must_use]
    pub fn media_count(&self) -> usize {
        self.elements()
            .filter(|e| matches!(e.node, UiNode::MediaSurface { .. }))
            .count()
    }

    /// Exact encoded size in bytes.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        UI_WIRE_HEADER_BYTES
            + self
                .elements()
                .map(|e| UI_WIRE_NODE_FIXED_BYTES + e.node.text_str().len())
                .sum::<usize>()
    }

    /// Encodes this tree (little-endian, versioned) into `out`, returning the bytes written.
    pub fn encode_into(&self, out: &mut [u8]) -> Result<usize, UiFault> {
        let required = self.encoded_len();
        if out.len() < required {
            return Err(UiFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }
        out[..2].copy_from_slice(&UI_TREE_MAGIC);
        out[2..4].copy_from_slice(&UI_TREE_FORMAT_VERSION.to_le_bytes());
        // Bounded by MAX_UI_NODES (< 256).
        out[4] = self.len as u8;
        let mut at = UI_WIRE_HEADER_BYTES;
        for element in self.elements() {
            let (p0, p1, p2) = element.node.payload();
            let text = element.node.text_str().as_bytes();
            out[at] = element.node.tag();
            out[at + 1] = element.depth;
            out[at + 2..at + 4].copy_from_slice(&p0.to_le_bytes());
            out[at + 4..at + 6].copy_from_slice(&p1.to_le_bytes());
            out[at + 6..at + 10].copy_from_slice(&p2.to_le_bytes());
            // Bounded by MAX_UI_TEXT_BYTES (< 256).
            out[at + 10] = text.len() as u8;
            at += UI_WIRE_NODE_FIXED_BYTES;
            out[at..at + text.len()].copy_from_slice(text);
            at += text.len();
        }
        Ok(at)
    }

    /// Strictly decodes and validates an encoded tree (rejects trailing bytes).
    pub fn decode(page: &[u8]) -> Result<Self, UiFault> {
        let header = page.get(..UI_WIRE_HEADER_BYTES).ok_or(UiFault::Truncated)?;
        if header[..2] != UI_TREE_MAGIC {
            return Err(UiFault::BadMagic);
        }
        let version = u16::from_le_bytes([header[2], header[3]]);
        if version != UI_TREE_FORMAT_VERSION {
            return Err(UiFault::UnsupportedVersion(version));
        }
        let count = usize::from(header[4]);
        if count > MAX_UI_NODES {
            return Err(UiFault::TooManyNodes {
                count,
                limit: MAX_UI_NODES,
            });
        }
        let mut tree = Self::empty();
        let mut at = UI_WIRE_HEADER_BYTES;
        for _ in 0..count {
            let fixed = page
                .get(at..at + UI_WIRE_NODE_FIXED_BYTES)
                .ok_or(UiFault::Truncated)?;
            let p0 = u16::from_le_bytes([fixed[2], fixed[3]]);
            let p1 = u16::from_le_bytes([fixed[4], fixed[5]]);
            let p2 = u32::from_le_bytes([fixed[6], fixed[7], fixed[8], fixed[9]]);
            let text_len = usize::from(fixed[10]);
            at += UI_WIRE_NODE_FIXED_BYTES;
            let raw_text = page.get(at..at + text_len).ok_or(UiFault::Truncated)?;
            at += text_len;
            let node = UiNode::decode(fixed[0], p0, p1, p2, UiText::from_utf8(raw_text)?)?;
            tree = tree.with(fixed[1], node)?;
        }
        if at != page.len() {
            return Err(UiFault::TrailingBytes);
        }
        Ok(tree)
    }
}

impl Default for UiTree {
    fn default() -> Self {
        Self::empty()
    }
}

/// Polymorphic contract yielding the app's current, validated [`UiTree`].
pub trait UiTreeSource {
    /// Pulls the current tree (or the reason it must not be rendered).
    fn ui_tree(&mut self) -> Result<UiTree, UiFault>;
}

impl<S: UiTreeSource + ?Sized> UiTreeSource for &mut S {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        (**self).ui_tree()
    }
}

/// [`UiTreeSource`] decoding a frozen, read-only page handed over by the app
/// (`1 Writer XOR N Readers`, zero-copy).
#[derive(Clone, Copy, Debug)]
pub struct WireUiTreeSource<'a> {
    page: &'a [u8],
}

impl<'a> WireUiTreeSource<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(page: &'a [u8]) -> Self {
        Self { page }
    }
}

impl UiTreeSource for WireUiTreeSource<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        UiTree::decode(self.page)
    }
}

/// Immutable, encoded [`UiTree`] page: the app side writes once via [`FrozenUiPage::freeze`],
/// afterwards only read-only [`WireUiTreeSource`] readers exist (`1 Writer XOR N Readers`).
#[derive(Clone, Copy)]
pub struct FrozenUiPage {
    bytes: [u8; MAX_UI_WIRE_BYTES],
    len: usize,
}

impl FrozenUiPage {
    /// Pulls the app's tree from `writer` and freezes its wire encoding.
    pub fn freeze<S: UiTreeSource>(mut writer: S) -> Result<Self, UiFault> {
        let tree = writer.ui_tree()?;
        let mut bytes = [0u8; MAX_UI_WIRE_BYTES];
        let len = tree.encode_into(&mut bytes)?;
        Ok(Self { bytes, len })
    }

    /// Encoded read-only bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// Read-only compositor-side [`UiTreeSource`] over this page.
    #[must_use]
    pub fn reader(&self) -> WireUiTreeSource<'_> {
        WireUiTreeSource::new(self.as_bytes())
    }
}

impl fmt::Debug for FrozenUiPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrozenUiPage")
            .field("len", &self.len)
            .finish()
    }
}

/// [`UiTreeSource`] decorator enforcing the zero-copy page hand-off: the origin's tree is
/// frozen into a [`FrozenUiPage`] and strictly re-decoded, so the compositor only ever sees what
/// survives the versioned wire format.
#[derive(Clone, Copy, Debug)]
pub struct FrozenUiTree<S> {
    origin: S,
}

impl<S> FrozenUiTree<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }
}

impl<S: UiTreeSource> UiTreeSource for FrozenUiTree<S> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        FrozenUiPage::freeze(&mut self.origin)?.reader().ui_tree()
    }
}

/// [`UiTreeSource`] decorator prepending a root [`UiNode::Heading`] to the origin's tree.
#[derive(Clone, Copy, Debug)]
pub struct HeadedUiTree<S> {
    origin: S,
    title: UiText,
}

impl<S> HeadedUiTree<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, title: UiText) -> Self {
        Self { origin, title }
    }
}

impl<S: UiTreeSource> UiTreeSource for HeadedUiTree<S> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        self.origin.ui_tree()?.elements().try_fold(
            UiTree::empty().with(0, UiNode::Heading(self.title))?,
            |tree, element| tree.with(element.depth(), element.node()),
        )
    }
}

/// Deterministic [`UiTreeSource`] fake counting pulls.
#[derive(Clone, Copy, Debug)]
pub struct FakeUiTreeSource {
    outcome: Result<UiTree, UiFault>,
    pulls: u32,
}

impl FakeUiTreeSource {
    /// Fake always yielding `tree`.
    #[must_use]
    pub const fn new(tree: UiTree) -> Self {
        Self {
            outcome: Ok(tree),
            pulls: 0,
        }
    }

    /// Fake always failing with `fault`.
    #[must_use]
    pub const fn failing(fault: UiFault) -> Self {
        Self {
            outcome: Err(fault),
            pulls: 0,
        }
    }

    /// Number of pulls served.
    #[must_use]
    pub const fn pulls(&self) -> u32 {
        self.pulls
    }
}

impl UiTreeSource for FakeUiTreeSource {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        self.pulls = self.pulls.saturating_add(1);
        self.outcome
    }
}

/// Immutable compositor budget enforced by [`BoundedUiTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiLimits {
    max_nodes: usize,
    max_depth: u8,
    max_text_bytes: usize,
}

impl UiLimits {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(max_nodes: usize, max_depth: u8, max_text_bytes: usize) -> Self {
        Self {
            max_nodes,
            max_depth,
            max_text_bytes,
        }
    }

    /// Default per-card compositor budget (32 nodes, depth 3, 512 text bytes — always <= 4 KiB).
    #[must_use]
    pub const fn compositor_default() -> Self {
        Self::new(MAX_UI_NODES, 3, 512)
    }

    /// Maximum element count.
    #[must_use]
    pub const fn max_nodes(&self) -> usize {
        self.max_nodes
    }

    /// Maximum nesting depth.
    #[must_use]
    pub const fn max_depth(&self) -> u8 {
        self.max_depth
    }

    /// Maximum total text bytes.
    #[must_use]
    pub const fn max_text_bytes(&self) -> usize {
        self.max_text_bytes
    }
}

impl Default for UiLimits {
    fn default() -> Self {
        Self::compositor_default()
    }
}

/// [`UiTreeSource`] decorator rejecting trees exceeding a [`UiLimits`] budget.
#[derive(Clone, Copy, Debug)]
pub struct BoundedUiTree<S> {
    origin: S,
    limits: UiLimits,
}

impl<S> BoundedUiTree<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, limits: UiLimits) -> Self {
        Self { origin, limits }
    }

    /// Borrows the wrapped source.
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }
}

impl<S: UiTreeSource> UiTreeSource for BoundedUiTree<S> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let tree = self.origin.ui_tree()?;
        if tree.len() > self.limits.max_nodes {
            return Err(UiFault::TooManyNodes {
                count: tree.len(),
                limit: self.limits.max_nodes,
            });
        }
        if tree.max_depth() > self.limits.max_depth {
            return Err(UiFault::TooDeep {
                depth: tree.max_depth(),
                limit: self.limits.max_depth,
            });
        }
        if tree.text_bytes() > self.limits.max_text_bytes {
            return Err(UiFault::TextBudgetExceeded {
                bytes: tree.text_bytes(),
                limit: self.limits.max_text_bytes,
            });
        }
        Ok(tree)
    }
}

/// UI surface capability granted to an app by the loader (`ui=declarative|media`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceGrant {
    /// Declarative nodes only (default).
    DeclarativeOnly,
    /// Declarative nodes plus isolated [`UiNode::MediaSurface`] regions.
    Media,
}

impl SurfaceGrant {
    /// Whether [`UiNode::MediaSurface`] is allowed.
    #[must_use]
    pub const fn allows_media(self) -> bool {
        matches!(self, Self::Media)
    }
}

/// [`UiTreeSource`] decorator rejecting any [`UiNode::MediaSurface`] without a
/// [`SurfaceGrant::Media`] capability.
#[derive(Clone, Copy, Debug)]
pub struct CapabilityGatedUiTree<S> {
    origin: S,
    grant: SurfaceGrant,
}

impl<S> CapabilityGatedUiTree<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, grant: SurfaceGrant) -> Self {
        Self { origin, grant }
    }

    /// Borrows the wrapped source.
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }
}

impl<S: UiTreeSource> UiTreeSource for CapabilityGatedUiTree<S> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let tree = self.origin.ui_tree()?;
        if !self.grant.allows_media() {
            if let Some(surface_id) = tree.first_media_surface() {
                return Err(UiFault::MediaSurfaceDenied { surface_id });
            }
        }
        Ok(tree)
    }
}

/// Immutable audit record emitted by [`AuditedUiTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAuditEvent {
    /// A tree passed all decorators.
    Accepted { nodes: usize, media: usize },
    /// A tree was rejected.
    Rejected { fault: UiFault },
}

/// Sink contract receiving [`UiAuditEvent`]s.
pub trait UiAuditSink {
    /// Appends one event.
    fn record(&mut self, event: UiAuditEvent);
}

impl<K: UiAuditSink + ?Sized> UiAuditSink for &mut K {
    fn record(&mut self, event: UiAuditEvent) {
        (**self).record(event);
    }
}

/// Zero-heap ring buffer implementing [`UiAuditSink`].
#[derive(Clone, Copy, Debug)]
pub struct RingUiLog<const N: usize = DEFAULT_UI_AUDIT_CAP> {
    entries: [Option<UiAuditEvent>; N],
    head: usize,
    len: usize,
    total: u64,
}

impl<const N: usize> RingUiLog<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            head: 0,
            len: 0,
            total: 0,
        }
    }

    /// Retained events (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Total events ever recorded.
    #[must_use]
    pub const fn total_recorded(&self) -> u64 {
        self.total
    }

    /// Reads the `index`-th retained event in FIFO order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<UiAuditEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        self.entries[(start + index) % N]
    }
}

impl<const N: usize> Default for RingUiLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> UiAuditSink for RingUiLog<N> {
    fn record(&mut self, event: UiAuditEvent) {
        self.total = self.total.wrapping_add(1);
        if N == 0 {
            return;
        }
        self.entries[self.head] = Some(event);
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }
}

/// [`UiTreeSource`] decorator recording every accepted or rejected pull.
#[derive(Clone, Copy, Debug)]
pub struct AuditedUiTree<S, K> {
    origin: S,
    sink: K,
}

impl<S, K> AuditedUiTree<S, K> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, sink: K) -> Self {
        Self { origin, sink }
    }

    /// Borrows the wrapped source.
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &K {
        &self.sink
    }
}

impl<S: UiTreeSource, K: UiAuditSink> UiTreeSource for AuditedUiTree<S, K> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let outcome = self.origin.ui_tree();
        self.sink.record(match outcome {
            Ok(tree) => UiAuditEvent::Accepted {
                nodes: tree.len(),
                media: tree.media_count(),
            },
            Err(fault) => UiAuditEvent::Rejected { fault },
        });
        outcome
    }
}

/// Isolated pixel provider for granted [`UiNode::MediaSurface`] regions (e.g. a `DmaBuf`).
///
/// Coordinates are local to the surface; the compositor alone decides where (and whether)
/// those pixels land on screen.
pub trait MediaSurfaceSource {
    /// Samples surface `surface_id` at local `(x, y)`.
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color;
}

/// Deterministic checkerboard [`MediaSurfaceSource`] fake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FakeMediaSurface {
    even: Color,
    odd: Color,
    cell: u32,
}

impl FakeMediaSurface {
    /// Code-free primary constructor (`cell` pixels per checker square).
    #[must_use]
    pub const fn new(even: Color, odd: Color, cell: u32) -> Self {
        Self { even, odd, cell }
    }

    /// Secondary constructor for a uniformly colored surface.
    #[must_use]
    pub const fn solid(color: Color) -> Self {
        Self::new(color, color, 1)
    }
}

impl MediaSurfaceSource for FakeMediaSurface {
    fn sample(&self, _surface_id: u32, x: u32, y: u32) -> Color {
        let cell = self.cell.max(1);
        if ((x / cell) + (y / cell)).is_multiple_of(2) {
            self.even
        } else {
            self.odd
        }
    }
}

/// Inner padding of the card body around the laid-out tree.
pub const UI_BODY_PADDING: u32 = 12;
/// Vertical gap between stacked elements.
pub const UI_ROW_GAP: u32 = 6;
/// Horizontal indentation per nesting level (lists).
pub const UI_INDENT: u32 = 12;
/// Height of one table row.
pub const UI_TABLE_ROW_HEIGHT: u32 = 16;
/// Gap in pixels between tactile buttons inside a [`UiNode::ActionGrid`].
pub const UI_KEY_GAP: u32 = 6;
/// Base height of a tactile button inside a [`UiNode::ActionGrid`].
pub const UI_KEY_HEIGHT: u32 = 28;
/// Maximum width of a tactile [`UiNode::ActionGrid`] so buttons stay compact instead of stretching.
pub const UI_ACTION_GRID_MAX_WIDTH: u32 = 264;
/// Minimum card body width at which [`ResponsiveSplitLayout`] switches from narrow stack to 2-column split.
pub const UI_RESPONSIVE_SPLIT_MIN_WIDTH: u32 = 440;
/// Horizontal gap between left primary pane and right secondary pane in [`ResponsiveSplitLayout`].
pub const UI_SPLIT_COLUMN_GAP: u32 = 20;

/// Small polymorphic layout contract computing per-element rectangles for a [`UiTree`].
pub trait UiGeometry {
    /// Computes deterministic, clipped per-element rectangles.
    #[must_use]
    fn rects(&self) -> UiRects;
}

#[derive(Clone, Copy)]
struct OpenContainer {
    index: usize,
    columns: u32,
    children: u32,
    top: u32,
    x: u32,
    width: u32,
    gap: u32,
    row_height: u32,
}

/// Pure deterministic geometry of a [`UiTree`] inside a card body.
#[derive(Clone, Copy, Debug)]
pub struct UiLayout<'a> {
    tree: &'a UiTree,
    body: Rect,
    text_scale: TextScale,
}

impl<'a> UiLayout<'a> {
    /// Code-free primary constructor specifying the semantic [`TextScale`].
    #[must_use]
    pub const fn with_scale(tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self {
            tree,
            body,
            text_scale,
        }
    }

    /// Secondary constructor defaulting to [`TextScale::Standard`].
    #[must_use]
    pub const fn new(tree: &'a UiTree, body: Rect) -> Self {
        Self::with_scale(tree, body, TextScale::Standard)
    }

    /// Arranges the tree top-to-bottom, one [`Rect`] per element, always clipped to the body.
    #[must_use]
    pub fn rects(&self) -> UiRects {
        let (tree, body) = (self.tree, self.body);
        let scale = self.text_scale.glyph_scale();
        let table_row_h = GLYPH_HEIGHT
            .saturating_mul(scale)
            .saturating_add(UI_TABLE_ROW_HEIGHT.saturating_sub(GLYPH_HEIGHT));
        let key_row_h = GLYPH_HEIGHT
            .saturating_mul(scale)
            .saturating_add(UI_KEY_HEIGHT.saturating_sub(GLYPH_HEIGHT));
        let mut rects = [Rect::new(0, 0, 0, 0); MAX_UI_NODES];
        let mut stack: [Option<OpenContainer>; MAX_UI_DEPTH as usize + 1] =
            [None; MAX_UI_DEPTH as usize + 1];
        let mut depth_open = 0usize;
        let left = body.x().saturating_add(UI_BODY_PADDING);
        let full_w = body.width().saturating_sub(UI_BODY_PADDING * 2);
        let bottom = body.bottom().saturating_sub(UI_BODY_PADDING);
        let mut cursor = body.y().saturating_add(UI_BODY_PADDING);
        let font = BitmapFont::new();

        for (i, element) in tree.elements().enumerate() {
            let depth = usize::from(element.depth());
            while depth_open > depth {
                depth_open -= 1;
                if let Some(open) = stack[depth_open].take() {
                    cursor = close_container(&mut rects, open, cursor);
                }
            }

            if let Some(parent) = depth.checked_sub(1).and_then(|d| stack[d].as_mut()) {
                if parent.columns > 0 {
                    let total_gaps = parent.gap.saturating_mul(parent.columns.saturating_sub(1));
                    let avail_w = parent.width.saturating_sub(total_gaps);
                    if let (Some(cell_w), Some(row), Some(col)) = (
                        avail_w.checked_div(parent.columns),
                        parent.children.checked_div(parent.columns),
                        parent.children.checked_rem(parent.columns),
                    ) {
                        let stride_x = cell_w.saturating_add(parent.gap);
                        let stride_y = parent.row_height.saturating_add(parent.gap);
                        rects[i] = Rect::new(
                            parent.x.saturating_add(col * stride_x),
                            parent.top.saturating_add(row * stride_y),
                            cell_w,
                            parent.row_height,
                        )
                        .intersect(body);
                        parent.children += 1;
                        continue;
                    }
                }
                parent.children += 1;
            }

            let indent = UI_INDENT.saturating_mul(u32::from(element.depth()));
            let x = left.saturating_add(indent);
            let width = full_w.saturating_sub(indent);
            let node = element.node();
            if matches!(node, UiNode::StatusBar(_)) {
                depth_open = depth;
                continue;
            }
            let (w, h) = match node {
                UiNode::Heading(_) => (
                    width,
                    GLYPH_HEIGHT
                        .saturating_mul(self.text_scale.heading_scale())
                        .saturating_add(6),
                ),
                UiNode::Text(_) => (width, GLYPH_HEIGHT.saturating_mul(scale).saturating_add(4)),
                UiNode::Action { label, .. } => (
                    (font.measure_width(label.as_str(), scale) + 16).min(width),
                    GLYPH_HEIGHT.saturating_mul(scale).saturating_add(13),
                ),
                UiNode::Input { .. } => {
                    (width, GLYPH_HEIGHT.saturating_mul(scale).saturating_add(15))
                }
                UiNode::Progress { .. } => (width, 12),
                UiNode::List(label) => (
                    width,
                    if label.is_empty() {
                        0
                    } else {
                        GLYPH_HEIGHT.saturating_mul(scale).saturating_add(4)
                    },
                ),
                UiNode::Table { .. } => (width, 0),
                UiNode::ActionGrid { .. } => (width.min(UI_ACTION_GRID_MAX_WIDTH), 0),
                UiNode::MediaSurface {
                    width: mw,
                    height: mh,
                    ..
                } => (
                    u32::from(mw).min(width),
                    u32::from(mh).min(bottom.saturating_sub(cursor)),
                ),
                UiNode::StatusBar(_) => (0, 0),
            };
            rects[i] = Rect::new(x, cursor, w, h).intersect(body);

            match node {
                UiNode::List(_) | UiNode::Table { .. } | UiNode::ActionGrid { .. } => {
                    let (columns, gap, row_height, container_w) = match node {
                        UiNode::Table { columns } => (u32::from(columns), 0, table_row_h, width),
                        UiNode::ActionGrid { columns } => (
                            u32::from(columns),
                            UI_KEY_GAP,
                            key_row_h,
                            width.min(UI_ACTION_GRID_MAX_WIDTH),
                        ),
                        _ => (0, 0, table_row_h, width),
                    };
                    let top = cursor;
                    if h > 0 {
                        cursor = cursor.saturating_add(h + UI_ROW_GAP / 2);
                    }
                    stack[depth] = Some(OpenContainer {
                        index: i,
                        columns,
                        children: 0,
                        top: if columns > 0 { cursor } else { top },
                        x,
                        width: container_w,
                        gap,
                        row_height,
                    });
                    depth_open = depth + 1;
                }
                _ => {
                    cursor = cursor.saturating_add(h + UI_ROW_GAP);
                    depth_open = depth;
                }
            }
        }
        while depth_open > 0 {
            depth_open -= 1;
            if let Some(open) = stack[depth_open].take() {
                cursor = close_container(&mut rects, open, cursor);
            }
        }
        for rect in rects.iter_mut().take(tree.len()) {
            *rect = rect.intersect(body);
        }
        UiRects {
            rects,
            len: tree.len(),
        }
    }
}

impl UiGeometry for UiLayout<'_> {
    fn rects(&self) -> UiRects {
        UiLayout::rects(self)
    }
}

/// [`UiGeometry`] decorator adapting layout between narrow stacked cards (50/50 split) and wide
/// 2-column cards (Single-Focus / Fullscreen) without apps ever inspecting pixel dimensions.
///
/// When `body.width() >= UI_RESPONSIVE_SPLIT_MIN_WIDTH` and the tree contains a root-level
/// [`UiNode::ActionGrid`] followed by a trailing root-level [`UiNode::List`], the primary
/// controls stay compact on the left while the trailing list (e.g. `RECENT`) moves into a
/// dedicated right-hand column.
#[derive(Clone, Copy, Debug)]
pub struct ResponsiveSplitLayout<'a, L> {
    origin: L,
    tree: &'a UiTree,
    body: Rect,
    text_scale: TextScale,
}

impl<'a, L> ResponsiveSplitLayout<'a, L> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: L, tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self {
            origin,
            tree,
            body,
            text_scale,
        }
    }

    /// Finds the split boundary: index of a trailing root `List` when a root `ActionGrid`
    /// precedes it and the card body is wide enough for two columns.
    fn split_list_index(&self) -> Option<usize> {
        if self.body.width() < UI_RESPONSIVE_SPLIT_MIN_WIDTH {
            return None;
        }
        let mut saw_action_grid = false;
        for (i, element) in self.tree.elements().enumerate() {
            if element.depth() == 0 {
                match element.node() {
                    UiNode::ActionGrid { .. } => saw_action_grid = true,
                    UiNode::List(_) if saw_action_grid => return Some(i),
                    _ => {}
                }
            }
        }
        None
    }

    /// Width reserved for the left primary column when split mode is active.
    fn left_column_width(&self) -> u32 {
        let max_left = self
            .body
            .width()
            .saturating_sub(UI_BODY_PADDING * 2 + UI_SPLIT_COLUMN_GAP)
            / 2;
        UI_ACTION_GRID_MAX_WIDTH.min(max_left).max(160)
    }

    /// X-coordinate of the subtle vertical divider when 2-column split mode is active.
    #[must_use]
    pub fn split_divider_x(&self) -> Option<u32> {
        self.split_list_index()?;
        let left_right = self
            .body
            .x()
            .saturating_add(UI_BODY_PADDING)
            .saturating_add(self.left_column_width());
        Some(left_right.saturating_add(UI_SPLIT_COLUMN_GAP / 2))
    }
}

impl<L: UiGeometry> UiGeometry for ResponsiveSplitLayout<'_, L> {
    fn rects(&self) -> UiRects {
        let Some(split_idx) = self.split_list_index() else {
            return self.origin.rects();
        };

        let left_w = self.left_column_width();
        let left_body = Rect::new(
            self.body.x(),
            self.body.y(),
            left_w.saturating_add(UI_BODY_PADDING * 2),
            self.body.height(),
        )
        .intersect(self.body);
        let right_x = self
            .body
            .x()
            .saturating_add(UI_BODY_PADDING)
            .saturating_add(left_w)
            .saturating_add(UI_SPLIT_COLUMN_GAP);
        let right_w = self
            .body
            .right()
            .saturating_sub(right_x)
            .saturating_sub(UI_BODY_PADDING);

        let mut rects = UiLayout::with_scale(self.tree, left_body, self.text_scale).rects();
        let scale = self.text_scale.glyph_scale();
        let row_h = GLYPH_HEIGHT.saturating_mul(scale).saturating_add(4);
        let mut cursor = self.body.y().saturating_add(UI_BODY_PADDING);

        for (i, slot) in rects
            .rects
            .iter_mut()
            .enumerate()
            .take(self.tree.len())
            .skip(split_idx)
        {
            let Some(element) = self.tree.get(i) else {
                continue;
            };
            let indent = UI_INDENT.saturating_mul(u32::from(element.depth()));
            let x = right_x.saturating_add(indent);
            let w = right_w.saturating_sub(indent);
            let h = match element.node() {
                UiNode::List(label) if label.is_empty() => 0,
                UiNode::Action { .. } => GLYPH_HEIGHT.saturating_mul(scale).saturating_add(13),
                _ => row_h,
            };
            *slot = Rect::new(x, cursor, w, h).intersect(self.body);
            if h > 0 {
                cursor = cursor.saturating_add(h + UI_ROW_GAP);
            }
        }
        rects
    }
}

/// [`UiGeometry`] decorator pinning [`UiNode::StatusBar`] elements to a dedicated bottom footer
/// band of `body` and clipping all document content above it so status chrome never blends into
/// document lines.
#[derive(Clone, Copy, Debug)]
pub struct StatusBarLayout<'a, L> {
    origin: L,
    tree: &'a UiTree,
    body: Rect,
    text_scale: TextScale,
}

impl<'a, L> StatusBarLayout<'a, L> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: L, tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self {
            origin,
            tree,
            body,
            text_scale,
        }
    }

    /// Height in pixels of one pinned [`UiNode::StatusBar`] footer row.
    #[must_use]
    const fn row_height(&self) -> u32 {
        GLYPH_HEIGHT
            .saturating_mul(self.text_scale.glyph_scale())
            .saturating_add(8)
    }
}

impl<L: UiGeometry> UiGeometry for StatusBarLayout<'_, L> {
    fn rects(&self) -> UiRects {
        let base = self.origin.rects();
        let count = self
            .tree
            .elements()
            .filter(|e| matches!(e.node(), UiNode::StatusBar(_)))
            .count() as u32;
        if count == 0 {
            return base;
        }

        let row_h = self.row_height();
        let footer_h = count.saturating_mul(row_h).min(self.body.height());
        let footer_top = self.body.bottom().saturating_sub(footer_h);
        let content_clip = Rect::new(
            self.body.x(),
            self.body.y(),
            self.body.width(),
            self.body.height().saturating_sub(footer_h),
        );

        let mut footer_y = footer_top;
        let mut out = base;
        for (i, element) in self.tree.elements().enumerate() {
            if matches!(element.node(), UiNode::StatusBar(_)) {
                let rect = Rect::new(self.body.x(), footer_y, self.body.width(), row_h)
                    .intersect(self.body);
                out = out.with_rect(i, rect);
                footer_y = footer_y.saturating_add(row_h);
            } else if let Some(existing) = out.get(i) {
                out = out.with_rect(i, existing.intersect(content_clip));
            }
        }
        out
    }
}

/// Immutable per-element rectangles produced by [`UiLayout::rects`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiRects {
    rects: [Rect; MAX_UI_NODES],
    len: usize,
}

impl UiRects {
    /// Clipped rectangle of the element at `index`.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<Rect> {
        self.rects[..self.len].get(index).copied()
    }

    /// Number of laid-out elements.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when nothing was laid out.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns a copy with element `index` replaced by `rect` (out-of-bounds indices are ignored).
    #[must_use]
    pub fn with_rect(mut self, index: usize, rect: Rect) -> Self {
        if index < self.len {
            self.rects[index] = rect;
        }
        self
    }
}

fn close_container(rects: &mut [Rect; MAX_UI_NODES], open: OpenContainer, cursor: u32) -> u32 {
    if open.columns > 0 {
        let rows = open.children.div_ceil(open.columns);
        let gaps = open.gap.saturating_mul(rows.saturating_sub(1));
        let height = rows.saturating_mul(open.row_height).saturating_add(gaps);
        rects[open.index] = Rect::new(open.x, open.top, open.width, height);
        open.top.saturating_add(height).saturating_add(UI_ROW_GAP)
    } else {
        rects[open.index] = Rect::new(
            open.x,
            open.top,
            open.width,
            cursor.saturating_sub(open.top),
        );
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget_tree() -> UiTree {
        UiTree::empty()
            .with(0, UiNode::heading("Budget 2026").unwrap())
            .unwrap()
            .with(0, UiNode::text("Monthly expenses").unwrap())
            .unwrap()
            .with(0, UiNode::Table { columns: 2 })
            .unwrap()
            .with(1, UiNode::text("Item").unwrap())
            .unwrap()
            .with(1, UiNode::text("EUR").unwrap())
            .unwrap()
            .with(1, UiNode::text("Rent").unwrap())
            .unwrap()
            .with(1, UiNode::text("950").unwrap())
            .unwrap()
            .with(0, UiNode::list("Next").unwrap())
            .unwrap()
            .with(1, UiNode::text("Export PDF").unwrap())
            .unwrap()
            .with(0, UiNode::Progress { done: 2, total: 4 })
            .unwrap()
            .with(0, UiNode::action("Add Row", 7).unwrap())
            .unwrap()
    }

    fn media_tree() -> UiTree {
        UiTree::empty()
            .with(0, UiNode::heading("Camera").unwrap())
            .unwrap()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 42,
                    width: 64,
                    height: 40,
                },
            )
            .unwrap()
    }

    #[test]
    fn tree_round_trips_through_versioned_wire_encoding() {
        let tree = budget_tree();
        assert_eq!(tree.len(), 11);
        assert_eq!(tree.max_depth(), 1);
        assert_eq!(tree.parent_of(4), Some(2));
        assert_eq!(tree.parent_of(8), Some(7));
        assert_eq!(tree.parent_of(0), None);

        let mut page = [0u8; MAX_UI_WIRE_BYTES];
        let len = tree.encode_into(&mut page).unwrap();
        assert_eq!(len, tree.encoded_len());
        assert_eq!(UiTree::decode(&page[..len]).unwrap(), tree);

        // Strict decoding: trailing bytes, truncation, version, magic, and unknown tags
        assert_eq!(
            UiTree::decode(&page[..len + 1]).unwrap_err(),
            UiFault::TrailingBytes
        );
        assert_eq!(
            UiTree::decode(&page[..len - 1]).unwrap_err(),
            UiFault::Truncated
        );
        let mut bad = page;
        bad[2] = 9;
        assert_eq!(
            UiTree::decode(&bad[..len]).unwrap_err(),
            UiFault::UnsupportedVersion(9)
        );
        let mut bad = page;
        bad[0] = b'X';
        assert_eq!(UiTree::decode(&bad[..len]).unwrap_err(), UiFault::BadMagic);
        let mut bad = page;
        bad[UI_WIRE_HEADER_BYTES] = 0xEE;
        assert_eq!(
            UiTree::decode(&bad[..len]).unwrap_err(),
            UiFault::UnknownTag(0xEE)
        );
        assert_eq!(
            tree.encode_into(&mut [0u8; 8]).unwrap_err(),
            UiFault::BufferTooSmall {
                required: len,
                provided: 8
            }
        );
    }

    #[test]
    fn construction_rejects_invalid_structure_and_payloads() {
        let leaf = UiTree::empty()
            .with(0, UiNode::text("leaf").unwrap())
            .unwrap();
        assert_eq!(
            leaf.with(1, UiNode::text("child").unwrap()).unwrap_err(),
            UiFault::MalformedStructure
        );
        assert_eq!(
            UiTree::empty()
                .with(1, UiNode::text("orphan").unwrap())
                .unwrap_err(),
            UiFault::MalformedStructure
        );
        let table = UiTree::empty()
            .with(0, UiNode::Table { columns: 2 })
            .unwrap();
        assert_eq!(
            table.with(1, UiNode::action("x", 1).unwrap()).unwrap_err(),
            UiFault::MalformedStructure
        );
        assert_eq!(
            UiTree::empty()
                .with(0, UiNode::Progress { done: 5, total: 4 })
                .unwrap_err(),
            UiFault::InvalidPayload
        );
        assert_eq!(
            UiTree::empty()
                .with(0, UiNode::Table { columns: 0 })
                .unwrap_err(),
            UiFault::InvalidPayload
        );
        assert_eq!(
            UiNode::text("this text is far too long to fit into a single ui node").unwrap_err(),
            UiFault::TextTooLong { len: 54 }
        );
        assert_eq!(
            UiTree::empty()
                .with(MAX_UI_DEPTH + 1, UiNode::text("x").unwrap())
                .unwrap_err(),
            UiFault::TooDeep {
                depth: MAX_UI_DEPTH + 1,
                limit: MAX_UI_DEPTH
            }
        );
        let mut full = UiTree::empty();
        for _ in 0..MAX_UI_NODES {
            full = full.with(0, UiNode::text("x").unwrap()).unwrap();
        }
        assert!(matches!(
            full.with(0, UiNode::text("x").unwrap()),
            Err(UiFault::TooManyNodes { .. })
        ));
    }

    #[test]
    fn decorator_stack_bounds_gates_and_audits_trees_from_frozen_page() {
        let mut page = [0u8; MAX_UI_WIRE_BYTES];
        let len = media_tree().encode_into(&mut page).unwrap();
        let mut log = RingUiLog::<4>::new();

        // Declarative-only grant: MediaSurface rejected and audited
        {
            let mut source = AuditedUiTree::new(
                CapabilityGatedUiTree::new(
                    BoundedUiTree::new(WireUiTreeSource::new(&page[..len]), UiLimits::default()),
                    SurfaceGrant::DeclarativeOnly,
                ),
                &mut log,
            );
            assert_eq!(
                source.ui_tree().unwrap_err(),
                UiFault::MediaSurfaceDenied { surface_id: 42 }
            );
        }
        // Media grant: accepted and audited
        {
            let mut source = AuditedUiTree::new(
                CapabilityGatedUiTree::new(
                    WireUiTreeSource::new(&page[..len]),
                    SurfaceGrant::Media,
                ),
                &mut log,
            );
            assert_eq!(source.ui_tree().unwrap().media_count(), 1);
        }
        assert_eq!(log.len(), 2);
        assert_eq!(
            log.get(0),
            Some(UiAuditEvent::Rejected {
                fault: UiFault::MediaSurfaceDenied { surface_id: 42 }
            })
        );
        assert_eq!(
            log.get(1),
            Some(UiAuditEvent::Accepted { nodes: 2, media: 1 })
        );

        // BoundedUiTree budgets
        let tree = budget_tree();
        assert_eq!(
            BoundedUiTree::new(FakeUiTreeSource::new(tree), UiLimits::new(4, 3, 512))
                .ui_tree()
                .unwrap_err(),
            UiFault::TooManyNodes {
                count: 11,
                limit: 4
            }
        );
        assert_eq!(
            BoundedUiTree::new(FakeUiTreeSource::new(tree), UiLimits::new(24, 0, 512))
                .ui_tree()
                .unwrap_err(),
            UiFault::TooDeep { depth: 1, limit: 0 }
        );
        assert!(matches!(
            BoundedUiTree::new(FakeUiTreeSource::new(tree), UiLimits::new(24, 3, 10)).ui_tree(),
            Err(UiFault::TextBudgetExceeded { limit: 10, .. })
        ));
        let mut fk = FakeUiTreeSource::failing(UiFault::Unavailable);
        assert_eq!(
            BoundedUiTree::new(&mut fk, UiLimits::default())
                .ui_tree()
                .unwrap_err(),
            UiFault::Unavailable
        );
        assert_eq!(fk.pulls(), 1);
    }

    #[test]
    fn frozen_and_headed_decorators_compose_around_any_source() {
        // HeadedUiTree prepends a root heading while preserving nested structure
        let body = UiTree::empty()
            .with(0, UiNode::list("").unwrap())
            .unwrap()
            .with(1, UiNode::text("item").unwrap())
            .unwrap();
        let mut headed = FrozenUiTree::new(HeadedUiTree::new(
            FakeUiTreeSource::new(body),
            UiText::parse("Notes").unwrap(),
        ));
        let tree = headed.ui_tree().unwrap();
        assert_eq!(tree.len(), 3);
        assert_eq!(
            tree.get(0).unwrap().node(),
            UiNode::heading("Notes").unwrap()
        );
        assert_eq!(tree.parent_of(2), Some(1));

        // Heading counts against capacity: a full origin overflows instead of truncating
        let mut full = UiTree::empty();
        for _ in 0..MAX_UI_NODES {
            full = full.with(0, UiNode::text("x").unwrap()).unwrap();
        }
        assert!(matches!(
            HeadedUiTree::new(FakeUiTreeSource::new(full), UiText::empty()).ui_tree(),
            Err(UiFault::TooManyNodes { .. })
        ));

        // Faults pass through both decorators untouched
        assert_eq!(
            FrozenUiTree::new(FakeUiTreeSource::failing(UiFault::Unavailable))
                .ui_tree()
                .unwrap_err(),
            UiFault::Unavailable
        );
    }

    #[test]
    fn layout_is_deterministic_and_clipped_to_card_body() {
        let body = Rect::new(20, 40, 300, 200);
        let tree = budget_tree();
        let layout = UiLayout::new(&tree, body).rects();
        assert_eq!(layout, UiLayout::new(&tree, body).rects());
        assert_eq!(layout.len(), tree.len());
        for i in 0..layout.len() {
            let r = layout.get(i).unwrap();
            assert_eq!(r.intersect(body), r, "element {i} escapes body");
        }
        // Table cells form a 2-column grid; second row sits below the header row
        let header = layout.get(3).unwrap();
        let next_col = layout.get(4).unwrap();
        let second_row = layout.get(5).unwrap();
        assert_eq!(header.y(), next_col.y());
        assert!(next_col.x() > header.x());
        assert_eq!(second_row.y(), header.y() + UI_TABLE_ROW_HEIGHT);
        // Table outline encloses its header row
        let table = layout.get(2).unwrap();
        assert_eq!(table.y(), header.y());
        assert_eq!(table.bottom(), second_row.bottom());
        // Elements after the table start below it
        assert!(layout.get(7).unwrap().y() >= layout.get(2).unwrap().bottom());

        // Media rect never exceeds body even when the hint is huge
        let huge = UiTree::empty()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 1,
                    width: 4000,
                    height: 4000,
                },
            )
            .unwrap();
        let media = UiLayout::new(&huge, body).rects().get(0).unwrap();
        assert_eq!(media.intersect(body.inset(UI_BODY_PADDING)), media);
    }

    #[test]
    fn status_bar_round_trips_wire_and_pins_below_document_content() {
        let tree = UiTree::empty()
            .with(0, UiNode::text("| Hello").unwrap())
            .unwrap()
            .with(0, UiNode::status_bar("WRITE | Z0 | Ln 1, Col 6").unwrap())
            .unwrap()
            .with(
                0,
                UiNode::status_bar("[Esc] Navi  [Alt+S/A/R] Status/App/Rail").unwrap(),
            )
            .unwrap();
        let mut page = [0u8; MAX_UI_WIRE_BYTES];
        let written = tree.encode_into(&mut page).unwrap();
        let decoded = UiTree::decode(&page[..written]).unwrap();
        assert_eq!(decoded, tree);

        let body = Rect::new(20, 40, 400, 260);
        let rects = StatusBarLayout::new(
            UiLayout::with_scale(&decoded, body, TextScale::Standard),
            &decoded,
            body,
            TextScale::Standard,
        )
        .rects();
        let doc = rects.get(0).unwrap();
        let status = rects.get(1).unwrap();
        let shortcuts = rects.get(2).unwrap();
        // Status bar rows are pinned to the bottom of body, far below the document line.
        assert_eq!(shortcuts.bottom(), body.bottom());
        assert_eq!(status.bottom(), shortcuts.y());
        assert!(status.y() > doc.bottom() + 100);
        assert_eq!(status.x(), body.x());
        assert_eq!(status.width(), body.width());
    }
}
