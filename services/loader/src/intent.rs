//! Declarative [`IntentManifest`] parsing from immutable `bundle/` containers and least-privilege
//! [`IntentBroker`] launching in Elegant Objects style:
//! - [`IntentManifest`]: parsed from `bundle/intent.manifest`, declaring the supported
//!   [`IntentKind`], human-readable label, coarse [`NetworkTier`] (`Offline` / `LanOnly` /
//!   `InternetOnly`), [`UiSurface`] (`ui=declarative|media`, ADR-001), page ceiling, and seed
//!   phrases for [`badger_intent::ManifestIntentResolver`].
//! - [`ManifestSource`] contract + [`BundleManifestSource`] + [`FkManifestSource`] +
//!   [`NetworkBoundedManifestSource`] and [`UiSurfaceBoundedManifestSource`] decorators.
//! - [`IntentBroker`] contract + [`ManifestIntentBroker`] + composable decorators
//!   ([`LocalIntentOnlyBroker`], [`AuditedIntentBroker`], [`RingBrokerLog`]).

use core::fmt;

use badger_intent::{
    FixedStr, IntentKind, ManifestIntentEntry, MAX_ENTRY_SEEDS, MAX_PROPOSAL_TITLE_BYTES,
    MAX_TOKEN_BYTES,
};
use badger_storage::{AppId, BundleCap, RealmId, ScopedPath, StorageFault, StorageOps};

use crate::loader::{AppLoader, InstanceId, LaunchRequest, LoadedApp, LoaderFault};
use crate::source::{ElfSource, SourceFault, DEFAULT_FAKE_ELF_BYTES};

/// Default relative path of the declarative intent manifest inside an app's `bundle/`.
pub const DEFAULT_BUNDLE_MANIFEST_PATH: &str = "intent.manifest";

/// Supported declarative manifest format version.
pub const MANIFEST_FORMAT_VERSION: u16 = 1;

/// Maximum UTF-8 byte length of a `bundle/intent.manifest` file.
pub const MAX_MANIFEST_BYTES: usize = 512;

/// Default maximum apps registered in [`BundleManifestSource`] / [`FkManifestSource`].
pub const DEFAULT_MAX_MANIFEST_APPS: usize = 8;

/// Default maximum 4 KiB pages granted when a manifest omits `max_pages`.
pub const DEFAULT_MANIFEST_MAX_PAGES: usize = 8;

/// Default capacity of [`RingBrokerLog`].
pub const DEFAULT_BROKER_AUDIT_CAP: usize = 32;

/// Coarse 3-tier network capability requested by a sandboxed application manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NetworkTier {
    /// Zero network access (`NetCap` omitted).
    Offline,
    /// Local network only (e.g. NAS / printer).
    LanOnly,
    /// Isolated external internet access (e.g. `WebSearchBroker`).
    InternetOnly,
}

impl NetworkTier {
    /// Parses a manifest `net=` value (`offline`, `lan-only`, `internet-only`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "offline" => Some(Self::Offline),
            "lan-only" => Some(Self::LanOnly),
            "internet-only" => Some(Self::InternetOnly),
            _ => None,
        }
    }

    /// Canonical manifest string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::LanOnly => "lan-only",
            Self::InternetOnly => "internet-only",
        }
    }

    /// Monotonic privilege rank (`Offline < LanOnly < InternetOnly`).
    #[must_use]
    pub const fn privilege_rank(self) -> u8 {
        match self {
            Self::Offline => 0,
            Self::LanOnly => 1,
            Self::InternetOnly => 2,
        }
    }

    /// Returns `true` when `self` does not exceed `ceiling`.
    #[must_use]
    pub const fn within(self, ceiling: Self) -> bool {
        self.privilege_rank() <= ceiling.privilege_rank()
    }
}

/// UI surface model requested by a sandboxed application manifest (ADR-001).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiSurface {
    /// Declarative UI tree only — the app never touches pixels (default).
    Declarative,
    /// Declarative UI tree plus one capability-gated isolated `MediaSurface` region.
    Media,
}

impl UiSurface {
    /// Parses a manifest `ui=` value (`declarative`, `media`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "declarative" => Some(Self::Declarative),
            "media" => Some(Self::Media),
            _ => None,
        }
    }

    /// Canonical manifest string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declarative => "declarative",
            Self::Media => "media",
        }
    }

    /// Monotonic privilege rank (`Declarative < Media`).
    #[must_use]
    pub const fn privilege_rank(self) -> u8 {
        match self {
            Self::Declarative => 0,
            Self::Media => 1,
        }
    }

    /// Returns `true` when `self` does not exceed `ceiling`.
    #[must_use]
    pub const fn within(self, ceiling: Self) -> bool {
        self.privilege_rank() <= ceiling.privilege_rank()
    }
}

/// Immutable least-privilege capability grant derived strictly from an [`IntentManifest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityGrant {
    bundle_read_only: bool,
    data_read_write: bool,
    network: NetworkTier,
    max_pages: usize,
    ui: UiSurface,
}

