//! Build-time verification policy engine for Badger OS in Elegant Objects style:
//! - [`CrateSource`] ([`FsCrateSource`], [`FakeCrateSource`]): decouples crate inspection from the
//!   host filesystem so every policy rule is unit-tested deterministically.
//! - [`BuildRule`] and composable decorators ([`PassRule`], [`ForbidUnsafeRootRule`],
//!   [`NoUnsafeAllowanceRule`], [`NoStdRootRule`], [`NoRenderModuleRule`],
//!   [`RequiredDependencyRule`]).
//! - Policy envelopes ([`VerifiedBusMasterCrateRule`], [`VerifiedSafeNoStdCrateRule`]) enforcing
//!   `#![forbid(unsafe_code)]` + `badger-dma` on IOMMU-less bus-master driver crates.
//! - [`CratePolicyAudit`] and [`WorkspacePolicyAudit`] implementing [`Task`] for `cargo xtask`.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::task::Task;

/// Immutable snapshot of a Rust crate's manifest and source files inspected by [`BuildRule`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrateSnapshot {
    name: String,
    cargo_toml: String,
    root_rs: String,
    sources: Vec<(String, String)>,
}

impl CrateSnapshot {
    /// Code-free primary constructor binding crate metadata and source snapshots.
    #[must_use]
    pub const fn new(
        name: String,
        cargo_toml: String,
        root_rs: String,
        sources: Vec<(String, String)>,
    ) -> Self {
        Self {
            name,
            cargo_toml,
            root_rs,
            sources,
        }
    }

    /// Logical crate name or relative workspace path.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Contents of `Cargo.toml`.
    #[must_use]
    pub fn cargo_toml(&self) -> &str {
        &self.cargo_toml
    }

    /// Contents of the crate root (`src/lib.rs` or `src/main.rs`).
    #[must_use]
    pub fn root_rs(&self) -> &str {
        &self.root_rs
    }

    /// All `(relative_path, source_text)` Rust source files inside `src/`.
    #[must_use]
    pub fn sources(&self) -> &[(String, String)] {
        &self.sources
    }
}

/// Typed build-time policy violation emitted by [`BuildRule`] decorators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyFailure {
    crate_name: String,
    rule: &'static str,
    detail: String,
}

impl PolicyFailure {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(crate_name: String, rule: &'static str, detail: String) -> Self {
        Self {
            crate_name,
            rule,
            detail,
        }
    }

    /// Name of the offending crate.
    #[must_use]
    pub fn crate_name(&self) -> &str {
        &self.crate_name
    }

    /// Name of the policy rule that failed.
    #[must_use]
    pub const fn rule(&self) -> &'static str {
        self.rule
    }

    /// Human-readable diagnostic explanation.
    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for PolicyFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "policy `{}` failed for crate `{}`: {}",
            self.rule, self.crate_name, self.detail
        )
    }
}

/// Polymorphic contract supplying a [`CrateSnapshot`] for build-time verification.
pub trait CrateSource {
    /// Reads and returns the crate's manifest and source snapshot.
    fn inspect(&self) -> Result<CrateSnapshot, String>;
}

/// Filesystem-backed [`CrateSource`] reading `Cargo.toml` and `src/**/*.rs` from a crate directory.
pub struct FsCrateSource<'a> {
    crate_dir: &'a Path,
    label: &'a str,
}

impl<'a> FsCrateSource<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(crate_dir: &'a Path, label: &'a str) -> Self {
        Self { crate_dir, label }
    }
}

impl CrateSource for FsCrateSource<'_> {
    fn inspect(&self) -> Result<CrateSnapshot, String> {
        let cargo_path = self.crate_dir.join("Cargo.toml");
        let cargo_toml = fs::read_to_string(&cargo_path)
            .map_err(|e| format!("failed to read `{}`: {e}", cargo_path.display()))?;

        let lib_path = self.crate_dir.join("src").join("lib.rs");
        let main_path = self.crate_dir.join("src").join("main.rs");
        let root_path = if lib_path.exists() {
            lib_path
        } else {
            main_path
        };
        let root_rs = fs::read_to_string(&root_path)
            .map_err(|e| format!("failed to read crate root `{}`: {e}", root_path.display()))?;

        let sources = RustSourceTree::new(&self.crate_dir.join("src"), self.crate_dir).collect()?;

        Ok(CrateSnapshot::new(
            self.label.to_owned(),
            cargo_toml,
            root_rs,
            sources,
        ))
    }
}

