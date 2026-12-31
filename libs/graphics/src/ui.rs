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
//! focus, theming, and the modeless `Alt+...` navigation.

use core::fmt;

use crate::font::{FakeFont, Font, SystemFont};
use crate::surface::{Color, Rect};
use crate::theme::{TextScale, UiScale};

/// Supported declarative UI tree wire format version (v2: shared UTF-8 text pool).
pub const UI_TREE_FORMAT_VERSION: u16 = 2;

/// Two-byte magic prefix of an encoded [`UiTree`] page (`"UT"`).
pub const UI_TREE_MAGIC: [u8; 2] = *b"UT";

/// Hard structural capacity of the [`UiTree`] node arena.
pub const MAX_UI_NODES: usize = 32;

/// Maximum UTF-8 byte length of a single [`UiText`] (a full wrapped paragraph or code line).
pub const MAX_UI_TEXT_BYTES: usize = 256;

/// Shared UTF-8 text pool capacity owned by a single [`UiTree`] inside one 4 KiB page.
pub const MAX_UI_TEXT_POOL_BYTES: usize = 2560;

/// Hard structural nesting limit (root elements live at depth `0`).
pub const MAX_UI_DEPTH: u8 = 4;

/// Maximum number of columns accepted for a [`UiNode::Table`].
pub const MAX_UI_TABLE_COLUMNS: u8 = 8;

/// Encoded header size: magic (2) + version (2) + node count (1) + text pool length (2).
pub const UI_WIRE_HEADER_BYTES: usize = 7;

/// Fixed encoded bytes per node: tag (1), depth (1), `p0: u16`, `p1: u16`, `p2: u32`,
/// `text_offset: u16`, `text_len: u16`.
pub const UI_WIRE_NODE_FIXED_BYTES: usize = 14;

/// Worst-case encoded size of a [`UiTree`] (always fits one frozen 4 KiB page).
pub const MAX_UI_WIRE_BYTES: usize =
    UI_WIRE_HEADER_BYTES + MAX_UI_NODES * UI_WIRE_NODE_FIXED_BYTES + MAX_UI_TEXT_POOL_BYTES;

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
const TAG_HEADER_META: u8 = 11;
const TAG_EDITABLE_LINE: u8 = 12;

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
    len: u16,
}

impl UiText {
    /// Code-free primary constructor.
    #[must_use]
    const fn from_parts(bytes: [u8; MAX_UI_TEXT_BYTES], len: u16) -> Self {
        Self { bytes, len }
    }

    /// Empty text.
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([0; MAX_UI_TEXT_BYTES], 0)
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
        let mut bytes = [0; MAX_UI_TEXT_BYTES];
        bytes[..raw.len()].copy_from_slice(raw);
        // Bounded by MAX_UI_TEXT_BYTES (256 <= u16::MAX) above.
        Ok(Self::from_parts(bytes, raw.len() as u16))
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

/// Immutable byte span `(offset, len)` addressing a UTF-8 slice inside [`TextPool`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextSpan {
    offset: u16,
    len: u16,
}

impl TextSpan {
    /// Code-free primary constructor.
    const fn new(offset: u16, len: u16) -> Self {
        Self { offset, len }
    }

    const fn offset(self) -> u16 {
        self.offset
    }

    const fn len(self) -> u16 {
        self.len
    }

    const fn end(self) -> usize {
        (self.offset as usize) + (self.len as usize)
    }
}

/// Immutable zero-heap UTF-8 arena shared across all nodes inside one [`UiTree`].
#[derive(Clone, Copy, PartialEq, Eq)]
struct TextPool {
    bytes: [u8; MAX_UI_TEXT_POOL_BYTES],
    len: u16,
}

impl TextPool {
    /// Code-free primary constructor.
    const fn from_parts(bytes: [u8; MAX_UI_TEXT_POOL_BYTES], len: u16) -> Self {
        Self { bytes, len }
    }

    /// Empty text pool.
    const fn empty() -> Self {
        Self::from_parts([0; MAX_UI_TEXT_POOL_BYTES], 0)
    }

    /// Constructs a validated UTF-8 pool from a wire slice.
    fn decode(raw: &[u8]) -> Result<Self, UiFault> {
        if raw.len() > MAX_UI_TEXT_POOL_BYTES {
            return Err(UiFault::TextBudgetExceeded {
                bytes: raw.len(),
                limit: MAX_UI_TEXT_POOL_BYTES,
            });
        }
        core::str::from_utf8(raw).map_err(|_| UiFault::InvalidUtf8)?;
        let mut bytes = [0; MAX_UI_TEXT_POOL_BYTES];
        bytes[..raw.len()].copy_from_slice(raw);
        Ok(Self::from_parts(bytes, raw.len() as u16))
    }

    /// Returns a new pool with `text` appended and its [`TextSpan`].
    fn with_str(self, text: &str) -> Result<(Self, TextSpan), UiFault> {
        let raw = text.as_bytes();
        let start = usize::from(self.len);
        let end = start.saturating_add(raw.len());
        if end > MAX_UI_TEXT_POOL_BYTES {
            return Err(UiFault::TextBudgetExceeded {
                bytes: end,
                limit: MAX_UI_TEXT_POOL_BYTES,
            });
        }
        let mut bytes = self.bytes;
        bytes[start..end].copy_from_slice(raw);
        let span = TextSpan::new(start as u16, raw.len() as u16);
        Ok((Self::from_parts(bytes, end as u16), span))
    }

    /// Validated UTF-8 slice for `span`.
    fn slice(&self, span: TextSpan) -> Result<&str, UiFault> {
        let start = usize::from(span.offset());
        let end = span.end();
        if end > usize::from(self.len) {
            return Err(UiFault::InvalidPayload);
        }
        let full = core::str::from_utf8(self.as_bytes()).map_err(|_| UiFault::InvalidUtf8)?;
        if !full.is_char_boundary(start) || !full.is_char_boundary(end) {
            return Err(UiFault::InvalidUtf8);
        }
        Ok(&full[start..end])
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    const fn len(&self) -> usize {
        self.len as usize
    }
}

impl fmt::Debug for TextPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPool").field("len", &self.len).finish()
    }
}

/// Typography style for [`UiNode::EditableLine`], matching the layout metrics of
/// [`UiNode::Text`], [`UiNode::Heading`], and [`UiNode::List`] so cursor movement never shifts
/// text vertically or horizontally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextLineStyle {
    /// Standard document body text.
    Body,
    /// Prominent section heading.
    Heading,
    /// List item line.
    List,
}

impl TextLineStyle {
    const fn as_u32(self) -> u32 {
        match self {
            Self::Body => 0,
            Self::Heading => 1,
            Self::List => 2,
        }
    }

