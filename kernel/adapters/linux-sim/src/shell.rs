//! Interactive Linux-hosted Badger OS shell (`HostedShell`) composing `badger-shell`
//! decorators (`BannerTerminal` -> `LivePromptTerminal` -> `SerialTerminal`) over host I/O
//! streams (`stdin`/`stdout` or any `io::Read` + `io::Write`) without an emulator.

use std::io::{self, Read, Write};

use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
use badger_loader::{
    ArchPinnedLoader, AuditedLoader, BundleElfSource, DigestVerifiedSource, DynamicAppLoader,
    ElfArch, FkPageCanvas, PieOnlyLoader, QuotaLimitedLoader, RingLoaderLog, SizeBoundedSource,
    SlidingAslrBias, SyntheticElfBuilder, DEFAULT_BUNDLE_ELF_PATH,
};
use badger_privacy::{
    OperatorConsole, SecureAttentionKey, SessionAuthority, SettingsCatalog, SettingsVault, UserId,
    UserSession,
};
use badger_shell::{
    BannerTerminal, ByteSink, ByteSource, InteractiveShell, LivePromptTerminal, RealmShellEnv,
    SerialTerminal, ShellFault,
};
use badger_storage::{
    AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, ScopedPath,
    StorageService,
};
use badger_store::{FkRamDisk, LogStore, Sha256};

const SHELL_BANNER: [&str; 3] = [
    "",
    "Badger OS Interactive Shell (Linux Host Simulator — user=alice, realm=2)",
    "Type 'help' for commands, 'apps' to list bundles, 'run demo-calc', or 'exit' to quit.",
];

type HostedStorage =
    StorageService<LogStore<FkRamDisk<32>, 32, 16, 8, 4>, ChaCha20Poly1305, 2, 4, 4, 4, 1536, 2048>;
type HostedElfSource =
    DigestVerifiedSource<SizeBoundedSource<BundleElfSource<HostedStorage, 4>>, 4>;
type HostedLoader = AuditedLoader<
    QuotaLimitedLoader<
        ArchPinnedLoader<PieOnlyLoader<DynamicAppLoader<SlidingAslrBias, FkPageCanvas<8>, 4>>>,
    >,
    RingLoaderLog<16>,
>;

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

    fn open_verified_source(&self) -> HostedElfSource {
        let disk = FkRamDisk::<32>::new();
        let store = LogStore::<_, 32, 16, 8, 4>::format(disk, 4)
            .expect("host simulator storage format must succeed");
        let (mut storage, owner_cap) = StorageService::<_, _, 2, 4, 4, 4, 1536, 2048>::bootstrap(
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

        let calc_len = SyntheticElfBuilder::aarch64_pie(0x1200)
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

        let echo_len = SyntheticElfBuilder::aarch64_pie(0x1200)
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

        let mut verified =
            DigestVerifiedSource::<_, 4>::new(SizeBoundedSource::new(bundle_source, 2048));
        verified
            .pin(self.demo_calc, calc_digest)
            .expect("pin demo-calc digest");
        verified
            .pin(self.demo_echo, echo_digest)
            .expect("pin demo-echo digest");
        verified
    }
}

/// Composed PIE/ASLR/quota/audit loader stack for the hosted Linux shell.
struct HostedLoaderStack {
    aslr_seed: u64,
}

impl HostedLoaderStack {
    const fn new(aslr_seed: u64) -> Self {
        Self { aslr_seed }
    }

    fn assemble(&self) -> HostedLoader {
        AuditedLoader::new(
            QuotaLimitedLoader::new(
                ArchPinnedLoader::new(
                    PieOnlyLoader::new(DynamicAppLoader::<_, _, 4>::new(
                        SlidingAslrBias::default_user_window(self.aslr_seed),
                        FkPageCanvas::<8>::new(),
                    )),
                    ElfArch::Aarch64,
                ),
                4,
                8,
            ),
            RingLoaderLog::<16>::new(),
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

        let source = HostedBundleStore::new(alice_realm, demo_calc, demo_echo, 0x8001)
            .open_verified_source();
        let loader = HostedLoaderStack::new(0xbad6_e205).assemble();
        let session = HostedAliceAccount::new(alice_realm, 0x8002).authenticate();
        let settings = SettingsVault::<4>::new(0x8002, FrozenPage::new(CapSlot::new(2))).snapshot();

        let mut env = RealmShellEnv::<_, _, 2048>::new(Some(session), source, loader, settings);
        let _ = env.register_alias("demo-calc", demo_calc);
        let _ = env.register_alias("demo-echo", demo_echo);

        let terminal = BannerTerminal::new(
            LivePromptTerminal::new(
                SerialTerminal::new(
                    StreamByteSource::new(self.reader),
                    StreamByteSink::new(self.writer),
                ),
                "badger[alice]> ",
            ),
            &SHELL_BANNER,
        );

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