/// Encapsulated recursive `.rs` source tree collector replacing procedural directory walkers.
struct RustSourceTree<'a> {
    dir: &'a Path,
    crate_root: &'a Path,
}

impl<'a> RustSourceTree<'a> {
    const fn new(dir: &'a Path, crate_root: &'a Path) -> Self {
        Self { dir, crate_root }
    }

    fn collect(&self) -> Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        self.walk_into(self.dir, &mut out)?;
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn walk_into(&self, dir: &Path, out: &mut Vec<(String, String)>) -> Result<(), String> {
        let entries = fs::read_dir(dir)
            .map_err(|e| format!("failed to read dir `{}`: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry
                .map_err(|e| format!("failed to inspect entry in `{}`: {e}", dir.display()))?;
            let path: PathBuf = entry.path();
            if path.is_dir() {
                self.walk_into(&path, out)?;
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                let rel = path
                    .strip_prefix(self.crate_root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                let text = fs::read_to_string(&path)
                    .map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;
                out.push((rel, text));
            }
        }
        Ok(())
    }
}

/// In-memory [`CrateSource`] fake for deterministic unit tests without filesystem I/O.
#[derive(Clone, Debug)]
pub struct FakeCrateSource {
    snapshot: CrateSnapshot,
}

impl FakeCrateSource {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(snapshot: CrateSnapshot) -> Self {
        Self { snapshot }
    }
}

impl CrateSource for FakeCrateSource {
    fn inspect(&self) -> Result<CrateSnapshot, String> {
        Ok(self.snapshot.clone())
    }
}

/// Polymorphic build-time verification rule auditing a [`CrateSnapshot`].
pub trait BuildRule {
    /// Audits `snapshot`, returning [`PolicyFailure`] on violation.
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure>;
}

impl<R: BuildRule + ?Sized> BuildRule for &R {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        (**self).audit(snapshot)
    }
}

/// Ordered flat [`BuildRule`] composition auditing a slice of `&dyn BuildRule` trait objects
/// sequentially without deep generic rule towers (`R15`).
#[derive(Clone, Copy)]
pub struct RuleSet<'a> {
    rules: &'a [&'a dyn BuildRule],
}

impl<'a> RuleSet<'a> {
    /// Code-free primary constructor binding the ordered build rules.
    #[must_use]
    pub const fn new(rules: &'a [&'a dyn BuildRule]) -> Self {
        Self { rules }
    }
}

impl BuildRule for RuleSet<'_> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        for rule in self.rules {
            rule.audit(snapshot)?;
        }
        Ok(())
    }
}

/// Neutral base [`BuildRule`] accepting any crate so decorators can compose cleanly on top of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct PassRule;

impl PassRule {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl BuildRule for PassRule {
    fn audit(&self, _snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        Ok(())
    }
}

/// [`BuildRule`] decorator enforcing `#![forbid(unsafe_code)]` in the crate root.
#[derive(Clone, Copy, Debug)]
pub struct ForbidUnsafeRootRule<R> {
    origin: R,
}

impl<R> ForbidUnsafeRootRule<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: BuildRule> BuildRule for ForbidUnsafeRootRule<R> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        let code = RustSourceCode::new(snapshot.root_rs()).stripped();
        if !code.has_crate_attribute("forbid(unsafe_code)") {
            return Err(PolicyFailure::new(
                snapshot.name().to_owned(),
                "forbid-unsafe-code",
                String::from("crate root is missing `#![forbid(unsafe_code)]`"),
            ));
        }
        self.origin.audit(snapshot)
    }
}

/// [`BuildRule`] decorator enforcing `#![no_std]` in the crate root.
#[derive(Clone, Copy, Debug)]
pub struct NoStdRootRule<R> {
    origin: R,
}

