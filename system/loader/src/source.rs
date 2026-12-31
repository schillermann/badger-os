//! Pluggable ELF binary sources ([`ElfSource`]) and composable Elegant Objects decorators
//! ([`DigestVerifiedSource`], [`SizeBoundedSource`]) bridging `badger-storage` `bundle/`
//! containers into `badger-loader`.

use core::fmt;

use badger_storage::{AppId, BundleCap, ScopedPath, Storage, StorageFault};
use badger_store::{ContentHash, Sha256};

/// Default entry path inside an application's immutable `bundle/` container.
pub const DEFAULT_BUNDLE_ELF_PATH: &str = "bin/app.elf";

/// Maximum entries tracked in [`FakeElfSource`].
pub const DEFAULT_MAX_SOURCE_APPS: usize = 8;

/// Maximum ELF byte size stored per entry in [`FakeElfSource`].
pub const DEFAULT_FAKE_ELF_BYTES: usize = 2048;

/// Typed failure returned by [`ElfSource`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFault {
    /// Requested application binary was not found in this source.
    NotFound(AppId),
    /// Caller's output buffer was smaller than the ELF image.
    BufferTooSmall { required: usize, provided: usize },
    /// Underlying `badger-storage` service failed while reading `bundle/`.
    Storage(StorageFault),
    /// ELF image exceeded [`SizeBoundedSource`]'s configured byte ceiling.
    ImageTooLarge { actual: usize, limit: usize },
    /// SHA-256 digest did not match [`DigestVerifiedSource`]'s pinned [`ContentHash`].
    DigestMismatch {
        expected: ContentHash,
        actual: ContentHash,
    },
    /// Fixed-capacity bundle registry is full.
    RegistryFull,
}

impl From<StorageFault> for SourceFault {
    fn from(fault: StorageFault) -> Self {
        Self::Storage(fault)
    }
}

impl fmt::Display for SourceFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(app) => write!(f, "elf binary not found for {app}"),
            Self::BufferTooSmall { required, provided } => {
                write!(f, "elf buffer too small: need {required}, got {provided}")
            }
            Self::Storage(s) => write!(f, "storage source fault: {s}"),
            Self::ImageTooLarge { actual, limit } => {
                write!(f, "elf image too large: {actual} bytes > {limit} limit")
            }
            Self::DigestMismatch { .. } => {
                f.write_str("elf SHA-256 digest mismatch against pinned bundle hash")
            }
            Self::RegistryFull => f.write_str("elf source registry capacity exceeded"),
        }
    }
}

/// Polymorphic contract fetching an application's immutable ELF bytes into a caller buffer.
pub trait ElfSource {
    /// Copies the ELF binary for `app` into `out`, returning the exact byte length.
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault>;

    /// Lists available [`AppId`]s into `out`, returning the count written.
    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize;
}

impl<S: ElfSource + ?Sized> ElfSource for &mut S {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        (**self).fetch_elf(app, out)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        (**self).list_apps(out)
    }
}

/// [`ElfSource`] reading `bin/app.elf` strictly from immutable `badger-storage` `bundle/`
/// capabilities ([`BundleCap`]) — zero ambient filesystem paths.
pub struct BundleElfSource<S, const MAX_APPS: usize = DEFAULT_MAX_SOURCE_APPS> {
    storage: S,
    caps: [Option<BundleCap>; MAX_APPS],
    elf_path: ScopedPath,
}

impl<S, const MAX_APPS: usize> BundleElfSource<S, MAX_APPS> {
    /// Primary constructor binding `storage` and an explicit bundle-relative `elf_path`.
    #[must_use]
    pub const fn with_path(storage: S, elf_path: ScopedPath) -> Self {
        Self {
            storage,
            caps: [None; MAX_APPS],
            elf_path,
        }
    }

    /// Secondary constructor using the standard `bin/app.elf` path inside each `bundle/`.
    pub fn new(storage: S) -> Result<Self, SourceFault> {
        let path = ScopedPath::parse(DEFAULT_BUNDLE_ELF_PATH)
            .map_err(|e| SourceFault::Storage(StorageFault::Path(e)))?;
        Ok(Self::with_path(storage, path))
    }

    /// Registers an immutable [`BundleCap`] for its owning [`AppId`], replacing any prior entry.
    pub fn register_bundle(&mut self, cap: BundleCap) -> Result<(), SourceFault> {
        for slot in &mut self.caps {
            if slot.is_some_and(|existing| existing.app() == cap.app()) {
                *slot = Some(cap);
                return Ok(());
            }
        }
        let free = self
            .caps
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(SourceFault::RegistryFull)?;
        *free = Some(cap);
        Ok(())
    }