    const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Body),
            1 => Some(Self::Heading),
            2 => Some(Self::List),
            _ => None,
        }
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
    /// Data-centric document metadata right-aligned inside the card header (zero body height).
    HeaderMeta(UiText),
    /// Editable document line with compositor-painted caret (`cursor_start == cursor_end`) or
    /// selection highlight (`cursor_start < cursor_end`) and zero text shifting.
    EditableLine {
        text: UiText,
        style: TextLineStyle,
        cursor_start: u16,
        cursor_end: u16,
    },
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

    /// Secondary constructor for [`UiNode::HeaderMeta`].
    pub fn header_meta(text: &str) -> Result<Self, UiFault> {
        Ok(Self::HeaderMeta(UiText::parse(text)?))
    }

    /// Secondary constructor for [`UiNode::EditableLine`].
    pub fn editable_line(
        text: &str,
        style: TextLineStyle,
        cursor_start: u16,
        cursor_end: u16,
    ) -> Result<Self, UiFault> {
        let node = Self::EditableLine {
            text: UiText::parse(text)?,
            style,
            cursor_start,
            cursor_end,
        };
        node.validate()?;
        Ok(node)
    }

    /// Whether this node is chrome-owned outside the scrolling document flow.
    #[must_use]
    pub const fn is_chrome_slot(&self) -> bool {
        matches!(self, Self::StatusBar(_) | Self::HeaderMeta(_))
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
            Self::Heading(t)
            | Self::Text(t)
            | Self::List(t)
            | Self::StatusBar(t)
            | Self::HeaderMeta(t)
            | Self::EditableLine { text: t, .. } => t.as_str(),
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
            Self::HeaderMeta(_) => TAG_HEADER_META,
            Self::EditableLine { .. } => TAG_EDITABLE_LINE,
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
            Self::EditableLine {
                style,
                cursor_start,
                cursor_end,
                ..
            } => (cursor_start, cursor_end, style.as_u32()),
            Self::Heading(_)
            | Self::Text(_)
            | Self::List(_)
            | Self::StatusBar(_)
            | Self::HeaderMeta(_) => (0, 0, 0),
        }
    }

    fn validate(&self) -> Result<(), UiFault> {
        let valid = match *self {
            Self::Progress { done, total } => total > 0 && done <= total,
            Self::Table { columns } | Self::ActionGrid { columns } => {
                columns > 0 && columns <= MAX_UI_TABLE_COLUMNS
            }
            Self::MediaSurface { width, height, .. } => width > 0 && height > 0,
            Self::EditableLine {
                text,
                cursor_start,
                cursor_end,
                ..
            } => {
                let chars = text.as_str().chars().count();
                cursor_start <= cursor_end
                    && usize::from(cursor_start) <= chars
                    && usize::from(cursor_end) <= chars.saturating_add(1)
            }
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
            TAG_HEADER_META if p0 == 0 && p1 == 0 && p2 == 0 => Self::HeaderMeta(text),
            TAG_EDITABLE_LINE => {
                let style = TextLineStyle::from_u32(p2).ok_or(UiFault::InvalidPayload)?;
                Self::EditableLine {
                    text,
                    style,
                    cursor_start: p0,
                    cursor_end: p1,
                }
            }
            TAG_HEADING..=TAG_EDITABLE_LINE => return Err(UiFault::InvalidPayload),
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

/// Compact immutable arena record stored inside [`UiTree`], addressing its text in [`TextPool`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StoredElement {
    tag: u8,
    depth: u8,
    p0: u16,
    p1: u16,
    p2: u32,
    text: TextSpan,
}

impl StoredElement {
    /// Code-free primary constructor.
    const fn new(tag: u8, depth: u8, p0: u16, p1: u16, p2: u32, text: TextSpan) -> Self {
        Self {
            tag,
            depth,
            p0,
            p1,
            p2,
            text,
        }
    }

    const fn is_container(self) -> bool {
        matches!(self.tag, TAG_LIST | TAG_TABLE | TAG_ACTION_GRID)
    }

    fn materialize(self, pool: &TextPool) -> Option<UiElement> {
        let raw = pool.slice(self.text).ok()?;
        let text = UiText::parse(raw).ok()?;
        let node = UiNode::decode(self.tag, self.p0, self.p1, self.p2, text).ok()?;
        Some(UiElement::new(node, self.depth))
    }
}

/// Immutable, zero-heap declarative UI tree stored as a validated pre-order arena backed by a
/// shared UTF-8 [`TextPool`] (fits one 4 KiB [`FrozenUiPage`]).
///
/// Every value is structurally valid by construction: each element is either a root
/// (`depth == 0`) or a child of the nearest preceding container one level up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiTree {
    elements: [Option<StoredElement>; MAX_UI_NODES],
    len: usize,
    pool: TextPool,
}

impl UiTree {
    /// Code-free primary constructor.
    #[must_use]
    const fn from_parts(
        elements: [Option<StoredElement>; MAX_UI_NODES],
        len: usize,
        pool: TextPool,
    ) -> Self {
        Self {
            elements,
            len,
            pool,
        }
    }