impl<R> NoStdRootRule<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: BuildRule> BuildRule for NoStdRootRule<R> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        let code = RustSourceCode::new(snapshot.root_rs()).stripped();
        if !code.has_crate_attribute("no_std") {
            return Err(PolicyFailure::new(
                snapshot.name().to_owned(),
                "no-std-root",
                String::from("crate root is missing `#![no_std]`"),
            ));
        }
        self.origin.audit(snapshot)
    }
}

/// [`BuildRule`] decorator scanning every `.rs` source file in the crate to ensure no
/// `allow(unsafe_code)` override or `unsafe` block/fn/impl/trait token appears in code.
#[derive(Clone, Copy, Debug)]
pub struct NoUnsafeAllowanceRule<R> {
    origin: R,
}

impl<R> NoUnsafeAllowanceRule<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: BuildRule> BuildRule for NoUnsafeAllowanceRule<R> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        for (path, text) in snapshot.sources() {
            let code = RustSourceCode::new(text).stripped();
            if code.has_unsafe_allowance() {
                return Err(PolicyFailure::new(
                    snapshot.name().to_owned(),
                    "no-unsafe-allowance",
                    format!("`{path}` attempts to weaken safety with `allow(unsafe_code)`"),
                ));
            }
            if code.contains_unsafe_keyword() {
                return Err(PolicyFailure::new(
                    snapshot.name().to_owned(),
                    "no-unsafe-keyword",
                    format!("`{path}` contains a forbidden `unsafe` keyword"),
                ));
            }
        }
        self.origin.audit(snapshot)
    }
}

/// [`BuildRule`] decorator rejecting procedural `render.rs` modules in favor of domain-named
/// modules (`surface.rs`, `stage.rs`, `viewport.rs`, etc.).
#[derive(Clone, Copy, Debug)]
pub struct NoRenderModuleRule<R> {
    origin: R,
}

impl<R> NoRenderModuleRule<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: BuildRule> BuildRule for NoRenderModuleRule<R> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        for (path, _) in snapshot.sources() {
            if Path::new(path).file_name().and_then(|n| n.to_str()) == Some("render.rs") {
                return Err(PolicyFailure::new(
                    snapshot.name().to_owned(),
                    "no-render-module",
                    format!(
                        "`{path}` uses verb-named `render.rs`; model domain objects in `surface.rs` or `stage.rs`"
                    ),
                ));
            }
        }
        self.origin.audit(snapshot)
    }
}

/// [`BuildRule`] decorator enforcing that `Cargo.toml` declares a required dependency
/// (e.g., `badger-dma`) in its `[dependencies]` table.
#[derive(Clone, Copy, Debug)]
pub struct RequiredDependencyRule<R> {
    origin: R,
    dependency: &'static str,
}

impl<R> RequiredDependencyRule<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R, dependency: &'static str) -> Self {
        Self { origin, dependency }
    }
}

impl<R: BuildRule> BuildRule for RequiredDependencyRule<R> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        if !CargoManifest::new(snapshot.cargo_toml()).declares_dependency(self.dependency) {
            return Err(PolicyFailure::new(
                snapshot.name().to_owned(),
                "required-dependency",
                format!(
                    "Cargo.toml `[dependencies]` must declare verified `{}` crate",
                    self.dependency
                ),
            ));
        }
        self.origin.audit(snapshot)
    }
}

/// Policy envelope for IOMMU-less bus-master / DMA driver crates:
/// requires `#![no_std]`, `#![forbid(unsafe_code)]`, zero `unsafe` keywords/allowances,
/// and a verified `badger-dma` dependency.
#[derive(Clone, Copy, Debug, Default)]
pub struct VerifiedBusMasterCrateRule;

impl VerifiedBusMasterCrateRule {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl BuildRule for VerifiedBusMasterCrateRule {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        let pass = PassRule::new();
        let forbid = ForbidUnsafeRootRule::new(pass);
        let no_allow = NoUnsafeAllowanceRule::new(pass);
        let dma = RequiredDependencyRule::new(pass, "badger-dma");
        let no_std = NoStdRootRule::new(pass);
        let no_render = NoRenderModuleRule::new(pass);
        RuleSet::new(&[&forbid, &no_allow, &dma, &no_std, &no_render]).audit(snapshot)
    }
}

