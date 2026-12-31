//! Project objects, capability-gated [`ProjectTreePortal`]s, time-travel [`ProjectSnapshot`]s,
//! and composable Elegant Objects decorators (`GatedProjectPortal`,
//! `SubtreeScopedPortal`, `AuditedProjectPortal`).

use core::fmt;
use core::num::NonZeroU64;

use badger_store::ContentHash;

use crate::path::{AppId, PathFault, RealmId, ScopedPath, MAX_PATH_LEN};
use crate::tree::{
    AuditSink, ContentVault, EntryKind, EntryName, PathTree, RingAuditLog, TreeEntry, TreeFault,
};

/// Maximum directory nesting depth inside a project path-tree (`8`).
pub const MAX_PROJECT_DEPTH: usize = 8;

/// Default maximum active project portals in [`ProjectPortalRegistry`] (`16`).
pub const DEFAULT_MAX_PROJECTS: usize = 16;

/// Default capacity of [`RingProjectLog`].
pub const DEFAULT_PROJECT_AUDIT_CAP: usize = 32;

/// Strongly typed non-zero project identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectId(NonZeroU64);

impl ProjectId {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_non_zero(id: NonZeroU64) -> Self {
        Self(id)
    }

    /// Secondary constructor rejecting `0`.
    #[must_use]
    pub const fn new(id: u64) -> Option<Self> {
        match NonZeroU64::new(id) {
            Some(nz) => Some(Self::from_non_zero(nz)),
            None => None,
        }
    }

    /// Raw 64-bit project identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "project#{}", self.raw())
    }
}

/// Access rights carried by a [`ProjectCap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectRights {
    /// Grantee may read files, list entries, and inspect snapshots inside the project.
    ReadOnly,
    /// Grantee may also write/remove files and switch snapshots inside the project.
    ReadWrite,
}

impl ProjectRights {
    /// Monotonically attenuates rights (`ReadWrite -> ReadOnly` allowed; escalation denied).
    pub const fn attenuate(self, target: Self) -> Result<Self, ProjectFault> {
        match (self, target) {
            (Self::ReadWrite, Self::ReadWrite) => Ok(Self::ReadWrite),
            (Self::ReadWrite | Self::ReadOnly, Self::ReadOnly) => Ok(Self::ReadOnly),
            (Self::ReadOnly, Self::ReadWrite) => Err(ProjectFault::EscalationDenied),
        }
    }

    /// Returns `true` if mutations are permitted.
    #[must_use]
    pub const fn allows_write(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// Unforgeable capability scoped strictly to one [`ProjectId`] inside a [`RealmId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectCap {
    project: ProjectId,
    realm: RealmId,
    grantee: AppId,
    rights: ProjectRights,
    generation: u64,
}

impl ProjectCap {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        project: ProjectId,
        realm: RealmId,
        grantee: AppId,
        rights: ProjectRights,
        generation: u64,
    ) -> Self {
        Self {
            project,
            realm,
            grantee,
            rights,
            generation,
        }
    }

    /// Target project identifier.
    #[must_use]
    pub const fn project(self) -> ProjectId {
        self.project
    }

    /// Owning user realm.
    #[must_use]
    pub const fn realm(self) -> RealmId {
        self.realm
    }

    /// Authorized grantee application.
    #[must_use]
    pub const fn grantee(self) -> AppId {
        self.grantee
    }

    /// Rights carried by this capability.
    #[must_use]
    pub const fn rights(self) -> ProjectRights {
        self.rights
    }

    /// Generation stamp preventing stale capability replay.
    #[must_use]
    pub const fn generation(self) -> u64 {
        self.generation
    }

    /// Monotonically attenuates this capability handle.
    pub const fn attenuate(self, target: ProjectRights) -> Result<Self, ProjectFault> {
        match self.rights.attenuate(target) {
            Ok(reduced) => Ok(Self::new(
                self.project,
                self.realm,
                self.grantee,
                reduced,
                self.generation,
            )),
            Err(fault) => Err(fault),
        }
    }
}

/// Immutable snapshot handle enabling deterministic time travel to any prior project tree root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectSnapshot {
    project: ProjectId,
    root_tree: ContentHash,
    parent: Option<ContentHash>,
    sequence: u64,
}

impl ProjectSnapshot {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        project: ProjectId,
        root_tree: ContentHash,
        parent: Option<ContentHash>,
        sequence: u64,
    ) -> Self {
        Self {
            project,
            root_tree,
            parent,
            sequence,
        }
    }

    /// Project this snapshot belongs to.
    #[must_use]
    pub const fn project(self) -> ProjectId {
        self.project
    }

    /// Content-addressed [`PathTree`] root hash of this snapshot.
    #[must_use]
    pub const fn root_tree(self) -> ContentHash {
        self.root_tree
    }

    /// Previous snapshot root hash, if any.
    #[must_use]
    pub const fn parent(self) -> Option<ContentHash> {
        self.parent
    }

    /// Monotonic snapshot counter within the portal session.
    #[must_use]
    pub const fn sequence(self) -> u64 {
        self.sequence
    }
}

