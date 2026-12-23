//! Dynamic ELF application loader contract ([`AppLaunch`]), core implementation
//! ([`DynamicAppLaunch`]), and composable Elegant Objects decorators:
//! - [`PieOnlyLaunch`]: rejects non-PIE (`ET_EXEC`) images, enforcing ASLR-ready `ET_DYN` binaries
//! - [`ArchPinnedLaunch`]: restricts loading strictly to one target [`ElfArch`]
//! - [`QuotaLimitedLaunch`]: caps active loaded instances and total mapped 4 KiB pages
//! - [`AuditedLaunch`]: emits immutable [`LoaderAuditEvent`]s into any [`LoaderAuditSink`]

use core::fmt;

use badger_storage::{AppId, RealmId};

use crate::elf::{
    DynamicElf, ElfArch, ElfFault, ElfKind, LoadBias, LoadBiasSource, MaterializedImage, PageCanvas,
};
use crate::policy::PolicyViolation;

/// Default maximum concurrent loaded application instances in [`DynamicAppLaunch`].
pub const DEFAULT_MAX_LOADED_APPS: usize = 16;

/// Default capacity of [`RingLoaderLog`].
pub const DEFAULT_LOADER_AUDIT_CAP: usize = 64;

/// Monotonic identifier of a dynamically loaded application instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceId(u64);

impl InstanceId {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Raw numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "inst#{}", self.0)
    }
}

/// Immutable launch context describing which realm and application are being loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    realm: RealmId,
    app: AppId,
}

impl LaunchRequest {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(realm: RealmId, app: AppId) -> Self {
        Self { realm, app }
    }

    /// Owning user realm.
    #[must_use]
    pub const fn realm(self) -> RealmId {
        self.realm
    }

    /// Application identifier.
    #[must_use]
    pub const fn app(self) -> AppId {
        self.app
    }
}

/// Immutable descriptor of a live dynamically loaded application instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadedApp {
    instance: InstanceId,
    realm: RealmId,
    app: AppId,
    image: MaterializedImage,
}

impl LoadedApp {
    /// Unique monotonic instance identifier.
    #[must_use]
    pub const fn instance(&self) -> InstanceId {
        self.instance
    }

    /// Owning user realm.
    #[must_use]
    pub const fn realm(&self) -> RealmId {
        self.realm
    }

    /// Application identifier.
    #[must_use]
    pub const fn app(&self) -> AppId {
        self.app
    }

    /// Materialized ELF image metadata (entry VA, bias, pages, relocations, RELRO).
    #[must_use]
    pub const fn image(&self) -> MaterializedImage {
        self.image
    }
}

/// Typed failure returned by [`AppLaunch`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoaderFault {
    /// ELF validation, relocation, or page-mapping failure.
    Elf(ElfFault),
    /// Static `ET_EXEC` image rejected by [`PieOnlyLaunch`].
    NonPieRejected,
    /// Image architecture did not match [`ArchPinnedLaunch`]'s pinned [`ElfArch`].
    ArchMismatch { expected: ElfArch, actual: ElfArch },
    /// Loader table or [`QuotaLimitedLaunch`] concurrent instance limit reached.
    InstanceQuotaExceeded,
    /// [`QuotaLimitedLaunch`] total mapped page limit would be exceeded.
    PageQuotaExceeded {
        current: usize,
        requested: usize,
        limit: usize,
    },
    /// Target [`InstanceId`] was not found in the active instance table.
    InstanceNotFound(InstanceId),
    /// Build or loader verification policy rejected the image.
    Policy(PolicyViolation),
}

impl From<ElfFault> for LoaderFault {
    fn from(fault: ElfFault) -> Self {
        Self::Elf(fault)
    }
}

impl From<PolicyViolation> for LoaderFault {
    fn from(violation: PolicyViolation) -> Self {
        Self::Policy(violation)
    }
}

