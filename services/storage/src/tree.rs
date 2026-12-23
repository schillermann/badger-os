//! Content-addressed [`PathTree`] value objects, Git-compatible [`GitTreeObject`] framing,
//! polymorphic [`ContentVault`] contract, and composable Elegant Objects decorators.

use core::cmp::Ordering;
use core::fmt;

use badger_store::{ContentHash, GcReport, ObjectStore, StoreFault};

/// Maximum UTF-8/ASCII byte length of a single directory or file segment (`32`).
pub const MAX_ENTRY_NAME_LEN: usize = 32;

/// Default maximum entries per [`PathTree`] node (`32`).
pub const DEFAULT_MAX_TREE_ENTRIES: usize = 32;

/// Canonical wire magic for serialized [`PathTree`] nodes (`v1`).
pub const TREE_MAGIC: [u8; 8] = *b"BDGRTR1\0";

/// Fixed wire header size (`8` magic + `2` entry count = `10` bytes).
pub const TREE_HEADER_LEN: usize = 10;

/// Per-entry wire overhead (`1` kind + `1` name_len + `32` hash = `34` bytes).
pub const TREE_ENTRY_WIRE_OVERHEAD: usize = 34;

/// Maximum wire-encoded byte size of a default [`PathTree`].
pub const DEFAULT_TREE_WIRE_BYTES: usize = PathTree::<DEFAULT_MAX_TREE_ENTRIES>::max_encoded_len();

/// Default capacity of [`RingContentLog`].
pub const DEFAULT_CONTENT_AUDIT_CAP: usize = 32;

/// Typed failure raised by [`PathTree`], [`GitTreeObject`], and [`ContentVault`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeFault {
    /// Entry name is empty, too long, contains `/`/`\\`/control bytes, or is `.`/`..`.
    InvalidEntryName,
    /// Fixed-capacity [`PathTree`] entry table is full.
    TreeFull,
    /// Requested entry name does not exist in the [`PathTree`].
    EntryNotFound,
    /// Output or encoding buffer was too small.
    BufferTooSmall { required: usize, provided: usize },
    /// Serialized [`PathTree`] or [`GitTreeObject`] bytes are malformed, unsorted, or truncated.
    CorruptTree,
    /// Requested content hash was not found in the [`ContentVault`].
    MissingObject(ContentHash),
    /// Mutation rejected by [`ReadOnlyContentVault`].
    ReadOnly,
    /// Underlying `badger-store` fault.
    Store(StoreFault),
}

impl From<StoreFault> for TreeFault {
    fn from(fault: StoreFault) -> Self {
        Self::Store(fault)
    }
}

impl fmt::Display for TreeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEntryName => f.write_str("invalid path-tree entry name"),
            Self::TreeFull => f.write_str("path-tree entry table is full"),
            Self::EntryNotFound => f.write_str("entry not found in path-tree"),
            Self::BufferTooSmall { required, provided } => {
                write!(f, "tree buffer too small: need {required}, got {provided}")
            }
            Self::CorruptTree => f.write_str("corrupt or non-canonical path-tree encoding"),
            Self::MissingObject(h) => write!(f, "content-addressed object {h} not found"),
            Self::ReadOnly => f.write_str("content vault is read-only"),
            Self::Store(err) => write!(f, "content vault store error: {err}"),
        }
    }
}

/// Git-compatible entry kind (`100644` blob, `100755` executable, `40000` subtree).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// Regular file blob (`100644`).
    Blob,
    /// Executable file blob (`100755`).
    Executable,
    /// Nested directory [`PathTree`] (`40000`).
    Tree,
}

impl EntryKind {
    /// Compact binary wire tag.
    #[must_use]
    pub const fn to_tag(self) -> u8 {
        match self {
            Self::Blob => 1,
            Self::Executable => 2,
            Self::Tree => 3,
        }
    }

    /// Parses a binary wire tag.
    #[must_use]
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Blob),
            2 => Some(Self::Executable),
            3 => Some(Self::Tree),
            _ => None,
        }
    }

    /// Canonical Git octal mode string (`"100644"`, `"100755"`, or `"40000"`).
    #[must_use]
    pub const fn git_mode(self) -> &'static str {
        match self {
            Self::Blob => "100644",
            Self::Executable => "100755",
            Self::Tree => "40000",
        }
    }

    /// Parses a canonical Git octal mode string.
    #[must_use]
    pub fn from_git_mode(raw: &[u8]) -> Option<Self> {
        match raw {
            b"100644" => Some(Self::Blob),
            b"100755" => Some(Self::Executable),
            b"40000" | b"040000" => Some(Self::Tree),
            _ => None,
        }
    }

    /// Returns `true` if this entry is a nested [`PathTree`] directory.
    #[must_use]
    pub const fn is_tree(self) -> bool {
        matches!(self, Self::Tree)
    }
}

/// Immutable, validated single directory or file name (no `/`, no `..`, no control chars).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntryName {
    bytes: [u8; MAX_ENTRY_NAME_LEN],
    len: u8,
}