/// Policy envelope for pure safe `no_std` core, HAL, storage, service, and shell crates:
/// requires `#![no_std]`, `#![forbid(unsafe_code)]`, zero `unsafe` keywords/allowances,
/// and zero procedural `render.rs` modules.
#[derive(Clone, Copy, Debug, Default)]
pub struct VerifiedSafeNoStdCrateRule;

impl VerifiedSafeNoStdCrateRule {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl BuildRule for VerifiedSafeNoStdCrateRule {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        let pass = PassRule::new();
        let forbid = ForbidUnsafeRootRule::new(pass);
        let no_allow = NoUnsafeAllowanceRule::new(pass);
        let no_std = NoStdRootRule::new(pass);
        let no_render = NoRenderModuleRule::new(pass);
        RuleSet::new(&[&forbid, &no_allow, &no_std, &no_render]).audit(snapshot)
    }
}

/// [`Task`] auditing a single [`CrateSource`] against a [`BuildRule`].
pub struct CratePolicyAudit<S, R> {
    source: S,
    rule: R,
}

impl<S, R> CratePolicyAudit<S, R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(source: S, rule: R) -> Self {
        Self { source, rule }
    }
}

impl<S: CrateSource, R: BuildRule> Task for CratePolicyAudit<S, R> {
    fn perform(&self) -> Result<(), String> {
        let snapshot = self.source.inspect()?;
        self.rule
            .audit(&snapshot)
            .map_err(|failure| failure.to_string())
    }
}

/// [`Task`] enforcing Badger OS build-time security policies across the workspace:
/// - IOMMU-less bus-master / DMA driver libraries (`drivers/virtio`, `drivers/rpi`):
///   `#![no_std]` + `#![forbid(unsafe_code)]` + zero unsafe + `badger-dma` dependency.
/// - Safe `no_std` kernel core, RISC-V HAL, store, services, and shell:
///   `#![no_std]` + `#![forbid(unsafe_code)]` + zero unsafe.
pub struct WorkspacePolicyAudit<'a> {
    workspace: &'a Path,
}

impl<'a> WorkspacePolicyAudit<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

const BUS_MASTER_DRIVER_CRATES: &[&str] = &[
    "drivers/ahci",
    "drivers/intel-hda",
    "drivers/usb-xhci",
    "drivers/virtio",
    "drivers/virtio-gpu",
    "drivers/virtio-input",
    "drivers/rpi",
];

const SAFE_NO_STD_CRATES: &[&str] = &[
    "libs/dma",
    "libs/store",
    "libs/graphics",
    "drivers/i2c-hid",
    "drivers/ps2",
    "drivers/usb-dwc2",
    "drivers/usb-hid",
    "kernel/core",
    "kernel/adapters/riscv64-hal",
    "kernel/adapters/x86_64-hal",
    "system/storage",
    "system/privacy",
    "system/intent",
    "system/workspace",
    "system/loader",
    "profiles/arcade",
    "profiles/desktop",
    "profiles/desktop-shell",
    "profiles/headless",
    "apps/astro-badger",
    "apps/badger-alpine",
    "apps/badger-cycles",
    "apps/badger-dig",
    "apps/badger-fall",
    "apps/badger-kart",
    "apps/badger-maze",
    "apps/badger-smash",
    "apps/badger-sunset",
    "apps/badger-zero",
    "apps/bomber-badger",
    "apps/burnt-badger",
    "apps/super-badger",
    "apps/tomb-badger",
    "apps/calc",
    "apps/text",
];

/// [`BuildRule`] decorator enforcing that `dependency` is declared strictly as `optional = true`
/// in `Cargo.toml` (used by ADR-005 to guarantee `badger-shell` and graphics crates stay isolated
/// behind mutually exclusive device-profile features).
#[derive(Clone, Copy, Debug)]
pub struct OptionalDependencyRule<R> {
    origin: R,
    dependency: &'static str,
}

impl<R> OptionalDependencyRule<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R, dependency: &'static str) -> Self {
        Self { origin, dependency }
    }
}