/// Flattened deterministic path-tree projection entry (`ScopedPath -> (EntryKind, ContentHash)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectedEntry {
    path: ScopedPath,
    kind: EntryKind,
    hash: ContentHash,
}

impl ProjectedEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(path: ScopedPath, kind: EntryKind, hash: ContentHash) -> Self {
        Self { path, kind, hash }
    }

    /// Relative validated path within the project root.
    #[must_use]
    pub const fn path(&self) -> &ScopedPath {
        &self.path
    }

    /// Entry kind (`Blob` or `Executable`).
    #[must_use]
    pub const fn kind(&self) -> EntryKind {
        self.kind
    }

    /// SHA-256 content hash of the file blob.
    #[must_use]
    pub const fn hash(&self) -> ContentHash {
        self.hash
    }
}

/// Typed failure raised by [`ProjectTreePortal`] and [`ProjectPortalRegistry`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectFault {
    /// Underlying path validation failed.
    InvalidPath(PathFault),
    /// Underlying content-addressed tree/vault fault.
    Tree(TreeFault),
    /// Requested file or directory does not exist in the project tree.
    NotFound,
    /// Expected a file blob, found a directory subtree.
    NotAFile,
    /// Expected a directory subtree, found a file blob.
    NotADirectory,
    /// Path nesting exceeds [`MAX_PROJECT_DEPTH`].
    TooDeep,
    /// Mutation rejected because the capability or portal is read-only.
    ReadOnly,
    /// Operation denied because portal is attenuated to a subdirectory scope.
    ScopeDenied,
    /// Output buffer was too small.
    BufferTooSmall { required: usize, provided: usize },
    /// Project capability was revoked or does not exist.
    RevokedOrNotFound(ProjectId),
    /// Capability generation is stale.
    StaleGeneration,
    /// Grantee mismatch or wrong project binding.
    WrongGrantee,
    /// Attempted to escalate `ReadOnly` rights to `ReadWrite`.
    EscalationDenied,
    /// Portal registry is full.
    RegistryFull,
    /// Sequence counter exhausted.
    IdExhausted,
}

impl From<PathFault> for ProjectFault {
    fn from(fault: PathFault) -> Self {
        Self::InvalidPath(fault)
    }
}

impl From<TreeFault> for ProjectFault {
    fn from(fault: TreeFault) -> Self {
        match fault {
            TreeFault::EntryNotFound | TreeFault::MissingObject(_) => Self::NotFound,
            TreeFault::BufferTooSmall { required, provided } => {
                Self::BufferTooSmall { required, provided }
            }
            TreeFault::ReadOnly => Self::ReadOnly,
            other => Self::Tree(other),
        }
    }
}

impl fmt::Display for ProjectFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(p) => write!(f, "project path error: {p}"),
            Self::Tree(t) => write!(f, "project tree error: {t}"),
            Self::NotFound => f.write_str("project path not found"),
            Self::NotAFile => f.write_str("project path refers to a directory, not a file"),
            Self::NotADirectory => f.write_str("project path segment is a file, not a directory"),
            Self::TooDeep => write!(f, "project path exceeds max depth {MAX_PROJECT_DEPTH}"),
            Self::ReadOnly => f.write_str("write denied on ReadOnly project capability"),
            Self::ScopeDenied => f.write_str("operation denied outside subtree portal scope"),
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "project buffer too small: need {required}, got {provided}"
                )
            }
            Self::RevokedOrNotFound(id) => write!(f, "{id} portal is revoked or not found"),
            Self::StaleGeneration => f.write_str("stale project capability generation"),
            Self::WrongGrantee => f.write_str("project capability grantee mismatch"),
            Self::EscalationDenied => f.write_str("project capability rights escalation denied"),
            Self::RegistryFull => f.write_str("project portal registry is full"),
            Self::IdExhausted => f.write_str("project portal sequence exhausted"),
        }
    }
}

/// Authorization gate validating [`ProjectCap`] grants (revocation & generation checks).
pub trait ProjectGate {
    /// Verifies `cap` for the target `project` and whether write permission is required.
    fn authorize(
        &self,
        cap: &ProjectCap,
        project: ProjectId,
        require_write: bool,
    ) -> Result<(), ProjectFault>;
}

#[derive(Clone, Copy)]
struct ProjectGrantRecord {
    project: ProjectId,
    realm: RealmId,
    grantee: AppId,
    rights: ProjectRights,
    generation: u64,
}

/// Fixed-capacity registry issuing, authorizing, and revoking [`ProjectCap`]s.
pub struct ProjectPortalRegistry<const MAX_GRANTS: usize = DEFAULT_MAX_PROJECTS> {
    records: [Option<ProjectGrantRecord>; MAX_GRANTS],
    next_generation: u64,
}