impl CapabilityGrant {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        bundle_read_only: bool,
        data_read_write: bool,
        network: NetworkTier,
        max_pages: usize,
        ui: UiSurface,
    ) -> Self {
        Self {
            bundle_read_only,
            data_read_write,
            network,
            max_pages,
            ui,
        }
    }

    /// Granted [`UiSurface`]; only [`UiSurface::Media`] lets the compositor accept an isolated
    /// `MediaSurface` node from this app.
    #[must_use]
    pub const fn ui_surface(self) -> UiSurface {
        self.ui
    }

    /// Whether read-only `BundleCap` access is granted.
    #[must_use]
    pub const fn bundle_read_only(self) -> bool {
        self.bundle_read_only
    }

    /// Whether confined `data/` `DataCap` access is granted.
    #[must_use]
    pub const fn data_read_write(self) -> bool {
        self.data_read_write
    }

    /// Granted coarse [`NetworkTier`].
    #[must_use]
    pub const fn network(self) -> NetworkTier {
        self.network
    }

    /// Maximum 4 KiB pages authorized for this sandboxed launch.
    #[must_use]
    pub const fn max_pages(self) -> usize {
        self.max_pages
    }
}

/// Typed failure returned by [`IntentManifest::parse`] and [`ManifestSource`] decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestFault {
    /// Manifest file exceeded [`MAX_MANIFEST_BYTES`] or contained invalid UTF-8.
    InvalidEncoding,
    /// A line was missing `key=value` syntax or used an unknown key.
    MalformedLine,
    /// `version=` was missing or did not match [`MANIFEST_FORMAT_VERSION`].
    UnsupportedVersion,
    /// Required `intent=` field was missing or unrecognized.
    InvalidIntent,
    /// Required `label=` field was missing or empty.
    MissingLabel,
    /// `net=` value was not one of `offline`, `lan-only`, `internet-only`.
    InvalidNetworkTier,
    /// `max_pages=` was not a positive integer.
    InvalidMaxPages,
    /// More than [`MAX_ENTRY_SEEDS`] `seed=` entries were declared.
    TooManySeeds,
    /// `ui=` value was not one of `declarative`, `media`.
    InvalidUiSurface,
    /// No manifest was registered for the requested [`AppId`].
    NotFound(AppId),
    /// Fixed-capacity manifest registry is full.
    RegistryFull,
    /// Manifest requested a [`NetworkTier`] exceeding policy ceiling.
    NetworkTierDenied {
        requested: NetworkTier,
        ceiling: NetworkTier,
    },
    /// Manifest requested a [`UiSurface`] exceeding policy ceiling.
    UiSurfaceDenied {
        requested: UiSurface,
        ceiling: UiSurface,
    },
    /// Underlying `badger-storage` service failed while reading `bundle/`.
    Storage(StorageFault),
}

impl From<StorageFault> for ManifestFault {
    fn from(fault: StorageFault) -> Self {
        Self::Storage(fault)
    }
}

impl fmt::Display for ManifestFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEncoding => f.write_str("invalid UTF-8 or oversized intent manifest"),
            Self::MalformedLine => f.write_str("malformed line in intent manifest"),
            Self::UnsupportedVersion => {
                f.write_str("missing or unsupported intent manifest version")
            }
            Self::InvalidIntent => f.write_str("missing or unknown intent key in manifest"),
            Self::MissingLabel => f.write_str("missing app label in intent manifest"),
            Self::InvalidNetworkTier => f.write_str("invalid network tier in intent manifest"),
            Self::InvalidMaxPages => f.write_str("invalid max_pages value in intent manifest"),
            Self::TooManySeeds => f.write_str("intent manifest exceeded maximum seed count"),
            Self::InvalidUiSurface => f.write_str("invalid ui surface in intent manifest"),
            Self::NotFound(app) => write!(f, "intent manifest not found for {app}"),
            Self::RegistryFull => f.write_str("manifest source registry capacity exceeded"),
            Self::NetworkTierDenied { requested, ceiling } => write!(
                f,
                "manifest network tier {:?} exceeds allowed ceiling {:?}",
                requested, ceiling
            ),
            Self::UiSurfaceDenied { requested, ceiling } => write!(
                f,
                "manifest ui surface `{}` exceeds allowed ceiling `{}`",
                requested.as_str(),
                ceiling.as_str()
            ),
            Self::Storage(err) => write!(f, "manifest storage fault: {err}"),
        }
    }
}

/// Immutable declarative manifest parsed from an app's `bundle/intent.manifest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntentManifest {
    app: AppId,
    intent: IntentKind,
    label: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    network: NetworkTier,
    ui: UiSurface,
    data_read_write: bool,
    max_pages: usize,
    seeds: [FixedStr<MAX_TOKEN_BYTES>; MAX_ENTRY_SEEDS],
    seed_len: usize,
}

