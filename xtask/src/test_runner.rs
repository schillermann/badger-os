use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::task::{DynamicProcess, Task};

/// Bare-metal and target-specific workspace crates excluded from host test runs.
pub(crate) const HOST_TEST_EXCLUDES: &[&str] = &[
    "adapter-aarch64",
    "adapter-riscv64",
    "adapter-rpi-zero",
    "adapter-x86_64",
    "boot-limine-x86_64",
    "boot-uefi-x86_64",
    "badger-app-demo-calc",
    "badger-app-demo-echo",
    "badger-app-ipc-client",
    "badger-app-ipc-server",
    "badger-driver-pl011",
    "badger-driver-rpi-sd",
    "badger-driver-virtio-blk",
    "badger-driver-virtio-net",
];

/// Host test execution backend preferring `cargo-nextest` (failure-only output) with automatic
/// fallback to quiet `cargo test -q`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestRunner {
    /// `cargo-nextest` with `--status-level fail --final-status-level fail`.
    Nextest,
    /// Standard `cargo test -q` (compact dots on pass, full output on failure).
    CargoTest,
}

impl TestRunner {
    /// Probes whether `cargo-nextest` is available on `PATH`, falling back to [`Self::CargoTest`].
    #[must_use]
    pub fn detect(workspace: &Path) -> Self {
        let available = Command::new("cargo")
            .args(["nextest", "--version"])
            .current_dir(workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if available {
            Self::Nextest
        } else {
            Self::CargoTest
        }
    }

    /// Builds the `cargo` CLI argument vector for running `selection` with compact failure-focused
    /// output.
    #[must_use]
    pub fn build_args(self, selection: &TestSelection<'_>) -> Vec<OsString> {
        let mut args = Vec::new();
        match self {
            Self::Nextest => {
                args.extend(
                    [
                        "nextest",
                        "run",
                        "--status-level",
                        "fail",
                        "--final-status-level",
                        "fail",
                        "--no-fail-fast",
                    ]
                    .into_iter()
                    .map(OsString::from),
                );
            }
            Self::CargoTest => {
                args.push(OsString::from("test"));
                args.push(OsString::from("-q"));
            }
        }

        match selection {
            TestSelection::AllHost => {
                args.push(OsString::from("--workspace"));
                for excluded in HOST_TEST_EXCLUDES {
                    args.push(OsString::from("--exclude"));
                    args.push(OsString::from(*excluded));
                }
            }
            TestSelection::Packages(packages) => {
                for pkg in *packages {
                    args.push(OsString::from("-p"));
                    args.push(OsString::from(pkg));
                }
            }
        }

        args
    }

    /// Executes `selection` inside `workspace` using this backend.
    pub fn run(self, workspace: &Path, selection: &TestSelection<'_>) -> Result<(), String> {
        DynamicProcess::new(workspace, "cargo", self.build_args(selection)).perform()
    }
}

/// Scope of host crates to execute in a test run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestSelection<'a> {
    /// Full host workspace (`--workspace` minus [`HOST_TEST_EXCLUDES`]).
    AllHost,
    /// Explicit set of host package names (`-p <name>`).
    Packages(&'a [String]),
}

/// Outcome of mapping changed workspace file paths onto host-testable crates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AffectedSelection {
    /// No host-testable crate is affected (e.g. docs-only or bare-metal-only edits).
    None,
    /// Specific host crates and their transitive reverse-dependencies.
    Packages(Vec<String>),
    /// Global workspace configuration changed; fall back to the full host suite.
    AllHost,
}

/// Immutable descriptor for one host-testable workspace crate parsed from `Cargo.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceCrate {
    name: String,
    rel_dir: String,
    deps: Vec<String>,
}

impl WorkspaceCrate {
    /// Code-free primary constructor binding crate `name`, workspace-relative `rel_dir`, and
    /// direct dependency package names.
    #[must_use]
    pub const fn new(name: String, rel_dir: String, deps: Vec<String>) -> Self {
        Self {
            name,
            rel_dir,
            deps,
        }
    }
}