    /// Empty tree.
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX_UI_NODES], 0, TextPool::empty())
    }

    /// Returns a new tree with `node` appended at `depth` (pre-order), validating structure and
    /// pooling its UTF-8 text into the shared [`TextPool`].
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
            let parent_tag = self
                .container_tag_at_tail(depth - 1)
                .ok_or(UiFault::MalformedStructure)?;
            if parent_tag == TAG_TABLE && !matches!(node, UiNode::Text(_)) {
                return Err(UiFault::MalformedStructure);
            }
            if parent_tag == TAG_ACTION_GRID && !matches!(node, UiNode::Action { .. }) {
                return Err(UiFault::MalformedStructure);
            }
        }
        let (pool, span) = self.pool.with_str(node.text_str())?;
        let (p0, p1, p2) = node.payload();
        let mut elements = self.elements;
        elements[self.len] = Some(StoredElement::new(node.tag(), depth, p0, p1, p2, span));
        Ok(Self::from_parts(elements, self.len + 1, pool))
    }

    /// Nearest open container tag at `depth` reachable from the tail without closing it.
    fn container_tag_at_tail(&self, depth: u8) -> Option<u8> {
        for element in self.elements[..self.len].iter().rev().flatten() {
            if element.depth < depth {
                return None;
            }
            if element.depth == depth {
                return element.is_container().then_some(element.tag);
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
        self.elements[..self.len]
            .get(index)
            .copied()
            .flatten()
            .and_then(|stored| stored.materialize(&self.pool))
    }

    /// Zero-copy UTF-8 text slice borrowed directly from the shared [`TextPool`] for `index`.
    #[must_use]
    pub fn text_of(&self, index: usize) -> &str {
        self.elements[..self.len]
            .get(index)
            .copied()
            .flatten()
            .and_then(|stored| self.pool.slice(stored.text).ok())
            .unwrap_or("")
    }

    /// Iterates over all elements in pre-order.
    pub fn elements(&self) -> impl Iterator<Item = UiElement> + '_ {
        self.elements[..self.len]
            .iter()
            .flatten()
            .filter_map(|stored| stored.materialize(&self.pool))
    }

    /// Index of the parent container of the element at `index`.
    #[must_use]
    pub fn parent_of(&self, index: usize) -> Option<usize> {
        let depth = self.elements[..self.len]
            .get(index)
            .copied()
            .flatten()?
            .depth;
        if depth == 0 {
            return None;
        }
        (0..index)
            .rev()
            .find(|&i| self.elements[i].is_some_and(|e| e.depth == depth - 1))
    }

    /// Deepest nesting level used (`0` for flat or empty trees).
    #[must_use]
    pub fn max_depth(&self) -> u8 {
        self.elements[..self.len]
            .iter()
            .flatten()
            .map(|e| e.depth)
            .max()
            .unwrap_or(0)
    }

    /// Total UTF-8 text bytes stored in the shared [`TextPool`].
    #[must_use]
    pub const fn text_bytes(&self) -> usize {
        self.pool.len()
    }

    /// First requested media surface id, if any.
    #[must_use]
    pub fn first_media_surface(&self) -> Option<u32> {
        self.elements[..self.len]
            .iter()
            .flatten()
            .find(|e| e.tag == TAG_MEDIA)
            .map(|e| e.p2)
    }

    /// Number of [`UiNode::MediaSurface`] elements.
    #[must_use]
    pub fn media_count(&self) -> usize {
        self.elements[..self.len]
            .iter()
            .flatten()
            .filter(|e| e.tag == TAG_MEDIA)
            .count()
    }

    /// Exact encoded size in bytes (v2 header + node table + shared UTF-8 text pool).
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        UI_WIRE_HEADER_BYTES + self.len * UI_WIRE_NODE_FIXED_BYTES + self.pool.len()
    }

    /// Encodes this tree (v2 little-endian pooled wire format) into `out`.
    pub fn encode_into(&self, out: &mut [u8]) -> Result<usize, UiFault> {
        let required = self.encoded_len();
        if out.len() < required {
            return Err(UiFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }
        let pool_bytes = self.pool.as_bytes();
        out[..2].copy_from_slice(&UI_TREE_MAGIC);
        out[2..4].copy_from_slice(&UI_TREE_FORMAT_VERSION.to_le_bytes());
        // Bounded by MAX_UI_NODES (< 256) and MAX_UI_TEXT_POOL_BYTES (<= u16::MAX).
        out[4] = self.len as u8;
        out[5..7].copy_from_slice(&(pool_bytes.len() as u16).to_le_bytes());
        let mut at = UI_WIRE_HEADER_BYTES;
        for stored in self.elements[..self.len].iter().flatten() {
            out[at] = stored.tag;
            out[at + 1] = stored.depth;
            out[at + 2..at + 4].copy_from_slice(&stored.p0.to_le_bytes());
            out[at + 4..at + 6].copy_from_slice(&stored.p1.to_le_bytes());
            out[at + 6..at + 10].copy_from_slice(&stored.p2.to_le_bytes());
            out[at + 10..at + 12].copy_from_slice(&stored.text.offset().to_le_bytes());
            out[at + 12..at + 14].copy_from_slice(&stored.text.len().to_le_bytes());
            at += UI_WIRE_NODE_FIXED_BYTES;
        }
        out[at..at + pool_bytes.len()].copy_from_slice(pool_bytes);
        at += pool_bytes.len();
        Ok(at)
    }

    /// Strictly decodes and validates a v2 pooled wire page (rejects trailing bytes).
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
        let pool_len = usize::from(u16::from_le_bytes([header[5], header[6]]));
        let nodes_end = UI_WIRE_HEADER_BYTES
            .checked_add(count * UI_WIRE_NODE_FIXED_BYTES)
            .ok_or(UiFault::Truncated)?;
        let pool_end = nodes_end.checked_add(pool_len).ok_or(UiFault::Truncated)?;
        let raw_pool = page.get(nodes_end..pool_end).ok_or(UiFault::Truncated)?;
        if pool_end != page.len() {
            return Err(UiFault::TrailingBytes);
        }
        let pool = TextPool::decode(raw_pool)?;

        let mut tree = Self::empty();
        let mut at = UI_WIRE_HEADER_BYTES;
        for _ in 0..count {
            let fixed = page
                .get(at..at + UI_WIRE_NODE_FIXED_BYTES)
                .ok_or(UiFault::Truncated)?;
            let tag = fixed[0];
            let depth = fixed[1];
            let p0 = u16::from_le_bytes([fixed[2], fixed[3]]);
            let p1 = u16::from_le_bytes([fixed[4], fixed[5]]);
            let p2 = u32::from_le_bytes([fixed[6], fixed[7], fixed[8], fixed[9]]);
            let text_offset = u16::from_le_bytes([fixed[10], fixed[11]]);
            let text_len = u16::from_le_bytes([fixed[12], fixed[13]]);
            at += UI_WIRE_NODE_FIXED_BYTES;

            let text_str = pool.slice(TextSpan::new(text_offset, text_len))?;
            let node = UiNode::decode(tag, p0, p1, p2, UiText::parse(text_str)?)?;
            tree = tree.with(depth, node)?;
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

    /// Default per-card compositor budget (32 nodes, depth 3, full shared text pool <= 4 KiB).
    #[must_use]
    pub const fn compositor_default() -> Self {
        Self::new(MAX_UI_NODES, 3, MAX_UI_TEXT_POOL_BYTES)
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

/// Named ADR-001 validation envelope composing [`FrozenUiTree`], [`BoundedUiTree`], and
/// [`CapabilityGatedUiTree`] flat via `&mut dyn UiTreeSource` without generic decorator towers
/// (`R15`).
#[derive(Clone, Copy, Debug)]
pub struct ValidatedUiTree<S> {
    origin: S,
    limits: UiLimits,
    grant: SurfaceGrant,
}

impl<S> ValidatedUiTree<S> {
    /// Code-free primary constructor binding `origin`, `limits`, and `grant`.
    #[must_use]
    pub const fn new(origin: S, limits: UiLimits, grant: SurfaceGrant) -> Self {
        Self {
            origin,
            limits,
            grant,
        }
    }

    /// Secondary constructor using [`UiLimits::compositor_default`] and [`SurfaceGrant::DeclarativeOnly`].
    #[must_use]
    pub const fn declarative(origin: S) -> Self {
        Self::new(
            origin,
            UiLimits::compositor_default(),
            SurfaceGrant::DeclarativeOnly,
        )
    }
}

impl<S: UiTreeSource> UiTreeSource for ValidatedUiTree<S> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let mut frozen = FrozenUiTree::new(&mut self.origin as &mut dyn UiTreeSource);
        let mut bounded = BoundedUiTree::new(&mut frozen as &mut dyn UiTreeSource, self.limits);
        let mut gated =
            CapabilityGatedUiTree::new(&mut bounded as &mut dyn UiTreeSource, self.grant);
        gated.ui_tree()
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

    /// Samples a horizontal span of `out.len()` pixels starting at `(x_start, y)`.
    ///
    /// Implementations with per-row or per-tile structure (e.g. arcade tilemaps) can override
    /// this to hoist setup out of the inner pixel loop and eliminate per-pixel dynamic dispatch.
    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.sample(surface_id, x_start.saturating_add(i as u32), y);
        }
    }

    /// Optional declarative [`crate::hud::GameHud`] rendered natively in display resolution above
    /// and over this surface by both the Desktop compositor and the TV Console (`R11`).
    fn game_hud(&self, _surface_id: u32) -> Option<crate::hud::GameHud> {
        None
    }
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
    ui_scale: UiScale,
}