impl<const MAX_GRANTS: usize> ProjectPortalRegistry<MAX_GRANTS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            records: [None; MAX_GRANTS],
            next_generation: 1,
        }
    }

    /// Issues a scoped [`ProjectCap`] granting `grantee` access to `project` in `realm`.
    pub fn issue(
        &mut self,
        project: ProjectId,
        realm: RealmId,
        grantee: AppId,
        rights: ProjectRights,
    ) -> Result<ProjectCap, ProjectFault> {
        let slot = self
            .records
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(ProjectFault::RegistryFull)?;
        let generation = self.next_generation;
        self.next_generation = self
            .next_generation
            .checked_add(1)
            .ok_or(ProjectFault::IdExhausted)?;
        *slot = Some(ProjectGrantRecord {
            project,
            realm,
            grantee,
            rights,
            generation,
        });
        Ok(ProjectCap::new(project, realm, grantee, rights, generation))
    }

    /// Revokes all active grants for `(realm, project)`.
    pub fn revoke_project(&mut self, realm: RealmId, project: ProjectId) -> usize {
        let mut count = 0usize;
        for slot in &mut self.records {
            if matches!(slot, Some(rec) if rec.realm == realm && rec.project == project) {
                *slot = None;
                count += 1;
            }
        }
        count
    }

    /// Revokes all active grants held by `grantee` in `realm`.
    pub fn revoke_for_app(&mut self, realm: RealmId, grantee: AppId) -> usize {
        let mut count = 0usize;
        for slot in &mut self.records {
            if matches!(slot, Some(rec) if rec.realm == realm && rec.grantee == grantee) {
                *slot = None;
                count += 1;
            }
        }
        count
    }

    /// Returns the count of currently active project grants.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.records.iter().filter(|s| s.is_some()).count()
    }
}

impl<const MAX_GRANTS: usize> Default for ProjectPortalRegistry<MAX_GRANTS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_GRANTS: usize> ProjectGate for ProjectPortalRegistry<MAX_GRANTS> {
    fn authorize(
        &self,
        cap: &ProjectCap,
        project: ProjectId,
        require_write: bool,
    ) -> Result<(), ProjectFault> {
        if cap.project != project {
            return Err(ProjectFault::WrongGrantee);
        }
        let rec = self
            .records
            .iter()
            .flatten()
            .find(|r| {
                r.project == cap.project
                    && r.realm == cap.realm
                    && r.grantee == cap.grantee
                    && r.generation == cap.generation
            })
            .ok_or_else(|| {
                if self
                    .records
                    .iter()
                    .flatten()
                    .any(|r| r.project == cap.project && r.realm == cap.realm)
                {
                    ProjectFault::StaleGeneration
                } else {
                    ProjectFault::RevokedOrNotFound(cap.project)
                }
            })?;
        rec.rights.attenuate(cap.rights)?;
        if require_write && (!cap.rights.allows_write() || !rec.rights.allows_write()) {
            return Err(ProjectFault::ReadOnly);
        }
        Ok(())
    }
}

/// Polymorphic contract for a capability-scoped project exposing a deterministic path-tree view.
pub trait ProjectTreePortal {
    /// Reads the file at `path` into `out`, returning its byte length.
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault>;

    /// Writes (creates or replaces) a file at `path`, returning the new project root [`ContentHash`].
    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault>;

    /// Removes the file at `path` (pruning empty parent trees), returning the new root [`ContentHash`].
    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault>;

    /// Looks up metadata (`EntryKind` + `ContentHash`) for `path`.
    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault>;

    /// Emits the flattened deterministic path-tree projection (`ScopedPath -> ContentHash`).
    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault>;

    /// Current content-addressed root [`PathTree`] hash of this project.
    fn root_hash(&self) -> ContentHash;

    /// Pins and commits the current root, returning an immutable [`ProjectSnapshot`].
    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault>;

    /// Time-travels the portal's view to any valid `PathTree` root hash in the backing vault.
    fn checkout(&mut self, snapshot_root: ContentHash) -> Result<(), ProjectFault>;
}

impl<P: ProjectTreePortal + ?Sized> ProjectTreePortal for &mut P {
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault> {
        (**self).read_file(path, out)
    }

    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault> {
        (**self).write_file(path, kind, data)
    }

    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault> {
        (**self).remove_file(path)
    }

    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        (**self).stat(path)
    }

    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault> {
        (**self).list_entries(out)
    }

    fn root_hash(&self) -> ContentHash {
        (**self).root_hash()
    }

    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault> {
        (**self).snapshot()
    }

    fn checkout(&mut self, snapshot_root: ContentHash) -> Result<(), ProjectFault> {
        (**self).checkout(snapshot_root)
    }
}

/// Copy-on-write hierarchical [`ProjectTreePortal`] backed by any [`ContentVault`].
pub struct VaultProjectPortal<V> {
    vault: V,
    project: ProjectId,
    root_hash: ContentHash,
    last_snapshot: Option<ContentHash>,
    snapshot_seq: u64,
}

impl<V: ContentVault> VaultProjectPortal<V> {
    /// Code-free primary constructor from an existing project root hash.
    #[must_use]
    pub const fn from_root(vault: V, project: ProjectId, root_hash: ContentHash) -> Self {
        Self {
            vault,
            project,
            root_hash,
            last_snapshot: None,
            snapshot_seq: 0,
        }
    }

    /// Secondary constructor initializing a fresh empty project [`PathTree`] in `vault`.
    pub fn create_empty(mut vault: V, project: ProjectId) -> Result<Self, ProjectFault> {
        let root_hash = vault.put_tree(&PathTree::empty())?;
        Ok(Self::from_root(vault, project, root_hash))
    }