impl EntryName {
    /// Code-free primary constructor from pre-validated bytes.
    const fn from_parts(bytes: [u8; MAX_ENTRY_NAME_LEN], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor validating a single path component.
    pub fn parse(raw: &str) -> Result<Self, TreeFault> {
        let src = raw.as_bytes();
        if src.is_empty() || src.len() > MAX_ENTRY_NAME_LEN {
            return Err(TreeFault::InvalidEntryName);
        }
        if src == b"." || src == b".." {
            return Err(TreeFault::InvalidEntryName);
        }
        for &b in src {
            if b == b'/' || b == b'\\' || !(0x20..=0x7E).contains(&b) {
                return Err(TreeFault::InvalidEntryName);
            }
        }
        let mut bytes = [0u8; MAX_ENTRY_NAME_LEN];
        bytes[..src.len()].copy_from_slice(src);
        Ok(Self::from_parts(bytes, src.len() as u8))
    }

    /// Validated name as a UTF-8/ASCII string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    /// Validated name as a byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// Byte length of this entry name.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Always `false` for a valid [`EntryName`].
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EntryName({:?})", self.as_str())
    }
}

impl fmt::Display for EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Immutable `(name, kind, ContentHash)` entry inside a [`PathTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TreeEntry {
    name: EntryName,
    kind: EntryKind,
    hash: ContentHash,
}

impl TreeEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(name: EntryName, kind: EntryKind, hash: ContentHash) -> Self {
        Self { name, kind, hash }
    }

    /// Validated entry name.
    #[must_use]
    pub const fn name(&self) -> &EntryName {
        &self.name
    }

    /// Entry kind (`Blob`, `Executable`, or `Tree`).
    #[must_use]
    pub const fn kind(&self) -> EntryKind {
        self.kind
    }

    /// SHA-256 content address of the referenced blob or child [`PathTree`].
    #[must_use]
    pub const fn hash(&self) -> ContentHash {
        self.hash
    }

    /// Compares two entries using Git's canonical tree sort rule (trees sort as `"name/"`).
    #[must_use]
    pub fn cmp_git(&self, other: &Self) -> Ordering {
        let a = self.name.as_bytes();
        let b = other.name.as_bytes();
        let min_len = a.len().min(b.len());
        match a[..min_len].cmp(&b[..min_len]) {
            Ordering::Equal => {
                let a_next = a.get(min_len).copied().or_else(|| {
                    if self.kind.is_tree() {
                        Some(b'/')
                    } else {
                        None
                    }
                });
                let b_next = b.get(min_len).copied().or_else(|| {
                    if other.kind.is_tree() {
                        Some(b'/')
                    } else {
                        None
                    }
                });
                match (a_next, b_next) {
                    (None, None) => Ordering::Equal,
                    (None, Some(_)) => Ordering::Less,
                    (Some(_), None) => Ordering::Greater,
                    (Some(x), Some(y)) => match x.cmp(&y) {
                        Ordering::Equal => a.len().cmp(&b.len()),
                        ord => ord,
                    },
                }
            }
            ord => ord,
        }
    }
}

/// Immutable, canonically sorted, zero-heap path-tree node (`name -> (EntryKind, ContentHash)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathTree<const MAX_ENTRIES: usize = DEFAULT_MAX_TREE_ENTRIES> {
    entries: [Option<TreeEntry>; MAX_ENTRIES],
    len: usize,
}

impl<const MAX_ENTRIES: usize> PathTree<MAX_ENTRIES> {
    /// Code-free primary constructor from pre-sorted entries.
    #[must_use]
    pub const fn from_parts(entries: [Option<TreeEntry>; MAX_ENTRIES], len: usize) -> Self {
        Self { entries, len }
    }

    /// Secondary constructor creating an empty [`PathTree`].
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX_ENTRIES], 0)
    }

    /// Maximum wire-encoded byte size for this `PathTree`'s capacity.
    #[must_use]
    pub const fn max_encoded_len() -> usize {
        TREE_HEADER_LEN + MAX_ENTRIES * (TREE_ENTRY_WIRE_OVERHEAD + MAX_ENTRY_NAME_LEN)
    }

    /// Number of entries in this tree node.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when this tree node has zero entries.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterates over entries in Git-canonical sorted order.
    pub fn entries(&self) -> impl Iterator<Item = &TreeEntry> {
        self.entries[..self.len].iter().flatten()
    }

    /// Looks up an entry by name.
    #[must_use]
    pub fn get(&self, name: &EntryName) -> Option<&TreeEntry> {
        self.entries().find(|entry| entry.name() == name)
    }

    /// Returns a new immutable [`PathTree`] with `entry` inserted or replaced in canonical order.
    pub fn with_entry(&self, entry: TreeEntry) -> Result<Self, TreeFault> {
        let mut next = [None; MAX_ENTRIES];
        let mut count = 0usize;
        let mut inserted = false;

        for existing in self.entries() {
            if existing.name() == entry.name() {
                continue;
            }
            if !inserted && entry.cmp_git(existing) == Ordering::Less {
                if count >= MAX_ENTRIES {
                    return Err(TreeFault::TreeFull);
                }
                next[count] = Some(entry);
                count += 1;
                inserted = true;
            }
            if count >= MAX_ENTRIES {
                return Err(TreeFault::TreeFull);
            }
            next[count] = Some(*existing);
            count += 1;
        }
        if !inserted {
            if count >= MAX_ENTRIES {
                return Err(TreeFault::TreeFull);
            }
            next[count] = Some(entry);
            count += 1;
        }
        Ok(Self::from_parts(next, count))
    }

    /// Returns a new immutable [`PathTree`] with `name` removed.
    pub fn without_entry(&self, name: &EntryName) -> Result<Self, TreeFault> {
        let mut next = [None; MAX_ENTRIES];
        let mut count = 0usize;
        let mut removed = false;

        for existing in self.entries() {
            if existing.name() == name {
                removed = true;
                continue;
            }
            next[count] = Some(*existing);
            count += 1;
        }
        if !removed {
            return Err(TreeFault::EntryNotFound);
        }
        Ok(Self::from_parts(next, count))
    }

    /// Exact serialized byte length in Badger's canonical binary tree format.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        let mut total = TREE_HEADER_LEN;
        for entry in self.entries() {
            total += TREE_ENTRY_WIRE_OVERHEAD + entry.name().len();
        }
        total
    }

    /// Deterministically serializes this tree into `out`.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, TreeFault> {
        let required = self.encoded_len();
        if out.len() < required {
            return Err(TreeFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }
        out[..8].copy_from_slice(&TREE_MAGIC);
        out[8..10].copy_from_slice(&(self.len as u16).to_le_bytes());

        let mut cursor = TREE_HEADER_LEN;
        for entry in self.entries() {
            out[cursor] = entry.kind().to_tag();
            cursor += 1;
            let name_bytes = entry.name().as_bytes();
            out[cursor] = name_bytes.len() as u8;
            cursor += 1;
            out[cursor..cursor + name_bytes.len()].copy_from_slice(name_bytes);
            cursor += name_bytes.len();
            out[cursor..cursor + 32].copy_from_slice(entry.hash().as_bytes());
            cursor += 32;
        }
        Ok(cursor)
    }

    /// Decodes a canonical [`PathTree`], rejecting unsorted, duplicate, or malformed payloads.
    pub fn decode(raw: &[u8]) -> Result<Self, TreeFault> {
        if raw.len() < TREE_HEADER_LEN || raw[..8] != TREE_MAGIC {
            return Err(TreeFault::CorruptTree);
        }
        let count = usize::from(u16::from_le_bytes([raw[8], raw[9]]));
        if count > MAX_ENTRIES {
            return Err(TreeFault::TreeFull);
        }

        let mut entries = [None; MAX_ENTRIES];
        let mut cursor = TREE_HEADER_LEN;
        let mut prev: Option<TreeEntry> = None;

        for slot in entries.iter_mut().take(count) {
            if cursor + 2 > raw.len() {
                return Err(TreeFault::CorruptTree);
            }
            let kind = EntryKind::from_tag(raw[cursor]).ok_or(TreeFault::CorruptTree)?;
            cursor += 1;
            let name_len = usize::from(raw[cursor]);
            cursor += 1;
            if cursor + name_len + 32 > raw.len() {
                return Err(TreeFault::CorruptTree);
            }
            let name_str = core::str::from_utf8(&raw[cursor..cursor + name_len])
                .map_err(|_| TreeFault::CorruptTree)?;
            let name = EntryName::parse(name_str)?;
            cursor += name_len;
            let hash =
                ContentHash::from_slice(&raw[cursor..cursor + 32]).ok_or(TreeFault::CorruptTree)?;
            cursor += 32;

            let entry = TreeEntry::new(name, kind, hash);
            if let Some(p) = prev {
                if p.name() == entry.name() || p.cmp_git(&entry) != Ordering::Less {
                    return Err(TreeFault::CorruptTree);
                }
            }
            prev = Some(entry);
            *slot = Some(entry);
        }
        if cursor != raw.len() {
            return Err(TreeFault::CorruptTree);
        }
        Ok(Self::from_parts(entries, count))
    }

    /// Deterministic SHA-256 content address of this canonical tree encoding.
    pub fn content_hash(&self) -> Result<ContentHash, TreeFault> {
        let mut buf = [0u8; DEFAULT_TREE_WIRE_BYTES];
        let required = self.encoded_len();
        if required > buf.len() {
            return Err(TreeFault::BufferTooSmall {
                required,
                provided: buf.len(),
            });
        }
        let n = self.encode(&mut buf)?;
        Ok(ContentHash::of(&buf[..n]))
    }
}

