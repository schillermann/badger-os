//! Strictly confined container identifiers ([`RealmId`], [`AppId`], [`ContainerSpace`]) and
//! validated relative [`ScopedPath`] value objects that make upward traversal (`..`), absolute
//! paths, and separator smuggling impossible by construction.

use core::fmt;
use core::num::{NonZeroU16, NonZeroU32};

use badger_store::RootId;

/// Maximum byte length of a container-scoped relative path (`64` bytes).
pub const MAX_PATH_LEN: usize = 64;

/// Strongly typed non-zero user realm identifier (`1..=65535`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RealmId(NonZeroU16);

impl RealmId {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_non_zero(id: NonZeroU16) -> Self {
        Self(id)
    }

    /// Secondary constructor rejecting `0`.
    #[must_use]
    pub const fn new(id: u16) -> Option<Self> {
        match NonZeroU16::new(id) {
            Some(nz) => Some(Self::from_non_zero(nz)),
            None => None,
        }
    }

    /// Raw 16-bit realm identifier.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0.get()
    }
}

impl fmt::Display for RealmId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "realm#{}", self.raw())
    }
}

/// Strongly typed non-zero application container identifier (`1..=u32::MAX`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AppId(NonZeroU32);

impl AppId {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_non_zero(id: NonZeroU32) -> Self {
        Self(id)
    }

    /// Secondary constructor rejecting `0`.
    #[must_use]
    pub const fn new(id: u32) -> Option<Self> {
        match NonZeroU32::new(id) {
            Some(nz) => Some(Self::from_non_zero(nz)),
            None => None,
        }
    }

    /// Raw 32-bit application identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "app#{}", self.raw())
    }
}

/// Distinct namespaces inside an application container (`bundle/` vs. `data/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContainerSpace {
    /// Immutable application bundle (`ELF` binary, read-only assets, capability manifest).
    Bundle,
    /// Mutable application-private state confined strictly to the app's own container.
    Data,
}

impl ContainerSpace {
    /// Unique 1-byte domain tag used in AAD and deterministic [`RootId`] derivation.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Bundle => 1,
            Self::Data => 2,
        }
    }
}

impl fmt::Display for ContainerSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundle => f.write_str("bundle/"),
            Self::Data => f.write_str("data/"),
        }
    }
}

/// Deterministically derives the unique `badger-store` [`RootId`] for `(realm, app, space)`.
#[must_use]
pub const fn root_id_for(realm: RealmId, app: AppId, space: ContainerSpace) -> RootId {
    let raw = ((realm.raw() as u64) << 40) | ((app.raw() as u64) << 8) | (space.tag() as u64);
    RootId::new(raw)
}

/// Deterministically derives a unique, namespace-disjoint `badger-store` [`RootId`] for a
/// realm-scoped encrypted object root (bit 63 set so it never collides with container roots
/// or device-level metadata roots).
#[must_use]
pub const fn realm_object_root(realm: RealmId, local_root: RootId) -> RootId {
    let raw =
        (0x80u64 << 56) | ((realm.raw() as u64) << 40) | (local_root.raw() & 0x0000_00FF_FFFF_FFFF);
    RootId::new(raw)
}

/// Validated non-user device metadata [`RootId`] guaranteed disjoint from encrypted realm roots
/// (bit 63 = 0, validated once at construction so callers never duplicate bit checks).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceRoot(RootId);

impl DeviceRoot {
    /// Code-free primary constructor from a pre-validated [`RootId`].
    const fn from_root(root: RootId) -> Self {
        Self(root)
    }

    /// Validating secondary constructor rejecting realm-namespaced roots (bit 63 set).
    #[must_use]
    pub const fn new(root: RootId) -> Option<Self> {
        if (root.raw() >> 63) != 0 {
            None
        } else {
            Some(Self::from_root(root))
        }
    }

    /// Underlying validated [`RootId`].
    #[must_use]
    pub const fn root_id(self) -> RootId {
        self.0
    }
}

/// Typed failure raised when validating a [`ScopedPath`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathFault {
    /// Path is empty.
    Empty,
    /// Path exceeds [`MAX_PATH_LEN`] bytes.
    TooLong,
    /// Path starts with `/` (absolute paths do not exist in Badger OS).
    AbsolutePath,
    /// Path contains a trailing `/` or empty `//` segment.
    EmptySegment,
    /// Path contains a `.` or `..` traversal segment.
    DotSegment,
    /// Path contains a forbidden byte (`\\`, NUL, control char, or non-ASCII).
    ForbiddenChar,
}