    /// Project identifier bound to this portal.
    #[must_use]
    pub const fn project(&self) -> ProjectId {
        self.project
    }

    /// Borrows the underlying [`ContentVault`].
    #[must_use]
    pub const fn vault(&self) -> &V {
        &self.vault
    }

    /// Mutably borrows the underlying [`ContentVault`].
    #[must_use]
    pub fn vault_mut(&mut self) -> &mut V {
        &mut self.vault
    }

    fn split_segments(
        path: &ScopedPath,
    ) -> Result<([Option<EntryName>; MAX_PROJECT_DEPTH], usize), ProjectFault> {
        let mut out = [None; MAX_PROJECT_DEPTH];
        let mut count = 0usize;
        for part in path.as_str().split('/') {
            if count >= MAX_PROJECT_DEPTH {
                return Err(ProjectFault::TooDeep);
            }
            out[count] = Some(EntryName::parse(part).map_err(ProjectFault::Tree)?);
            count += 1;
        }
        Ok((out, count))
    }

    fn resolve_entry(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        let (segs, depth) = Self::split_segments(path)?;
        let mut current_hash = self.root_hash;
        for (idx, seg_opt) in segs.iter().take(depth).enumerate() {
            let seg = seg_opt.ok_or(ProjectFault::NotFound)?;
            let tree = self.vault.get_tree(current_hash)?;
            let entry = tree.get(&seg).ok_or(ProjectFault::NotFound)?;
            if idx + 1 == depth {
                return Ok(*entry);
            }
            if !entry.kind().is_tree() {
                return Err(ProjectFault::NotADirectory);
            }
            current_hash = entry.hash();
        }
        Err(ProjectFault::NotFound)
    }

    fn write_at_depth(
        &mut self,
        tree_hash: ContentHash,
        segs: &[Option<EntryName>],
        file_entry: TreeEntry,
    ) -> Result<ContentHash, ProjectFault> {
        let tree = self.vault.get_tree(tree_hash)?;
        let seg = segs[0].ok_or(ProjectFault::NotFound)?;
        if segs.len() == 1 {
            if let Some(existing) = tree.get(&seg) {
                if existing.kind().is_tree() {
                    return Err(ProjectFault::NotAFile);
                }
            }
            let updated = tree.with_entry(file_entry)?;
            return Ok(self.vault.put_tree(&updated)?);
        }

        let child_hash = match tree.get(&seg) {
            Some(existing) => {
                if !existing.kind().is_tree() {
                    return Err(ProjectFault::NotADirectory);
                }
                existing.hash()
            }
            None => self.vault.put_tree(&PathTree::empty())?,
        };
        let new_child_hash = self.write_at_depth(child_hash, &segs[1..], file_entry)?;
        let updated = tree.with_entry(TreeEntry::new(seg, EntryKind::Tree, new_child_hash))?;
        Ok(self.vault.put_tree(&updated)?)
    }

    fn remove_at_depth(
        &mut self,
        tree_hash: ContentHash,
        segs: &[Option<EntryName>],
    ) -> Result<(ContentHash, bool), ProjectFault> {
        let tree = self.vault.get_tree(tree_hash)?;
        let seg = segs[0].ok_or(ProjectFault::NotFound)?;
        let existing = tree.get(&seg).ok_or(ProjectFault::NotFound)?;
        if segs.len() == 1 {
            if existing.kind().is_tree() {
                return Err(ProjectFault::NotAFile);
            }
            let updated = tree.without_entry(&seg)?;
            let new_hash = self.vault.put_tree(&updated)?;
            return Ok((new_hash, updated.is_empty()));
        }
        if !existing.kind().is_tree() {
            return Err(ProjectFault::NotADirectory);
        }
        let (new_child_hash, child_empty) = self.remove_at_depth(existing.hash(), &segs[1..])?;
        let updated = if child_empty {
            tree.without_entry(&seg)?
        } else {
            tree.with_entry(TreeEntry::new(seg, EntryKind::Tree, new_child_hash))?
        };
        let new_hash = self.vault.put_tree(&updated)?;
        Ok((new_hash, updated.is_empty()))
    }

    fn collect_entries(
        &mut self,
        tree_hash: ContentHash,
        prefix: &str,
        out: &mut [Option<ProjectedEntry>],
        written: &mut usize,
    ) -> Result<(), ProjectFault> {
        let tree = self.vault.get_tree(tree_hash)?;
        for entry in tree.entries() {
            let mut path_buf = [0u8; MAX_PATH_LEN];
            let p_bytes = prefix.as_bytes();
            let n_bytes = entry.name().as_bytes();
            let needed = if p_bytes.is_empty() {
                n_bytes.len()
            } else {
                p_bytes.len() + 1 + n_bytes.len()
            };
            if needed > MAX_PATH_LEN {
                return Err(ProjectFault::InvalidPath(PathFault::TooLong));
            }
            if p_bytes.is_empty() {
                path_buf[..n_bytes.len()].copy_from_slice(n_bytes);
            } else {
                path_buf[..p_bytes.len()].copy_from_slice(p_bytes);
                path_buf[p_bytes.len()] = b'/';
                path_buf[p_bytes.len() + 1..needed].copy_from_slice(n_bytes);
            }
            let path_str = core::str::from_utf8(&path_buf[..needed])
                .map_err(|_| ProjectFault::InvalidPath(PathFault::ForbiddenChar))?;

            if entry.kind().is_tree() {
                self.collect_entries(entry.hash(), path_str, out, written)?;
            } else {
                if *written >= out.len() {
                    return Err(ProjectFault::BufferTooSmall {
                        required: *written + 1,
                        provided: out.len(),
                    });
                }
                let scoped = ScopedPath::parse(path_str)?;
                out[*written] = Some(ProjectedEntry::new(scoped, entry.kind(), entry.hash()));
                *written += 1;
            }
        }
        Ok(())
    }
}

