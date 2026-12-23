//! Interactive Linux-hosted Badger OS shell (`HostedShell`) composing `badger-shell`
//! decorators (`BannerTerminal` -> `LivePromptTerminal` -> `SerialTerminal`) over host I/O
//! streams (`stdin`/`stdout` or any `io::Read` + `io::Write`) without an emulator.

use std::io::{self, Read, Write};

use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
use badger_loader::{
    AppLaunch, AuditedLaunch, BundleElfSource, DynamicAppLaunch, ElfArch, ElfSource,
    FakePageCanvas, HardenedAppLaunch, InstanceId, LaunchRequest, LoadedApp, LoaderFault,
    RingLoaderLog, SlidingAslrBias, SourceFault, SyntheticElf, VerifiedElfSource,
    DEFAULT_BUNDLE_ELF_PATH,
};
use badger_privacy::{
    OperatorConsole, SecureAttentionKey, SessionAuthority, SettingsCatalog, SettingsVault, UserId,
    UserSession,
};
use badger_shell::{
    BannerTerminal, ByteSink, ByteSource, InlineTerminal, InteractiveShell, LivePromptTerminal,
    RealmShellEnv, SerialTerminal, ShellFault, Terminal,
};
use badger_storage::{
    AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, RealmStorage,
    ScopedPath,
};
use badger_store::{ContentHash, FakeRamDisk, LogStore, Sha256};

const SHELL_BANNER: [&str; 3] = [
    "",
    "Badger OS Interactive Shell (Linux Host Simulator — user=alice, realm=2)",
    "Type 'help' for commands, 'apps' to list bundles, 'run demo-calc', or 'exit' to quit.",
];

type HostedStorage =
    RealmStorage<LogStore<FakeRamDisk<32>, 32, 16, 8, 4>, ChaCha20Poly1305, 2, 4, 4, 4, 1536, 2048>;

/// Named envelope encapsulating the bundle-backed ELF source (`R15`).
struct HostedBundleSource {
    inner: BundleElfSource<HostedStorage, 4>,
}

impl HostedBundleSource {
    const fn new(inner: BundleElfSource<HostedStorage, 4>) -> Self {
        Self { inner }
    }
}

impl ElfSource for HostedBundleSource {
    fn fetch_elf(&mut self, app: AppId, out: &mut [u8]) -> Result<usize, SourceFault> {
        self.inner.fetch_elf(app, out)
    }

    fn list_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.inner.list_apps(out)
    }
}

/// Named envelope encapsulating the ASLR-biased dynamic loader canvas (`R15`).
struct HostedDynamicLaunch {
    inner: DynamicAppLaunch<SlidingAslrBias, FakePageCanvas<8>, 4>,
}

impl HostedDynamicLaunch {
    const fn from_inner(inner: DynamicAppLaunch<SlidingAslrBias, FakePageCanvas<8>, 4>) -> Self {
        Self { inner }
    }

    const fn new(aslr_seed: u64) -> Self {
        Self::from_inner(DynamicAppLaunch::new(
            SlidingAslrBias::default_user_window(aslr_seed),
            FakePageCanvas::new(),
        ))
    }
}

impl AppLaunch for HostedDynamicLaunch {
    fn load(&mut self, request: LaunchRequest, elf_bytes: &[u8]) -> Result<LoadedApp, LoaderFault> {
        self.inner.load(request, elf_bytes)
    }

    fn unload(&mut self, instance: InstanceId) -> Result<(), LoaderFault> {
        self.inner.unload(instance)
    }

    fn instance(&self, instance: InstanceId) -> Option<LoadedApp> {
        self.inner.instance(instance)
    }

    fn list_instances(&self, out: &mut [Option<LoadedApp>]) -> usize {
        self.inner.list_instances(out)
    }

    fn active_count(&self) -> usize {
        self.inner.active_count()
    }

    fn total_mapped_pages(&self) -> usize {
        self.inner.total_mapped_pages()
    }
}

/// Provisioned bundle source paired with its SHA-256 digest pins so `HostedShell::run` can
/// compose `VerifiedElfSource` over `&mut dyn ElfSource` without nesting generic towers (`R15`).
struct ProvisionedBundles {
    source: HostedBundleSource,
    pins: [(AppId, ContentHash); 2],
}

impl ProvisionedBundles {
    const fn new(source: HostedBundleSource, pins: [(AppId, ContentHash); 2]) -> Self {
        Self { source, pins }
    }
}

/// Adapter bridging any [`io::Read`] stream into `badger-shell`'s [`ByteSource`] contract.
pub struct StreamByteSource<R> {
    reader: R,
}

impl<R> StreamByteSource<R> {
    /// Code-free primary constructor binding `reader`.
    #[must_use]
    pub const fn new(reader: R) -> Self {
        Self { reader }
    }
}