impl IntentManifest {
    /// Parses a strict `key=value` manifest text bound to `app`.
    pub fn parse(app: AppId, text: &str) -> Result<Self, ManifestFault> {
        let mut version: Option<u16> = None;
        let mut intent: Option<IntentKind> = None;
        let mut label: Option<FixedStr<MAX_PROPOSAL_TITLE_BYTES>> = None;
        let mut network = NetworkTier::Offline;
        let mut ui = UiSurface::Declarative;
        let mut data_read_write = true;
        let mut max_pages = DEFAULT_MANIFEST_MAX_PAGES;
        let mut seeds = [FixedStr::empty(); MAX_ENTRY_SEEDS];
        let mut seed_len = 0usize;

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, val) = line.split_once('=').ok_or(ManifestFault::MalformedLine)?;
            let key = key.trim();
            let val = val.trim();
            match key {
                "version" => {
                    let parsed = val
                        .parse::<u16>()
                        .map_err(|_| ManifestFault::UnsupportedVersion)?;
                    if parsed != MANIFEST_FORMAT_VERSION {
                        return Err(ManifestFault::UnsupportedVersion);
                    }
                    version = Some(parsed);
                }
                "intent" => {
                    intent = Some(
                        IntentKind::from_manifest_key(val).ok_or(ManifestFault::InvalidIntent)?,
                    );
                }
                "label" => {
                    if val.is_empty() {
                        return Err(ManifestFault::MissingLabel);
                    }
                    label = Some(FixedStr::from_str_truncating(val));
                }
                "net" => {
                    network = NetworkTier::parse(val).ok_or(ManifestFault::InvalidNetworkTier)?;
                }
                "ui" => {
                    ui = UiSurface::parse(val).ok_or(ManifestFault::InvalidUiSurface)?;
                }
                "data" => match val {
                    "rw" => data_read_write = true,
                    "none" => data_read_write = false,
                    _ => return Err(ManifestFault::MalformedLine),
                },
                "max_pages" => {
                    let pages = val
                        .parse::<usize>()
                        .map_err(|_| ManifestFault::InvalidMaxPages)?;
                    if pages == 0 {
                        return Err(ManifestFault::InvalidMaxPages);
                    }
                    max_pages = pages;
                }
                "seed" => {
                    if val.is_empty() {
                        continue;
                    }
                    if seed_len >= MAX_ENTRY_SEEDS {
                        return Err(ManifestFault::TooManySeeds);
                    }
                    seeds[seed_len] = FixedStr::from_str_truncating(val);
                    seed_len += 1;
                }
                _ => return Err(ManifestFault::MalformedLine),
            }
        }

        if version != Some(MANIFEST_FORMAT_VERSION) {
            return Err(ManifestFault::UnsupportedVersion);
        }

        Ok(Self {
            app,
            intent: intent.ok_or(ManifestFault::InvalidIntent)?,
            label: label.ok_or(ManifestFault::MissingLabel)?,
            network,
            ui,
            data_read_write,
            max_pages,
            seeds,
            seed_len,
        })
    }

    /// Owning application identifier.
    #[must_use]
    pub const fn app(&self) -> AppId {
        self.app
    }

    /// Declared semantic [`IntentKind`].
    #[must_use]
    pub const fn intent(&self) -> IntentKind {
        self.intent
    }

    /// Human-readable application label.
    #[must_use]
    pub fn label(&self) -> &str {
        self.label.as_str()
    }

    /// Requested coarse [`NetworkTier`].
    #[must_use]
    pub const fn network(&self) -> NetworkTier {
        self.network
    }

    /// Requested [`UiSurface`] model (`Declarative` unless `ui=media` is declared).
    #[must_use]
    pub const fn ui(&self) -> UiSurface {
        self.ui
    }

    /// Maximum 4 KiB pages authorized for this app.
    #[must_use]
    pub const fn max_pages(&self) -> usize {
        self.max_pages
    }

    /// Iterates over the declared seed phrases.
    pub fn seeds(&self) -> impl Iterator<Item = &str> {
        self.seeds[..self.seed_len].iter().map(FixedStr::as_str)
    }

    /// Derives the least-privilege [`CapabilityGrant`] authorized by this manifest.
    #[must_use]
    pub const fn least_privilege_grant(&self) -> CapabilityGrant {
        CapabilityGrant::new(
            true,
            self.data_read_write,
            self.network,
            self.max_pages,
            self.ui,
        )
    }

    /// Converts this manifest into a [`ManifestIntentEntry`] consumable by
    /// `badger_intent::ManifestIntentResolver`.
    #[must_use]
    pub const fn to_intent_entry(&self) -> ManifestIntentEntry {
        ManifestIntentEntry::from_parts(
            self.app.raw(),
            self.intent,
            self.label,
            self.seeds,
            self.seed_len,
        )
    }
}

/// Polymorphic contract supplying declarative [`IntentManifest`]s for installed applications.
pub trait ManifestSource {
    /// Fetches and parses the [`IntentManifest`] for `app`.
    fn fetch_manifest(&mut self, app: AppId) -> Result<IntentManifest, ManifestFault>;

    /// Lists available [`AppId`]s into `out`, returning the count written.
    fn list_manifest_apps(&self, out: &mut [Option<AppId>]) -> usize;
}

impl<M: ManifestSource + ?Sized> ManifestSource for &mut M {
    fn fetch_manifest(&mut self, app: AppId) -> Result<IntentManifest, ManifestFault> {
        (**self).fetch_manifest(app)
    }

    fn list_manifest_apps(&self, out: &mut [Option<AppId>]) -> usize {
        (**self).list_manifest_apps(out)
    }
}

/// [`ManifestSource`] reading `intent.manifest` strictly from immutable `badger-storage`
/// `bundle/` capabilities ([`BundleCap`]) — zero ambient filesystem paths.
pub struct BundleManifestSource<S, const MAX_APPS: usize = DEFAULT_MAX_MANIFEST_APPS> {
    storage: S,
    caps: [Option<BundleCap>; MAX_APPS],
    manifest_path: ScopedPath,
}

impl<S, const MAX_APPS: usize> BundleManifestSource<S, MAX_APPS> {
    /// Primary code-free constructor binding `storage` and an explicit bundle-relative path.
    #[must_use]
    pub const fn with_path(storage: S, manifest_path: ScopedPath) -> Self {
        Self {
            storage,
            caps: [None; MAX_APPS],
            manifest_path,
        }
    }