    /// Unregisters `app`'s [`BundleCap`] upon uninstall.
    pub fn unregister_bundle(&mut self, app: AppId) -> bool {
        for slot in &mut self.caps {
            if slot.is_some_and(|existing| existing.app() == app) {
                *slot = None;
                return true;
            }
        }
        false
    }

    /// Borrows the underlying `Storage` implementation.
    #[must_use]
    pub const fn storage(&self) -> &S {
        &self.storage
    }

    /// Mutably borrows the underlying `Storage` implementation.
    pub fn storage_mut(&mut self) -> &mut S {
        &mut self.storage
    }
}

impl<S: Storage, const MAX_APPS: usize> ElfSource for BundleElfSource<S, MAX_APPS> {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        let cap = self
            .caps
            .iter()
            .flatten()
            .copied()
            .find(|c| c.app() == app)
            .ok_or(SourceFault::NotFound(app))?;
        self.storage
            .read_bundle_entry(&cap, &self.elf_path, out)
            .map_err(SourceFault::from)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        let mut count = 0usize;
        for cap in self.caps.iter().flatten() {
            if count >= out.len() {
                break;
            }
            out[count] = Some(cap.app());
            count += 1;
        }
        count
    }
}

/// Decorator enforcing a maximum ELF byte size before images enter the parser.
#[derive(Debug)]
pub struct SizeBoundedSource<S> {
    origin: S,
    max_bytes: usize,
}

impl<S> SizeBoundedSource<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, max_bytes: usize) -> Self {
        Self { origin, max_bytes }
    }

    /// Configured maximum ELF size in bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }
}

impl<S: ElfSource> ElfSource for SizeBoundedSource<S> {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        let len = self.origin.fetch_elf(app, out)?;
        if len > self.max_bytes {
            out[..len].fill(0);
            return Err(SourceFault::ImageTooLarge {
                actual: len,
                limit: self.max_bytes,
            });
        }
        Ok(len)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.origin.list_apps(out)
    }
}

/// Decorator verifying each fetched ELF binary's SHA-256 digest against a pinned table
/// of trusted [`ContentHash`] digests before handing bytes to the loader.
pub struct DigestVerifiedSource<S, const MAX_PINS: usize = DEFAULT_MAX_SOURCE_APPS> {
    origin: S,
    pins: [Option<(AppId, ContentHash)>; MAX_PINS],
}

impl<S, const MAX_PINS: usize> DigestVerifiedSource<S, MAX_PINS> {
    /// Code-free primary constructor starting with an empty pin table.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self {
            origin,
            pins: [None; MAX_PINS],
        }
    }

    /// Pins the expected SHA-256 [`ContentHash`] for `app`.
    pub fn pin(&mut self, app: AppId, digest: ContentHash) -> Result<(), SourceFault> {
        for slot in &mut self.pins {
            if slot.is_some_and(|(id, _)| id == app) {
                *slot = Some((app, digest));
                return Ok(());
            }
        }
        let free = self
            .pins
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(SourceFault::RegistryFull)?;
        *free = Some((app, digest));
        Ok(())
    }

    /// Borrows the wrapped [`ElfSource`].
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }

    /// Mutably borrows the wrapped [`ElfSource`].
    pub fn origin_mut(&mut self) -> &mut S {
        &mut self.origin
    }
}

impl<S: ElfSource, const MAX_PINS: usize> ElfSource for DigestVerifiedSource<S, MAX_PINS> {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        let expected = self
            .pins
            .iter()
            .flatten()
            .find_map(|&(id, hash)| if id == app { Some(hash) } else { None })
            .ok_or(SourceFault::NotFound(app))?;
        let len = self.origin.fetch_elf(app, out)?;
        let mut hasher = Sha256::new();
        hasher.update(&out[..len]);
        let actual = hasher.finalize();
        if actual != expected {
            out[..len].fill(0);
            return Err(SourceFault::DigestMismatch { expected, actual });
        }
        Ok(len)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.origin.list_apps(out)
    }
}

/// Named domain envelope encapsulating size-bounded, SHA-256 digest-verified ELF fetching
/// (`DigestVerifiedSource<SizeBoundedSource<S>, MAX_PINS>`) so callers avoid deep generic towers
/// (`R15`).
pub struct VerifiedElfSource<S, const MAX_PINS: usize = DEFAULT_MAX_SOURCE_APPS> {
    inner: DigestVerifiedSource<SizeBoundedSource<S>, MAX_PINS>,
}

impl<S, const MAX_PINS: usize> VerifiedElfSource<S, MAX_PINS> {
    const fn from_inner(inner: DigestVerifiedSource<SizeBoundedSource<S>, MAX_PINS>) -> Self {
        Self { inner }
    }

