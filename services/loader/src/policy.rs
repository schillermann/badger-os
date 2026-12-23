//! Build & loader verification policies (`VerificationPolicy`), cryptographic build
//! provenance ([`BuildAttestation`], [`ProvenanceSource`]), and composable Elegant Objects
//! decorators for `badger-loader`:
//! - [`DigestBoundPolicy`]: binds any present [`BuildAttestation`] to the exact SHA-256
//!   [`ContentHash`] of the ELF image, preventing replay or binary tampering
//! - [`AttestationRequiredPolicy`]: rejects images lacking a [`BuildAttestation`]
//! - [`IommuBusMasterPolicy`]: enforces `docs/ARCHITECTURE.md` §6 — on IOMMU-less boards,
//!   untrusted binary bus-master drivers are rejected and bus-master drivers MUST carry
//!   verified `#![forbid(unsafe_code)]` + `badger-dma` provenance
//! - [`PacFallbackPolicy`]: enforces `docs/ARCHITECTURE.md` §1 — missing hardware Pointer
//!   Authentication never silently downgrades security; requires software CFI hardening
//! - [`RelroRequiredPolicy`]: requires `PT_GNU_RELRO` protection on loaded ELF images
//! - [`BoardSecurityPolicy`]: envelope composing the full board-derived decorator stack
//! - [`RealmScopedProvenance`]: provenance decorator isolating attestations to one [`RealmId`]
//! - [`PolicyGatedLaunch`]: [`AppLaunch`] decorator verifying policy before loading

use core::fmt;

use badger_storage::RealmId;
use badger_store::{ContentHash, Sha256};

use crate::elf::{DynamicElf, ElfFault};
use crate::loader::{AppLaunch, InstanceId, LaunchRequest, LoadedApp, LoaderFault};

/// Default capacity of [`FakeProvenanceSource`].
pub const DEFAULT_PROVENANCE_CAP: usize = 16;

/// Hardware IOMMU / ARM SMMU isolation presence negotiated from the board adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IommuPresence {
    /// Hardware IOMMU / SMMU enforces per-device physical frame page tables.
    HardwareIsolated,
    /// Board lacks a hardware IOMMU (e.g., Raspberry Pi 3/4 or QEMU `virt` without SMMU).
    Absent,
}

/// Hardware Pointer Authentication (ARMv8.3-A PAC) presence negotiated from the board adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacPresence {
    /// Hardware cryptographic pointer signing instructions are available.
    Hardware,
    /// Silicon lacks hardware pointer authentication; software fallback policy applies.
    Absent,
}

/// Encapsulated board security capability profile driving loader verification policies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardSecurityProfile {
    iommu: IommuPresence,
    pac: PacPresence,
}

impl BoardSecurityProfile {
    /// Code-free primary constructor binding negotiated board security capabilities.
    #[must_use]
    pub const fn new(iommu: IommuPresence, pac: PacPresence) -> Self {
        Self { iommu, pac }
    }

    /// Secondary constructor for IOMMU-less boards without hardware PAC (e.g., Raspberry Pi 3/4,
    /// QEMU `virt` without SMMU).
    #[must_use]
    pub const fn iommu_less() -> Self {
        Self::new(IommuPresence::Absent, PacPresence::Absent)
    }

    /// Secondary constructor for boards with hardware IOMMU and hardware PAC.
    #[must_use]
    pub const fn iommu_isolated() -> Self {
        Self::new(IommuPresence::HardwareIsolated, PacPresence::Hardware)
    }

    /// Negotiated IOMMU isolation presence.
    #[must_use]
    pub const fn iommu(self) -> IommuPresence {
        self.iommu
    }

    /// Negotiated hardware PAC presence.
    #[must_use]
    pub const fn pac(self) -> PacPresence {
        self.pac
    }
}

/// Device/workload trust class determining which DMA and loader verification policies apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverClass {
    /// Standard unprivileged application with no hardware capabilities.
    Application,
    /// MMIO + IRQ peripheral driver confined via `MmioCap` and `IrqCap`.
    MmioDriver,
    /// Central SoC DMA driver confined via kernel-validated `DmaCap`.
    SocDmaDriver,
    /// Bus-master device driver with on-device DMA (PCIe, NVMe, VirtIO, USB xHCI).
    BusMasterDriver,
}