impl<const MAX_ENTRIES: usize> Default for PathTree<MAX_ENTRIES> {
    fn default() -> Self {
        Self::empty()
    }
}

/// Git SHA-256 *tree* object projection (`"tree <size>\0<mode> <name>\0<32-byte hash>..."`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitTreeObject<const MAX_ENTRIES: usize = DEFAULT_MAX_TREE_ENTRIES> {
    tree: PathTree<MAX_ENTRIES>,
}

impl<const MAX_ENTRIES: usize> GitTreeObject<MAX_ENTRIES> {
    /// Code-free primary constructor wrapping an immutable [`PathTree`].
    #[must_use]
    pub const fn new(tree: PathTree<MAX_ENTRIES>) -> Self {
        Self { tree }
    }

    /// Inner [`PathTree`].
    #[must_use]
    pub const fn tree(&self) -> &PathTree<MAX_ENTRIES> {
        &self.tree
    }

    /// Byte length of the Git tree body (excluding the `"tree <len>\0"` object header).
    #[must_use]
    pub fn body_len(&self) -> usize {
        let mut total = 0usize;
        for entry in self.tree.entries() {
            // "<mode> <name>\0<32-byte-sha256>"
            total += entry.kind().git_mode().len() + 1 + entry.name().len() + 1 + 32;
        }
        total
    }