impl<V: ContentVault> ProjectTreePortal for VaultProjectPortal<V> {
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault> {
        let entry = self.resolve_entry(path)?;
        if entry.kind().is_tree() {
            return Err(ProjectFault::NotAFile);
        }
        Ok(self.vault.get_blob(entry.hash(), out)?)
    }

    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault> {
        if kind.is_tree() {
            return Err(ProjectFault::NotAFile);
        }
        let (segs, depth) = Self::split_segments(path)?;
        let last_seg = segs[depth - 1].ok_or(ProjectFault::NotFound)?;
        let blob_hash = self.vault.put_blob(data)?;
        let leaf = TreeEntry::new(last_seg, kind, blob_hash);
        let new_root = self.write_at_depth(self.root_hash, &segs[..depth], leaf)?;
        self.root_hash = new_root;
        Ok(new_root)
    }

    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault> {
        let (segs, depth) = Self::split_segments(path)?;
        let (new_root, _) = self.remove_at_depth(self.root_hash, &segs[..depth])?;
        self.root_hash = new_root;
        Ok(new_root)
    }

    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        self.resolve_entry(path)
    }

    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault> {
        let mut written = 0usize;
        self.collect_entries(self.root_hash, "", out, &mut written)?;
        Ok(written)
    }

    fn root_hash(&self) -> ContentHash {
        self.root_hash
    }

    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault> {
        self.vault.pin(self.root_hash)?;
        self.vault.commit()?;
        self.snapshot_seq += 1;
        let snap = ProjectSnapshot::new(
            self.project,
            self.root_hash,
            self.last_snapshot,
            self.snapshot_seq,
        );
        self.last_snapshot = Some(self.root_hash);
        Ok(snap)
    }

    fn checkout(&mut self, snapshot_root: ContentHash) -> Result<(), ProjectFault> {
        // Verify snapshot_root is a valid PathTree in the vault before switching view
        let _ = self.vault.get_tree(snapshot_root)?;
        self.root_hash = snapshot_root;
        Ok(())
    }
}

/// Decorator enforcing [`ProjectCap`] authorization and rights on any [`ProjectTreePortal`].
pub struct GatedProjectPortal<'a, P, G> {
    inner: P,
    gate: &'a G,
    cap: ProjectCap,
    project: ProjectId,
}

impl<'a, P, G> GatedProjectPortal<'a, P, G> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: P, gate: &'a G, cap: ProjectCap, project: ProjectId) -> Self {
        Self {
            inner,
            gate,
            cap,
            project,
        }
    }

    /// Borrows the wrapped portal.
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.inner
    }

    /// Capability bound to this portal decorator.
    #[must_use]
    pub const fn cap(&self) -> ProjectCap {
        self.cap
    }
}

impl<P: ProjectTreePortal, G: ProjectGate> ProjectTreePortal for GatedProjectPortal<'_, P, G> {
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault> {
        self.gate.authorize(&self.cap, self.project, false)?;
        self.inner.read_file(path, out)
    }

    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault> {
        self.gate.authorize(&self.cap, self.project, true)?;
        self.inner.write_file(path, kind, data)
    }

    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault> {
        self.gate.authorize(&self.cap, self.project, true)?;
        self.inner.remove_file(path)
    }

    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        self.gate.authorize(&self.cap, self.project, false)?;
        self.inner.stat(path)
    }

    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault> {
        self.gate.authorize(&self.cap, self.project, false)?;
        self.inner.list_entries(out)
    }

    fn root_hash(&self) -> ContentHash {
        self.inner.root_hash()
    }

    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault> {
        self.gate.authorize(&self.cap, self.project, true)?;
        self.inner.snapshot()
    }

    fn checkout(&mut self, snapshot_root: ContentHash) -> Result<(), ProjectFault> {
        self.gate.authorize(&self.cap, self.project, true)?;
        self.inner.checkout(snapshot_root)
    }
}

/// Decorator attenuating any [`ProjectTreePortal`] to a single subdirectory prefix (e.g. `"src"`).
pub struct SubtreeScopedPortal<P> {
    inner: P,
    prefix: ScopedPath,
}

impl<P> SubtreeScopedPortal<P> {
    /// Code-free primary constructor binding `inner` to a validated directory `prefix`.
    #[must_use]
    pub const fn new(inner: P, prefix: ScopedPath) -> Self {
        Self { inner, prefix }
    }

    /// Subtree prefix enforced by this decorator.
    #[must_use]
    pub const fn prefix(&self) -> &ScopedPath {
        &self.prefix
    }