impl<R: Read> ByteSource for StreamByteSource<R> {
    fn read_byte(&mut self) -> Option<u8> {
        let mut byte = [0u8; 1];
        match self.reader.read(&mut byte) {
            Ok(1) => Some(byte[0]),
            Ok(_) | Err(_) => None,
        }
    }
}

/// Adapter bridging any [`io::Write`] stream into `badger-shell`'s [`ByteSink`] contract.
pub struct StreamByteSink<W> {
    writer: W,
}

impl<W> StreamByteSink<W> {
    /// Code-free primary constructor binding `writer`.
    #[must_use]
    pub const fn new(writer: W) -> Self {
        Self { writer }
    }

    /// Borrows the underlying writer.
    #[must_use]
    pub const fn writer(&self) -> &W {
        &self.writer
    }
}

impl<W: Write> ByteSink for StreamByteSink<W> {
    fn write_byte(&mut self, byte: u8) {
        let _ = self.writer.write_all(&[byte]);
    }

    fn flush(&mut self) {
        let _ = self.writer.flush();
    }
}

/// Encrypted `badger-storage` bundle repository provisioning `demo-calc` and `demo-echo`.
struct HostedBundleStore {
    realm: RealmId,
    demo_calc: AppId,
    demo_echo: AppId,
    storage_seed: u64,
}

impl HostedBundleStore {
    const fn new(realm: RealmId, demo_calc: AppId, demo_echo: AppId, storage_seed: u64) -> Self {
        Self {
            realm,
            demo_calc,
            demo_echo,
            storage_seed,
        }
    }

    fn provision(&self) -> ProvisionedBundles {
        let disk = FakeRamDisk::<32>::new();
        let store = LogStore::<_, 32, 16, 8, 4>::format(disk, 4)
            .expect("host simulator storage format must succeed");
        let (mut storage, owner_cap) = RealmStorage::<_, _, 2, 4, 4, 4, 1536, 2048>::bootstrap(
            store,
            ChaCha20Poly1305::new(),
            self.storage_seed,
        );

        storage
            .create_realm(&owner_cap, self.realm, QuotaLimit::new(8192, 32))
            .expect("create alice realm");
        let alice_key =
            RealmKey::derive_from_passphrase(b"alice-realm-key", b"salt-2", 8).expect("realm key");
        let alice_realm_cap = storage
            .unlock_realm(self.realm, alice_key)
            .expect("unlock alice realm");

        let elf_path = ScopedPath::parse(DEFAULT_BUNDLE_ELF_PATH).expect("valid elf path");
        let mut elf_buf = [0u8; 0x600];

        let calc_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf_buf)
            .expect("build demo-calc ELF");
        let mut calc_hasher = Sha256::new();
        calc_hasher.update(&elf_buf[..calc_len]);
        let calc_digest = calc_hasher.finalize();
        let mut calc_bundle = ContainerArchive::<4, 1536>::new();
        calc_bundle
            .put(elf_path, &elf_buf[..calc_len])
            .expect("pack demo-calc bundle");
        let calc_rec = storage
            .install_package(
                &alice_realm_cap,
                self.demo_calc,
                1,
                &calc_bundle,
                QuotaLimit::new(2048, 8),
            )
            .expect("install demo-calc");

        let echo_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf_buf)
            .expect("build demo-echo ELF");
        let mut echo_hasher = Sha256::new();
        echo_hasher.update(&elf_buf[..echo_len]);
        let echo_digest = echo_hasher.finalize();
        let mut echo_bundle = ContainerArchive::<4, 1536>::new();
        echo_bundle
            .put(elf_path, &elf_buf[..echo_len])
            .expect("pack demo-echo bundle");
        let echo_rec = storage
            .install_package(
                &alice_realm_cap,
                self.demo_echo,
                1,
                &echo_bundle,
                QuotaLimit::new(2048, 8),
            )
            .expect("install demo-echo");

        let mut bundle_source = BundleElfSource::<_, 4>::new(storage).expect("bundle source");
        bundle_source
            .register_bundle(calc_rec.bundle_cap())
            .expect("register demo-calc");
        bundle_source
            .register_bundle(echo_rec.bundle_cap())
            .expect("register demo-echo");

        ProvisionedBundles::new(
            HostedBundleSource::new(bundle_source),
            [(self.demo_calc, calc_digest), (self.demo_echo, echo_digest)],
        )
    }
}

/// Provisioned unprivileged Alice account authenticated through the Trusted Path console.
struct HostedAliceAccount {
    realm: RealmId,
    authority_seed: u64,
}

impl HostedAliceAccount {
    const fn new(realm: RealmId, authority_seed: u64) -> Self {
        Self {
            realm,
            authority_seed,
        }
    }