    /// Encodes the full Git SHA-256 tree object (`"tree <len>\0<body>"`) into `out`.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, TreeFault> {
        let body_len = self.body_len();
        let mut dec_buf = [0u8; 10];
        let header_num = format_usize(body_len, &mut dec_buf);
        let header_len = 5 + header_num.len() + 1; // "tree " + digits + '\0'
        let required = header_len + body_len;
        if out.len() < required {
            return Err(TreeFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }

        out[..5].copy_from_slice(b"tree ");
        out[5..5 + header_num.len()].copy_from_slice(header_num);
        out[5 + header_num.len()] = 0;
        let mut cursor = header_len;

        for entry in self.tree.entries() {
            let mode = entry.kind().git_mode().as_bytes();
            out[cursor..cursor + mode.len()].copy_from_slice(mode);
            cursor += mode.len();
            out[cursor] = b' ';
            cursor += 1;
            let name = entry.name().as_bytes();
            out[cursor..cursor + name.len()].copy_from_slice(name);
            cursor += name.len();
            out[cursor] = 0;
            cursor += 1;
            out[cursor..cursor + 32].copy_from_slice(entry.hash().as_bytes());
            cursor += 32;
        }
        Ok(cursor)
    }

    /// Computes the Git SHA-256 object ID (`SHA256("tree <len>\0<body>")`) for this tree.
    pub fn object_id(&self) -> Result<ContentHash, TreeFault> {
        let mut buf = [0u8; DEFAULT_TREE_WIRE_BYTES];
        let n = self.encode(&mut buf)?;
        Ok(ContentHash::of(&buf[..n]))
    }

    /// Decodes a canonical Git SHA-256 tree object into a verified [`GitTreeObject`].
    pub fn decode(raw: &[u8]) -> Result<Self, TreeFault> {
        let rest = raw.strip_prefix(b"tree ").ok_or(TreeFault::CorruptTree)?;
        let nul_pos = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or(TreeFault::CorruptTree)?;
        let body_len = parse_usize(&rest[..nul_pos]).ok_or(TreeFault::CorruptTree)?;
        let body = &rest[nul_pos + 1..];
        if body.len() != body_len {
            return Err(TreeFault::CorruptTree);
        }

        let mut entries = [None; MAX_ENTRIES];
        let mut count = 0usize;
        let mut cursor = 0usize;
        let mut prev: Option<TreeEntry> = None;

        while cursor < body.len() {
            if count >= MAX_ENTRIES {
                return Err(TreeFault::TreeFull);
            }
            let space_rel = body[cursor..]
                .iter()
                .position(|&b| b == b' ')
                .ok_or(TreeFault::CorruptTree)?;
            let kind = EntryKind::from_git_mode(&body[cursor..cursor + space_rel])
                .ok_or(TreeFault::CorruptTree)?;
            cursor += space_rel + 1;

            let nul_rel = body[cursor..]
                .iter()
                .position(|&b| b == 0)
                .ok_or(TreeFault::CorruptTree)?;
            let name_str = core::str::from_utf8(&body[cursor..cursor + nul_rel])
                .map_err(|_| TreeFault::CorruptTree)?;
            let name = EntryName::parse(name_str)?;
            cursor += nul_rel + 1;

            if cursor + 32 > body.len() {
                return Err(TreeFault::CorruptTree);
            }
            let hash = ContentHash::from_slice(&body[cursor..cursor + 32])
                .ok_or(TreeFault::CorruptTree)?;
            cursor += 32;

            let entry = TreeEntry::new(name, kind, hash);
            if let Some(p) = prev {
                if p.name() == entry.name() || p.cmp_git(&entry) != Ordering::Less {
                    return Err(TreeFault::CorruptTree);
                }
            }
            prev = Some(entry);
            entries[count] = Some(entry);
            count += 1;
        }

        Ok(Self::new(PathTree::from_parts(entries, count)))
    }
}

fn format_usize(mut value: usize, buf: &mut [u8; 10]) -> &[u8] {
    if value == 0 {
        buf[9] = b'0';
        return &buf[9..];
    }
    let mut i = buf.len();
    while value > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    &buf[i..]
}

fn parse_usize(raw: &[u8]) -> Option<usize> {
    if raw.is_empty() {
        return None;
    }
    let mut acc = 0usize;
    for &b in raw {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(usize::from(b - b'0'))?;
    }
    Some(acc)
}

/// Polymorphic contract for content-addressed blob and [`PathTree`] storage.
pub trait ContentVault {
    /// Stores an immutable blob and returns its SHA-256 [`ContentHash`].
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault>;

    /// Reads and verifies a blob into `out`, returning its byte length.
    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault>;

    /// Stores a canonical [`PathTree`] and returns its SHA-256 [`ContentHash`].
    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault>;

