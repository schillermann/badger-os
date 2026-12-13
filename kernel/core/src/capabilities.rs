use core::fmt;

use crate::console::{Console, Scribe};

/// Hardware Address-Space Identifier (ASID / PCID) silicon capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsidSupport {
    /// Silicon tags TLB entries with `bits`-wide ASIDs (for example `8` or `16` bits).
    Hardware { bits: u8 },
    /// Silicon lacks ASID tags; switching protection domains requires a TLB flush.
    Absent,
}

impl fmt::Display for AsidSupport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hardware { bits } => write!(f, "{bits}-bit hardware"),
            Self::Absent => f.write_str("absent (software flush)"),
        }
    }
}

/// System IOMMU / ARM SMMU DMA-isolation silicon capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IommuSupport {
    /// Hardware IOMMU enforces per-device physical frame tables.
    HardwareIsolated,
    /// Board lacks an IOMMU (for example Raspberry Pi 3/4 SoC peripherals).
    Absent,
}

/// Hardware Pointer Authentication (ARMv8.3-A PAC) capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacSupport {
    /// Hardware cryptographic pointer signing instructions are available.
    Hardware,
    /// Silicon does not implement hardware pointer authentication.
    Absent,
}

impl fmt::Display for PacSupport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hardware => f.write_str("hardware"),
            Self::Absent => f.write_str("absent"),
        }
    }
}

/// TLB maintenance discipline derived from [`AsidSupport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlbDiscipline {
    /// Hardware ASIDs isolate TLB entries across protection-domain switches.
    HardwareTagged,
    /// [`crate::Platform`] decorator must emit `FlushTlb` whenever switching protection domains.
    FlushOnDomainSwitch,
}

/// Loader / admission policy for user-space bus-master DMA drivers derived from [`IommuSupport`].
///
/// Implements the security-feature rule in `docs/ARCHITECTURE.md`: missing hardware
/// isolation never silently downgrades security; it triggers stricter verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverAdmissionPolicy {
    /// Untrusted binary bus-master drivers are confined by IOMMU page tables.
    UntrustedBinariesIsolatedByIommu,
    /// Bus-master drivers must be compiled with `#![forbid(unsafe_code)]` against `badger-dma`.
    RequireVerifiedSafeRust,
}

impl fmt::Display for DriverAdmissionPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UntrustedBinariesIsolatedByIommu => f.write_str("iommu-isolated"),
            Self::RequireVerifiedSafeRust => f.write_str("forbid(unsafe_code)"),
        }
    }
}

/// Encapsulated silicon capability profile negotiated at boot.
///
/// Exposes domain policies (`tlb_discipline`, `bus_master_policy`) and *Tell, Don't Ask*
/// reporting (`announce`) rather than naked boolean fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HardwareCapabilities {
    asid: AsidSupport,
    iommu: IommuSupport,
    pac: PacSupport,
}

impl HardwareCapabilities {
    /// Code-free constructor binding negotiated silicon features.
    pub const fn new(asid: AsidSupport, iommu: IommuSupport, pac: PacSupport) -> Self {
        Self { asid, iommu, pac }
    }

    /// Derives the required TLB shootdown discipline for protection-domain switches.
    #[must_use]
    pub const fn tlb_discipline(&self) -> TlbDiscipline {
        match self.asid {
            AsidSupport::Hardware { .. } => TlbDiscipline::HardwareTagged,
            AsidSupport::Absent => TlbDiscipline::FlushOnDomainSwitch,
        }
    }

    /// Derives the mandatory admission policy for third-party bus-master DMA drivers.
    #[must_use]
    pub const fn bus_master_policy(&self) -> DriverAdmissionPolicy {
        match self.iommu {
            IommuSupport::HardwareIsolated => {
                DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
            }
            IommuSupport::Absent => DriverAdmissionPolicy::RequireVerifiedSafeRust,
        }
    }

    /// Announces negotiated silicon capabilities and derived security policies onto `console`.
    pub fn announce(&self, console: &mut dyn Console) {
        let iommu_desc = match self.iommu {
            IommuSupport::HardwareIsolated => "present",
            IommuSupport::Absent => "absent",
        };
        Scribe::new(console).inscribe_line(format_args!(
            "ASID: {} | IOMMU: {} (DMA policy: {}) | PAC: {}",
            self.asid,
            iommu_desc,
            self.bus_master_policy(),
            self.pac
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;

    #[test]
    fn missing_iommu_enforces_safe_rust_driver_policy_and_missing_asid_flushes_tlb() {
        let minimal = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        assert_eq!(minimal.tlb_discipline(), TlbDiscipline::FlushOnDomainSwitch);
        assert_eq!(
            minimal.bus_master_policy(),
            DriverAdmissionPolicy::RequireVerifiedSafeRust
        );

        let rich = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::HardwareIsolated,
            PacSupport::Hardware,
        );
        assert_eq!(rich.tlb_discipline(), TlbDiscipline::HardwareTagged);
        assert_eq!(
            rich.bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );

        let mut out = FakeConsole::<128>::new();
        minimal.announce(&mut out);
        assert!(out
            .text()
            .unwrap()
            .contains("DMA policy: forbid(unsafe_code)"));
    }
}