impl fmt::Display for LoaderFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Elf(e) => write!(f, "elf load fault: {e}"),
            Self::NonPieRejected => f.write_str("non-PIE (ET_EXEC) binary rejected by policy"),
            Self::ArchMismatch { expected, actual } => {
                write!(
                    f,
                    "elf arch mismatch: expected {expected:?}, got {actual:?}"
                )
            }
            Self::InstanceQuotaExceeded => f.write_str("maximum concurrent app instances reached"),
            Self::PageQuotaExceeded {
                current,
                requested,
                limit,
            } => write!(
                f,
                "page quota exceeded: {current} + {requested} > {limit} pages"
            ),
            Self::InstanceNotFound(id) => write!(f, "loaded instance {id} not found"),
            Self::Policy(v) => write!(f, "verification policy violation: {v}"),
        }
    }
}

/// Polymorphic contract for dynamically loading and unloading ELF applications.
pub trait AppLaunch {
    /// Validates, relocates, maps, and registers an ELF application, returning [`LoadedApp`].
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault>;

    /// Unloads a running instance and releases all of its mapped pages.
    fn unload(&mut self, instance: InstanceId) -> Result<(), LoaderFault>;

    /// Looks up a currently loaded instance by [`InstanceId`].
    fn instance(&self, instance: InstanceId) -> Option<LoadedApp>;

    /// Copies descriptors of all active instances into `out`, returning the count written.
    fn list_instances(&self, out: &mut [Option<LoadedApp>]) -> usize;

    /// Number of currently loaded application instances.
    fn active_count(&self) -> usize;

    /// Total 4 KiB pages currently mapped across all active instances.
    fn total_mapped_pages(&self) -> usize;
}

impl<L: AppLaunch + ?Sized> AppLaunch for &mut L {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        (**self).load(request, elf_bytes)
    }

    fn unload(&mut self, instance: InstanceId) -> Result<(), LoaderFault> {
        (**self).unload(instance)
    }

    fn instance(&self, instance: InstanceId) -> Option<LoadedApp> {
        (**self).instance(instance)
    }

    fn list_instances(&self, out: &mut [Option<LoadedApp>]) -> usize {
        (**self).list_instances(out)
    }

    fn active_count(&self) -> usize {
        (**self).active_count()
    }

    fn total_mapped_pages(&self) -> usize {
        (**self).total_mapped_pages()
    }
}

/// Named domain envelope composing [`QuotaLimitedLaunch`], [`ArchPinnedLaunch`], and
/// [`PieOnlyLaunch`] flat via `&mut dyn AppLaunch` without generic decorator towers (`R15`).
#[derive(Debug)]
pub struct HardenedAppLaunch<L> {
    origin: L,
    arch: ElfArch,
    max_instances: usize,
    max_total_pages: usize,
}

impl<L> HardenedAppLaunch<L> {
    /// Code-free primary constructor binding `origin`, pinned `arch`, and instance/page quotas.
    #[must_use]
    pub const fn new(
        origin: L,
        arch: ElfArch,
        max_instances: usize,
        max_total_pages: usize,
    ) -> Self {
        Self {
            origin,
            arch,
            max_instances,
            max_total_pages,
        }
    }
}

impl<L: AppLaunch> AppLaunch for HardenedAppLaunch<L> {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        let mut pie = PieOnlyLaunch::new(&mut self.origin as &mut dyn AppLaunch);
        let mut arch = ArchPinnedLaunch::new(&mut pie as &mut dyn AppLaunch, self.arch);
        let mut quota = QuotaLimitedLaunch::new(
            &mut arch as &mut dyn AppLaunch,
            self.max_instances,
            self.max_total_pages,
        );
        quota.load(request, elf_bytes)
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

/// Core zero-heap dynamic ELF application loader.
pub struct DynamicAppLaunch<B, C, const MAX_APPS: usize = DEFAULT_MAX_LOADED_APPS> {
    bias_source: B,
    canvas: C,
    instances: [Option<LoadedApp>; MAX_APPS],
    next_id: u64,
}

impl<B, C, const MAX_APPS: usize> DynamicAppLaunch<B, C, MAX_APPS> {
    /// Code-free primary constructor wiring a [`LoadBiasSource`] and a [`PageCanvas`].
    #[must_use]
    pub const fn new(bias_source: B, canvas: C) -> Self {
        Self {
            bias_source,
            canvas,
            instances: [None; MAX_APPS],
            next_id: 1,
        }
    }