/// Lightweight workspace dependency graph built directly from `Cargo.toml` manifests (zero
/// external JSON/TOML dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceGraph {
    crates: Vec<WorkspaceCrate>,
}

impl WorkspaceGraph {
    /// Code-free primary constructor wrapping a pre-parsed crate list (also used by unit tests).
    #[must_use]
    pub const fn from_crates(crates: Vec<WorkspaceCrate>) -> Self {
        Self { crates }
    }

    /// Loads host-testable crates from root `Cargo.toml` `default-members` and each member's
    /// manifest.
    pub fn from_workspace(workspace: &Path) -> Result<Self, String> {
        let root_manifest = fs::read_to_string(workspace.join("Cargo.toml"))
            .map_err(|err| format!("failed to read root Cargo.toml: {err}"))?;
        let member_dirs = parse_string_array(&root_manifest, "default-members");
        if member_dirs.is_empty() {
            return Err(String::from(
                "root Cargo.toml has no `default-members` entries",
            ));
        }

        let mut crates = Vec::with_capacity(member_dirs.len());
        for rel_dir in member_dirs {
            let manifest_path = workspace.join(&rel_dir).join("Cargo.toml");
            let manifest = fs::read_to_string(&manifest_path)
                .map_err(|err| format!("failed to read {}: {err}", manifest_path.display()))?;
            let name = parse_package_name(&manifest)
                .ok_or_else(|| format!("missing [package] name in {}", manifest_path.display()))?;
            let deps = parse_dependency_names(&manifest);
            crates.push(WorkspaceCrate::new(name, rel_dir, deps));
        }

        Ok(Self::from_crates(crates))
    }

    /// Resolves `changed_paths` (workspace-relative `/` paths) to the affected host crates plus
    /// all transitive reverse-dependencies.
    #[must_use]
    pub fn affected_packages(&self, changed_paths: &[String]) -> AffectedSelection {
        if changed_paths.is_empty() {
            return AffectedSelection::None;
        }

        if changed_paths.iter().any(|path| is_global_trigger(path)) {
            return AffectedSelection::AllHost;
        }

        let mut directly_changed = BTreeSet::new();
        for raw_path in changed_paths {
            let path = raw_path.replace('\\', "/");
            if let Some(pkg) = self.owner_of(&path) {
                directly_changed.insert(pkg.to_owned());
            }
        }

        if directly_changed.is_empty() {
            return AffectedSelection::None;
        }

        // Build reverse-dependency adjacency map: dep -> crates depending on dep.
        let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for krate in &self.crates {
            for dep in &krate.deps {
                reverse
                    .entry(dep.as_str())
                    .or_default()
                    .push(krate.name.as_str());
            }
        }

        let mut affected = BTreeSet::new();
        let mut queue: VecDeque<String> = directly_changed.into_iter().collect();
        while let Some(pkg) = queue.pop_front() {
            if !affected.insert(pkg.clone()) {
                continue;
            }
            if let Some(dependents) = reverse.get(pkg.as_str()) {
                for &dependent in dependents {
                    if !affected.contains(dependent) {
                        queue.push_back(dependent.to_owned());
                    }
                }
            }
        }

        AffectedSelection::Packages(affected.into_iter().collect())
    }