/// Compile-time `#![forbid(unsafe_code)]` verification status recorded at build time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsafeCodeGuarantee {
    /// Crate compiled from source with `#![forbid(unsafe_code)]` and zero unsafe allowances.
    ForbidUnsafeCode,
    /// Binary was not verified to forbid `unsafe` code.
    Unverified,
}

/// Compile-time `badger-dma` typestate ring dependency status recorded at build time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaCrateGuarantee {
    /// Driver compiled against the verified `badger-dma` typestate ring crate.
    VerifiedBadgerDma,
    /// Driver was not verified to use `badger-dma`.
    Unverified,
}

/// Control-flow / pointer hardening status recorded at build time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacHardening {
    /// Compiled with hardware PAC pointer signing (`branch-protection=pac-ret`).
    HardwarePacSigned,
    /// Compiled with software CFI / shadow-stack hardening for non-PAC silicon.
    SoftwareCfiHardened,
    /// Binary carries no pointer/CFI hardening metadata.
    Unhardened,
}

/// Immutable build-time verification attestation cryptographically bound to an ELF image digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildAttestation {
    image_digest: ContentHash,
    driver_class: DriverClass,
    unsafe_guarantee: UnsafeCodeGuarantee,
    dma_guarantee: DmaCrateGuarantee,
    pac_hardening: PacHardening,
}

impl BuildAttestation {
    /// Code-free primary constructor binding build provenance fields.
    #[must_use]
    pub const fn new(
        image_digest: ContentHash,
        driver_class: DriverClass,
        unsafe_guarantee: UnsafeCodeGuarantee,
        dma_guarantee: DmaCrateGuarantee,
        pac_hardening: PacHardening,
    ) -> Self {
        Self {
            image_digest,
            driver_class,
            unsafe_guarantee,
            dma_guarantee,
            pac_hardening,
        }
    }

    /// Secondary constructor computing the SHA-256 [`ContentHash`] of `elf_bytes` for a verified
    /// safe-Rust bus-master driver (`#![forbid(unsafe_code)]` + `badger-dma` + software CFI).
    #[must_use]
    pub fn verified_safe_bus_master(elf_bytes: &[u8]) -> Self {
        Self::new(
            sha256_of(elf_bytes),
            DriverClass::BusMasterDriver,
            UnsafeCodeGuarantee::ForbidUnsafeCode,
            DmaCrateGuarantee::VerifiedBadgerDma,
            PacHardening::SoftwareCfiHardened,
        )
    }

    /// Secondary constructor for a verified unprivileged application with software CFI hardening.
    #[must_use]
    pub fn verified_application(elf_bytes: &[u8]) -> Self {
        Self::new(
            sha256_of(elf_bytes),
            DriverClass::Application,
            UnsafeCodeGuarantee::ForbidUnsafeCode,
            DmaCrateGuarantee::Unverified,
            PacHardening::SoftwareCfiHardened,
        )
    }

    /// SHA-256 digest of the attested ELF image.
    #[must_use]
    pub const fn image_digest(&self) -> ContentHash {
        self.image_digest
    }

    /// Workload / driver classification.
    #[must_use]
    pub const fn driver_class(&self) -> DriverClass {
        self.driver_class
    }

    /// Compile-time `#![forbid(unsafe_code)]` guarantee.
    #[must_use]
    pub const fn unsafe_guarantee(&self) -> UnsafeCodeGuarantee {
        self.unsafe_guarantee
    }

    /// Compile-time `badger-dma` crate binding guarantee.
    #[must_use]
    pub const fn dma_guarantee(&self) -> DmaCrateGuarantee {
        self.dma_guarantee
    }

    /// Pointer / control-flow hardening status.
    #[must_use]
    pub const fn pac_hardening(&self) -> PacHardening {
        self.pac_hardening
    }
}