    /// Secondary constructor layering `max_bytes` and SHA-256 digest pinning over `origin`.
    #[must_use]
    pub const fn new(origin: S, max_bytes: usize) -> Self {
        Self::from_inner(DigestVerifiedSource::new(SizeBoundedSource::new(
            origin, max_bytes,
        )))
    }

    /// Pins the expected SHA-256 `digest` for `app`.
    pub fn pin(&mut self, app: AppId, digest: ContentHash) -> Result<(), SourceFault> {
        self.inner.pin(app, digest)
    }
}

impl<S: ElfSource, const MAX_PINS: usize> ElfSource for VerifiedElfSource<S, MAX_PINS> {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        self.inner.fetch_elf(app, out)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.inner.list_apps(out)
    }
}

#[derive(Clone, Copy)]
struct StoredAppBinary<const BUF: usize> {
    app: AppId,
    len: usize,
    bytes: [u8; BUF],
}

/// Deterministic zero-heap [`ElfSource`] fake for unit tests and host simulation.
pub struct FakeElfSource<
    const MAX_APPS: usize = DEFAULT_MAX_SOURCE_APPS,
    const BUF: usize = DEFAULT_FAKE_ELF_BYTES,
> {
    entries: [Option<StoredAppBinary<BUF>>; MAX_APPS],
}

impl<const MAX_APPS: usize, const BUF: usize> FakeElfSource<MAX_APPS, BUF> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_APPS],
        }
    }

    /// Inserts or replaces an ELF binary for `app`.
    pub fn insert(&mut self, app: AppId, elf_bytes: &[u8]) -> Result<(), SourceFault> {
        if elf_bytes.len() > BUF {
            return Err(SourceFault::BufferTooSmall {
                required: elf_bytes.len(),
                provided: BUF,
            });
        }
        let mut buf = [0u8; BUF];
        buf[..elf_bytes.len()].copy_from_slice(elf_bytes);
        let entry = StoredAppBinary {
            app,
            len: elf_bytes.len(),
            bytes: buf,
        };
        for slot in &mut self.entries {
            if slot.as_ref().is_some_and(|e| e.app == app) {
                *slot = Some(entry);
                return Ok(());
            }
        }
        let free = self
            .entries
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(SourceFault::RegistryFull)?;
        *free = Some(entry);
        Ok(())
    }
}

impl<const MAX_APPS: usize, const BUF: usize> Default for FakeElfSource<MAX_APPS, BUF> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_APPS: usize, const BUF: usize> ElfSource for FakeElfSource<MAX_APPS, BUF> {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        let entry = self
            .entries
            .iter()
            .flatten()
            .find(|e| e.app == app)
            .ok_or(SourceFault::NotFound(app))?;
        if out.len() < entry.len {
            return Err(SourceFault::BufferTooSmall {
                required: entry.len,
                provided: out.len(),
            });
        }
        out[..entry.len].copy_from_slice(&entry.bytes[..entry.len]);
        Ok(entry.len)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        let mut count = 0usize;
        for entry in self.entries.iter().flatten() {
            if count >= out.len() {
                break;
            }
            out[count] = Some(entry.app);
            count += 1;
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::SyntheticElf;

    #[test]
    fn digest_verified_and_size_bounded_decorators_compose_and_scrub_tampered_bytes() {
        let app = AppId::new(10).expect("app id");
        let mut elf = [0u8; 0x600];
        let len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf)
            .expect("build");
        let mut hasher = Sha256::new();
        hasher.update(&elf[..len]);
        let expected_hash = hasher.finalize();

        let mut fake = FakeElfSource::<4, 0x600>::new();
        fake.insert(app, &elf[..len]).expect("insert");

        let bounded = SizeBoundedSource::new(fake, 0x500);
        let mut verified = DigestVerifiedSource::<_, 4>::new(bounded);
        verified.pin(app, expected_hash).expect("pin");

        let mut out = [0u8; 0x600];
        let got = verified.fetch_elf(app, &mut out).expect("verified fetch");
        assert_eq!(got, len);

        // Tamper with the stored image -> digest check must fail and scrub `out`!
        let mut tampered = elf;
        tampered[0x200] ^= 0xff;
        verified
            .origin_mut()
            .origin
            .insert(app, &tampered[..len])
            .expect("overwrite");
        let err = verified.fetch_elf(app, &mut out).unwrap_err();
        assert!(matches!(err, SourceFault::DigestMismatch { .. }));
        assert!(out[..len].iter().all(|&b| b == 0));
    }
}