    /// Borrows the underlying [`PageCanvas`] for inspection.
    #[must_use]
    pub const fn canvas(&self) -> &C {
        &self.canvas
    }
}

impl<B: LoadBiasSource, C: PageCanvas, const MAX_APPS: usize> AppLaunch
    for DynamicAppLaunch<B, C, MAX_APPS>
{
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        let free_idx = self
            .instances
            .iter()
            .position(|slot| slot.is_none())
            .ok_or(LoaderFault::InstanceQuotaExceeded)?;

        let elf = DynamicElf::parse(elf_bytes)?;
        let bias = match elf.kind() {
            ElfKind::Pie => self.bias_source.next_bias()?,
            ElfKind::StaticExec => LoadBias::zero(),
        };

        let id = InstanceId::new(self.next_id);
        let materialized = match elf.materialize(id.raw(), bias, &mut self.canvas) {
            Ok(img) => img,
            Err(fault) => {
                // Roll back any partially mapped pages on failure.
                self.canvas.release_owner(id.raw());
                return Err(LoaderFault::Elf(fault));
            }
        };

        self.next_id = self.next_id.wrapping_add(1);
        let loaded = LoadedApp {
            instance: id,
            realm: request.realm(),
            app: request.app(),
            image: materialized,
        };
        self.instances[free_idx] = Some(loaded);
        Ok(loaded)
    }

    fn unload(&mut self, instance: InstanceId) -> Result<(), LoaderFault> {
        let slot = self
            .instances
            .iter_mut()
            .find(|s| s.is_some_and(|app| app.instance == instance))
            .ok_or(LoaderFault::InstanceNotFound(instance))?;
        *slot = None;
        self.canvas.release_owner(instance.raw());
        Ok(())
    }

    fn instance(&self, instance: InstanceId) -> Option<LoadedApp> {
        self.instances
            .iter()
            .flatten()
            .copied()
            .find(|app| app.instance == instance)
    }

    fn list_instances(&self, out: &mut [Option<LoadedApp>]) -> usize {
        let mut count = 0usize;
        for app in self.instances.iter().flatten() {
            if count >= out.len() {
                break;
            }
            out[count] = Some(*app);
            count += 1;
        }
        count
    }

    fn active_count(&self) -> usize {
        self.instances.iter().filter(|s| s.is_some()).count()
    }

    fn total_mapped_pages(&self) -> usize {
        self.instances
            .iter()
            .flatten()
            .map(|app| app.image.mapped_pages())
            .sum()
    }
}

/// Policy decorator rejecting non-PIE (`ET_EXEC`) binaries so every dynamically loaded
/// application benefits from ASLR placement.
#[derive(Debug)]
pub struct PieOnlyLaunch<L> {
    origin: L,
}