/// Typed failure emitted when a [`VerificationPolicy`] rejects an ELF image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyViolation {
    /// Policy requires a [`BuildAttestation`], but none was found for the launch request.
    MissingAttestation,
    /// ELF image SHA-256 digest did not match the [`BuildAttestation`]'s pinned digest.
    DigestMismatch,
    /// Unattested binary rejected on an IOMMU-less board (fail-closed bus-master defense).
    UntrustedBusMasterRejected,
    /// Bus-master driver on an IOMMU-less board lacked `#![forbid(unsafe_code)]`.
    UnsafeCodeForbidden,
    /// Bus-master driver on an IOMMU-less board was not compiled against `badger-dma`.
    UnverifiedDmaCrate,
    /// ELF image lacked a `PT_GNU_RELRO` segment required for read-only GOT hardening.
    MissingRelro,
    /// Board lacks hardware PAC and image lacked software CFI / PAC hardening attestation.
    MissingSoftwareCfiFallback,
    /// Fixed-capacity provenance registry cannot store additional attestations.
    ProvenanceRegistryFull,
    /// ELF image could not be parsed during policy inspection.
    MalformedImage(ElfFault),
}

impl From<ElfFault> for PolicyViolation {
    fn from(fault: ElfFault) -> Self {
        Self::MalformedImage(fault)
    }
}

impl fmt::Display for PolicyViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAttestation => {
                f.write_str("build verification attestation missing for launch request")
            }
            Self::DigestMismatch => {
                f.write_str("elf SHA-256 digest does not match build attestation")
            }
            Self::UntrustedBusMasterRejected => {
                f.write_str("untrusted binary rejected on IOMMU-less board")
            }
            Self::UnsafeCodeForbidden => {
                f.write_str("bus-master driver on IOMMU-less board must forbid(unsafe_code)")
            }
            Self::UnverifiedDmaCrate => {
                f.write_str("bus-master driver on IOMMU-less board must use verified badger-dma")
            }
            Self::MissingRelro => f.write_str("elf image lacks required PT_GNU_RELRO segment"),
            Self::MissingSoftwareCfiFallback => {
                f.write_str("missing hardware PAC requires software CFI hardening attestation")
            }
            Self::ProvenanceRegistryFull => {
                f.write_str("fixed-capacity provenance registry is full")
            }
            Self::MalformedImage(e) => write!(f, "malformed elf during policy check: {e}"),
        }
    }
}

/// Polymorphic contract supplying [`BuildAttestation`] records for launch requests.
pub trait ProvenanceSource {
    /// Looks up the immutable [`BuildAttestation`] associated with `request`, if any.
    fn attestation(&self, request: LaunchRequest) -> Option<BuildAttestation>;
}

impl<S: ProvenanceSource + ?Sized> ProvenanceSource for &S {
    fn attestation(&self, request: LaunchRequest) -> Option<BuildAttestation> {
        (**self).attestation(request)
    }
}

/// Zero-heap in-memory [`ProvenanceSource`] fake for deterministic tests and static manifests.
#[derive(Debug)]
pub struct FakeProvenanceSource<const N: usize = DEFAULT_PROVENANCE_CAP> {
    entries: [Option<(LaunchRequest, BuildAttestation)>; N],
}

impl<const N: usize> FakeProvenanceSource<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: [None; N] }
    }

    /// Registers or replaces the [`BuildAttestation`] for `request`.
    ///
    /// Returns `Err(PolicyViolation::ProvenanceRegistryFull)` if the fixed table is full.
    pub fn register(
        &mut self,
        request: LaunchRequest,
        attestation: BuildAttestation,
    ) -> Result<(), PolicyViolation> {
        for (existing_req, existing_att) in self.entries.iter_mut().flatten() {
            if *existing_req == request {
                *existing_att = attestation;
                return Ok(());
            }
        }
        let free = self
            .entries
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(PolicyViolation::ProvenanceRegistryFull)?;
        *free = Some((request, attestation));
        Ok(())
    }
}

impl<const N: usize> Default for FakeProvenanceSource<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ProvenanceSource for FakeProvenanceSource<N> {
    fn attestation(&self, request: LaunchRequest) -> Option<BuildAttestation> {
        self.entries
            .iter()
            .flatten()
            .find_map(|&(req, att)| if req == request { Some(att) } else { None })
    }
}

/// [`ProvenanceSource`] decorator confining attestation lookups strictly to one [`RealmId`],
/// preventing cross-realm attestation leakage.
#[derive(Debug)]
pub struct RealmScopedProvenance<S> {
    origin: S,
    allowed_realm: RealmId,
}