impl<R: BuildRule> BuildRule for OptionalDependencyRule<R> {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        if !CargoManifest::new(snapshot.cargo_toml()).declares_optional_dependency(self.dependency)
        {
            return Err(PolicyFailure::new(
                snapshot.name().to_owned(),
                "adr005-profile-isolation",
                format!(
                    "ADR-005 requires `{}` to be an optional profile-gated dependency in Cargo.toml",
                    self.dependency
                ),
            ));
        }
        self.origin.audit(snapshot)
    }
}

/// Composed ADR-005 profile-isolation rule verifying that `badger-shell` and graphics crates
/// remain optional, feature-gated dependencies in `adapter-aarch64`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceProfileIsolationRule;

impl DeviceProfileIsolationRule {
    /// Code-free primary constructor enforcing optional gating for `badger-shell`,
    /// `badger-compositor`, `badger-virtio-gpu`, and `badger-virtio-input`.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl BuildRule for DeviceProfileIsolationRule {
    fn audit(&self, snapshot: &CrateSnapshot) -> Result<(), PolicyFailure> {
        let pass = PassRule::new();
        let input = OptionalDependencyRule::new(pass, "badger-virtio-input");
        let gpu = OptionalDependencyRule::new(pass, "badger-virtio-gpu");
        let comp = OptionalDependencyRule::new(pass, "badger-compositor");
        let desktop = OptionalDependencyRule::new(pass, "badger-desktop");
        let shell = OptionalDependencyRule::new(pass, "badger-shell");
        RuleSet::new(&[&input, &gpu, &comp, &desktop, &shell]).audit(snapshot)
    }
}

impl Task for WorkspacePolicyAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        let bus_master_rule = VerifiedBusMasterCrateRule::new();
        for rel in BUS_MASTER_DRIVER_CRATES {
            let dir = self.workspace.join(rel);
            CratePolicyAudit::new(FsCrateSource::new(&dir, rel), bus_master_rule).perform()?;
        }

        let safe_rule = VerifiedSafeNoStdCrateRule::new();
        for rel in SAFE_NO_STD_CRATES {
            let dir = self.workspace.join(rel);
            CratePolicyAudit::new(FsCrateSource::new(&dir, rel), safe_rule).perform()?;
        }

        let aarch64_dir = self.workspace.join("kernel/adapters/aarch64");
        CratePolicyAudit::new(
            FsCrateSource::new(&aarch64_dir, "kernel/adapters/aarch64"),
            DeviceProfileIsolationRule::new(),
        )
        .perform()?;

        let x86_64_dir = self.workspace.join("kernel/adapters/x86_64");
        let pass = PassRule::new();
        let opt_shell = OptionalDependencyRule::new(pass, "badger-shell");
        let opt_comp = OptionalDependencyRule::new(pass, "badger-compositor");
        let opt_desktop = OptionalDependencyRule::new(pass, "badger-desktop");
        let opt_i2c_hid = OptionalDependencyRule::new(pass, "badger-i2c-hid");
        let opt_hda = OptionalDependencyRule::new(pass, "badger-intel-hda");
        let opt_xhci = OptionalDependencyRule::new(pass, "badger-usb-xhci");
        CratePolicyAudit::new(
            FsCrateSource::new(&x86_64_dir, "kernel/adapters/x86_64"),
            RuleSet::new(&[
                &opt_comp,
                &opt_desktop,
                &opt_hda,
                &opt_i2c_hid,
                &opt_shell,
                &opt_xhci,
            ]),
        )
        .perform()?;

        let uefi_stub_dir = self.workspace.join("boot/uefi-x86_64");
        let no_std = NoStdRootRule::new(pass);
        let req_hal = RequiredDependencyRule::new(pass, "badger-x86_64");
        let req_adapter = RequiredDependencyRule::new(pass, "adapter-x86_64");
        let boot_shim_list: [&dyn BuildRule; 3] = [&no_std, &req_adapter, &req_hal];
        let boot_shim_rules = RuleSet::new(&boot_shim_list);
        CratePolicyAudit::new(
            FsCrateSource::new(&uefi_stub_dir, "boot/uefi-x86_64"),
            boot_shim_rules,
        )
        .perform()?;

        let limine_stub_dir = self.workspace.join("boot/limine-x86_64");
        CratePolicyAudit::new(
            FsCrateSource::new(&limine_stub_dir, "boot/limine-x86_64"),
            boot_shim_rules,
        )
        .perform()?;

        Ok(())
    }
}