    /// Secondary constructor using the standard [`DEFAULT_BUNDLE_MANIFEST_PATH`].
    pub fn new(storage: S) -> Result<Self, ManifestFault> {
        let path = ScopedPath::parse(DEFAULT_BUNDLE_MANIFEST_PATH)
            .map_err(|e| ManifestFault::Storage(StorageFault::Path(e)))?;
        Ok(Self::with_path(storage, path))
    }

    /// Registers an immutable [`BundleCap`] for its owning [`AppId`], replacing any prior entry.
    pub fn register_bundle(&mut self, cap: BundleCap) -> Result<(), ManifestFault> {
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
            .ok_or(ManifestFault::RegistryFull)?;
        *free = Some(cap);
        Ok(())
    }

    /// Borrows the underlying `StorageOps` implementation.
    #[must_use]
    pub const fn storage(&self) -> &S {
        &self.storage
    }
}

impl<S: StorageOps, const MAX_APPS: usize> ManifestSource for BundleManifestSource<S, MAX_APPS> {
    fn fetch_manifest(&mut self, app: AppId) -> Result<IntentManifest, ManifestFault> {
        let cap = self
            .caps
            .iter()
            .flatten()
            .copied()
            .find(|c| c.app() == app)
            .ok_or(ManifestFault::NotFound(app))?;
        let mut buf = [0u8; MAX_MANIFEST_BYTES];
        let len = self
            .storage
            .read_bundle_entry(&cap, &self.manifest_path, &mut buf)?;
        let text = core::str::from_utf8(&buf[..len]).map_err(|_| ManifestFault::InvalidEncoding)?;
        IntentManifest::parse(app, text)
    }

    fn list_manifest_apps(&self, out: &mut [Option<AppId>]) -> usize {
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

/// Deterministic zero-heap [`ManifestSource`] fake for unit tests.
pub struct FkManifestSource<const MAX_APPS: usize = DEFAULT_MAX_MANIFEST_APPS> {
    manifests: [Option<IntentManifest>; MAX_APPS],
}

impl<const MAX_APPS: usize> FkManifestSource<MAX_APPS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            manifests: [None; MAX_APPS],
        }
    }

    /// Inserts or replaces an [`IntentManifest`].
    pub fn insert(&mut self, manifest: IntentManifest) -> Result<(), ManifestFault> {
        for slot in &mut self.manifests {
            if slot.is_some_and(|existing| existing.app() == manifest.app()) {
                *slot = Some(manifest);
                return Ok(());
            }
        }
        let free = self
            .manifests
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(ManifestFault::RegistryFull)?;
        *free = Some(manifest);
        Ok(())
    }
}

impl<const MAX_APPS: usize> Default for FkManifestSource<MAX_APPS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_APPS: usize> ManifestSource for FkManifestSource<MAX_APPS> {
    fn fetch_manifest(&mut self, app: AppId) -> Result<IntentManifest, ManifestFault> {
        self.manifests
            .iter()
            .flatten()
            .copied()
            .find(|m| m.app() == app)
            .ok_or(ManifestFault::NotFound(app))
    }

    fn list_manifest_apps(&self, out: &mut [Option<AppId>]) -> usize {
        let mut count = 0usize;
        for m in self.manifests.iter().flatten() {
            if count >= out.len() {
                break;
            }
            out[count] = Some(m.app());
            count += 1;
        }
        count
    }
}

/// [`ManifestSource`] decorator enforcing a maximum allowed [`NetworkTier`] ceiling.
///
/// Rejects any over-privileged manifest before an ELF binary is even fetched or loaded.
#[derive(Debug)]
pub struct NetworkBoundedManifestSource<M> {
    origin: M,
    ceiling: NetworkTier,
}

impl<M> NetworkBoundedManifestSource<M> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: M, ceiling: NetworkTier) -> Self {
        Self { origin, ceiling }
    }

    /// Borrows the wrapped [`ManifestSource`].
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }
}

impl<M: ManifestSource> ManifestSource for NetworkBoundedManifestSource<M> {
    fn fetch_manifest(&mut self, app: AppId) -> Result<IntentManifest, ManifestFault> {
        let manifest = self.origin.fetch_manifest(app)?;
        if !manifest.network().within(self.ceiling) {
            return Err(ManifestFault::NetworkTierDenied {
                requested: manifest.network(),
                ceiling: self.ceiling,
            });
        }
        Ok(manifest)
    }

    fn list_manifest_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.origin.list_manifest_apps(out)
    }
}

/// [`ManifestSource`] decorator enforcing a maximum allowed [`UiSurface`] ceiling (e.g. kiosk or
/// low-trust realms permitting declarative UI trees only).
#[derive(Debug)]
pub struct UiSurfaceBoundedManifestSource<M> {
    origin: M,
    ceiling: UiSurface,
}

impl<M> UiSurfaceBoundedManifestSource<M> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: M, ceiling: UiSurface) -> Self {
        Self { origin, ceiling }
    }

    /// Borrows the wrapped [`ManifestSource`].
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }
}

impl<M: ManifestSource> ManifestSource for UiSurfaceBoundedManifestSource<M> {
    fn fetch_manifest(&mut self, app: AppId) -> Result<IntentManifest, ManifestFault> {
        let manifest = self.origin.fetch_manifest(app)?;
        if !manifest.ui().within(self.ceiling) {
            return Err(ManifestFault::UiSurfaceDenied {
                requested: manifest.ui(),
                ceiling: self.ceiling,
            });
        }
        Ok(manifest)
    }