impl<'a> UiLayout<'a> {
    /// Code-free primary constructor specifying the effective native [`UiScale`].
    #[must_use]
    pub const fn with_ui_scale(tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Self {
        Self {
            tree,
            body,
            ui_scale,
        }
    }

    /// Secondary constructor specifying a semantic [`TextScale`] at `1×` display density.
    #[must_use]
    pub const fn with_scale(tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self::with_ui_scale(tree, body, UiScale::from_text(text_scale))
    }

    /// Secondary constructor defaulting to [`UiScale::standard`].
    #[must_use]
    pub const fn new(tree: &'a UiTree, body: Rect) -> Self {
        Self::with_ui_scale(tree, body, UiScale::standard())
    }

    /// Arranges the tree top-to-bottom, one [`Rect`] per element, always clipped to the body.
    #[must_use]
    pub fn rects(&self) -> UiRects {
        let (tree, body) = (self.tree, self.body);
        let scale = self.ui_scale;
        let extra = scale.extra();
        let body_h = scale.body_font().line_height();
        let base_line_h = SystemFont::new().line_height();
        let body_pad = scale.body_padding();
        let row_gap = scale.row_gap();
        let indent_step = scale.indent();
        let table_row_h = body_h.saturating_add(UI_TABLE_ROW_HEIGHT.saturating_sub(base_line_h));
        let key_row_h = body_h
            .saturating_add(UI_KEY_HEIGHT.saturating_sub(base_line_h))
            .saturating_add(extra.saturating_mul(4));
        let key_gap = UI_KEY_GAP.saturating_add(extra.saturating_mul(2));
        let action_grid_max_w = UI_ACTION_GRID_MAX_WIDTH.saturating_mul(scale.factor());
        let mut rects = [Rect::new(0, 0, 0, 0); MAX_UI_NODES];
        let mut stack: [Option<OpenContainer>; MAX_UI_DEPTH as usize + 1] =
            [None; MAX_UI_DEPTH as usize + 1];
        let mut depth_open = 0usize;
        let content = StatusBarBand::new(tree, body, scale).content_body();
        let left = body.x().saturating_add(body_pad);
        let full_w = body.width().saturating_sub(body_pad.saturating_mul(2));
        let bottom = content.bottom().saturating_sub(body_pad);
        let mut cursor = body.y().saturating_add(body_pad);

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

            let indent = indent_step.saturating_mul(u32::from(element.depth()));
            let x = left.saturating_add(indent);
            let width = full_w.saturating_sub(indent);
            let node = element.node();
            if node.is_chrome_slot() {
                depth_open = depth;
                continue;
            }
            let (w, h) =
                NodeMetrics::new(tree, i, scale).base_size(width, bottom.saturating_sub(cursor));
            rects[i] = Rect::new(x, cursor, w, h).intersect(body);

            match node {
                UiNode::List(_) | UiNode::Table { .. } | UiNode::ActionGrid { .. } => {
                    let (columns, gap, row_height, container_w) = match node {
                        UiNode::Table { columns } => (u32::from(columns), 0, table_row_h, width),
                        UiNode::ActionGrid { columns } => (
                            u32::from(columns),
                            key_gap,
                            key_row_h,
                            width.min(action_grid_max_w),
                        ),
                        _ => (0, 0, table_row_h, width),
                    };
                    let top = cursor;
                    if h > 0 {
                        cursor = cursor.saturating_add(h + row_gap / 2);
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
                    cursor = cursor.saturating_add(h + row_gap);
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

/// Immutable aspect-ratio-preserving dimension fitter for scaled [`UiNode::MediaSurface`] slots.
#[derive(Clone, Copy)]
struct AspectFit {
    width: u32,
    height: u32,
}

impl AspectFit {
    const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    const fn within(self, max_w: u32, max_h: u32) -> (u32, u32) {
        if self.width == 0 || self.height == 0 || max_w == 0 || max_h == 0 {
            return (0, 0);
        }
        let mut w = self.width as u64;
        let mut h = self.height as u64;
        let mw = max_w as u64;
        let mh = max_h as u64;
        if w > mw {
            h = (h * mw) / w;
            w = mw;
        }
        if h > mh && h > 0 {
            w = (w * mh) / h;
            h = mh;
        }
        (w as u32, h as u32)
    }

    /// Scales `(self.width, self.height)` proportionally (up or down) to fill as much of
    /// `(max_w, max_h)` as possible without exceeding either bound or distorting aspect ratio.
    const fn fill(self, max_w: u32, max_h: u32) -> (u32, u32) {
        if self.width == 0 || self.height == 0 || max_w == 0 || max_h == 0 {
            return (0, 0);
        }
        let sw = self.width as u64;
        let sh = self.height as u64;
        let mw = max_w as u64;
        let mh = max_h as u64;
        if mw * sh <= mh * sw {
            (mw as u32, ((mw * sh) / sw) as u32)
        } else {
            (((mh * sw) / sh) as u32, mh as u32)
        }
    }
}

/// Immutable single-source-of-truth metrics for one [`UiElement`] inside a [`UiTree`], shared
/// between [`UiLayout`], [`SoftWrappedLayout`], and [`ResponsiveSplitLayout`].
#[derive(Clone, Copy)]
struct NodeMetrics<'a> {
    tree: &'a UiTree,
    index: usize,
    ui_scale: UiScale,
}

impl<'a> NodeMetrics<'a> {
    const fn new(tree: &'a UiTree, index: usize, ui_scale: UiScale) -> Self {
        Self {
            tree,
            index,
            ui_scale,
        }
    }

    fn parent_node(&self) -> Option<UiNode> {
        self.tree
            .parent_of(self.index)
            .and_then(|p| self.tree.get(p))
            .map(|el| el.node())
    }

    fn base_size(&self, avail_w: u32, avail_h: u32) -> (u32, u32) {
        let Some(element) = self.tree.get(self.index) else {
            return (0, 0);
        };
        let scale = self.ui_scale;
        let extra = scale.extra();
        let body_font = scale.body_font();
        let body_h = body_font.line_height();
        let action_grid_max_w = UI_ACTION_GRID_MAX_WIDTH.saturating_mul(scale.factor());
        match element.node() {
            UiNode::Heading(_)
            | UiNode::EditableLine {
                style: TextLineStyle::Heading,
                ..
            } => (
                avail_w,
                scale
                    .heading_font()
                    .line_height()
                    .saturating_add(6)
                    .saturating_add(extra.saturating_mul(2)),
            ),
            UiNode::Text(_)
            | UiNode::EditableLine {
                style: TextLineStyle::Body | TextLineStyle::List,
                ..
            } => (avail_w, body_h.saturating_add(4)),
            UiNode::Action { label, .. } => (
                (body_font.measure_width(label.as_str()) + 16u32.saturating_mul(scale.factor()))
                    .min(avail_w),
                body_h
                    .saturating_add(13)
                    .saturating_add(extra.saturating_mul(6)),
            ),
            UiNode::Input { .. } => (
                avail_w,
                body_h
                    .saturating_add(15)
                    .saturating_add(extra.saturating_mul(6)),
            ),
            UiNode::Progress { .. } => (avail_w, 12u32.saturating_add(extra.saturating_mul(4))),
            UiNode::List(label) => (
                avail_w,
                if label.is_empty() {
                    0
                } else {
                    body_h.saturating_add(4)
                },
            ),
            UiNode::Table { .. } => (avail_w, 0),
            UiNode::ActionGrid { .. } => (avail_w.min(action_grid_max_w), 0),
            UiNode::MediaSurface {
                width: mw,
                height: mh,
                ..
            } => AspectFit::new(
                u32::from(mw).saturating_mul(scale.factor()),
                u32::from(mh).saturating_mul(scale.factor()),
            )
            .within(avail_w, avail_h),
            UiNode::StatusBar(_) | UiNode::HeaderMeta(_) => (0, 0),
        }
    }

    fn wrap_extra_height(&self, width: u32) -> u32 {
        let Some(element) = self.tree.get(self.index) else {
            return 0;
        };
        let parent = self.parent_node();
        if matches!(parent, Some(UiNode::Table { .. })) {
            return 0;
        }
        let font = match element.node() {
            UiNode::Heading(_)
            | UiNode::EditableLine {
                style: TextLineStyle::Heading,
                ..
            } => self.ui_scale.heading_font(),
            UiNode::Text(_)
            | UiNode::List(_)
            | UiNode::EditableLine {
                style: TextLineStyle::Body | TextLineStyle::List,
                ..
            } => self.ui_scale.body_font(),
            _ => return 0,
        };
        let text_w = if matches!(parent, Some(UiNode::List(_))) {
            width.saturating_sub(10)
        } else {
            width
        };
        let rows = SoftWrap::for_font(self.tree.text_of(self.index), text_w, font).line_count();
        (rows.saturating_sub(1) as u32).saturating_mul(font.line_height().saturating_add(4))
    }

    fn sidebar_size(&self, avail_w: u32, avail_h: u32) -> (u32, u32) {
        let (base_w, base_h) = self.base_size(avail_w, avail_h);
        if base_h == 0 {
            return (base_w, 0);
        }
        let w = match self.tree.get(self.index).map(|el| el.node()) {
            Some(UiNode::Action { .. }) => avail_w.min(
                UI_ACTION_GRID_MAX_WIDTH
                    .saturating_mul(self.ui_scale.factor())
                    .max(base_w),
            ),
            _ => base_w,
        };
        (w, base_h.saturating_add(self.wrap_extra_height(w)))
    }
}

/// Resolved 2-column split strategy with precomputed left-column width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SplitPlan {
    /// Action-grid split (e.g. Calculator): elements `0..split_idx` stay in the left column while
    /// trailing `split_idx..` (`RECENT` list) moves into the right column.
    TrailingList { split_idx: usize, left_w: u32 },
    /// Media-led split (e.g. Badger Maze): the root [`UiNode::MediaSurface`] claims the left column
    /// with zero text stacked above it, while all other non-chrome details (both leading
    /// `0..media_idx` such as score/level/lives and trailing `(media_idx + 1)..` controls/stats)
    /// stack cleanly in the right-hand column.
    MediaLeft {
        media_idx: usize,
        left_w: u32,
        media_w: u32,
        media_h: u32,
    },
}

impl SplitPlan {
    const fn left_width(self) -> u32 {
        match self {
            Self::TrailingList { left_w, .. } | Self::MediaLeft { left_w, .. } => left_w,
        }
    }
}

/// Immutable resolved 2-column geometry shared between divider placement and element rectangles.
#[derive(Clone, Copy)]
struct SplitColumns<'a> {
    tree: &'a UiTree,
    content: Rect,
    ui_scale: UiScale,
    plan: SplitPlan,
}

impl<'a> SplitColumns<'a> {
    fn resolve(tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Option<Self> {
        let min_w = UI_RESPONSIVE_SPLIT_MIN_WIDTH.saturating_mul(ui_scale.factor());
        if body.width() < min_w {
            return None;
        }
        let mut saw_action_grid = false;
        let mut trailing_list: Option<usize> = None;
        let mut media: Option<(usize, u16, u16)> = None;
        for (i, element) in tree.elements().enumerate() {
            if element.depth() == 0 {
                match element.node() {
                    UiNode::MediaSurface { width, height, .. } if media.is_none() => {
                        media = Some((i, width, height));
                    }
                    UiNode::ActionGrid { .. } => saw_action_grid = true,
                    UiNode::List(_) if saw_action_grid && trailing_list.is_none() => {
                        trailing_list = Some(i);
                    }
                    _ => {}
                }
            }
        }

        let content = StatusBarBand::new(tree, body, ui_scale).content_body();
        let pad = ui_scale.body_padding();
        let gap = UI_SPLIT_COLUMN_GAP.saturating_mul(ui_scale.factor());
        let avail_w = content
            .width()
            .saturating_sub(pad.saturating_mul(2).saturating_add(gap));
        let min_col = 160u32.saturating_mul(ui_scale.factor());

        let plan = if let Some((media_idx, src_w, src_h)) = media {
            let has_side_details = tree
                .elements()
                .enumerate()
                .any(|(i, el)| i != media_idx && !el.node().is_chrome_slot());
            if !has_side_details {
                return None;
            }
            let max_left = avail_w.saturating_sub(min_col);
            let avail_h = content.height().saturating_sub(pad.saturating_mul(2));
            let (media_w, media_h) =
                AspectFit::new(u32::from(src_w), u32::from(src_h)).fill(max_left, avail_h);
            SplitPlan::MediaLeft {
                media_idx,
                left_w: media_w.max(min_col).min(max_left),
                media_w,
                media_h,
            }
        } else {
            let split_idx = trailing_list?;
            let left_w = UI_ACTION_GRID_MAX_WIDTH
                .saturating_mul(ui_scale.factor())
                .min(avail_w / 2)
                .max(min_col);
            SplitPlan::TrailingList { split_idx, left_w }
        };

        Some(Self {
            tree,
            content,
            ui_scale,
            plan,
        })
    }

    fn divider_x(&self) -> u32 {
        let pad = self.ui_scale.body_padding();
        let gap = UI_SPLIT_COLUMN_GAP.saturating_mul(self.ui_scale.factor());
        self.content
            .x()
            .saturating_add(pad)
            .saturating_add(self.plan.left_width())
            .saturating_add(gap / 2)
    }

    fn stack_right(&self, rects: &mut [Rect; MAX_UI_NODES], include: impl Fn(usize) -> bool) {
        let pad = self.ui_scale.body_padding();
        let gap = UI_SPLIT_COLUMN_GAP.saturating_mul(self.ui_scale.factor());
        let right_x = self
            .content
            .x()
            .saturating_add(pad)
            .saturating_add(self.plan.left_width())
            .saturating_add(gap);
        let right_w = self
            .content
            .right()
            .saturating_sub(right_x)
            .saturating_sub(pad);
        let row_gap = self.ui_scale.row_gap();
        let indent_step = self.ui_scale.indent();
        let mut cursor = self.content.y().saturating_add(pad);

        for (i, element) in self.tree.elements().enumerate() {
            if !include(i) {
                continue;
            }
            if element.node().is_chrome_slot() {
                rects[i] = Rect::new(0, 0, 0, 0);
                continue;
            }
            let indent = indent_step.saturating_mul(u32::from(element.depth()));
            let x = right_x.saturating_add(indent);
            let avail_w = right_w.saturating_sub(indent);
            let avail_h = self
                .content
                .bottom()
                .saturating_sub(pad)
                .saturating_sub(cursor);
            let (w, h) =
                NodeMetrics::new(self.tree, i, self.ui_scale).sidebar_size(avail_w, avail_h);
            rects[i] = Rect::new(x, cursor, w, h).intersect(self.content);
            if h > 0 {
                cursor = cursor.saturating_add(h).saturating_add(row_gap);
            }
        }
    }

    fn rects(&self) -> UiRects {
        let pad = self.ui_scale.body_padding();
        match self.plan {
            SplitPlan::TrailingList { split_idx, left_w } => {
                let left_body = Rect::new(
                    self.content.x(),
                    self.content.y(),
                    left_w.saturating_add(pad.saturating_mul(2)),
                    self.content.height(),
                )
                .intersect(self.content);
                let base = UiLayout::with_ui_scale(self.tree, left_body, self.ui_scale);
                let mut rects =
                    SoftWrappedLayout::with_ui_scale(base, self.tree, left_body, self.ui_scale)
                        .rects();
                self.stack_right(&mut rects.rects, |i| i >= split_idx);
                rects
            }
            SplitPlan::MediaLeft {
                media_idx,
                media_w,
                media_h,
                ..
            } => {
                let mut rects = [Rect::new(0, 0, 0, 0); MAX_UI_NODES];
                rects[media_idx] = Rect::new(
                    self.content.x().saturating_add(pad),
                    self.content.y().saturating_add(pad),
                    media_w,
                    media_h,
                )
                .intersect(self.content);
                self.stack_right(&mut rects, |i| i != media_idx);
                UiRects {
                    rects,
                    len: self.tree.len(),
                }
            }
        }
    }
}

/// [`UiGeometry`] decorator adapting layout between narrow stacked cards (50/50 split) and wide
/// 2-column cards (Single-Focus / Fullscreen) without apps ever inspecting pixel dimensions.
///
/// When `body.width() >= UI_RESPONSIVE_SPLIT_MIN_WIDTH * ui_scale.factor()`:
/// - If the tree contains a root-level [`UiNode::MediaSurface`] alongside other non-chrome
///   elements (e.g. Badger Maze's score/level/lives heading and arcade sidebar), the media surface
///   occupies the full left column while **all** accompanying details move cleanly to its right.
/// - Otherwise, if a root-level [`UiNode::ActionGrid`] is followed by a trailing root-level
///   [`UiNode::List`], the primary controls stay compact on the left while the trailing list
///   (e.g. `RECENT`) moves into the right-hand column.
#[derive(Clone, Copy, Debug)]
pub struct ResponsiveSplitLayout<'a, L> {
    origin: L,
    tree: &'a UiTree,
    body: Rect,
    ui_scale: UiScale,
}

impl<'a, L> ResponsiveSplitLayout<'a, L> {
    /// Code-free primary constructor decorating `origin` at native `ui_scale`.
    #[must_use]
    pub const fn with_ui_scale(origin: L, tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Self {
        Self {
            origin,
            tree,
            body,
            ui_scale,
        }
    }

    /// Secondary constructor decorating `origin` at `text_scale` (`1×` display density).
    #[must_use]
    pub const fn new(origin: L, tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self::with_ui_scale(origin, tree, body, UiScale::from_text(text_scale))
    }

    /// X-coordinate of the subtle vertical divider when 2-column split mode is active.
    #[must_use]
    pub fn split_divider_x(&self) -> Option<u32> {
        SplitColumns::resolve(self.tree, self.body, self.ui_scale).map(|cols| cols.divider_x())
    }
}

impl<L: UiGeometry> UiGeometry for ResponsiveSplitLayout<'_, L> {
    fn rects(&self) -> UiRects {
        match SplitColumns::resolve(self.tree, self.body, self.ui_scale) {
            Some(cols) => cols.rects(),
            None => self.origin.rects(),
        }
    }
}

/// One immutable visual row produced by [`SoftWrap`], carrying its exact UTF-8 slice and
/// half-open Unicode scalar range `[char_start..char_end)` in the source string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrappedSlice<'a> {
    text: &'a str,
    char_start: usize,
    char_end: usize,
    row_index: usize,
    is_last: bool,
}

impl<'a> WrappedSlice<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        text: &'a str,
        char_start: usize,
        char_end: usize,
        row_index: usize,
        is_last: bool,
    ) -> Self {
        Self {
            text,
            char_start,
            char_end,
            row_index,
            is_last,
        }
    }

