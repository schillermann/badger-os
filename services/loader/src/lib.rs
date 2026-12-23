//! # `badger-loader`
//!
//! Dynamic ELF64 (`ET_DYN` PIE & `ET_EXEC`) application loader service for Badger OS, pure
//! `#![no_std]`, `#![forbid(unsafe_code)]`, and zero-heap in Elegant Objects style:
//! - **Dynamic ELF64 Validation & Materialization** ([`DynamicElf`], [`LoadSegment`],
//!   [`RelaEntry`], [`RelroWindow`], [`PageCanvas`], [`FakePageCanvas`], [`SlidingAslrBias`],
//!   [`SyntheticElf`]).
//! - **Pluggable Bundle Sources & Decorators** ([`ElfSource`], [`BundleElfSource`],
//!   [`FakeElfSource`], [`DigestVerifiedSource`], [`SizeBoundedSource`]).
//! - **Composable Loader Policy & Audit Decorators** ([`AppLaunch`], [`DynamicAppLaunch`],
//!   [`PieOnlyLaunch`], [`ArchPinnedLaunch`], [`QuotaLimitedLaunch`], [`PolicyGatedLaunch`],
//!   [`AuditedLaunch`], [`RingLoaderLog`]).
//! - **Build & Loader Verification Policies** ([`VerificationPolicy`], [`BoardSecurityProfile`],
//!   [`BoardSecurityPolicy`], [`BuildAttestation`], [`ProvenanceSource`], [`FakeProvenanceSource`],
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
    DynamicElf, ElfArch, ElfDynamic, ElfFault, ElfKind, FakePageCanvas, FixedBias, LoadBias,
    LoadBiasSource, LoadSegment, MaterializedImage, PageCanvas, PagePerm, RelaEntry, RelroWindow,
    SlidingAslrBias, SyntheticElf, DEFAULT_CANVAS_PAGES, MAX_LOAD_SEGMENTS, PAGE_BYTES,
    USER_VA_LIMIT,
};
pub use intent::{
    AuditedIntentGate, BrokerAuditEvent, BrokerAuditSink, BrokerFault, BrokeredLaunch,
    BundleManifestSource, CapabilityGrant, FakeManifestSource, IntentGate, IntentManifest,
    LocalOnlyIntentGate, ManifestFault, ManifestIntentGate, ManifestSource, NetBoundedManifests,
    NetworkTier, RingBrokerLog, SurfaceBoundedManifests, UiSurface, DEFAULT_BROKER_AUDIT_CAP,
    DEFAULT_BUNDLE_MANIFEST_PATH, DEFAULT_MANIFEST_MAX_PAGES, DEFAULT_MAX_MANIFEST_APPS,
    MANIFEST_FORMAT_VERSION, MAX_MANIFEST_BYTES,
};
pub use loader::{
    AppLaunch, ArchPinnedLaunch, AuditedLaunch, DynamicAppLaunch, HardenedAppLaunch, InstanceId,
    LaunchRequest, LoadedApp, LoaderAuditEvent, LoaderAuditSink, LoaderFault, PieOnlyLaunch,
    QuotaLimitedLaunch, RingLoaderLog, DEFAULT_LOADER_AUDIT_CAP, DEFAULT_MAX_LOADED_APPS,
};
pub use policy::{
    AllowAllPolicy, AttestationRequiredPolicy, BoardSecurityPolicy, BoardSecurityProfile,
    BuildAttestation, DigestBoundPolicy, DmaCrateGuarantee, DriverClass, FakeProvenanceSource,
    IommuBusMasterPolicy, IommuPresence, PacFallbackPolicy, PacHardening, PacPresence,
    PolicyGatedLaunch, PolicyViolation, ProvenanceSource, RealmScopedProvenance,
    RelroRequiredPolicy, UnsafeCodeGuarantee, VerificationPolicy, DEFAULT_PROVENANCE_CAP,
};
pub use source::{
    BundleElfSource, DigestVerifiedSource, ElfSource, FakeElfSource, SizeBoundedSource,
    SourceFault, VerifiedElfSource, DEFAULT_BUNDLE_ELF_PATH, DEFAULT_FAKE_ELF_BYTES,
    DEFAULT_MAX_SOURCE_APPS,
};
