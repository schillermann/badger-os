use std::collections::{BTreeMap, VecDeque};
use std::thread;

use badger_core::{
    AsidSupport, Console, DomainId, FrameAddress, HardwareCapabilities, IommuSupport, KernelEvent,
    KernelIntent, PacSupport, PageAccess, Platform, PlatformFault, Scribe, VirtualPage,
};

/// Software protection-domain translation table used by [`LinuxSimPlatform`].
struct SimulatedMmu {
    active_domain: DomainId,
    mappings: BTreeMap<(DomainId, VirtualPage), (FrameAddress, PageAccess)>,
    tlb_flushes: usize,
}

impl SimulatedMmu {
    const fn new() -> Self {
        Self {
            active_domain: DomainId::KERNEL,
            mappings: BTreeMap::new(),
            tlb_flushes: 0,
        }
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match intent {
            KernelIntent::ActivateDomain(domain) => {
                self.active_domain = domain;
                Ok(())
            }
            KernelIntent::MapPage {
                domain,
                page,
                frame,
                access,
            } => {
                self.mappings.insert((domain, page), (frame, access));
                Ok(())
            }
            KernelIntent::UnmapPage { domain, page } => self
                .mappings
                .remove(&(domain, page))
                .map(|_| ())
                .ok_or(PlatformFault::NotMapped),
            KernelIntent::FlushTlb => {
                self.tlb_flushes = self.tlb_flushes.saturating_add(1);
                Ok(())
            }
            KernelIntent::AcknowledgeIrq(_) => Ok(()),
        }
    }
}

/// Hosted Linux user-space [`Platform`] emulating protection domains, TLB shootdowns, and events.
pub struct LinuxSimPlatform {
    capabilities: HardwareCapabilities,
    mmu: SimulatedMmu,
    events: VecDeque<KernelEvent>,
}

impl LinuxSimPlatform {
    /// Primary code-free constructor binding configurable [`HardwareCapabilities`].
    pub const fn with_capabilities(capabilities: HardwareCapabilities) -> Self {
        Self {
            capabilities,
            mmu: SimulatedMmu::new(),
            events: VecDeque::new(),
        }
    }

    /// Secondary constructor creating the default Linux host simulator profile
    /// (software-flushed TLB, safe-Rust DMA policy).
    pub const fn new() -> Self {
        Self::with_capabilities(HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        ))
    }

    /// Queues a synthetic [`KernelEvent`] for deterministic simulation scenarios.
    pub fn enqueue_event(&mut self, event: KernelEvent) {
        self.events.push_back(event);
    }

    /// Returns the currently active simulated [`DomainId`].
    pub const fn active_domain(&self) -> DomainId {
        self.mmu.active_domain
    }

    /// Returns the simulated `(FrameAddress, PageAccess)` mapped at `(domain, page)`.
    #[must_use]
    pub fn mapping_at(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Option<(FrameAddress, PageAccess)> {
        self.mmu.mappings.get(&(domain, page)).copied()
    }

    /// Returns the number of simulated `FlushTlb` intents executed.
    pub const fn tlb_flushes(&self) -> usize {
        self.mmu.tlb_flushes
    }
}

impl Default for LinuxSimPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for LinuxSimPlatform {
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} (linux-sim) active in host user-space",
            std::env::consts::ARCH
        ));
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.capabilities
    }

    fn next_event(&mut self) -> KernelEvent {
        thread::yield_now();
        self.events.pop_front().unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        self.mmu.apply(intent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::{
        AsidCompensatedPlatform, BoundedPageSpace, CheckedMmuPlatform, FrameDisposition, FrameSpan,
        OwnershipGuardedPlatform, OwnershipTransition, PageSpace,
    };

    #[test]
    fn linux_sim_platform_tracks_mappings_and_compensates_missing_asid() {
        let mut sim = LinuxSimPlatform::new();
        assert_eq!(sim.active_domain(), DomainId::KERNEL);

        let dom1 = DomainId::new(1);
        let vpage = VirtualPage::from_page_number(16);
        let frame = FrameAddress::from_frame_index(64);

        {
            let mut decorated =
                CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim));
            decorated.apply(KernelIntent::ActivateDomain(dom1)).unwrap();
            decorated
                .apply(KernelIntent::MapPage {
                    domain: dom1,
                    page: vpage,
                    frame,
                    access: PageAccess::ReadWrite,
                })
                .unwrap();
        }

        assert_eq!(sim.active_domain(), dom1);
        assert_eq!(sim.tlb_flushes(), 1);
        assert_eq!(
            sim.mapping_at(dom1, vpage),
            Some((frame, PageAccess::ReadWrite))
        );

        sim.apply(KernelIntent::UnmapPage {
            domain: dom1,
            page: vpage,
        })
        .unwrap();
        assert_eq!(
            sim.apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            }),
            Err(PlatformFault::NotMapped)
        );
    }

    #[test]
    fn decorated_linux_sim_enforces_zero_copy_move_and_frozen_sharing() {
        let mut sim = LinuxSimPlatform::new();
        let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 16);
        let space = BoundedPageSpace::<1, 16>::new(ram_span, 8);

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_page_number(32);

        let mut stack = OwnershipGuardedPlatform::new(
            space,
            CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim)),
        );

        // 1. Allocate Exclusive frame to dom1 and map ReadWrite:
        let frame = stack.allocate_exclusive(dom1).unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // 2. Zero-copy move from dom1 -> dom2 requires unmapping from dom1 first:
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            })
            .unwrap();
        stack
            .transition(
                frame,
                OwnershipTransition::Move {
                    from: dom1,
                    to: dom2,
                },
            )
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // 3. Freeze in dom2 and share read-only into dom1 simultaneously:
        stack
            .transition(frame, OwnershipTransition::Freeze { owner: dom2 })
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();
        stack
            .transition(frame, OwnershipTransition::ShareFrozen)
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();

        // 4. Unmap and release both reader holds:
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            })
            .unwrap();
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom2,
                page: vpage,
            })
            .unwrap();
        assert!(matches!(
            stack.release_frame(frame, dom1),
            Ok(FrameDisposition::Retained { .. })
        ));
        assert_eq!(
            stack.release_frame(frame, dom2),
            Ok(FrameDisposition::ReclaimedFrozen)
        );
    }
}