impl fmt::Display for PathFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "scoped path must not be empty"),
            Self::TooLong => write!(f, "scoped path exceeds {MAX_PATH_LEN} bytes"),
            Self::AbsolutePath => write!(f, "absolute paths are forbidden in confined containers"),
            Self::EmptySegment => write!(f, "scoped path contains empty or trailing '/' segment"),
            Self::DotSegment => write!(f, "'.' and '..' traversal segments are forbidden"),
            Self::ForbiddenChar => write!(f, "scoped path contains forbidden byte"),
        }
    }
}

/// Validated, immutable container-relative path (e.g., `"notes/todo.txt"`, `"bin/app.elf"`).
///
/// Guarantees by construction:
/// - Non-empty, `<= MAX_PATH_LEN` bytes, printable ASCII (`0x20..=0x7E`), no `\\`.
/// - No leading `/`, no trailing `/`, no `//`.
/// - No `.` or `..` segment anywhere in the path.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScopedPath {
    bytes: [u8; MAX_PATH_LEN],
    len: u8,
}

impl ScopedPath {
    /// Code-free primary constructor from pre-validated bytes.
    const fn from_parts(bytes: [u8; MAX_PATH_LEN], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor validating `raw` against strict confinement rules.
    pub fn parse(raw: &str) -> Result<Self, PathFault> {
        let src = raw.as_bytes();
        if src.is_empty() {
            return Err(PathFault::Empty);
        }
        if src.len() > MAX_PATH_LEN {
            return Err(PathFault::TooLong);
        }
        if src[0] == b'/' {
            return Err(PathFault::AbsolutePath);
        }

        let mut seg_start = 0usize;
        for (i, &b) in src.iter().enumerate() {
            if b == b'\\' || !(0x20..=0x7E).contains(&b) {
                return Err(PathFault::ForbiddenChar);
            }
            if b == b'/' {
                let seg = &src[seg_start..i];
                if seg.is_empty() {
                    return Err(PathFault::EmptySegment);
                }
                if seg == b"." || seg == b".." {
                    return Err(PathFault::DotSegment);
                }
                seg_start = i + 1;
            }
        }
        let last_seg = &src[seg_start..];
        if last_seg.is_empty() {
            return Err(PathFault::EmptySegment);
        }
        if last_seg == b"." || last_seg == b".." {
            return Err(PathFault::DotSegment);
        }

        let mut buf = [0u8; MAX_PATH_LEN];
        buf[..src.len()].copy_from_slice(src);
        Ok(Self::from_parts(buf, src.len() as u8))
    }

    /// Returns the validated path as a UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }

    /// Returns the validated path as a byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// Byte length of the path.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Always `false` for a valid [`ScopedPath`].
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for ScopedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ScopedPath({:?})", self.as_str())
    }
}

impl fmt::Display for ScopedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_path_accepts_valid_relative_paths_and_blocks_escapes() {
        let p = ScopedPath::parse("notes/2026/todo.txt").unwrap();
        assert_eq!(p.as_str(), "notes/2026/todo.txt");
        assert_eq!(p.len(), 19);

        assert_eq!(ScopedPath::parse(""), Err(PathFault::Empty));
        assert_eq!(
            ScopedPath::parse("/etc/passwd"),
            Err(PathFault::AbsolutePath)
        );
        assert_eq!(ScopedPath::parse(".."), Err(PathFault::DotSegment));
        assert_eq!(ScopedPath::parse("a/../b"), Err(PathFault::DotSegment));
        assert_eq!(ScopedPath::parse("./a"), Err(PathFault::DotSegment));
        assert_eq!(ScopedPath::parse("a/."), Err(PathFault::DotSegment));
        assert_eq!(ScopedPath::parse("a//b"), Err(PathFault::EmptySegment));
        assert_eq!(ScopedPath::parse("a/"), Err(PathFault::EmptySegment));
        assert_eq!(ScopedPath::parse("a\\b"), Err(PathFault::ForbiddenChar));
        assert_eq!(ScopedPath::parse("a\0b"), Err(PathFault::ForbiddenChar));
        assert_eq!(ScopedPath::parse("a\nb"), Err(PathFault::ForbiddenChar));
    }

    #[test]
    fn root_id_derivation_is_injective_across_realm_app_and_space() {
        let r1 = RealmId::new(1).unwrap();
        let r2 = RealmId::new(2).unwrap();
        let a1 = AppId::new(10).unwrap();
        let a2 = AppId::new(11).unwrap();

        let id_r1_a1_b = root_id_for(r1, a1, ContainerSpace::Bundle);
        let id_r1_a1_d = root_id_for(r1, a1, ContainerSpace::Data);
        let id_r1_a2_b = root_id_for(r1, a2, ContainerSpace::Bundle);
        let id_r2_a1_b = root_id_for(r2, a1, ContainerSpace::Bundle);

        assert_ne!(id_r1_a1_b, id_r1_a1_d);
        assert_ne!(id_r1_a1_b, id_r1_a2_b);
        assert_ne!(id_r1_a1_b, id_r2_a1_b);
    }
}