impl<S> RealmScopedProvenance<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, allowed_realm: RealmId) -> Self {
        Self {
            origin,
            allowed_realm,
        }
    }

    /// Borrows the wrapped [`ProvenanceSource`].
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }
}

impl<S: ProvenanceSource> ProvenanceSource for RealmScopedProvenance<S> {
    fn attestation(&self, request: LaunchRequest) -> Option<BuildAttestation> {
        if request.realm() != self.allowed_realm {
            return None;
        }
        self.origin.attestation(request)
    }
}

/// Polymorphic contract verifying whether an ELF binary satisfies build and loader policies.
pub trait VerificationPolicy {
    /// Validates `elf_bytes` and its optional [`BuildAttestation`] for `request`.
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation>;
}

impl<P: VerificationPolicy + ?Sized> VerificationPolicy for &P {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        (**self).verify(request, elf_bytes, attestation)
    }
}

/// Neutral base [`VerificationPolicy`] permitting all images so concrete policy decorators can
/// compose cleanly on top of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllowAllPolicy;

impl AllowAllPolicy {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl VerificationPolicy for AllowAllPolicy {
    fn verify(
        &self,
        _request: LaunchRequest,
        _elf_bytes: &[u8],
        _attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        Ok(())
    }
}

/// Policy decorator ensuring that whenever a [`BuildAttestation`] is supplied, its pinned
/// SHA-256 digest matches `elf_bytes` bit-for-bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DigestBoundPolicy<P> {
    origin: P,
}

impl<P> DigestBoundPolicy<P> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped policy.
    #[must_use]
    pub const fn origin(&self) -> &P {
        &self.origin
    }
}

impl<P: VerificationPolicy> VerificationPolicy for DigestBoundPolicy<P> {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        if let Some(att) = attestation {
            if sha256_of(elf_bytes) != att.image_digest() {
                return Err(PolicyViolation::DigestMismatch);
            }
        }
        self.origin.verify(request, elf_bytes, attestation)
    }
}

/// Policy decorator rejecting any launch request that lacks a [`BuildAttestation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttestationRequiredPolicy<P> {
    origin: P,
}

impl<P> AttestationRequiredPolicy<P> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped policy.
    #[must_use]
    pub const fn origin(&self) -> &P {
        &self.origin
    }
}

impl<P: VerificationPolicy> VerificationPolicy for AttestationRequiredPolicy<P> {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        if attestation.is_none() {
            return Err(PolicyViolation::MissingAttestation);
        }
        self.origin.verify(request, elf_bytes, attestation)
    }
}

/// Policy decorator enforcing Badger OS's IOMMU-dependent bus-master driver admission rule:
/// - On [`IommuPresence::HardwareIsolated`] boards, hardware IOMMU page tables confine even
///   untrusted binary bus-master drivers.
/// - On [`IommuPresence::Absent`] boards, unattested binaries are rejected fail-closed, and
///   [`DriverClass::BusMasterDriver`] binaries MUST carry [`UnsafeCodeGuarantee::ForbidUnsafeCode`]
///   and [`DmaCrateGuarantee::VerifiedBadgerDma`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IommuBusMasterPolicy<P> {
    origin: P,
    iommu: IommuPresence,
}

impl<P> IommuBusMasterPolicy<P> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: P, iommu: IommuPresence) -> Self {
        Self { origin, iommu }
    }

    /// Borrows the wrapped policy.
    #[must_use]
    pub const fn origin(&self) -> &P {
        &self.origin
    }
}

impl<P: VerificationPolicy> VerificationPolicy for IommuBusMasterPolicy<P> {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        if self.iommu == IommuPresence::Absent {
            let att = attestation.ok_or(PolicyViolation::UntrustedBusMasterRejected)?;
            if att.driver_class() == DriverClass::BusMasterDriver {
                if att.unsafe_guarantee() != UnsafeCodeGuarantee::ForbidUnsafeCode {
                    return Err(PolicyViolation::UnsafeCodeForbidden);
                }
                if att.dma_guarantee() != DmaCrateGuarantee::VerifiedBadgerDma {
                    return Err(PolicyViolation::UnverifiedDmaCrate);
                }
            }
        }
        self.origin.verify(request, elf_bytes, attestation)
    }
}