    fn list_manifest_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.origin.list_manifest_apps(out)
    }
}

/// Immutable receipt returned by an [`IntentBroker`] after launching a sandboxed app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrokeredLaunch {
    loaded: LoadedApp,
    manifest: IntentManifest,
    grant: CapabilityGrant,
}

impl BrokeredLaunch {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(loaded: LoadedApp, manifest: IntentManifest, grant: CapabilityGrant) -> Self {
        Self {
            loaded,
            manifest,
            grant,
        }
    }

    /// Loaded ELF application instance descriptor.
    #[must_use]
    pub const fn loaded(&self) -> LoadedApp {
        self.loaded
    }

    /// Validated declarative [`IntentManifest`].
    #[must_use]
    pub const fn manifest(&self) -> IntentManifest {
        self.manifest
    }

    /// Least-privilege [`CapabilityGrant`] derived for this launch.
    #[must_use]
    pub const fn grant(&self) -> CapabilityGrant {
        self.grant
    }
}

/// Typed failure returned by [`IntentBroker`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerFault {
    /// No installed application declared support for the requested [`IntentKind`].
    NoHandlerForIntent(IntentKind),
    /// Intent was denied by a policy decorator (e.g., [`LocalIntentOnlyBroker`]).
    IntentDenied(IntentKind),
    /// Loaded binary exceeded the manifest's declared `max_pages` ceiling.
    ManifestPageCeilingExceeded { mapped: usize, limit: usize },
    /// Manifest lookup or validation failed.
    Manifest(ManifestFault),
    /// ELF fetch from `bundle/` failed.
    Source(SourceFault),
    /// Dynamic ELF loading or loader policy failed.
    Loader(LoaderFault),
}

impl From<ManifestFault> for BrokerFault {
    fn from(fault: ManifestFault) -> Self {
        Self::Manifest(fault)
    }
}

impl From<SourceFault> for BrokerFault {
    fn from(fault: SourceFault) -> Self {
        Self::Source(fault)
    }
}

impl From<LoaderFault> for BrokerFault {
    fn from(fault: LoaderFault) -> Self {
        Self::Loader(fault)
    }
}

impl fmt::Display for BrokerFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHandlerForIntent(kind) => {
                write!(
                    f,
                    "no installed app handles intent `{}`",
                    kind.manifest_key()
                )
            }
            Self::IntentDenied(kind) => {
                write!(
                    f,
                    "intent `{}` denied by broker policy",
                    kind.manifest_key()
                )
            }
            Self::ManifestPageCeilingExceeded { mapped, limit } => {
                write!(
                    f,
                    "app mapped {mapped} pages exceeding manifest ceiling of {limit}"
                )
            }
            Self::Manifest(e) => write!(f, "broker manifest fault: {e}"),
            Self::Source(e) => write!(f, "broker elf source fault: {e}"),
            Self::Loader(e) => write!(f, "broker loader fault: {e}"),
        }
    }
}

/// Polymorphic least-privilege contract launching sandboxed apps by intent or [`AppId`].
pub trait IntentBroker {
    /// Resolves an installed handler for `intent` and launches it in `realm`.
    fn launch_for_intent(
        &mut self,
        realm: RealmId,
        intent: IntentKind,
    ) -> Result<BrokeredLaunch, BrokerFault>;

    /// Launches a specific installed `app` in `realm` using its declarative [`IntentManifest`].
    fn launch_app(&mut self, realm: RealmId, app: AppId) -> Result<BrokeredLaunch, BrokerFault>;
}

/// Core least-privilege [`IntentBroker`] coordinating a [`ManifestSource`], an [`ElfSource`],
/// and an [`AppLoader`].
pub struct ManifestIntentBroker<
    M,
    E,
    L,
    const MAX_APPS: usize = DEFAULT_MAX_MANIFEST_APPS,
    const ELF_BUF: usize = DEFAULT_FAKE_ELF_BYTES,
> {
    manifests: M,
    elves: E,
    loader: L,
}

impl<M, E, L, const MAX_APPS: usize, const ELF_BUF: usize>
    ManifestIntentBroker<M, E, L, MAX_APPS, ELF_BUF>
{
    /// Code-free primary constructor wiring manifest, ELF, and loader collaborators.
    #[must_use]
    pub const fn new(manifests: M, elves: E, loader: L) -> Self {
        Self {
            manifests,
            elves,
            loader,
        }
    }

    /// Borrows the underlying [`AppLoader`].
    #[must_use]
    pub const fn loader(&self) -> &L {
        &self.loader
    }

    /// Mutably borrows the underlying [`AppLoader`].
    pub fn loader_mut(&mut self) -> &mut L {
        &mut self.loader
    }
}