impl<L> PieOnlyLaunch<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped loader.
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: AppLaunch> AppLaunch for PieOnlyLaunch<L> {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        let elf = DynamicElf::parse(elf_bytes)?;
        if elf.kind() != ElfKind::Pie {
            return Err(LoaderFault::NonPieRejected);
        }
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

/// Policy decorator enforcing that every loaded ELF matches a single target [`ElfArch`].
#[derive(Debug)]
pub struct ArchPinnedLaunch<L> {
    origin: L,
    arch: ElfArch,
}

impl<L> ArchPinnedLaunch<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L, arch: ElfArch) -> Self {
        Self { origin, arch }
    }

    /// Borrows the wrapped loader.
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: AppLaunch> AppLaunch for ArchPinnedLaunch<L> {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        let elf = DynamicElf::parse(elf_bytes)?;
        if elf.arch() != self.arch {
            return Err(LoaderFault::ArchMismatch {
                expected: self.arch,
                actual: elf.arch(),
            });
        }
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

/// Resource-quota decorator bounding maximum concurrent instances and total mapped 4 KiB pages.
#[derive(Debug)]
pub struct QuotaLimitedLaunch<L> {
    origin: L,
    max_instances: usize,
    max_total_pages: usize,
}

impl<L> QuotaLimitedLaunch<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L, max_instances: usize, max_total_pages: usize) -> Self {
        Self {
            origin,
            max_instances,
            max_total_pages,
        }
    }

    /// Borrows the wrapped loader.
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: AppLaunch> AppLaunch for QuotaLimitedLaunch<L> {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        if self.origin.active_count() >= self.max_instances {
            return Err(LoaderFault::InstanceQuotaExceeded);
        }
        let elf = DynamicElf::parse(elf_bytes)?;
        let probe_bias = match elf.kind() {
            ElfKind::Pie => LoadBias::new(0x0000_0001_0000_0000)?,
            ElfKind::StaticExec => LoadBias::zero(),
        };
        let requested_pages = elf.validate_placement(probe_bias)?;
        let current_pages = self.origin.total_mapped_pages();
        if current_pages.saturating_add(requested_pages) > self.max_total_pages {
            return Err(LoaderFault::PageQuotaExceeded {
                current: current_pages,
                requested: requested_pages,
                limit: self.max_total_pages,
            });
        }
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

/// Immutable audit event emitted by [`AuditedLaunch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoaderAuditEvent {
    /// An ELF application was validated, relocated, and mapped.
    AppLoaded {
        instance: InstanceId,
        realm: RealmId,
        app: AppId,
        entry_va: u64,
        mapped_pages: usize,
    },
    /// An ELF application load attempt was rejected.
    AppLoadDenied {
        realm: RealmId,
        app: AppId,
        fault: LoaderFault,
    },
    /// A running application instance was unloaded and its pages released.
    AppUnloaded { instance: InstanceId },
}

/// Sink contract receiving immutable [`LoaderAuditEvent`] records.
pub trait LoaderAuditSink {
    /// Appends one [`LoaderAuditEvent`].
    fn record(&mut self, event: LoaderAuditEvent);
}

/// Zero-heap ring buffer implementing [`LoaderAuditSink`].
#[derive(Debug)]
pub struct RingLoaderLog<const N: usize = DEFAULT_LOADER_AUDIT_CAP> {
    entries: [Option<LoaderAuditEvent>; N],
    head: usize,
    len: usize,
    total: u64,
}

impl<const N: usize> RingLoaderLog<N> {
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

    /// Number of retained entries (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the log is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Total events ever recorded (including overwritten entries).
    #[must_use]
    pub const fn total_recorded(&self) -> u64 {
        self.total
    }

    /// Reads the `index`-th retained entry in FIFO order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<LoaderAuditEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        self.entries[(start + index) % N]
    }
}

impl<const N: usize> Default for RingLoaderLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> LoaderAuditSink for RingLoaderLog<N> {
    fn record(&mut self, event: LoaderAuditEvent) {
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

/// Auditing decorator wrapping any [`AppLaunch`] and emitting [`LoaderAuditEvent`]s.
pub struct AuditedLaunch<L, S> {
    origin: L,
    sink: S,
}

impl<L, S> AuditedLaunch<L, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L, sink: S) -> Self {
        Self { origin, sink }
    }