    /// Reads and validates a [`PathTree`] by its [`ContentHash`].
    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault>;

    /// Pins a root [`ContentHash`] so garbage collection retains reachable objects.
    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault>;

    /// Releases a previously pinned [`ContentHash`].
    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault>;

    /// Free writable capacity indicator used by transparent GC decorators.
    fn writable_free_blocks(&self) -> u64;

    /// Runs crash-safe garbage collection on unreferenced objects.
    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault>;

    /// Atomically commits staged content objects.
    fn commit(&mut self) -> Result<(), TreeFault>;
}

impl<V: ContentVault + ?Sized> ContentVault for &mut V {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        (**self).put_blob(data)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        (**self).get_blob(hash, out)
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        (**self).put_tree(tree)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        (**self).get_tree(hash)
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        (**self).pin(hash)
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        (**self).unpin(hash)
    }

    fn writable_free_blocks(&self) -> u64 {
        (**self).writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        (**self).collect_garbage()
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        (**self).commit()
    }
}

/// [`ContentVault`] backed directly by `badger-store`'s copy-on-write [`ObjectStore`].
pub struct StoreContentVault<S> {
    store: S,
}

impl<S> StoreContentVault<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(store: S) -> Self {
        Self { store }
    }

    /// Borrows the underlying [`ObjectStore`].
    #[must_use]
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// Mutably borrows the underlying [`ObjectStore`].
    #[must_use]
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    /// Consumes the vault and returns the wrapped [`ObjectStore`].
    #[must_use]
    pub fn into_store(self) -> S {
        self.store
    }
}

impl<S: ObjectStore> ContentVault for StoreContentVault<S> {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        Ok(self.store.put_object(data)?)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        match self.store.read_object(hash, out) {
            Ok(n) => Ok(n),
            Err(StoreFault::MissingChunk(m)) => Err(TreeFault::MissingObject(m)),
            Err(err) => Err(TreeFault::Store(err)),
        }
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        let mut buf = [0u8; DEFAULT_TREE_WIRE_BYTES];
        let len = tree.encode(&mut buf)?;
        Ok(self.store.put_object(&buf[..len])?)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        let mut buf = [0u8; DEFAULT_TREE_WIRE_BYTES];
        let n = self.get_blob(hash, &mut buf)?;
        PathTree::decode(&buf[..n])
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        Ok(self.store.pin_root(hash)?)
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        Ok(self.store.unpin_root(hash)?)
    }

    fn writable_free_blocks(&self) -> u64 {
        self.store.stats().writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        Ok(self.store.collect_garbage()?)
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        let _ = self.store.commit()?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct StoredObject<const OBJ_BYTES: usize> {
    hash: ContentHash,
    data: [u8; OBJ_BYTES],
    len: usize,
    pinned: bool,
    is_tree: bool,
}

/// Deterministic zero-heap in-memory fake [`ContentVault`] for Elegant Objects unit tests.
pub struct FakeContentVault<const CAP: usize = 64, const OBJ_BYTES: usize = DEFAULT_TREE_WIRE_BYTES>
{
    objects: [Option<StoredObject<OBJ_BYTES>>; CAP],
    commits: u64,
    gc_runs: u32,
    simulated_free_blocks: u64,
}

impl<const CAP: usize, const OBJ_BYTES: usize> FakeContentVault<CAP, OBJ_BYTES> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(simulated_free_blocks: u64) -> Self {
        Self {
            objects: [None; CAP],
            commits: 0,
            gc_runs: 0,
            simulated_free_blocks,
        }
    }

    /// Number of distinct deduplicated objects stored.
    #[must_use]
    pub fn object_count(&self) -> usize {
        self.objects.iter().filter(|slot| slot.is_some()).count()
    }

    /// Number of commits performed.
    #[must_use]
    pub const fn commits(&self) -> u64 {
        self.commits
    }

    /// Number of garbage-collection runs triggered.
    #[must_use]
    pub const fn gc_runs(&self) -> u32 {
        self.gc_runs
    }

    /// Adjusts the simulated writable free block count for transparent-GC testing.
    pub fn set_free_blocks(&mut self, free: u64) {
        self.simulated_free_blocks = free;
    }

    fn store_bytes(&mut self, data: &[u8], is_tree: bool) -> Result<ContentHash, TreeFault> {
        if data.len() > OBJ_BYTES {
            return Err(TreeFault::BufferTooSmall {
                required: data.len(),
                provided: OBJ_BYTES,
            });
        }
        let hash = ContentHash::of(data);
        if self.objects.iter().flatten().any(|obj| obj.hash == hash) {
            return Ok(hash);
        }
        let slot = self
            .objects
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(TreeFault::TreeFull)?;
        let mut buf = [0u8; OBJ_BYTES];
        buf[..data.len()].copy_from_slice(data);
        *slot = Some(StoredObject {
            hash,
            data: buf,
            len: data.len(),
            pinned: false,
            is_tree,
        });
        self.simulated_free_blocks = self.simulated_free_blocks.saturating_sub(1);
        Ok(hash)
    }
}

impl<const CAP: usize, const OBJ_BYTES: usize> Default for FakeContentVault<CAP, OBJ_BYTES> {
    fn default() -> Self {
        Self::new(CAP as u64)
    }
}