/// Section classifier for [`CargoManifest`] line scanning (no naked `bool` flag).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ManifestSection {
    Other,
    Dependencies,
}

/// Immutable stripped line of a `Cargo.toml` manifest.
struct ManifestLine<'a> {
    trimmed: &'a str,
}

impl<'a> ManifestLine<'a> {
    const fn from_trimmed(trimmed: &'a str) -> Self {
        Self { trimmed }
    }

    fn parse(raw_line: &'a str) -> Self {
        Self::from_trimmed(raw_line.split('#').next().unwrap_or("").trim())
    }

    fn section(&self) -> Option<ManifestSection> {
        if self.trimmed.starts_with('[') && self.trimmed.ends_with(']') {
            let header = self.trimmed[1..self.trimmed.len() - 1].trim();
            if header == "dependencies" || header.ends_with(".dependencies") {
                Some(ManifestSection::Dependencies)
            } else {
                Some(ManifestSection::Other)
            }
        } else {
            None
        }
    }

    fn dependency_entry(&self) -> Option<(&'a str, &'a str)> {
        let (key, value) = self.trimmed.split_once('=')?;
        Some((key.trim(), value))
    }
}

/// Immutable `Cargo.toml` manifest inspector encapsulating dependency-table queries.
struct CargoManifest<'a> {
    text: &'a str,
}

impl<'a> CargoManifest<'a> {
    const fn new(text: &'a str) -> Self {
        Self { text }
    }