    fn qualify(&self, rel: &ScopedPath) -> Result<ScopedPath, ProjectFault> {
        let mut buf = [0u8; MAX_PATH_LEN];
        let p = self.prefix.as_bytes();
        let r = rel.as_bytes();
        let total = p.len() + 1 + r.len();
        if total > MAX_PATH_LEN {
            return Err(ProjectFault::InvalidPath(PathFault::TooLong));
        }
        buf[..p.len()].copy_from_slice(p);
        buf[p.len()] = b'/';
        buf[p.len() + 1..total].copy_from_slice(r);
        let s = core::str::from_utf8(&buf[..total])
            .map_err(|_| ProjectFault::InvalidPath(PathFault::ForbiddenChar))?;
        Ok(ScopedPath::parse(s)?)
    }

    fn strip_prefix(&self, full: &ScopedPath) -> Option<ScopedPath> {
        let prefix_str = self.prefix.as_str();
        let rest = full.as_str().strip_prefix(prefix_str)?.strip_prefix('/')?;
        ScopedPath::parse(rest).ok()
    }
}

impl<P: ProjectTreePortal> ProjectTreePortal for SubtreeScopedPortal<P> {
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault> {
        let qualified = self.qualify(path)?;
        self.inner.read_file(&qualified, out)
    }

    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault> {
        let qualified = self.qualify(path)?;
        self.inner.write_file(&qualified, kind, data)
    }

    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault> {
        let qualified = self.qualify(path)?;
        self.inner.remove_file(&qualified)
    }

    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        let qualified = self.qualify(path)?;
        self.inner.stat(&qualified)
    }

    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault> {
        let mut scratch = [None; 64];
        let count = self.inner.list_entries(&mut scratch)?;
        let mut written = 0usize;
        for entry in scratch.iter().take(count).flatten() {
            if let Some(rel) = self.strip_prefix(entry.path()) {
                if written >= out.len() {
                    return Err(ProjectFault::BufferTooSmall {
                        required: written + 1,
                        provided: out.len(),
                    });
                }
                out[written] = Some(ProjectedEntry::new(rel, entry.kind(), entry.hash()));
                written += 1;
            }
        }
        Ok(written)
    }

    fn root_hash(&self) -> ContentHash {
        self.inner.root_hash()
    }

    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault> {
        Err(ProjectFault::ScopeDenied)
    }

    fn checkout(&mut self, _snapshot_root: ContentHash) -> Result<(), ProjectFault> {
        Err(ProjectFault::ScopeDenied)
    }
}

/// Immutable audit event emitted by [`AuditedProjectPortal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAuditEvent {
    /// File read through the portal.
    ReadFile(ScopedPath),
    /// File written through the portal.
    WriteFile(ScopedPath, ContentHash),
    /// File removed through the portal.
    RemoveFile(ScopedPath, ContentHash),
    /// Path-tree projection listed.
    ListEntries(usize),
    /// Snapshot pinned and committed.
    Snapshot(ContentHash),
    /// Checked out a prior snapshot root.
    Checkout(ContentHash),
}

/// Ring log specialization for [`ProjectAuditEvent`].
pub type RingProjectLog<const CAP: usize = DEFAULT_PROJECT_AUDIT_CAP> =
    RingAuditLog<ProjectAuditEvent, CAP>;

/// Decorator recording every [`ProjectTreePortal`] operation into an [`AuditSink<ProjectAuditEvent>`].
pub struct AuditedProjectPortal<P, S> {
    inner: P,
    sink: S,
}

impl<P, S> AuditedProjectPortal<P, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: P, sink: S) -> Self {
        Self { inner, sink }
    }

    /// Borrows the wrapped portal.
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.inner
    }

    /// Mutably borrows the wrapped portal.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut P {
        &mut self.inner
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<P: ProjectTreePortal, S: AuditSink<ProjectAuditEvent>> ProjectTreePortal
    for AuditedProjectPortal<P, S>
{
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault> {
        let n = self.inner.read_file(path, out)?;
        self.sink.record(ProjectAuditEvent::ReadFile(*path));
        Ok(n)
    }

    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault> {
        let root = self.inner.write_file(path, kind, data)?;
        self.sink.record(ProjectAuditEvent::WriteFile(*path, root));
        Ok(root)
    }

    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault> {
        let root = self.inner.remove_file(path)?;
        self.sink.record(ProjectAuditEvent::RemoveFile(*path, root));
        Ok(root)
    }

    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        self.inner.stat(path)
    }

    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault> {
        let count = self.inner.list_entries(out)?;
        self.sink.record(ProjectAuditEvent::ListEntries(count));
        Ok(count)
    }

    fn root_hash(&self) -> ContentHash {
        self.inner.root_hash()
    }

    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault> {
        let snap = self.inner.snapshot()?;
        self.sink
            .record(ProjectAuditEvent::Snapshot(snap.root_tree()));
        Ok(snap)
    }

    fn checkout(&mut self, snapshot_root: ContentHash) -> Result<(), ProjectFault> {
        self.inner.checkout(snapshot_root)?;
        self.sink.record(ProjectAuditEvent::Checkout(snapshot_root));
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct StoredFile<const MAX_BYTES: usize> {
    path: ScopedPath,
    kind: EntryKind,
    data: [u8; MAX_BYTES],
    len: usize,
    hash: ContentHash,
}

/// Pure in-memory fake [`ProjectTreePortal`] for tests.
pub struct FakeProjectPortal<const MAX_FILES: usize = 16, const MAX_BYTES: usize = 512> {
    project: ProjectId,
    files: [Option<StoredFile<MAX_BYTES>>; MAX_FILES],
    seq: u64,
}

impl<const MAX_FILES: usize, const MAX_BYTES: usize> FakeProjectPortal<MAX_FILES, MAX_BYTES> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(project: ProjectId) -> Self {
        Self {
            project,
            files: [None; MAX_FILES],
            seq: 0,
        }
    }
}