impl<const CAP: usize, const OBJ_BYTES: usize> ContentVault for FakeContentVault<CAP, OBJ_BYTES> {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        self.store_bytes(data, false)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        let obj = self
            .objects
            .iter()
            .flatten()
            .find(|o| o.hash == hash)
            .ok_or(TreeFault::MissingObject(hash))?;
        if out.len() < obj.len {
            return Err(TreeFault::BufferTooSmall {
                required: obj.len,
                provided: out.len(),
            });
        }
        out[..obj.len].copy_from_slice(&obj.data[..obj.len]);
        Ok(obj.len)
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        let mut buf = [0u8; DEFAULT_TREE_WIRE_BYTES];
        let len = tree.encode(&mut buf)?;
        self.store_bytes(&buf[..len], true)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        let mut buf = [0u8; DEFAULT_TREE_WIRE_BYTES];
        let len = self.get_blob(hash, &mut buf)?;
        PathTree::decode(&buf[..len])
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        let obj = self
            .objects
            .iter_mut()
            .flatten()
            .find(|o| o.hash == hash)
            .ok_or(TreeFault::MissingObject(hash))?;
        obj.pinned = true;
        Ok(())
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        let obj = self
            .objects
            .iter_mut()
            .flatten()
            .find(|o| o.hash == hash)
            .ok_or(TreeFault::MissingObject(hash))?;
        obj.pinned = false;
        Ok(())
    }

    fn writable_free_blocks(&self) -> u64 {
        self.simulated_free_blocks
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        let mut reclaimed = 0u64;
        for slot in &mut self.objects {
            if let Some(obj) = slot {
                if !obj.pinned && !obj.is_tree {
                    *slot = None;
                    reclaimed += 1;
                    self.simulated_free_blocks = self.simulated_free_blocks.saturating_add(1);
                }
            }
        }
        self.gc_runs += 1;
        Ok(GcReport::new(reclaimed, 0, 1))
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        self.commits += 1;
        Ok(())
    }
}

/// Decorator enforcing read-only access on any [`ContentVault`].
pub struct ReadOnlyContentVault<V> {
    inner: V,
}

impl<V> ReadOnlyContentVault<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: V) -> Self {
        Self { inner }
    }

    /// Borrows the wrapped vault.
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.inner
    }
}

impl<V: ContentVault> ContentVault for ReadOnlyContentVault<V> {
    fn put_blob(&mut self, _data: &[u8]) -> Result<ContentHash, TreeFault> {
        Err(TreeFault::ReadOnly)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        self.inner.get_blob(hash, out)
    }

    fn put_tree(&mut self, _tree: &PathTree) -> Result<ContentHash, TreeFault> {
        Err(TreeFault::ReadOnly)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        self.inner.get_tree(hash)
    }

    fn pin(&mut self, _hash: ContentHash) -> Result<(), TreeFault> {
        Err(TreeFault::ReadOnly)
    }

    fn unpin(&mut self, _hash: ContentHash) -> Result<(), TreeFault> {
        Err(TreeFault::ReadOnly)
    }

    fn writable_free_blocks(&self) -> u64 {
        self.inner.writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        Err(TreeFault::ReadOnly)
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        Err(TreeFault::ReadOnly)
    }
}

/// Decorator caching recently decoded [`PathTree`] nodes by [`ContentHash`] in a fixed ring.
pub struct CachedTreeVault<V, const SLOTS: usize = 8> {
    inner: V,
    entries: [Option<(ContentHash, PathTree)>; SLOTS],
    next_evict: usize,
    hits: u64,
    misses: u64,
}

impl<V, const SLOTS: usize> CachedTreeVault<V, SLOTS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: V) -> Self {
        Self {
            inner,
            entries: [None; SLOTS],
            next_evict: 0,
            hits: 0,
            misses: 0,
        }
    }

    /// Borrows the wrapped vault.
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.inner
    }

    /// Mutably borrows the wrapped vault.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut V {
        &mut self.inner
    }

    /// Cache hits observed for [`PathTree`] reads.
    #[must_use]
    pub const fn hits(&self) -> u64 {
        self.hits
    }

    /// Cache misses observed for [`PathTree`] reads.
    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses
    }

    fn insert_cache(&mut self, hash: ContentHash, tree: PathTree) {
        if SLOTS == 0 {
            return;
        }
        if self.entries.iter().flatten().any(|(h, _)| *h == hash) {
            return;
        }
        self.entries[self.next_evict] = Some((hash, tree));
        self.next_evict = (self.next_evict + 1) % SLOTS;
    }
}

impl<V: ContentVault, const SLOTS: usize> ContentVault for CachedTreeVault<V, SLOTS> {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        self.inner.put_blob(data)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        self.inner.get_blob(hash, out)
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        let hash = self.inner.put_tree(tree)?;
        self.insert_cache(hash, *tree);
        Ok(hash)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        if let Some((_, tree)) = self.entries.iter().flatten().find(|(h, _)| *h == hash) {
            self.hits += 1;
            return Ok(*tree);
        }
        self.misses += 1;
        let tree = self.inner.get_tree(hash)?;
        self.insert_cache(hash, tree);
        Ok(tree)
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.inner.pin(hash)
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.inner.unpin(hash)
    }

    fn writable_free_blocks(&self) -> u64 {
        self.inner.writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        self.inner.collect_garbage()
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        self.inner.commit()
    }
}