    /// Sub-slice of the original string rendered on this visual row.
    #[must_use]
    pub const fn text(self) -> &'a str {
        self.text
    }

    /// Inclusive start Unicode scalar index in the original string.
    #[must_use]
    pub const fn char_start(self) -> usize {
        self.char_start
    }

    /// Exclusive end Unicode scalar index in the original string.
    #[must_use]
    pub const fn char_end(self) -> usize {
        self.char_end
    }

    /// Zero-based visual row index within the wrapped node.
    #[must_use]
    pub const fn row_index(self) -> usize {
        self.row_index
    }

    /// Returns `true` when `caret` belongs to this visual row.
    #[must_use]
    pub const fn owns_caret(self, caret: usize) -> bool {
        if self.is_last {
            caret >= self.char_start && caret <= self.char_end
        } else {
            caret >= self.char_start && caret < self.char_end
        }
    }
}

/// Pure immutable word-aware soft-wrapper measuring characters through an injected [`Font`] so
/// layout geometry and rendered glyphs can never disagree (works for both monospace and
/// proportional fonts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftWrap<'a, F = FakeFont> {
    text: &'a str,
    max_width: u32,
    font: F,
}

impl<'a, F> SoftWrap<'a, F> {
    /// Code-free primary constructor wrapping `text` into pixel budget `max_width` using `font`.
    #[must_use]
    pub const fn for_font(text: &'a str, max_width: u32, font: F) -> Self {
        Self {
            text,
            max_width,
            font,
        }
    }
}