impl<
        M: ManifestSource,
        E: ElfSource,
        L: AppLoader,
        const MAX_APPS: usize,
        const ELF_BUF: usize,
    > IntentBroker for ManifestIntentBroker<M, E, L, MAX_APPS, ELF_BUF>
{
    fn launch_for_intent(
        &mut self,
        realm: RealmId,
        intent: IntentKind,
    ) -> Result<BrokeredLaunch, BrokerFault> {
        let mut apps = [None; MAX_APPS];
        let count = self.manifests.list_manifest_apps(&mut apps);
        for app in apps[..count].iter().flatten().copied() {
            // Skip non-compliant or unreadable candidates during discovery so one
            // over-privileged package cannot DoS launching another valid handler.
            let Ok(manifest) = self.manifests.fetch_manifest(app) else {
                continue;
            };
            if manifest.intent() == intent {
                return self.launch_with_manifest(realm, manifest);
            }
        }
        Err(BrokerFault::NoHandlerForIntent(intent))
    }

    fn launch_app(&mut self, realm: RealmId, app: AppId) -> Result<BrokeredLaunch, BrokerFault> {
        let manifest = self.manifests.fetch_manifest(app)?;
        self.launch_with_manifest(realm, manifest)
    }
}

impl<
        M: ManifestSource,
        E: ElfSource,
        L: AppLoader,
        const MAX_APPS: usize,
        const ELF_BUF: usize,
    > ManifestIntentBroker<M, E, L, MAX_APPS, ELF_BUF>
{
    fn launch_with_manifest(
        &mut self,
        realm: RealmId,
        manifest: IntentManifest,
    ) -> Result<BrokeredLaunch, BrokerFault> {
        let mut elf_buf = [0u8; ELF_BUF];
        let elf_len = self.elves.fetch_elf(manifest.app(), &mut elf_buf)?;
        let loaded = self.loader.load(
            LaunchRequest::new(realm, manifest.app()),
            &elf_buf[..elf_len],
        )?;
        if loaded.image().mapped_pages() > manifest.max_pages() {
            let _ = self.loader.unload(loaded.instance());
            return Err(BrokerFault::ManifestPageCeilingExceeded {
                mapped: loaded.image().mapped_pages(),
                limit: manifest.max_pages(),
            });
        }
        let grant = manifest.least_privilege_grant();
        Ok(BrokeredLaunch::new(loaded, manifest, grant))
    }
}

/// [`IntentBroker`] decorator blocking [`IntentKind::WebSearch`] launches on local-only broker
/// endpoints.
#[derive(Debug)]
pub struct LocalIntentOnlyBroker<B> {
    origin: B,
}

impl<B> LocalIntentOnlyBroker<B> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`IntentBroker`].
    #[must_use]
    pub const fn origin(&self) -> &B {
        &self.origin
    }
}

impl<B: IntentBroker> IntentBroker for LocalIntentOnlyBroker<B> {
    fn launch_for_intent(
        &mut self,
        realm: RealmId,
        intent: IntentKind,
    ) -> Result<BrokeredLaunch, BrokerFault> {
        if intent == IntentKind::WebSearch {
            return Err(BrokerFault::IntentDenied(intent));
        }
        self.origin.launch_for_intent(realm, intent)
    }

    fn launch_app(&mut self, realm: RealmId, app: AppId) -> Result<BrokeredLaunch, BrokerFault> {
        self.origin.launch_app(realm, app)
    }
}

/// Immutable audit event emitted by [`AuditedIntentBroker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerAuditEvent {
    /// An application was launched via its declarative [`IntentManifest`].
    Launched {
        instance: InstanceId,
        realm: RealmId,
        app: AppId,
        intent: IntentKind,
        network: NetworkTier,
    },
    /// An intent launch attempt was denied or failed.
    Denied { realm: RealmId, fault: BrokerFault },
}

/// Sink contract receiving immutable [`BrokerAuditEvent`] records.
pub trait BrokerAuditSink {
    /// Appends one [`BrokerAuditEvent`].
    fn record(&mut self, event: BrokerAuditEvent);
}

/// Zero-heap ring buffer implementing [`BrokerAuditSink`].
#[derive(Debug)]
pub struct RingBrokerLog<const N: usize = DEFAULT_BROKER_AUDIT_CAP> {
    entries: [Option<BrokerAuditEvent>; N],
    head: usize,
    len: usize,
    total: u64,
}

impl<const N: usize> RingBrokerLog<N> {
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

    /// Number of retained audit events (`<= N`).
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

    /// Reads the `index`-th retained entry in FIFO order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<BrokerAuditEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        self.entries[(start + index) % N]
    }
}

impl<const N: usize> Default for RingBrokerLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BrokerAuditSink for RingBrokerLog<N> {
    fn record(&mut self, event: BrokerAuditEvent) {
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

/// Auditing decorator wrapping any [`IntentBroker`] and emitting [`BrokerAuditEvent`]s.
pub struct AuditedIntentBroker<B, S> {
    origin: B,
    sink: S,
}

impl<B, S> AuditedIntentBroker<B, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: B, sink: S) -> Self {
        Self { origin, sink }
    }