/// Decorator providing transparent garbage collection when writable free space drops to `threshold`.
pub struct AutoGcContentVault<V> {
    inner: V,
    free_threshold: u64,
    auto_gc_runs: u32,
}

impl<V> AutoGcContentVault<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: V, free_threshold: u64) -> Self {
        Self {
            inner,
            free_threshold,
            auto_gc_runs: 0,
        }
    }

    /// Borrows the wrapped vault.
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.inner
    }

    /// Mutably borrows the wrapped vault.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut V {
        &mut self.inner
    }

    /// Number of automatic garbage collection cycles triggered.
    #[must_use]
    pub const fn auto_gc_runs(&self) -> u32 {
        self.auto_gc_runs
    }
}

impl<V: ContentVault> ContentVault for AutoGcContentVault<V> {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        if self.inner.writable_free_blocks() <= self.free_threshold {
            let _ = self.inner.commit();
            if self.inner.collect_garbage().is_ok() {
                self.auto_gc_runs += 1;
            }
        }
        self.inner.put_blob(data)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        self.inner.get_blob(hash, out)
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        if self.inner.writable_free_blocks() <= self.free_threshold {
            let _ = self.inner.commit();
            if self.inner.collect_garbage().is_ok() {
                self.auto_gc_runs += 1;
            }
        }
        self.inner.put_tree(tree)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        self.inner.get_tree(hash)
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.inner.pin(hash)
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.inner.unpin(hash)
    }

    fn writable_free_blocks(&self) -> u64 {
        self.inner.writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        self.inner.collect_garbage()
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        self.inner.commit()?;
        if self.inner.writable_free_blocks() <= self.free_threshold {
            let _ = self.inner.collect_garbage()?;
            self.auto_gc_runs += 1;
        }
        Ok(())
    }
}

/// Immutable audit record emitted by [`AuditedContentVault`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentAuditEvent {
    /// Stored a content-addressed blob.
    PutBlob(ContentHash),
    /// Read a content-addressed blob.
    GetBlob(ContentHash),
    /// Stored a canonical [`PathTree`].
    PutTree(ContentHash),
    /// Read a canonical [`PathTree`].
    GetTree(ContentHash),
    /// Pinned a root hash.
    Pin(ContentHash),
    /// Unpinned a root hash.
    Unpin(ContentHash),
    /// Executed garbage collection.
    GarbageCollect(u64),
    /// Committed staged objects.
    Commit,
}

/// Generic polymorphic sink collecting immutable audit events of type `E`.
pub trait AuditSink<E> {
    /// Appends an immutable audit event.
    fn record(&mut self, event: E);
}

/// Fixed-capacity zero-heap ring log implementing [`AuditSink<E>`] for any audit event type `E`.
pub struct RingAuditLog<E, const CAP: usize = DEFAULT_CONTENT_AUDIT_CAP> {
    events: [Option<E>; CAP],
    cursor: usize,
    total: u64,
}

impl<E: Copy, const CAP: usize> RingAuditLog<E, CAP> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events: [None; CAP],
            cursor: 0,
            total: 0,
        }
    }

    /// Total events logged (including overwritten ring entries).
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }

    /// Iterates over currently retained audit events.
    pub fn events(&self) -> impl Iterator<Item = E> + '_ {
        self.events.iter().flatten().copied()
    }
}

impl<E: Copy, const CAP: usize> Default for RingAuditLog<E, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Copy, const CAP: usize> AuditSink<E> for RingAuditLog<E, CAP> {
    fn record(&mut self, event: E) {
        if CAP > 0 {
            self.events[self.cursor] = Some(event);
            self.cursor = (self.cursor + 1) % CAP;
        }
        self.total += 1;
    }
}

/// Ring log specialization for [`ContentAuditEvent`].
pub type RingContentLog<const CAP: usize = DEFAULT_CONTENT_AUDIT_CAP> =
    RingAuditLog<ContentAuditEvent, CAP>;

/// Decorator recording all [`ContentVault`] operations into an [`AuditSink<ContentAuditEvent>`].
pub struct AuditedContentVault<V, S> {
    inner: V,
    sink: S,
}