impl<'a> SoftWrap<'a, FakeFont> {
    /// Secondary constructor wrapping by exact character count (`1px` per character cell).
    #[must_use]
    pub const fn new(text: &'a str, max_chars: usize) -> Self {
        let cap = if max_chars > u32::MAX as usize {
            u32::MAX
        } else {
            max_chars as u32
        };
        Self::for_font(text, cap, FakeFont::new(1, 1))
    }
}

impl<'a, F: Font + Copy> SoftWrap<'a, F> {
    /// Zero-heap iterator over visual [`WrappedSlice`] rows (always yields at least one row).
    #[must_use]
    pub const fn lines(self) -> SoftWrapIter<'a, F> {
        SoftWrapIter::new(self.text, self.max_width, self.font)
    }

    /// Total number of visual rows occupied by this text (at least `1`).
    #[must_use]
    pub fn line_count(self) -> usize {
        self.lines().count()
    }
}

/// Zero-heap iterator yielding [`WrappedSlice`] rows for [`SoftWrap`].
#[derive(Clone, Copy, Debug)]
pub struct SoftWrapIter<'a, F = FakeFont> {
    text: &'a str,
    max_width: u32,
    font: F,
    byte_pos: usize,
    char_pos: usize,
    row_index: usize,
    done: bool,
}

impl<'a, F> SoftWrapIter<'a, F> {
    const fn new(text: &'a str, max_width: u32, font: F) -> Self {
        Self {
            text,
            max_width,
            font,
            byte_pos: 0,
            char_pos: 0,
            row_index: 0,
            done: false,
        }
    }
}

impl<'a, F: Font> Iterator for SoftWrapIter<'a, F> {
    type Item = WrappedSlice<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let rest = &self.text[self.byte_pos..];
        if rest.is_empty() {
            self.done = true;
            return Some(WrappedSlice::new(
                "",
                self.char_pos,
                self.char_pos,
                self.row_index,
                true,
            ));
        }

        let mut fit_bytes = 0usize;
        let mut fit_chars = 0usize;
        let mut line_w = 0u32;
        let mut last_space: Option<(usize, usize)> = None;
        let mut overflowed = false;

        for (rel_byte, ch) in rest.char_indices() {
            let next_byte = rel_byte + ch.len_utf8();
            let adv = self.font.char_advance(ch);
            let next_w = line_w.saturating_add(adv);
            if fit_chars > 0 && next_w > self.max_width {
                overflowed = true;
                break;
            }
            line_w = next_w;
            fit_bytes = next_byte;
            fit_chars += 1;
            if ch == ' ' {
                last_space = Some((fit_bytes, fit_chars));
            }
        }

        let (take_bytes, take_chars, is_last) = if !overflowed {
            (rest.len(), fit_chars, true)
        } else if let Some((sp_bytes, sp_chars)) = last_space {
            (sp_bytes, sp_chars, false)
        } else {
            (fit_bytes, fit_chars, false)
        };

        let slice = &rest[..take_bytes];
        let start_char = self.char_pos;
        let end_char = start_char + take_chars;
        let row = self.row_index;

        self.byte_pos += take_bytes;
        self.char_pos = end_char;
        self.row_index += 1;
        if is_last || self.byte_pos >= self.text.len() {
            self.done = true;
        }

        Some(WrappedSlice::new(
            slice, start_char, end_char, row, self.done,
        ))
    }
}

/// [`UiGeometry`] decorator expanding wrappable text nodes (`Heading`, `Text`, `List`,
/// `EditableLine`) to their soft-wrapped height and shifting subsequent elements downward without
/// overlapping.
#[derive(Clone, Copy, Debug)]
pub struct SoftWrappedLayout<'a, L> {
    origin: L,
    tree: &'a UiTree,
    body: Rect,
    ui_scale: UiScale,
}

