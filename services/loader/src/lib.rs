//! # `badger-loader`
//!
//! Dynamic ELF64 (`ET_DYN` PIE & `ET_EXEC`) application loader service for Badger OS, pure
//! `#![no_std]`, `#![forbid(unsafe_code)]`, and zero-heap in Elegant Objects style:
//! - **Dynamic ELF64 Validation & Materialization** ([`DynamicElf`], [`LoadSegment`],
//!   [`RelaEntry`], [`RelroWindow`], [`PageCanvas`], [`FkPageCanvas`], [`SlidingAslrBias`],
//!   [`SyntheticElfBuilder`]).
//! - **Pluggable Bundle Sources & Decorators** ([`ElfSource`], [`BundleElfSource`],
//!   [`FkElfSource`], [`DigestVerifiedSource`], [`SizeBoundedSource`]).
//! - **Composable Loader Policy & Audit Decorators** ([`AppLoader`], [`DynamicAppLoader`],
//!   [`PieOnlyLoader`], [`ArchPinnedLoader`], [`QuotaLimitedLoader`], [`PolicyEnforcingLoader`],
//!   [`AuditedLoader`], [`RingLoaderLog`]).
//! - **Build & Loader Verification Policies** ([`VerificationPolicy`], [`BoardSecurityProfile`],
//!   [`BoardSecurityPolicy`], [`BuildAttestation`], [`ProvenanceSource`], [`FkProvenanceSource`],
//!   [`RealmScopedProvenance`], [`DigestBoundPolicy`], [`AttestationRequiredPolicy`],
//!   [`IommuBusMasterPolicy`], [`PacFallbackPolicy`], [`RelroRequiredPolicy`]).

#![no_std]
#![forbid(unsafe_code)]

pub mod elf;
pub mod intent;
pub mod loader;
pub mod policy;
pub mod source;

pub use elf::{
    DynamicElf, DynamicInfo, ElfArch, ElfFault, ElfKind, FixedBias, FkPageCanvas, LoadBias,
    LoadBiasSource, LoadSegment, MaterializedImage, PageCanvas, PagePerm, RelaEntry, RelroWindow,
    SlidingAslrBias, SyntheticElfBuilder, DEFAULT_CANVAS_PAGES, MAX_LOAD_SEGMENTS, PAGE_BYTES,
    USER_VA_LIMIT,
};
pub use intent::{
    AuditedIntentBroker, BrokerAuditEvent, BrokerAuditSink, BrokerFault, BrokeredLaunch,
    BundleManifestSource, CapabilityGrant, FkManifestSource, IntentBroker, IntentManifest,
    LocalIntentOnlyBroker, ManifestFault, ManifestIntentBroker, ManifestSource,
    NetworkBoundedManifestSource, NetworkTier, RingBrokerLog, UiSurface,
    UiSurfaceBoundedManifestSource, DEFAULT_BROKER_AUDIT_CAP, DEFAULT_BUNDLE_MANIFEST_PATH,
    DEFAULT_MANIFEST_MAX_PAGES, DEFAULT_MAX_MANIFEST_APPS, MANIFEST_FORMAT_VERSION,
    MAX_MANIFEST_BYTES,
};
pub use loader::{
    AppLoader, ArchPinnedLoader, AuditedLoader, DynamicAppLoader, InstanceId, LaunchRequest,
    LoadedApp, LoaderAuditEvent, LoaderAuditSink, LoaderFault, PieOnlyLoader, QuotaLimitedLoader,
    RingLoaderLog, DEFAULT_LOADER_AUDIT_CAP, DEFAULT_MAX_LOADED_APPS,
};
pub use policy::{
    AllowAllPolicy, AttestationRequiredPolicy, BoardSecurityPolicy, BoardSecurityProfile,
    BuildAttestation, DigestBoundPolicy, DmaCrateGuarantee, DriverClass, FkProvenanceSource,
    IommuBusMasterPolicy, IommuPresence, PacFallbackPolicy, PacHardening, PacPresence,
    PolicyEnforcingLoader, PolicyViolation, ProvenanceSource, RealmScopedProvenance,
    RelroRequiredPolicy, UnsafeCodeGuarantee, VerificationPolicy, DEFAULT_PROVENANCE_CAP,
};
pub use source::{
    BundleElfSource, DigestVerifiedSource, ElfSource, FkElfSource, SizeBoundedSource, SourceFault,
    DEFAULT_BUNDLE_ELF_PATH, DEFAULT_FAKE_ELF_BYTES, DEFAULT_MAX_SOURCE_APPS,
};