/// Policy decorator enforcing that missing hardware Pointer Authentication ([`PacPresence::Absent`])
/// triggers mandatory software CFI hardening rather than silent security downgrade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacFallbackPolicy<P> {
    origin: P,
    pac: PacPresence,
}

impl<P> PacFallbackPolicy<P> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: P, pac: PacPresence) -> Self {
        Self { origin, pac }
    }

    /// Borrows the wrapped policy.
    #[must_use]
    pub const fn origin(&self) -> &P {
        &self.origin
    }
}

impl<P: VerificationPolicy> VerificationPolicy for PacFallbackPolicy<P> {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        if self.pac == PacPresence::Absent {
            let att = attestation.ok_or(PolicyViolation::MissingSoftwareCfiFallback)?;
            if att.pac_hardening() != PacHardening::SoftwareCfiHardened {
                return Err(PolicyViolation::MissingSoftwareCfiFallback);
            }
        }
        self.origin.verify(request, elf_bytes, attestation)
    }
}

/// Policy decorator requiring a valid `PT_GNU_RELRO` segment so relocated GOT / function-pointer
/// tables are frozen read-only before execution begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelroRequiredPolicy<P> {
    origin: P,
}

impl<P> RelroRequiredPolicy<P> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped policy.
    #[must_use]
    pub const fn origin(&self) -> &P {
        &self.origin
    }
}

impl<P: VerificationPolicy> VerificationPolicy for RelroRequiredPolicy<P> {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        let elf = DynamicElf::parse(elf_bytes)?;
        if elf.relro().is_none() {
            return Err(PolicyViolation::MissingRelro);
        }
        self.origin.verify(request, elf_bytes, attestation)
    }
}

/// Envelope composing the complete board-derived loader verification policy over a flat
/// `#![no_std]` slice of [`VerificationPolicy`] trait objects (`R15`, zero generic tower):
/// `DigestBoundPolicy` -> `IommuBusMasterPolicy` -> `PacFallbackPolicy` -> `RelroRequiredPolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardSecurityPolicy {
    profile: BoardSecurityProfile,
}

impl BoardSecurityPolicy {
    /// Code-free primary constructor deriving the full loader verification policy from `profile`.
    #[must_use]
    pub const fn from_profile(profile: BoardSecurityProfile) -> Self {
        Self { profile }
    }
}

impl VerificationPolicy for BoardSecurityPolicy {
    fn verify(
        &self,
        request: LaunchRequest,
        elf_bytes: &[u8],
        attestation: Option<&BuildAttestation>,
    ) -> Result<(), PolicyViolation> {
        let allow = AllowAllPolicy::new();
        let digest = DigestBoundPolicy::new(allow);
        let iommu = IommuBusMasterPolicy::new(allow, self.profile.iommu());
        let pac = PacFallbackPolicy::new(allow, self.profile.pac());
        let relro = RelroRequiredPolicy::new(allow);
        let checks: [&dyn VerificationPolicy; 4] = [&digest, &iommu, &pac, &relro];
        for check in checks {
            check.verify(request, elf_bytes, attestation)?;
        }
        Ok(())
    }
}

/// [`AppLaunch`] decorator enforcing a [`VerificationPolicy`] against a [`ProvenanceSource`]
/// before delegating to the wrapped loader.
#[derive(Debug)]
pub struct PolicyGatedLaunch<L, P, S> {
    origin: L,
    policy: P,
    provenance: S,
}

impl<L, P, S> PolicyGatedLaunch<L, P, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L, policy: P, provenance: S) -> Self {
        Self {
            origin,
            policy,
            provenance,
        }
    }

    /// Borrows the wrapped [`AppLaunch`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }

    /// Borrows the configured [`VerificationPolicy`].
    #[must_use]
    pub const fn policy(&self) -> &P {
        &self.policy
    }

    /// Borrows the configured [`ProvenanceSource`].
    #[must_use]
    pub const fn provenance(&self) -> &S {
        &self.provenance
    }

    /// Mutably borrows the [`ProvenanceSource`] (e.g., to register newly built attestations).
    #[must_use]
    pub fn provenance_mut(&mut self) -> &mut S {
        &mut self.provenance
    }
}