    fn authenticate(&self) -> UserSession {
        let owner_user = UserId::new(1).expect("owner user id");
        let owner_realm = RealmId::new(1).expect("owner realm id");
        let alice_user = UserId::new(2).expect("alice user id");
        let mut op = OperatorConsole::<4, 4>::bootstrap(
            self.authority_seed,
            owner_user,
            owner_realm,
            b"owner-pass",
            QuotaLimit::new(16384, 32),
        )
        .expect("bootstrap operator console");
        let mut sak = SecureAttentionKey::new(self.authority_seed);
        let admin = op
            .enter_operator_console(sak.press(), b"owner-pass")
            .expect("enter operator console");
        op.create_user(
            &admin,
            alice_user,
            self.realm,
            b"alice-pass",
            QuotaLimit::new(16384, 32),
        )
        .expect("create alice user");
        op.exit_operator_console(admin)
            .expect("exit operator console");
        op.login_user(
            alice_user,
            b"alice-pass",
            ChannelHandle::new(CapSlot::new(1)),
        )
        .expect("login alice")
    }
}

/// Interactive host-executed Badger OS shell session provisioned with an encrypted user realm,
/// verified PIE demo bundles (`demo-calc`, `demo-echo`), and a `sudo`-free Trusted Path login.
pub struct HostedShell<R, W> {
    reader: R,
    writer: W,
}

impl<R, W> HostedShell<R, W> {
    /// Code-free primary constructor binding `reader` and `writer`.
    #[must_use]
    pub const fn new(reader: R, writer: W) -> Self {
        Self { reader, writer }
    }
}

impl HostedShell<io::Stdin, io::Stdout> {
    /// Secondary constructor targeting the host process's interactive `stdin`/`stdout`.
    #[must_use]
    pub fn stdio() -> Self {
        Self::new(io::stdin(), io::stdout())
    }
}

impl<R: Read, W: Write> HostedShell<R, W> {
    /// Provisions the realm environment and runs the interactive shell until `exit` or EOF.
    pub fn run(self) -> Result<u64, ShellFault> {
        let alice_realm = RealmId::new(2).expect("valid realm id");
        let demo_calc = AppId::new(100).expect("valid app id");
        let demo_echo = AppId::new(101).expect("valid app id");

        let mut provisioned =
            HostedBundleStore::new(alice_realm, demo_calc, demo_echo, 0x8001).provision();
        let mut source =
            VerifiedElfSource::<_, 4>::new(&mut provisioned.source as &mut dyn ElfSource, 2048);
        for (app, digest) in provisioned.pins {
            source.pin(app, digest).expect("pin app digest");
        }
        let mut core_loader = HostedDynamicLaunch::new(0xbad6_e205);
        let mut hardened = HardenedAppLaunch::new(
            &mut core_loader as &mut dyn AppLaunch,
            ElfArch::Aarch64,
            4,
            8,
        );
        let mut loader = AuditedLaunch::new(
            &mut hardened as &mut dyn AppLaunch,
            RingLoaderLog::<16>::new(),
        );
        let session = HostedAliceAccount::new(alice_realm, 0x8002).authenticate();
        let settings = SettingsVault::<4>::new(0x8002, FrozenPage::new(CapSlot::new(2))).snapshot();

        let mut env = RealmShellEnv::<_, _, 2048>::new(
            Some(session),
            &mut source as &mut dyn ElfSource,
            &mut loader as &mut dyn AppLaunch,
            settings,
        );
        let _ = env.register_alias("demo-calc", demo_calc);
        let _ = env.register_alias("demo-echo", demo_echo);

        let mut serial = SerialTerminal::new(
            StreamByteSource::new(self.reader),
            StreamByteSink::new(self.writer),
        );
        let mut prompted =
            LivePromptTerminal::new(&mut serial as &mut dyn InlineTerminal, "badger[alice]> ");
        let terminal = BannerTerminal::new(&mut prompted as &mut dyn Terminal, &SHELL_BANNER);

        InteractiveShell::new(env, terminal).run_until_exit()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn hosted_shell_executes_interactive_session_over_streams() {
        let script = b"whoami\napps\nrun demo-calc\nps\nsudo kill 1\nkill 1\nexit\n";
        let mut output = Vec::new();
        let steps = HostedShell::new(Cursor::new(&script[..]), &mut output)
            .run()
            .expect("hosted shell session");
        assert_eq!(steps, 7);

        let text = String::from_utf8(output).expect("utf-8 output");
        assert!(text.contains("Badger OS Interactive Shell (Linux Host Simulator"));
        assert!(text.contains("badger[alice]> "));
        assert!(text.contains("user=2"));
        assert!(text.contains("demo-calc"));
        assert!(text.contains("inst#1"));
        assert!(text.contains("sudo does not exist"));
    }
}