    /// Borrows the wrapped loader.
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<L: AppLaunch, S: LoaderAuditSink> AppLaunch for AuditedLaunch<L, S> {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        match self.origin.load(request, elf_bytes) {
            Ok(loaded) => {
                self.sink.record(LoaderAuditEvent::AppLoaded {
                    instance: loaded.instance(),
                    realm: loaded.realm(),
                    app: loaded.app(),
                    entry_va: loaded.image().entry_va(),
                    mapped_pages: loaded.image().mapped_pages(),
                });
                Ok(loaded)
            }
            Err(fault) => {
                self.sink.record(LoaderAuditEvent::AppLoadDenied {
                    realm: request.realm(),
                    app: request.app(),
                    fault,
                });
                Err(fault)
            }
        }
    }

    fn unload(&mut self, instance: InstanceId) -> Result<(), LoaderFault> {
        self.origin.unload(instance)?;
        self.sink.record(LoaderAuditEvent::AppUnloaded { instance });
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::{FakePageCanvas, SlidingAslrBias, SyntheticElf};

    #[test]
    fn stacked_loader_decorators_enforce_pie_arch_quota_and_emit_audit_trail() {
        let mut core = DynamicAppLaunch::<_, _, 8>::new(
            SlidingAslrBias::default_user_window(42),
            FakePageCanvas::<16>::new(),
        );
        let mut hardened =
            HardenedAppLaunch::new(&mut core as &mut dyn AppLaunch, ElfArch::Aarch64, 2, 4);
        let mut loader = AuditedLaunch::new(
            &mut hardened as &mut dyn AppLaunch,
            RingLoaderLog::<16>::new(),
        );

        let realm = RealmId::new(1).expect("realm");
        let calc = AppId::new(10).expect("app");
        let echo = AppId::new(11).expect("app");

        // 1. Static ET_EXEC is rejected by PieOnlyLaunch
        let mut static_buf = [0u8; 0x600];
        let static_len = SyntheticElf::new(ElfArch::Aarch64, ElfKind::StaticExec, false, 0)
            .write_into(&mut static_buf)
            .expect("static elf");
        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, calc), &static_buf[..static_len])
                .unwrap_err(),
            LoaderFault::NonPieRejected
        );

        // 2. Wrong architecture (RISC-V) is rejected by ArchPinnedLaunch
        let mut rv_buf = [0u8; 0x600];
        let rv_len = SyntheticElf::new(ElfArch::Riscv64, ElfKind::Pie, true, 0x1200)
            .write_into(&mut rv_buf)
            .expect("rv elf");
        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, calc), &rv_buf[..rv_len])
                .unwrap_err(),
            LoaderFault::ArchMismatch {
                expected: ElfArch::Aarch64,
                actual: ElfArch::Riscv64,
            }
        );

        // 3. Valid AArch64 PIE loads succeed with distinct ASLR biases
        let mut pie_buf = [0u8; 0x600];
        let pie_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut pie_buf)
            .expect("pie elf");
        let inst1 = loader
            .load(LaunchRequest::new(realm, calc), &pie_buf[..pie_len])
            .expect("load 1");
        let inst2 = loader
            .load(LaunchRequest::new(realm, echo), &pie_buf[..pie_len])
            .expect("load 2");
        assert_ne!(inst1.image().bias(), inst2.image().bias());
        assert_eq!(loader.active_count(), 2);
        assert_eq!(loader.total_mapped_pages(), 4);

        // 4. Third load hits QuotaLimitedLaunch instance ceiling
        assert_eq!(
            loader
                .load(LaunchRequest::new(realm, calc), &pie_buf[..pie_len])
                .unwrap_err(),
            LoaderFault::InstanceQuotaExceeded
        );

        // 5. Unload releases pages and frees quota
        loader.unload(inst1.instance()).expect("unload 1");
        assert_eq!(loader.active_count(), 1);
        assert_eq!(loader.total_mapped_pages(), 2);

        // Audit trail captured: 2 denials + 2 loads + 1 quota denial + 1 unload = 6 events
        assert_eq!(loader.sink().len(), 6);
        assert!(matches!(
            loader.sink().get(5),
            Some(LoaderAuditEvent::AppUnloaded { instance }) if instance == inst1.instance()
        ));
    }
}