impl<L: AppLaunch, P: VerificationPolicy, S: ProvenanceSource> AppLaunch
    for PolicyGatedLaunch<L, P, S>
{
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        let attestation = self.provenance.attestation(request);
        self.policy
            .verify(request, elf_bytes, attestation.as_ref())?;
        self.origin.load(request, elf_bytes)
    }

    fn unload(&mut self, instance: InstanceId) -> Result<(), LoaderFault> {
        self.origin.unload(instance)
    }

    fn instance(&self, instance: InstanceId) -> Option<LoadedApp> {
        self.origin.instance(instance)
    }

    fn list_instances(&self, out: &mut [Option<LoadedApp>]) -> usize {
        self.origin.list_instances(out)
    }

    fn active_count(&self) -> usize {
        self.origin.active_count()
    }

    fn total_mapped_pages(&self) -> usize {
        self.origin.total_mapped_pages()
    }
}

fn sha256_of(bytes: &[u8]) -> ContentHash {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize()
}

#[cfg(test)]
mod tests {
    use badger_storage::AppId;

    use super::*;
    use crate::elf::{ElfArch, ElfKind, FakePageCanvas, SlidingAslrBias, SyntheticElf};
    use crate::loader::{AuditedLaunch, DynamicAppLaunch, LoaderAuditEvent, RingLoaderLog};

    fn build_pie_elf(with_relro: bool) -> ([u8; 0x600], usize) {
        let mut buf = [0u8; 0x600];
        let len = SyntheticElf::new(ElfArch::Aarch64, ElfKind::Pie, with_relro, 0x1200)
            .write_into(&mut buf)
            .expect("synthetic pie elf");
        (buf, len)
    }