impl<'a, L> SoftWrappedLayout<'a, L> {
    /// Code-free primary constructor decorating `origin` at native `ui_scale`.
    #[must_use]
    pub const fn with_ui_scale(origin: L, tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Self {
        Self {
            origin,
            tree,
            body,
            ui_scale,
        }
    }

    /// Secondary constructor decorating `origin` at `text_scale` (`1×` display density).
    #[must_use]
    pub const fn new(origin: L, tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self::with_ui_scale(origin, tree, body, UiScale::from_text(text_scale))
    }
}

impl<L: UiGeometry> UiGeometry for SoftWrappedLayout<'_, L> {
    fn rects(&self) -> UiRects {
        let base = self.origin.rects();
        let mut out = base;
        let mut dy = 0u32;

        for (i, _) in self.tree.elements().enumerate() {
            let Some(r) = base.get(i) else {
                continue;
            };
            if r.is_empty() {
                continue;
            }
            let shifted_y = r.y().saturating_add(dy);
            let extra_h =
                NodeMetrics::new(self.tree, i, self.ui_scale).wrap_extra_height(r.width());
            let grown = Rect::new(
                r.x(),
                shifted_y,
                r.width(),
                r.height().saturating_add(extra_h),
            )
            .intersect(self.body);
            out = out.with_rect(i, grown);
            dy = dy.saturating_add(extra_h);
        }
        out
    }
}

/// Immutable geometry of the bottom-pinned [`UiNode::StatusBar`] footer band inside a card body,
/// shared by [`UiLayout`], [`ResponsiveSplitLayout`], and [`StatusBarLayout`].
#[derive(Clone, Copy)]
struct StatusBarBand<'a> {
    tree: &'a UiTree,
    body: Rect,
    ui_scale: UiScale,
}