impl<const MAX_FILES: usize, const MAX_BYTES: usize> ProjectTreePortal
    for FakeProjectPortal<MAX_FILES, MAX_BYTES>
{
    fn read_file(&mut self, path: &ScopedPath, out: &mut [u8]) -> Result<usize, ProjectFault> {
        let file = self
            .files
            .iter()
            .flatten()
            .find(|f| &f.path == path)
            .ok_or(ProjectFault::NotFound)?;
        if out.len() < file.len {
            return Err(ProjectFault::BufferTooSmall {
                required: file.len,
                provided: out.len(),
            });
        }
        out[..file.len].copy_from_slice(&file.data[..file.len]);
        Ok(file.len)
    }

    fn write_file(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<ContentHash, ProjectFault> {
        if kind.is_tree() {
            return Err(ProjectFault::NotAFile);
        }
        if data.len() > MAX_BYTES {
            return Err(ProjectFault::BufferTooSmall {
                required: data.len(),
                provided: MAX_BYTES,
            });
        }
        let hash = ContentHash::of(data);
        let mut buf = [0u8; MAX_BYTES];
        buf[..data.len()].copy_from_slice(data);
        let record = StoredFile {
            path: *path,
            kind,
            data: buf,
            len: data.len(),
            hash,
        };
        if let Some(slot) = self
            .files
            .iter_mut()
            .find(|s| matches!(s, Some(f) if &f.path == path))
        {
            *slot = Some(record);
        } else {
            let empty = self
                .files
                .iter_mut()
                .find(|s| s.is_none())
                .ok_or(ProjectFault::Tree(TreeFault::TreeFull))?;
            *empty = Some(record);
        }
        Ok(self.root_hash())
    }

    fn remove_file(&mut self, path: &ScopedPath) -> Result<ContentHash, ProjectFault> {
        let slot = self
            .files
            .iter_mut()
            .find(|s| matches!(s, Some(f) if &f.path == path))
            .ok_or(ProjectFault::NotFound)?;
        *slot = None;
        Ok(self.root_hash())
    }

    fn stat(&mut self, path: &ScopedPath) -> Result<TreeEntry, ProjectFault> {
        let file = self
            .files
            .iter()
            .flatten()
            .find(|f| &f.path == path)
            .ok_or(ProjectFault::NotFound)?;
        let last = path.as_str().rsplit('/').next().unwrap_or(path.as_str());
        let name = EntryName::parse(last).map_err(ProjectFault::Tree)?;
        Ok(TreeEntry::new(name, file.kind, file.hash))
    }

    fn list_entries(&mut self, out: &mut [Option<ProjectedEntry>]) -> Result<usize, ProjectFault> {
        let mut written = 0usize;
        for file in self.files.iter().flatten() {
            if written >= out.len() {
                return Err(ProjectFault::BufferTooSmall {
                    required: written + 1,
                    provided: out.len(),
                });
            }
            out[written] = Some(ProjectedEntry::new(file.path, file.kind, file.hash));
            written += 1;
        }
        Ok(written)
    }

    fn root_hash(&self) -> ContentHash {
        let mut acc = [0u8; 32];
        for (i, file) in self.files.iter().flatten().enumerate() {
            for (j, b) in file.hash.as_bytes().iter().enumerate() {
                acc[j] ^= b.wrapping_add(i as u8);
            }
        }
        ContentHash::from_bytes(acc)
    }

    fn snapshot(&mut self) -> Result<ProjectSnapshot, ProjectFault> {
        self.seq += 1;
        Ok(ProjectSnapshot::new(
            self.project,
            self.root_hash(),
            None,
            self.seq,
        ))
    }

    fn checkout(&mut self, _snapshot_root: ContentHash) -> Result<(), ProjectFault> {
        Err(ProjectFault::ScopeDenied)
    }
}

#[cfg(test)]
mod tests {
    use badger_store::{FakeRamDisk, LogStore};

    use super::*;
    use crate::tree::{CachedTreeVault, StoreContentVault};

    #[test]
    fn vault_project_portal_supports_git_paths_dedup_and_time_travel_snapshots() {
        let disk = FakeRamDisk::<128>::new();
        let store = LogStore::<_, 128, 32, 16, 4>::format(disk, 8).unwrap();
        let vault = CachedTreeVault::<_, 8>::new(StoreContentVault::new(store));
        let pid = ProjectId::new(1).unwrap();
        let mut portal = VaultProjectPortal::create_empty(vault, pid).unwrap();

        let p_cargo = ScopedPath::parse("Cargo.toml").unwrap();
        let p_main = ScopedPath::parse("src/main.rs").unwrap();
        let p_git_head = ScopedPath::parse(".git/HEAD").unwrap();

        portal
            .write_file(&p_cargo, EntryKind::Blob, b"[package]\nname = \"demo\"\n")
            .unwrap();
        portal
            .write_file(
                &p_main,
                EntryKind::Blob,
                b"fn main() { println!(\"v1\"); }\n",
            )
            .unwrap();
        portal
            .write_file(&p_git_head, EntryKind::Blob, b"ref: refs/heads/main\n")
            .unwrap();

        let snap_v1 = portal.snapshot().unwrap();
        assert_eq!(snap_v1.sequence(), 1);
        assert_eq!(snap_v1.parent(), None);

        // Mutate src/main.rs -> new root, Cargo.toml & .git/HEAD stay deduplicated
        portal
            .write_file(
                &p_main,
                EntryKind::Blob,
                b"fn main() { println!(\"v2\"); }\n",
            )
            .unwrap();
        let snap_v2 = portal.snapshot().unwrap();
        assert_ne!(snap_v1.root_tree(), snap_v2.root_tree());
        assert_eq!(snap_v2.parent(), Some(snap_v1.root_tree()));

        // Deterministic sorted projection: .git/HEAD, Cargo.toml, src/main.rs
        let mut list = [None; 8];
        let count = portal.list_entries(&mut list).unwrap();
        assert_eq!(count, 3);
        assert_eq!(list[0].unwrap().path().as_str(), ".git/HEAD");
        assert_eq!(list[1].unwrap().path().as_str(), "Cargo.toml");
        assert_eq!(list[2].unwrap().path().as_str(), "src/main.rs");

        // Time travel back to v1!
        portal.checkout(snap_v1.root_tree()).unwrap();
        let mut buf = [0u8; 64];
        let n = portal.read_file(&p_main, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"fn main() { println!(\"v1\"); }\n");
    }

    #[test]
    fn stacked_portal_decorators_gate_capabilities_scope_subtrees_and_audit() {
        let vault = crate::tree::FakeContentVault::<64>::new(64);
        let pid = ProjectId::new(7).unwrap();
        let realm = RealmId::new(1).unwrap();
        let editor = AppId::new(42).unwrap();

        let mut registry = ProjectPortalRegistry::<4>::new();
        let rw_cap = registry
            .issue(pid, realm, editor, ProjectRights::ReadWrite)
            .unwrap();
        let ro_cap = rw_cap.attenuate(ProjectRights::ReadOnly).unwrap();

        let mut raw_portal = VaultProjectPortal::create_empty(vault, pid).unwrap();
        raw_portal
            .write_file(
                &ScopedPath::parse("Cargo.toml").unwrap(),
                EntryKind::Blob,
                b"[package]",
            )
            .unwrap();
        raw_portal
            .write_file(
                &ScopedPath::parse("src/lib.rs").unwrap(),
                EntryKind::Blob,
                b"pub fn hi() {}",
            )
            .unwrap();

        // SubtreeScopedPortal(src/) + CapabilityGated(rw) + Audited
        {
            let mut gated = GatedProjectPortal::new(
                &mut raw_portal as &mut dyn ProjectTreePortal,
                &registry,
                rw_cap,
                pid,
            );
            let mut scoped = SubtreeScopedPortal::new(
                &mut gated as &mut dyn ProjectTreePortal,
                ScopedPath::parse("src").unwrap(),
            );
            let mut audited = AuditedProjectPortal::new(
                &mut scoped as &mut dyn ProjectTreePortal,
                RingProjectLog::<8>::new(),
            );

            let mut entries = [None; 4];
            let n = audited.list_entries(&mut entries).unwrap();
            assert_eq!(n, 1);
            assert_eq!(entries[0].unwrap().path().as_str(), "lib.rs");

            // Write inside src/ works; snapshot/checkout outside scope is denied
            audited
                .write_file(
                    &ScopedPath::parse("mod.rs").unwrap(),
                    EntryKind::Blob,
                    b"pub mod a;",
                )
                .unwrap();
            assert_eq!(audited.snapshot(), Err(ProjectFault::ScopeDenied));
            assert_eq!(audited.sink().total(), 2);
        }

        // Attenuated ReadOnly capability blocks writes, and revocation blocks reads too
        {
            let mut ro_portal = GatedProjectPortal::new(&mut raw_portal, &registry, ro_cap, pid);
            assert_eq!(
                ro_portal.write_file(
                    &ScopedPath::parse("Cargo.toml").unwrap(),
                    EntryKind::Blob,
                    b"x"
                ),
                Err(ProjectFault::ReadOnly)
            );
        }
        registry.revoke_project(realm, pid);
        {
            let mut revoked_portal =
                GatedProjectPortal::new(&mut raw_portal, &registry, ro_cap, pid);
            assert_eq!(
                revoked_portal.stat(&ScopedPath::parse("Cargo.toml").unwrap()),
                Err(ProjectFault::RevokedOrNotFound(pid))
            );
        }
    }
}