    #[test]
    fn iommu_less_board_rejects_untrusted_and_unsafe_bus_master_drivers_and_admits_verified_safe_rust(
    ) {
        let realm = RealmId::new(1).expect("realm");
        let drv_untrusted = AppId::new(100).expect("app");
        let drv_unsafe = AppId::new(101).expect("app");
        let drv_no_dma = AppId::new(102).expect("app");
        let drv_no_cfi = AppId::new(103).expect("app");
        let drv_verified = AppId::new(104).expect("app");

        let (elf_buf, elf_len) = build_pie_elf(true);
        let elf = &elf_buf[..elf_len];
        let digest = sha256_of(elf);

        let mut provenance = FakeProvenanceSource::<8>::new();
        // drv_untrusted intentionally omitted (no attestation).
        provenance
            .register(
                LaunchRequest::new(realm, drv_unsafe),
                BuildAttestation::new(
                    digest,
                    DriverClass::BusMasterDriver,
                    UnsafeCodeGuarantee::Unverified,
                    DmaCrateGuarantee::VerifiedBadgerDma,
                    PacHardening::SoftwareCfiHardened,
                ),
            )
            .expect("register unsafe");
        provenance
            .register(
                LaunchRequest::new(realm, drv_no_dma),
                BuildAttestation::new(
                    digest,
                    DriverClass::BusMasterDriver,
                    UnsafeCodeGuarantee::ForbidUnsafeCode,
                    DmaCrateGuarantee::Unverified,
                    PacHardening::SoftwareCfiHardened,
                ),
            )
            .expect("register no dma");
        provenance
            .register(
                LaunchRequest::new(realm, drv_no_cfi),
                BuildAttestation::new(
                    digest,
                    DriverClass::BusMasterDriver,
                    UnsafeCodeGuarantee::ForbidUnsafeCode,
                    DmaCrateGuarantee::VerifiedBadgerDma,
                    PacHardening::Unhardened,
                ),
            )
            .expect("register no cfi");
        provenance
            .register(
                LaunchRequest::new(realm, drv_verified),
                BuildAttestation::verified_safe_bus_master(elf),
            )
            .expect("register verified");

        let mut core = DynamicAppLaunch::<_, _, 8>::new(
            SlidingAslrBias::default_user_window(7),
            FakePageCanvas::<16>::new(),
        );
        let mut hardened = crate::loader::HardenedAppLaunch::new(
            &mut core as &mut dyn AppLaunch,
            ElfArch::Aarch64,
            4,
            16,
        );
        let mut policy_loader = PolicyGatedLaunch::new(
            &mut hardened as &mut dyn AppLaunch,
            BoardSecurityPolicy::from_profile(BoardSecurityProfile::iommu_less()),
            provenance,
        );
        let mut loader = AuditedLaunch::new(
            &mut policy_loader as &mut dyn AppLaunch,
            RingLoaderLog::<16>::new(),
        );

        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, drv_untrusted), elf)
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::UntrustedBusMasterRejected)
        );
        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, drv_unsafe), elf)
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::UnsafeCodeForbidden)
        );
        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, drv_no_dma), elf)
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::UnverifiedDmaCrate)
        );
        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, drv_no_cfi), elf)
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::MissingSoftwareCfiFallback)
        );

        // Tampering with 1 byte of the verified ELF fails digest binding.
        let mut tampered = elf_buf;
        tampered[elf_len - 1] ^= 0xff;
        assert_eq!(
            loader
                .load(
                    LaunchRequest::new(realm, drv_verified),
                    &tampered[..elf_len]
                )
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::DigestMismatch)
        );

        // Authentic verified safe-Rust bus-master driver loads cleanly!
        let loaded = loader
            .load(LaunchRequest::new(realm, drv_verified), elf)
            .expect("verified bus-master driver should load");
        assert_eq!(loaded.app(), drv_verified);
        assert_eq!(loader.sink().len(), 6);
        assert!(matches!(
            loader.sink().get(0),
            Some(LoaderAuditEvent::AppLoadDenied {
                fault: LoaderFault::Policy(PolicyViolation::UntrustedBusMasterRejected),
                ..
            })
        ));
    }

    #[test]
    fn iommu_isolated_board_admits_untrusted_relro_binary_but_still_rejects_missing_relro() {
        let realm = RealmId::new(2).expect("realm");
        let drv = AppId::new(200).expect("app");
        let (relro_buf, relro_len) = build_pie_elf(true);
        let (no_relro_buf, no_relro_len) = build_pie_elf(false);

        let core = DynamicAppLaunch::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(11),
            FakePageCanvas::<16>::new(),
        );
        let mut loader = PolicyGatedLaunch::new(
            core,
            BoardSecurityPolicy::from_profile(BoardSecurityProfile::iommu_isolated()),
            FakeProvenanceSource::<4>::new(),
        );

        // Missing PT_GNU_RELRO is still rejected even with hardware IOMMU + PAC.
        assert_eq!(
            loader
                .load(
                    LaunchRequest::new(realm, drv),
                    &no_relro_buf[..no_relro_len]
                )
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::MissingRelro)
        );

        // Unattested binary with PT_GNU_RELRO is admitted because hardware IOMMU isolates DMA.
        let loaded = loader
            .load(LaunchRequest::new(realm, drv), &relro_buf[..relro_len])
            .expect("iommu-isolated board admits untrusted relro binary");
        assert_eq!(loaded.app(), drv);
    }

    #[test]
    fn realm_scoped_provenance_and_attestation_required_policy_prevent_cross_realm_leakage() {
        let realm_a = RealmId::new(1).expect("realm a");
        let realm_b = RealmId::new(2).expect("realm b");
        let app = AppId::new(50).expect("app");
        let (elf_buf, elf_len) = build_pie_elf(true);
        let elf = &elf_buf[..elf_len];

        let mut source = FakeProvenanceSource::<4>::new();
        source
            .register(
                LaunchRequest::new(realm_a, app),
                BuildAttestation::verified_application(elf),
            )
            .expect("register realm a");
        source
            .register(
                LaunchRequest::new(realm_b, app),
                BuildAttestation::verified_application(elf),
            )
            .expect("register realm b");

        let scoped = RealmScopedProvenance::new(source, realm_a);
        let policy = AttestationRequiredPolicy::new(DigestBoundPolicy::new(AllowAllPolicy::new()));

        assert!(policy
            .verify(
                LaunchRequest::new(realm_a, app),
                elf,
                scoped
                    .attestation(LaunchRequest::new(realm_a, app))
                    .as_ref()
            )
            .is_ok());
        assert_eq!(
            policy.verify(
                LaunchRequest::new(realm_b, app),
                elf,
                scoped
                    .attestation(LaunchRequest::new(realm_b, app))
                    .as_ref()
            ),
            Err(PolicyViolation::MissingAttestation)
        );
    }
}