impl<'a> StatusBarBand<'a> {
    const fn new(tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Self {
        Self {
            tree,
            body,
            ui_scale,
        }
    }

    fn row_height(&self) -> u32 {
        self.ui_scale
            .body_font()
            .line_height()
            .saturating_add(8)
            .saturating_add(self.ui_scale.extra().saturating_mul(3))
    }

    fn height(&self) -> u32 {
        let count = self
            .tree
            .elements()
            .filter(|e| matches!(e.node(), UiNode::StatusBar(_)))
            .count() as u32;
        count
            .saturating_mul(self.row_height())
            .min(self.body.height())
    }

    fn content_body(&self) -> Rect {
        Rect::new(
            self.body.x(),
            self.body.y(),
            self.body.width(),
            self.body.height().saturating_sub(self.height()),
        )
    }

    fn footer_top(&self) -> u32 {
        self.body.bottom().saturating_sub(self.height())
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
    ui_scale: UiScale,
}

impl<'a, L> StatusBarLayout<'a, L> {
    /// Code-free primary constructor decorating `origin` at native `ui_scale`.
    #[must_use]
    pub const fn with_ui_scale(origin: L, tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Self {
        Self {
            origin,
            tree,
            body,
            ui_scale,
        }
    }

    /// Secondary constructor decorating `origin` at `text_scale` (`1×` display density).
    #[must_use]
    pub const fn new(origin: L, tree: &'a UiTree, body: Rect, text_scale: TextScale) -> Self {
        Self::with_ui_scale(origin, tree, body, UiScale::from_text(text_scale))
    }
}

impl<L: UiGeometry> UiGeometry for StatusBarLayout<'_, L> {
    fn rects(&self) -> UiRects {
        let base = self.origin.rects();
        let band = StatusBarBand::new(self.tree, self.body, self.ui_scale);
        if band.height() == 0 {
            return base;
        }

        let row_h = band.row_height();
        let content_clip = band.content_body();
        let mut footer_y = band.footer_top();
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

/// Named envelope encapsulating the standard 4-stage card UI geometry pipeline
/// (`UiLayout -> SoftWrappedLayout -> ResponsiveSplitLayout -> StatusBarLayout`, `R15`), keeping
/// callers free of generic decorator towers and duplicated layout wiring.
#[derive(Clone, Copy, Debug)]
pub struct CardUiLayout<'a> {
    tree: &'a UiTree,
    body: Rect,
    ui_scale: UiScale,
}

impl<'a> CardUiLayout<'a> {
    /// Code-free primary constructor binding `tree`, card `body`, and `ui_scale`.
    #[must_use]
    pub const fn with_ui_scale(tree: &'a UiTree, body: Rect, ui_scale: UiScale) -> Self {
        Self {
            tree,
            body,
            ui_scale,
        }
    }

    fn split_stage(&self) -> ResponsiveSplitLayout<'a, SoftWrappedLayout<'a, UiLayout<'a>>> {
        let base = UiLayout::with_ui_scale(self.tree, self.body, self.ui_scale);
        let wrapped = SoftWrappedLayout::with_ui_scale(base, self.tree, self.body, self.ui_scale);
        ResponsiveSplitLayout::with_ui_scale(wrapped, self.tree, self.body, self.ui_scale)
    }

    /// Horizontal x-coordinate for the optional split-column divider, if two columns are active.
    #[must_use]
    pub fn split_divider_x(&self) -> Option<u32> {
        SplitColumns::resolve(self.tree, self.body, self.ui_scale).map(|cols| cols.divider_x())
    }
}

impl UiGeometry for CardUiLayout<'_> {
    fn rects(&self) -> UiRects {
        StatusBarLayout::with_ui_scale(self.split_stage(), self.tree, self.body, self.ui_scale)
            .rects()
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
        let oversized = [b'a'; MAX_UI_TEXT_BYTES + 1];
        let oversized_str = core::str::from_utf8(&oversized).unwrap();
        assert_eq!(
            UiNode::text(oversized_str).unwrap_err(),
            UiFault::TextTooLong {
                len: MAX_UI_TEXT_BYTES + 1
            }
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
            let mut validated = ValidatedUiTree::new(
                WireUiTreeSource::new(&page[..len]),
                UiLimits::default(),
                SurfaceGrant::DeclarativeOnly,
            );
            let mut source = AuditedUiTree::new(&mut validated as &mut dyn UiTreeSource, &mut log);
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
    fn status_bar_header_meta_and_editable_line_round_trip_wire_and_pin_footer() {
        let tree = UiTree::empty()
            .with(
                0,
                UiNode::editable_line("Hello world", TextLineStyle::Body, 5, 5).unwrap(),
            )
            .unwrap()
            .with(0, UiNode::header_meta("3 lines | 18 words").unwrap())
            .unwrap()
            .with(0, UiNode::status_bar("! unclosed '{'").unwrap())
            .unwrap();
        let mut page = [0u8; MAX_UI_WIRE_BYTES];
        let written = tree.encode_into(&mut page).unwrap();
        let decoded = UiTree::decode(&page[..written]).unwrap();
        assert_eq!(decoded, tree);

        // Out-of-bounds or inverted cursor ranges are rejected.
        assert_eq!(
            UiNode::editable_line("abc", TextLineStyle::Body, 3, 2),
            Err(UiFault::InvalidPayload)
        );
        assert_eq!(
            UiNode::editable_line("abc", TextLineStyle::Body, 4, 4),
            Err(UiFault::InvalidPayload)
        );

        let body = Rect::new(20, 40, 400, 260);
        let rects = StatusBarLayout::new(
            UiLayout::with_scale(&decoded, body, TextScale::Standard),
            &decoded,
            body,
            TextScale::Standard,
        )
        .rects();
        let doc = rects.get(0).unwrap();
        let header_meta = rects.get(1).unwrap();
        let diag = rects.get(2).unwrap();
        // HeaderMeta consumes zero body height; StatusBar is pinned to bottom.
        assert!(header_meta.is_empty());
        assert_eq!(diag.bottom(), body.bottom());
        assert!(diag.y() > doc.bottom() + 100);
        assert_eq!(diag.x(), body.x());
        assert_eq!(diag.width(), body.width());
    }

    #[test]
    fn soft_wrap_and_soft_wrapped_layout_expand_long_paragraphs_and_shift_siblings() {
        let paragraph =
            "Badger OS puts user data first with calm typography and zero legacy chrome.";
        let wrap = SoftWrap::new(paragraph, 24);
        let rows: [Option<WrappedSlice<'_>>; 6] = {
            let mut arr = [None; 6];
            for (idx, slice) in wrap.lines().take(6).enumerate() {
                arr[idx] = Some(slice);
            }
            arr
        };
        let count = wrap.line_count();
        assert!(count >= 3);
        // Wrapped slices partition 0..paragraph.chars().count() bijectively without gaps.
        let mut expected_start = 0usize;
        for row in rows.iter().flatten() {
            assert_eq!(row.char_start(), expected_start);
            expected_start = row.char_end();
        }
        assert_eq!(expected_start, paragraph.chars().count());

        // SoftWrappedLayout decorator expands wrapped node height and pushes the next line down.
        let tree = UiTree::empty()
            .with(
                0,
                UiNode::editable_line(paragraph, TextLineStyle::Body, 40, 40).unwrap(),
            )
            .unwrap()
            .with(0, UiNode::text("Second line").unwrap())
            .unwrap();
        let body = Rect::new(0, 0, 160, 240);
        let base = UiLayout::with_scale(&tree, body, TextScale::Standard).rects();
        let wrapped = SoftWrappedLayout::new(
            UiLayout::with_scale(&tree, body, TextScale::Standard),
            &tree,
            body,
            TextScale::Standard,
        )
        .rects();
        let r0_base = base.get(0).unwrap();
        let r0_wrap = wrapped.get(0).unwrap();
        let r1_wrap = wrapped.get(1).unwrap();
        assert!(r0_wrap.height() > r0_base.height());
        assert!(r1_wrap.y() >= r0_wrap.bottom());

        // Shared TextPool supports large trees up to MAX_UI_TEXT_POOL_BYTES and rejects overflow.
        let chunk = [b'x'; MAX_UI_TEXT_BYTES];
        let chunk_str = core::str::from_utf8(&chunk).unwrap();
        let mut pooled = UiTree::empty();
        for _ in 0..10 {
            pooled = pooled.with(0, UiNode::text(chunk_str).unwrap()).unwrap();
        }
        assert_eq!(pooled.text_bytes(), 10 * MAX_UI_TEXT_BYTES);
        assert_eq!(
            pooled
                .with(0, UiNode::text("overflow").unwrap())
                .unwrap_err(),
            UiFault::TextBudgetExceeded {
                bytes: 10 * MAX_UI_TEXT_BYTES + 8,
                limit: MAX_UI_TEXT_POOL_BYTES,
            }
        );
    }

    #[test]
    fn soft_wrap_for_font_respects_proportional_character_advances() {
        #[derive(Clone, Copy)]
        struct ProportionalFakeFont;
        impl Font for ProportionalFakeFont {
            fn line_height(&self) -> u32 {
                10
            }
            fn char_advance(&self, ch: char) -> u32 {
                match ch {
                    'i' => 2,
                    'W' => 10,
                    _ => 5,
                }
            }
            fn measure_width(&self, text: &str) -> u32 {
                text.chars().map(|ch| self.char_advance(ch)).sum()
            }
            fn paint_text<F: crate::surface::Framebuffer>(
                &self,
                _fb: &mut F,
                _x: u32,
                _y: u32,
                _text: &str,
                _color: crate::surface::Color,
            ) {
            }
        }

        // Ten narrow 'i' glyphs (20px) fit on 1 row inside 20px, while four wide 'W' glyphs (40px)
        // wrap across 2 rows of 2 glyphs each.
        assert_eq!(
            SoftWrap::for_font("iiiiiiiiii", 20, ProportionalFakeFont).line_count(),
            1
        );
        assert_eq!(
            SoftWrap::for_font("WWWW", 20, ProportionalFakeFont).line_count(),
            2
        );
    }

    #[test]
    fn responsive_split_places_media_details_to_right_wraps_heading_and_respects_status_band() {
        let tree = UiTree::empty()
            .with(
                0,
                UiNode::heading("SCORE 00000  BEST 00000  LVL 1  LIVES 3").unwrap(),
            )
            .unwrap()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 7,
                    width: 304,
                    height: 336,
                },
            )
            .unwrap()
            .with(0, UiNode::list("ARCADE").unwrap())
            .unwrap()
            .with(1, UiNode::action("Pause", 1).unwrap())
            .unwrap()
            .with(0, UiNode::status_bar("READY").unwrap())
            .unwrap();

        // Compact wide card (540px at 1x) forces the right-column heading to wrap across rows
        // while keeping the media surface cleanly above the status bar band.
        let body = Rect::new(0, 0, 540, 340);
        let layout = CardUiLayout::with_ui_scale(&tree, body, UiScale::standard());
        let div_x = layout.split_divider_x().expect("wide split active");
        let rects = layout.rects();

        let heading = rects.get(0).unwrap();
        let media = rects.get(1).unwrap();
        let list = rects.get(2).unwrap();
        let status = rects.get(4).unwrap();

        assert!(media.right() < div_x);
        assert!(media.bottom() <= status.y());
        assert!(heading.x() > div_x);
        assert_eq!(heading.y(), media.y());
        assert!(
            heading.height() > UiScale::standard().heading_font().line_height() + 6,
            "long right-column heading must expand for soft-wrapped rows"
        );
        assert!(list.y() >= heading.bottom());

        // MediaSurface takes precedence even when an ActionGrid + List precede it.
        let mixed = UiTree::empty()
            .with(0, UiNode::ActionGrid { columns: 2 })
            .unwrap()
            .with(1, UiNode::action("A", 1).unwrap())
            .unwrap()
            .with(0, UiNode::list("SIDE").unwrap())
            .unwrap()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 9,
                    width: 200,
                    height: 200,
                },
            )
            .unwrap();
        let mixed_layout =
            CardUiLayout::with_ui_scale(&mixed, Rect::new(0, 0, 640, 400), UiScale::standard());
        let mixed_div = mixed_layout.split_divider_x().expect("mixed tree splits");
        let mixed_rects = mixed_layout.rects();
        assert!(mixed_rects.get(3).unwrap().right() < mixed_div);
        assert!(mixed_rects.get(2).unwrap().x() > mixed_div);
    }

    #[test]
    fn media_left_split_scales_media_surface_up_to_fill_full_card_height() {
        let tree = UiTree::empty()
            .with(0, UiNode::heading("SCORE 00000").unwrap())
            .unwrap()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 7,
                    width: 304,
                    height: 336,
                },
            )
            .unwrap()
            .with(0, UiNode::list("ARCADE").unwrap())
            .unwrap()
            .with(1, UiNode::action("Pause", 1).unwrap())
            .unwrap();

        let scale = UiScale::new(2);
        let pad = scale.body_padding();
        let short_body = Rect::new(20, 60, 1720, 690);
        let tall_body = Rect::new(20, 60, 1720, 1240);

        let short_media = CardUiLayout::with_ui_scale(&tree, short_body, scale)
            .rects()
            .get(1)
            .unwrap();
        let tall_media = CardUiLayout::with_ui_scale(&tree, tall_body, scale)
            .rects()
            .get(1)
            .unwrap();

        // Both fill the entire vertical content height of their card body (scaling well past 2x).
        assert_eq!(short_media.height(), short_body.height() - pad * 2);
        assert_eq!(tall_media.height(), tall_body.height() - pad * 2);
        assert!(tall_media.height() > 336 * 3);
        assert!(tall_media.width() > short_media.width());
        let lhs = u64::from(tall_media.width()) * 336;
        let rhs = u64::from(tall_media.height()) * 304;
        assert!(lhs.abs_diff(rhs) <= 336);
    }
}