impl<V, S> AuditedContentVault<V, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: V, sink: S) -> Self {
        Self { inner, sink }
    }

    /// Borrows the wrapped vault.
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.inner
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<V: ContentVault, S: AuditSink<ContentAuditEvent>> ContentVault for AuditedContentVault<V, S> {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        let h = self.inner.put_blob(data)?;
        self.sink.record(ContentAuditEvent::PutBlob(h));
        Ok(h)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        let n = self.inner.get_blob(hash, out)?;
        self.sink.record(ContentAuditEvent::GetBlob(hash));
        Ok(n)
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        let h = self.inner.put_tree(tree)?;
        self.sink.record(ContentAuditEvent::PutTree(h));
        Ok(h)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        let tree = self.inner.get_tree(hash)?;
        self.sink.record(ContentAuditEvent::GetTree(hash));
        Ok(tree)
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.inner.pin(hash)?;
        self.sink.record(ContentAuditEvent::Pin(hash));
        Ok(())
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.inner.unpin(hash)?;
        self.sink.record(ContentAuditEvent::Unpin(hash));
        Ok(())
    }

    fn writable_free_blocks(&self) -> u64 {
        self.inner.writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        let rep = self.inner.collect_garbage()?;
        self.sink
            .record(ContentAuditEvent::GarbageCollect(rep.reclaimed_blocks()));
        Ok(rep)
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        self.inner.commit()?;
        self.sink.record(ContentAuditEvent::Commit);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use badger_store::{FakeRamDisk, LogStore};

    use super::*;

    #[test]
    fn entry_name_blocks_traversal_and_separators() {
        assert!(EntryName::parse("Cargo.toml").is_ok());
        assert!(EntryName::parse(".git").is_ok());
        assert_eq!(EntryName::parse(""), Err(TreeFault::InvalidEntryName));
        assert_eq!(EntryName::parse("."), Err(TreeFault::InvalidEntryName));
        assert_eq!(EntryName::parse(".."), Err(TreeFault::InvalidEntryName));
        assert_eq!(
            EntryName::parse("src/main.rs"),
            Err(TreeFault::InvalidEntryName)
        );
        assert_eq!(
            EntryName::parse("bad\\name"),
            Err(TreeFault::InvalidEntryName)
        );
    }

    #[test]
    fn path_tree_sorts_canonically_like_git_and_roundtrips_git_tree_object() {
        let h_file = ContentHash::of(b"main");
        let h_dir = ContentHash::of(b"dir-tree");
        let h_dash = ContentHash::of(b"foo-bar");

        let tree = PathTree::<DEFAULT_MAX_TREE_ENTRIES>::empty()
            .with_entry(TreeEntry::new(
                EntryName::parse("foo-bar").unwrap(),
                EntryKind::Blob,
                h_dash,
            ))
            .unwrap()
            .with_entry(TreeEntry::new(
                EntryName::parse("foo").unwrap(),
                EntryKind::Tree,
                h_dir,
            ))
            .unwrap()
            .with_entry(TreeEntry::new(
                EntryName::parse("Cargo.toml").unwrap(),
                EntryKind::Executable,
                h_file,
            ))
            .unwrap();

        // Git sort rule: "Cargo.toml" ('C' < 'f'), then "foo-bar" ('-' = 0x2D < '/' = 0x2F), then "foo/"
        let names: [&str; 3] = {
            let mut it = tree.entries();
            [
                it.next().unwrap().name().as_str(),
                it.next().unwrap().name().as_str(),
                it.next().unwrap().name().as_str(),
            ]
        };
        assert_eq!(names, ["Cargo.toml", "foo-bar", "foo"]);

        let mut wire = [0u8; 512];
        let wlen = tree.encode(&mut wire).unwrap();
        assert_eq!(PathTree::decode(&wire[..wlen]).unwrap(), tree);

        let git_obj = GitTreeObject::new(tree);
        let mut git_buf = [0u8; 512];
        let glen = git_obj.encode(&mut git_buf).unwrap();
        assert!(git_buf[..glen].starts_with(b"tree "));
        let decoded_git = GitTreeObject::decode(&git_buf[..glen]).unwrap();
        assert_eq!(decoded_git.tree(), &tree);
    }

    #[test]
    fn stacked_content_vault_decorators_cache_enforce_readonly_auto_gc_and_audit() {
        let disk = FakeRamDisk::<128>::new();
        let store = LogStore::<_, 128, 32, 16, 4>::format(disk, 8).unwrap();
        let mut vault = StoreContentVault::new(store);
        let mut cached = CachedTreeVault::<_, 4>::new(&mut vault as &mut dyn ContentVault);
        let blob_hash = {
            let mut auto_gc = AutoGcContentVault::new(&mut cached as &mut dyn ContentVault, 100);
            let mut audited = AuditedContentVault::new(
                &mut auto_gc as &mut dyn ContentVault,
                RingContentLog::<16>::new(),
            );

            let blob_hash = audited.put_blob(b"fn main() {}").unwrap();
            let tree = PathTree::empty()
                .with_entry(TreeEntry::new(
                    EntryName::parse("main.rs").unwrap(),
                    EntryKind::Blob,
                    blob_hash,
                ))
                .unwrap();
            let tree_hash = audited.put_tree(&tree).unwrap();
            audited.pin(tree_hash).unwrap();
            audited.commit().unwrap();

            // Cache hit on get_tree after put_tree
            assert_eq!(audited.get_tree(tree_hash).unwrap(), tree);
            assert!(audited.sink().total() >= 4);

            // ReadOnly decorator blocks mutation
            let mut ro = ReadOnlyContentVault::new(&mut audited as &mut dyn ContentVault);
            assert_eq!(ro.put_blob(b"nope"), Err(TreeFault::ReadOnly));
            let mut buf = [0u8; 32];
            let n = ro.get_blob(blob_hash, &mut buf).unwrap();
            assert_eq!(&buf[..n], b"fn main() {}");
            blob_hash
        };
        assert_eq!(cached.hits(), 1);
        let _ = blob_hash;
    }
}