    /// Borrows the wrapped [`IntentBroker`].
    #[must_use]
    pub const fn origin(&self) -> &B {
        &self.origin
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<B: IntentBroker, S: BrokerAuditSink> IntentBroker for AuditedIntentBroker<B, S> {
    fn launch_for_intent(
        &mut self,
        realm: RealmId,
        intent: IntentKind,
    ) -> Result<BrokeredLaunch, BrokerFault> {
        match self.origin.launch_for_intent(realm, intent) {
            Ok(launch) => {
                self.sink.record(BrokerAuditEvent::Launched {
                    instance: launch.loaded().instance(),
                    realm,
                    app: launch.manifest().app(),
                    intent: launch.manifest().intent(),
                    network: launch.grant().network(),
                });
                Ok(launch)
            }
            Err(fault) => {
                self.sink.record(BrokerAuditEvent::Denied { realm, fault });
                Err(fault)
            }
        }
    }

    fn launch_app(&mut self, realm: RealmId, app: AppId) -> Result<BrokeredLaunch, BrokerFault> {
        match self.origin.launch_app(realm, app) {
            Ok(launch) => {
                self.sink.record(BrokerAuditEvent::Launched {
                    instance: launch.loaded().instance(),
                    realm,
                    app: launch.manifest().app(),
                    intent: launch.manifest().intent(),
                    network: launch.grant().network(),
                });
                Ok(launch)
            }
            Err(fault) => {
                self.sink.record(BrokerAuditEvent::Denied { realm, fault });
                Err(fault)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_intent::{IntentEngine, IntentResolver, ManifestIntentResolver, ResolvedAction};
    use badger_storage::{
        ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmKey, StorageService,
    };
    use badger_store::{FkRamDisk, LogStore};

    use super::*;
    use crate::elf::{FkPageCanvas, SlidingAslrBias, SyntheticElfBuilder};
    use crate::loader::{DynamicAppLoader, PieOnlyLoader};
    use crate::source::{BundleElfSource, FkElfSource};

    const SHEET_MANIFEST: &str = "\
# Declarative Badger OS intent manifest
version=1
intent=spreadsheet.create
label=CalcSheet
net=offline
data=rw
max_pages=4
seed=buchhaltung
seed=haushaltsbuch
";

    const OVERPRIVILEGED_MANIFEST: &str = "\
version=1
intent=note.create
label=LeakyNote
net=internet-only
seed=notiz
";

    #[test]
    fn manifest_parses_bridges_to_resolver_and_rejects_malformed_input() {
        let app = AppId::new(20).unwrap();
        let manifest = IntentManifest::parse(app, SHEET_MANIFEST).expect("parse manifest");
        assert_eq!(manifest.intent(), IntentKind::SpreadsheetCreate);
        assert_eq!(manifest.label(), "CalcSheet");
        assert_eq!(manifest.network(), NetworkTier::Offline);
        assert_eq!(manifest.max_pages(), 4);

        // Bridge directly into badger-intent's ManifestIntentResolver decorator
        let engine = IntentEngine::new();
        let mut resolver = ManifestIntentResolver::<_, 4>::new(&engine);
        resolver.register(manifest.to_intent_entry());

        let proposals = resolver.resolve("buchhaltung");
        assert!(matches!(
            proposals.top().unwrap().action(),
            ResolvedAction::LaunchApp { app_id: 20, .. }
        ));

        // Invalid version rejected
        assert_eq!(
            IntentManifest::parse(app, "version=9\nintent=calc.open\nlabel=X\n").unwrap_err(),
            ManifestFault::UnsupportedVersion
        );
    }

    #[test]
    fn bundle_manifest_and_elf_launch_through_stacked_least_privilege_broker() {
        let disk = FkRamDisk::<128>::new();
        let store = LogStore::<_, 128, 32, 16, 4>::format(disk, 8).unwrap();
        let (mut storage, owner) = StorageService::<_, _, 4, 8, 8, 8, 2048, 2560>::bootstrap(
            store,
            ChaCha20Poly1305::new(),
            0xBADC_0FFE_CAFE_2222,
        );

        let alice = RealmId::new(1).unwrap();
        let sheet_app = AppId::new(30).unwrap();
        let key = RealmKey::derive_from_passphrase(b"alice", b"salt-2", 4).unwrap();
        storage
            .create_realm(&owner, alice, QuotaLimit::new(4096, 16))
            .unwrap();
        let rcap = storage.unlock_realm(alice, key).unwrap();

        let mut elf_bytes = [0u8; 0x600];
        let elf_len = SyntheticElfBuilder::aarch64_pie(0x1200)
            .write_into(&mut elf_bytes)
            .unwrap();

        let mut bundle = ContainerArchive::<8, 2048>::new();
        bundle
            .put(
                ScopedPath::parse("bin/app.elf").unwrap(),
                &elf_bytes[..elf_len],
            )
            .unwrap();
        bundle
            .put(
                ScopedPath::parse("intent.manifest").unwrap(),
                SHEET_MANIFEST.as_bytes(),
            )
            .unwrap();
        let receipt = storage
            .install_package(&rcap, sheet_app, 1, &bundle, QuotaLimit::new(2048, 8))
            .unwrap();

        // Read manifest strictly from bundle/ via BundleManifestSource + NetworkBoundedManifestSource
        {
            let mut bundle_manifests = BundleManifestSource::<_, 4>::new(&mut storage).unwrap();
            bundle_manifests
                .register_bundle(receipt.bundle_cap())
                .unwrap();
            let bounded_manifests =
                NetworkBoundedManifestSource::new(bundle_manifests, NetworkTier::Offline);

            // Fetch ELF from fake (or another storage handle) and load through PieOnlyLoader
            let mut elves = FkElfSource::<4, 0x600>::new();
            elves.insert(sheet_app, &elf_bytes[..elf_len]).unwrap();
            let loader = PieOnlyLoader::new(DynamicAppLoader::<_, _, 4>::new(
                SlidingAslrBias::default_user_window(7),
                FkPageCanvas::<16>::new(),
            ));

            let core_broker =
                ManifestIntentBroker::<_, _, _, 4, 0x600>::new(bounded_manifests, elves, loader);
            let local_only = LocalIntentOnlyBroker::new(core_broker);
            let mut broker = AuditedIntentBroker::new(local_only, RingBrokerLog::<8>::new());

            // 1. WebSearch denied by LocalIntentOnlyBroker
            assert_eq!(
                broker
                    .launch_for_intent(alice, IntentKind::WebSearch)
                    .unwrap_err(),
                BrokerFault::IntentDenied(IntentKind::WebSearch)
            );

            // 2. SpreadsheetCreate launches CalcSheet with Offline least-privilege CapabilityGrant
            let launched = broker
                .launch_for_intent(alice, IntentKind::SpreadsheetCreate)
                .expect("launch spreadsheet app");
            assert_eq!(launched.manifest().app(), sheet_app);
            assert_eq!(launched.grant().network(), NetworkTier::Offline);
            assert!(launched.grant().bundle_read_only());
            assert_eq!(broker.sink().len(), 2);
        }

        // Also verify BundleElfSource works seamlessly with the installed bundle
        let mut bundle_elves = BundleElfSource::<_, 4>::new(&mut storage).unwrap();
        bundle_elves.register_bundle(receipt.bundle_cap()).unwrap();
        let mut out = [0u8; 0x600];
        let fetched = bundle_elves.fetch_elf(sheet_app, &mut out).unwrap();
        assert_eq!(fetched, elf_len);
    }

    const CAMERA_MANIFEST: &str = "\
version=1
intent=note.create
label=CameraNote
ui=media
seed=foto
";

    #[test]
    fn ui_surface_manifest_key_maps_to_media_grant_and_is_policy_bounded() {
        let sheet = AppId::new(40).unwrap();
        let camera = AppId::new(41).unwrap();

        // Default is declarative-only: no MediaSurface capability
        let declarative = IntentManifest::parse(sheet, SHEET_MANIFEST).unwrap();
        assert_eq!(declarative.ui(), UiSurface::Declarative);
        assert_eq!(
            declarative.least_privilege_grant().ui_surface(),
            UiSurface::Declarative
        );

        // ui=media grants the isolated MediaSurface capability
        let media = IntentManifest::parse(camera, CAMERA_MANIFEST).unwrap();
        assert_eq!(media.ui(), UiSurface::Media);
        assert_eq!(media.least_privilege_grant().ui_surface(), UiSurface::Media);

        // Unknown ui value rejected
        assert_eq!(
            IntentManifest::parse(camera, "version=1\nintent=calc.open\nlabel=X\nui=gpu\n")
                .unwrap_err(),
            ManifestFault::InvalidUiSurface
        );

        // Declarative-only ceiling rejects media apps but keeps declarative apps working
        let mut manifests = FkManifestSource::<4>::new();
        manifests.insert(declarative).unwrap();
        manifests.insert(media).unwrap();
        let mut bounded = UiSurfaceBoundedManifestSource::new(manifests, UiSurface::Declarative);
        assert_eq!(
            bounded.fetch_manifest(camera).unwrap_err(),
            ManifestFault::UiSurfaceDenied {
                requested: UiSurface::Media,
                ceiling: UiSurface::Declarative,
            }
        );
        assert_eq!(bounded.fetch_manifest(sheet).unwrap().app(), sheet);
        let mut out = [None; 4];
        assert_eq!(bounded.list_manifest_apps(&mut out), 2);
    }

    #[test]
    fn network_bounded_manifest_source_blocks_overprivileged_app_without_blocking_valid_handlers() {
        let realm = RealmId::new(1).unwrap();
        let leaky = AppId::new(99).unwrap();
        let sheet = AppId::new(100).unwrap();

        let mut manifests = FkManifestSource::<4>::new();
        // Register over-privileged app BEFORE valid offline app
        manifests
            .insert(IntentManifest::parse(leaky, OVERPRIVILEGED_MANIFEST).unwrap())
            .unwrap();
        manifests
            .insert(IntentManifest::parse(sheet, SHEET_MANIFEST).unwrap())
            .unwrap();
        let bounded = NetworkBoundedManifestSource::new(manifests, NetworkTier::Offline);

        let mut elf_bytes = [0u8; 0x600];
        let elf_len = SyntheticElfBuilder::aarch64_pie(0x1200)
            .write_into(&mut elf_bytes)
            .unwrap();
        let mut elves = FkElfSource::<4, 0x600>::new();
        elves.insert(sheet, &elf_bytes[..elf_len]).unwrap();

        let loader = DynamicAppLoader::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(11),
            FkPageCanvas::<8>::new(),
        );
        let mut broker = ManifestIntentBroker::<_, _, _, 4, 0x600>::new(bounded, elves, loader);

        // Direct launch of over-privileged app is denied before any ELF pages are mapped
        let err = broker.launch_app(realm, leaky).unwrap_err();
        assert_eq!(
            err,
            BrokerFault::Manifest(ManifestFault::NetworkTierDenied {
                requested: NetworkTier::InternetOnly,
                ceiling: NetworkTier::Offline,
            })
        );
        assert_eq!(broker.loader().active_count(), 0);

        // Discovery for SpreadsheetCreate skips the denied candidate and launches CalcSheet cleanly
        let launched = broker
            .launch_for_intent(realm, IntentKind::SpreadsheetCreate)
            .expect("valid offline handler must still launch");
        assert_eq!(launched.manifest().app(), sheet);
        assert_eq!(broker.loader().active_count(), 1);
    }
}