    fn owner_of(&self, path: &str) -> Option<&str> {
        self.crates
            .iter()
            .filter(|krate| {
                path == krate.rel_dir
                    || path
                        .strip_prefix(krate.rel_dir.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|krate| krate.rel_dir.len())
            .map(|krate| krate.name.as_str())
    }
}

/// [`Task`] running only host crates affected by current `git` changes (plus reverse-dependencies)
/// with compact failure-focused test output.
pub struct ChangedHostSuite<'a> {
    workspace: &'a Path,
}

impl<'a> ChangedHostSuite<'a> {
    /// Code-free primary constructor binding `workspace`.
    #[must_use]
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

impl Task for ChangedHostSuite<'_> {
    fn perform(&self) -> Result<(), String> {
        let changed = collect_git_changed_paths(self.workspace)?;
        let graph = WorkspaceGraph::from_workspace(self.workspace)?;
        let runner = TestRunner::detect(self.workspace);

        match graph.affected_packages(&changed) {
            AffectedSelection::None => {
                eprintln!("[xtask] no host crates affected by current git changes; skipping tests");
                Ok(())
            }
            AffectedSelection::AllHost => {
                eprintln!(
                    "[xtask] workspace-level config changed; running full host suite via {:?}",
                    runner
                );
                runner.run(self.workspace, &TestSelection::AllHost)
            }
            AffectedSelection::Packages(packages) => {
                eprintln!(
                    "[xtask] testing {} affected host crate(s) via {:?}: {}",
                    packages.len(),
                    runner,
                    packages.join(", ")
                );
                runner.run(self.workspace, &TestSelection::Packages(&packages))
            }
        }
    }
}

fn is_global_trigger(path: &str) -> bool {
    matches!(
        path,
        "Cargo.toml" | "Cargo.lock" | ".cargo/config.toml" | "rust-toolchain.toml"
    )
}

fn collect_git_changed_paths(workspace: &Path) -> Result<Vec<String>, String> {
    let mut paths = BTreeSet::new();
    for args in [
        &["diff", "--name-only", "HEAD"][..],
        &["ls-files", "--others", "--exclude-standard"][..],
    ] {
        let output = Command::new("git")
            .args(args)
            .current_dir(workspace)
            .output()
            .map_err(|err| format!("failed to run git {}: {err}", args.join(" ")))?;
        if !output.status.success() {
            return Err(format!(
                "git {} failed with status {}",
                args.join(" "),
                output.status
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
            paths.insert(line.to_owned());
        }
    }
    Ok(paths.into_iter().collect())
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_string_array(toml: &str, key: &str) -> Vec<String> {
    let mut collecting = false;
    let mut out = Vec::new();
    for raw in toml.lines() {
        let line = strip_toml_comment(raw).trim();
        if !collecting {
            if let Some(rest) = line.strip_prefix(key) {
                let rest = rest.trim_start();
                if let Some(after_eq) = rest.strip_prefix('=') {
                    if let Some(after_bracket) = after_eq.trim_start().strip_prefix('[') {
                        collecting = true;
                        collect_quoted_strings(after_bracket, &mut out);
                        if after_bracket.contains(']') {
                            break;
                        }
                    }
                }
            }
        } else {
            collect_quoted_strings(line, &mut out);
            if line.contains(']') {
                break;
            }
        }
    }
    out
}

fn collect_quoted_strings(segment: &str, out: &mut Vec<String>) {
    let mut rest = segment;
    while let Some(start) = rest.find('"') {
        let after_start = &rest[start + 1..];
        let Some(end) = after_start.find('"') else {
            break;
        };
        out.push(after_start[..end].to_owned());
        rest = &after_start[end + 1..];
    }
}

fn parse_package_name(toml: &str) -> Option<String> {
    let mut in_package = false;
    for raw in toml.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = line.strip_prefix("name") {
                let rest = rest.trim_start();
                if let Some(val) = rest.strip_prefix('=') {
                    let mut names = Vec::new();
                    collect_quoted_strings(val, &mut names);
                    if let Some(name) = names.into_iter().next() {
                        return Some(name);
                    }
                }
            }
        }
    }
    None
}

fn parse_dependency_names(toml: &str) -> Vec<String> {
    let mut in_deps = false;
    let mut deps = BTreeSet::new();
    for raw in toml.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_deps = is_dependency_section(line);
            continue;
        }
        if !in_deps {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let key = lhs.trim().trim_matches('"');
        if key.is_empty() {
            continue;
        }
        // Respect renamed dependencies (`foo = { package = "bar", path = "..." }`).
        if let Some(pkg) = extract_inline_package_rename(rhs) {
            deps.insert(pkg);
        } else {
            deps.insert(key.to_owned());
        }
    }
    deps.into_iter().collect()
}

fn is_dependency_section(header: &str) -> bool {
    matches!(
        header,
        "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]"
    ) || header.ends_with(".dependencies]")
        || header.ends_with(".dev-dependencies]")
        || header.ends_with(".build-dependencies]")
}

fn extract_inline_package_rename(rhs: &str) -> Option<String> {
    let idx = rhs.find("package")?;
    let rest = rhs[idx + "package".len()..].trim_start();
    let after_eq = rest.strip_prefix('=')?;
    let mut names = Vec::new();
    collect_quoted_strings(after_eq, &mut names);
    names.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_graph() -> WorkspaceGraph {
        WorkspaceGraph::from_crates(vec![
            WorkspaceCrate::new("badger-abi".into(), "abi".into(), vec![]),
            WorkspaceCrate::new(
                "badger-compositor".into(),
                "services/compositor".into(),
                vec!["badger-abi".into()],
            ),
            WorkspaceCrate::new(
                "badger-maze".into(),
                "apps/badger-maze".into(),
                vec!["badger-abi".into(), "badger-compositor".into()],
            ),
            WorkspaceCrate::new(
                "badger-console".into(),
                "services/console".into(),
                vec!["badger-compositor".into(), "badger-maze".into()],
            ),
            WorkspaceCrate::new("xtask".into(), "xtask".into(), vec![]),
        ])
    }

    #[test]
    fn affected_packages_computes_transitive_reverse_dependencies() {
        let graph = sample_graph();

        assert_eq!(
            graph.affected_packages(&["apps/badger-maze/src/engine.rs".into()]),
            AffectedSelection::Packages(vec!["badger-console".into(), "badger-maze".into()])
        );

        assert_eq!(
            graph.affected_packages(&["services/compositor/src/hud.rs".into()]),
            AffectedSelection::Packages(vec![
                "badger-compositor".into(),
                "badger-console".into(),
                "badger-maze".into(),
            ])
        );

        assert_eq!(
            graph.affected_packages(&["xtask/src/cli.rs".into()]),
            AffectedSelection::Packages(vec!["xtask".into()])
        );
    }

    #[test]
    fn affected_packages_handles_docs_only_and_global_triggers() {
        let graph = sample_graph();

        assert_eq!(
            graph.affected_packages(&["docs/README.md".into(), "hama-controller.jpg".into()]),
            AffectedSelection::None
        );

        assert_eq!(
            graph.affected_packages(&["Cargo.toml".into()]),
            AffectedSelection::AllHost
        );
    }

    #[test]
    fn test_runner_builds_compact_failure_focused_arguments() {
        let pkgs = vec![String::from("badger-maze"), String::from("badger-console")];

        let cargo_args: Vec<String> = TestRunner::CargoTest
            .build_args(&TestSelection::Packages(&pkgs))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            cargo_args,
            vec!["test", "-q", "-p", "badger-maze", "-p", "badger-console"]
        );

        let nextest_args: Vec<String> = TestRunner::Nextest
            .build_args(&TestSelection::Packages(&pkgs))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            nextest_args,
            vec![
                "nextest",
                "run",
                "--status-level",
                "fail",
                "--final-status-level",
                "fail",
                "--no-fail-fast",
                "-p",
                "badger-maze",
                "-p",
                "badger-console",
            ]
        );
    }

    #[test]
    fn workspace_graph_parses_real_workspace_manifests() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root");
        let graph = WorkspaceGraph::from_workspace(workspace).expect("valid workspace graph");

        let affected = graph.affected_packages(&["apps/badger-maze/src/engine.rs".into()]);
        match affected {
            AffectedSelection::Packages(pkgs) => {
                assert!(pkgs.iter().any(|p| p == "badger-maze"));
                assert!(pkgs.iter().any(|p| p == "badger-console"));
            }
            other => panic!("expected Packages selection, got {other:?}"),
        }
    }
}