    fn declares_optional_dependency(&self, dependency: &str) -> bool {
        let mut section = ManifestSection::Other;
        for raw_line in self.text.lines() {
            let line = ManifestLine::parse(raw_line);
            if let Some(next) = line.section() {
                section = next;
                continue;
            }
            if section == ManifestSection::Dependencies {
                if let Some((key, value)) = line.dependency_entry() {
                    if key == dependency {
                        let compact: String =
                            value.chars().filter(|c| !c.is_whitespace()).collect();
                        if compact.contains("optional=true") {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn declares_dependency(&self, dependency: &str) -> bool {
        let mut section = ManifestSection::Other;
        for raw_line in self.text.lines() {
            let line = ManifestLine::parse(raw_line);
            if let Some(next) = line.section() {
                section = next;
                continue;
            }
            if section == ManifestSection::Dependencies {
                if let Some((key, _)) = line.dependency_entry() {
                    if key == dependency
                        || key
                            .strip_prefix(dependency)
                            .is_some_and(|rest| rest.starts_with('.'))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Immutable ASCII Rust identifier byte classifier.
#[derive(Clone, Copy)]
struct IdentByte {
    byte: u8,
}

impl IdentByte {
    const fn new(byte: u8) -> Self {
        Self { byte }
    }

    const fn is_start(self) -> bool {
        self.byte.is_ascii_alphabetic() || self.byte == b'_'
    }

    const fn is_continue(self) -> bool {
        self.byte.is_ascii_alphanumeric() || self.byte == b'_'
    }
}

/// Immutable comment- and literal-stripped Rust source snapshot for policy rule matching.
struct StrippedRustCode {
    code: String,
}

impl StrippedRustCode {
    const fn new(code: String) -> Self {
        Self { code }
    }

    fn compact(&self) -> String {
        self.code.chars().filter(|c| !c.is_whitespace()).collect()
    }

    fn has_crate_attribute(&self, attr_body: &str) -> bool {
        let needle = format!("#![{attr_body}]");
        self.compact().contains(&needle)
    }

    fn has_unsafe_allowance(&self) -> bool {
        self.compact().contains("allow(unsafe_code)")
    }

    fn contains_unsafe_keyword(&self) -> bool {
        let bytes = self.code.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if IdentByte::new(bytes[i]).is_start() {
                let start = i;
                i += 1;
                while i < bytes.len() && IdentByte::new(bytes[i]).is_continue() {
                    i += 1;
                }
                if &self.code[start..i] == "unsafe" {
                    return true;
                }
            } else {
                i += 1;
            }
        }
        false
    }
}

/// Immutable Rust source text value object stripping comments (`//`, nested `/* ... */`),
/// char literals, string literals, and raw string literals (`r#"..."#`).
struct RustSourceCode<'a> {
    src: &'a str,
}

impl<'a> RustSourceCode<'a> {
    const fn new(src: &'a str) -> Self {
        Self { src }
    }

    fn stripped(&self) -> StrippedRustCode {
        let bytes = self.src.as_bytes();
        let mut out = String::with_capacity(self.src.len());
        let mut i = 0usize;

        while i < bytes.len() {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                let mut depth = 1usize;
                i += 2;
                while i + 1 < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                out.push(' ');
                continue;
            }
            if bytes[i] == b'r'
                && (i == 0 || !IdentByte::new(bytes[i - 1]).is_continue() || bytes[i - 1] == b'b')
            {
                let mut j = i + 1;
                let mut hashes = 0usize;
                while j < bytes.len() && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    i = j + 1;
                    while i < bytes.len() {
                        if bytes[i] == b'"' {
                            let mut k = i + 1;
                            let mut matched = 0usize;
                            while matched < hashes && k < bytes.len() && bytes[k] == b'#' {
                                matched += 1;
                                k += 1;
                            }
                            if matched == hashes {
                                i = k;
                                break;
                            }
                        }
                        i += 1;
                    }
                    out.push(' ');
                    continue;
                }
            }
            if bytes[i] == b'\'' {
                if let Some(end) = self.match_char_literal(i) {
                    i = end;
                    out.push(' ');
                    continue;
                }
            }
            if bytes[i] == b'"' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                out.push(' ');
                continue;
            }

            if let Some(ch) = self.src[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }

        StrippedRustCode::new(out)
    }

    fn match_char_literal(&self, start: usize) -> Option<usize> {
        let bytes = self.src.as_bytes();
        let mut j = start + 1;
        if j >= bytes.len() {
            return None;
        }
        if bytes[j] == b'\\' {
            j += 1;
            if j >= bytes.len() {
                return None;
            }
            while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\'' {
                return Some(j + 1);
            }
            return None;
        }
        let ch = self.src[j..].chars().next()?;
        let after = j + ch.len_utf8();
        if after < bytes.len() && bytes[after] == b'\'' {
            Some(after + 1)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_bus_master_snapshot() -> CrateSnapshot {
        let root = String::from(
            "//! Pure `#![forbid(unsafe_code)]` driver mentioning unsafe only in docs.\n\
             #![no_std]\n\
             #![forbid(unsafe_code)]\n\
             pub fn banner() -> &'static str { \"unsafe in string literal is ignored\" }\n",
        );
        CrateSnapshot::new(
            String::from("drivers/fake-nvme"),
            String::from("[package]\nname = \"fake-nvme\"\n[dependencies]\nbadger-dma = { path = \"../../dma\" }\n"),
            root.clone(),
            vec![(String::from("src/lib.rs"), root)],
        )
    }

    #[test]
    fn verified_bus_master_rule_accepts_compliant_crate_and_ignores_comments_and_strings() {
        let audit = CratePolicyAudit::new(
            FakeCrateSource::new(valid_bus_master_snapshot()),
            VerifiedBusMasterCrateRule::new(),
        );
        assert!(audit.perform().is_ok());
    }

    #[test]
    fn verified_bus_master_rule_rejects_missing_forbid_unsafe_attribute() {
        let mut snap = valid_bus_master_snapshot();
        snap.root_rs = String::from("#![no_std]\n// #![forbid(unsafe_code)] commented out!\n");
        let err = VerifiedBusMasterCrateRule::new().audit(&snap).unwrap_err();
        assert_eq!(err.rule(), "forbid-unsafe-code");
    }

    #[test]
    fn verified_bus_master_rule_rejects_missing_badger_dma_dependency() {
        let mut snap = valid_bus_master_snapshot();
        snap.cargo_toml = String::from("[package]\nname = \"fake-nvme\"\n[dependencies]\n");
        let err = VerifiedBusMasterCrateRule::new().audit(&snap).unwrap_err();
        assert_eq!(err.rule(), "required-dependency");
    }

    #[test]
    fn verified_bus_master_rule_rejects_unsafe_block_or_allow_override_in_submodule() {
        let mut snap = valid_bus_master_snapshot();
        snap.sources.push((
            String::from("src/ring.rs"),
            String::from("pub fn sneaky() { unsafe { } }\n"),
        ));
        let err = VerifiedBusMasterCrateRule::new().audit(&snap).unwrap_err();
        assert_eq!(err.rule(), "no-unsafe-keyword");

        let mut allow_snap = valid_bus_master_snapshot();
        allow_snap.sources.push((
            String::from("src/escape.rs"),
            String::from("#[allow(unsafe_code)]\npub fn escape() {}\n"),
        ));
        let err2 = VerifiedBusMasterCrateRule::new()
            .audit(&allow_snap)
            .unwrap_err();
        assert_eq!(err2.rule(), "no-unsafe-allowance");
    }

    #[test]
    fn char_quote_literal_does_not_mask_subsequent_unsafe_block_and_dotted_dep_is_recognized() {
        let mut snap = valid_bus_master_snapshot();
        snap.cargo_toml = String::from(
            "[package]\nname = \"fake-nvme\"\n[dependencies]\nbadger-dma.path = \"../../dma\"\n",
        );
        snap.sources.push((
            String::from("src/quote.rs"),
            String::from("pub fn sneaky<'a>() -> char { let q = '\"'; unsafe { q } }\n"),
        ));
        let err = VerifiedBusMasterCrateRule::new().audit(&snap).unwrap_err();
        assert_eq!(err.rule(), "no-unsafe-keyword");
    }

    #[test]
    fn device_profile_isolation_rule_rejects_unconditional_shell_dependency() {
        let mut snap = valid_bus_master_snapshot();
        snap.cargo_toml = String::from(
            "[package]\nname = \"adapter-aarch64\"\n[dependencies]\n\
             badger-shell = { path = \"../../../profiles/headless\" }\n\
             badger-compositor = { path = \"../../../libs/graphics\", optional = true }\n\
             badger-virtio-gpu = { path = \"../../../drivers/virtio-gpu\", optional = true }\n\
             badger-virtio-input = { path = \"../../../drivers/virtio-input\", optional = true }\n",
        );
        let err = DeviceProfileIsolationRule::new().audit(&snap).unwrap_err();
        assert_eq!(err.rule(), "adr005-profile-isolation");
    }

    #[test]
    fn no_render_module_rule_rejects_render_rs_and_accepts_domain_modules() {
        let mut ok_snap = valid_bus_master_snapshot();
        ok_snap.sources.push((
            String::from("src/surface.rs"),
            String::from("pub const SURFACE_ID: u32 = 1;\n"),
        ));
        ok_snap.sources.push((
            String::from("src/screensaver/disco/stage.rs"),
            String::from("pub struct DiscoStage;\n"),
        ));
        assert!(VerifiedSafeNoStdCrateRule::new().audit(&ok_snap).is_ok());

        let mut root_render = valid_bus_master_snapshot();
        root_render.sources.push((
            String::from("src/render.rs"),
            String::from("pub const SURFACE_ID: u32 = 1;\n"),
        ));
        let err = VerifiedSafeNoStdCrateRule::new()
            .audit(&root_render)
            .unwrap_err();
        assert_eq!(err.rule(), "no-render-module");

        let mut nested_render = valid_bus_master_snapshot();
        nested_render.sources.push((
            String::from("src/screensaver/disco/render.rs"),
            String::from("pub struct DiscoStage;\n"),
        ));
        let err2 = VerifiedSafeNoStdCrateRule::new()
            .audit(&nested_render)
            .unwrap_err();
        assert_eq!(err2.rule(), "no-render-module");
    }

    #[test]
    fn workspace_policy_audit_passes_on_real_badger_os_workspace() {
        assert!(BUS_MASTER_DRIVER_CRATES.contains(&"drivers/ahci"));
        assert!(SAFE_NO_STD_CRATES.contains(&"drivers/ps2"));
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = manifest_dir.parent().expect("workspace root");
        WorkspacePolicyAudit::new(workspace)
            .perform()
            .expect("real workspace crates must satisfy build verification policies");
    }
}
