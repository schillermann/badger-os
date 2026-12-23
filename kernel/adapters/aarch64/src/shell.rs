//! Bare-metal AArch64 interactive UART shell decorator ([`ShellKernel`] / [`ShellLive`])
//! attaching `badger-shell` onto QEMU `virt`'s PL011 console once kernel bring-up completes.

use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
use badger_core::{Console, Kernel, LiveKernel, Scribe, TaggedConsole};
use badger_loader::{
    AppLaunch, AuditedLaunch, DynamicAppLaunch, ElfArch, FakeElfSource, FakePageCanvas,
    HardenedAppLaunch, InstanceId, LaunchRequest, LoadedApp, LoaderFault, RingLoaderLog,
    SlidingAslrBias, SyntheticElf, VerifiedElfSource,
};
use badger_privacy::{
    OperatorConsole, SecureAttentionKey, SessionAuthority, SettingsCatalog, SettingsVault, UserId,
    UserSession,
};
use badger_shell::{
    BannerTerminal, CrLfByteSink, InlineTerminal, InteractiveShell, LivePromptTerminal,
    RealmShellEnv, SerialTerminal, Terminal,
};
use badger_storage::{AppId, QuotaLimit, RealmId};
use badger_store::Sha256;

use crate::mmio::MmioRegion;
use crate::pl011::{Pl011, VirtConsole};

const UART_SHELL_BANNER: [&str; 3] = [
    "",
    "Badger OS Interactive Shell (AArch64 PL011 UART — user=alice, realm=2)",
    "Type 'help' for commands, 'apps' to list bundles, 'run demo-calc', or 'exit' for idle loop.",
];

/// Named envelope encapsulating the ASLR-biased dynamic loader canvas (`R15`).
struct BareMetalDynamicLaunch {
    inner: DynamicAppLaunch<SlidingAslrBias, FakePageCanvas<4>, 2>,
}

impl BareMetalDynamicLaunch {
    const fn from_inner(inner: DynamicAppLaunch<SlidingAslrBias, FakePageCanvas<4>, 2>) -> Self {
        Self { inner }
    }

    const fn new(aslr_seed: u64) -> Self {
        Self::from_inner(DynamicAppLaunch::new(
            SlidingAslrBias::default_user_window(aslr_seed),
            FakePageCanvas::new(),
        ))
    }
}

impl AppLaunch for BareMetalDynamicLaunch {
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

type BareMetalSource = VerifiedElfSource<FakeElfSource<2, 1536>, 2>;
type BareMetalLoader = AuditedLaunch<HardenedAppLaunch<BareMetalDynamicLaunch>, RingLoaderLog<8>>;

/// Immutable descriptor of the built-in bare-metal PIE demo bundles (`demo-calc`, `demo-echo`).
struct DemoBundleCatalog {
    demo_calc: AppId,
    demo_echo: AppId,
}

impl DemoBundleCatalog {
    const fn new(demo_calc: AppId, demo_echo: AppId) -> Self {
        Self {
            demo_calc,
            demo_echo,
        }
    }

    #[inline(never)]
    fn materialize(&self) -> BareMetalSource {
        let mut source = FakeElfSource::<2, 1536>::new();
        let mut elf_buf = [0u8; 0x600];

        let calc_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf_buf)
            .expect("build demo-calc ELF");
        let mut calc_hasher = Sha256::new();
        calc_hasher.update(&elf_buf[..calc_len]);
        let calc_digest = calc_hasher.finalize();
        source
            .insert(self.demo_calc, &elf_buf[..calc_len])
            .expect("insert demo-calc");

        let echo_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf_buf)
            .expect("build demo-echo ELF");
        let mut echo_hasher = Sha256::new();
        echo_hasher.update(&elf_buf[..echo_len]);
        let echo_digest = echo_hasher.finalize();
        source
            .insert(self.demo_echo, &elf_buf[..echo_len])
            .expect("insert demo-echo");

        let mut verified = VerifiedElfSource::<_, 2>::new(source, 1536);
        verified
            .pin(self.demo_calc, calc_digest)
            .expect("pin demo-calc");
        verified
            .pin(self.demo_echo, echo_digest)
            .expect("pin demo-echo");
        verified
    }
}

/// Composed bare-metal AArch64 PIE/ASLR/quota/audit loader stack.
struct Aarch64LoaderStack {
    aslr_seed: u64,
}

impl Aarch64LoaderStack {
    const fn new(aslr_seed: u64) -> Self {
        Self { aslr_seed }
    }

    #[inline(never)]
    fn assemble(&self) -> BareMetalLoader {
        let hardened = HardenedAppLaunch::new(
            BareMetalDynamicLaunch::new(self.aslr_seed),
            ElfArch::Aarch64,
            2,
            4,
        );
        AuditedLaunch::new(hardened, RingLoaderLog::<8>::new())
    }
}

/// Provisioned unprivileged Alice realm account authenticated through the Trusted Path console.
struct AliceRealmAccount {
    realm: RealmId,
    authority_seed: u64,
}

impl AliceRealmAccount {
    const fn new(realm: RealmId, authority_seed: u64) -> Self {
        Self {
            realm,
            authority_seed,
        }
    }

    #[inline(never)]
    fn authenticate(&self) -> UserSession {
        let owner_user = UserId::new(1).expect("owner user id");
        let owner_realm = RealmId::new(1).expect("owner realm id");
        let alice_user = UserId::new(2).expect("alice user id");
        let mut op = OperatorConsole::<2, 2>::bootstrap(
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
        .expect("create alice");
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

/// [`Kernel`] decorator that boots `origin` completely and returns a [`ShellLive`] handle
/// attaching an interactive `badger-shell` session to `uart`.
pub struct ShellKernel<K> {
    uart: MmioRegion,
    origin: K,
}

impl<K> ShellKernel<K> {
    /// Code-free primary constructor binding `uart` and `origin`.
    pub const fn new(uart: MmioRegion, origin: K) -> Self {
        Self { uart, origin }
    }
}

impl<K: Kernel> Kernel for ShellKernel<K> {
    type Live = ShellLive<K::Live>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let live = self.origin.boot(console);
        ShellLive::new(self.uart, live)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellPhase {
    Ready,
    Idle,
}

/// [`LiveKernel`] decorator running an interactive PL011 `badger-shell` session before
/// transitioning to `origin`'s low-power idle loop on `exit` or Ctrl+D.
pub struct ShellLive<L> {
    uart: MmioRegion,
    origin: L,
    phase: ShellPhase,
}

impl<L> ShellLive<L> {
    /// Code-free primary constructor wrapping `origin` with interactive PL011 shell capability.
    pub const fn new(uart: MmioRegion, origin: L) -> Self {
        Self {
            uart,
            origin,
            phase: ShellPhase::Ready,
        }
    }

    #[inline(never)]
    fn run_interactive_session(&self) {
        let catalog = DemoBundleCatalog::new(
            AppId::new(100).expect("valid demo-calc app id"),
            AppId::new(101).expect("valid demo-echo app id"),
        );
        let account =
            AliceRealmAccount::new(RealmId::new(2).expect("valid alice realm id"), 0x8002);
        let mut source = catalog.materialize();
        let mut loader = Aarch64LoaderStack::new(0xbad6_e205).assemble();
        let settings =
            SettingsVault::<4>::new(account.authority_seed, FrozenPage::new(CapSlot::new(2)))
                .snapshot();
        let mut env = RealmShellEnv::<_, _, 1536>::new(
            Some(account.authenticate()),
            &mut source as &mut dyn badger_loader::ElfSource,
            &mut loader as &mut dyn AppLaunch,
            settings,
        );
        let _ = env.register_alias("demo-calc", catalog.demo_calc);
        let _ = env.register_alias("demo-echo", catalog.demo_echo);

        let mut serial = SerialTerminal::echoing(
            Pl011::new(self.uart),
            CrLfByteSink::new(Pl011::new(self.uart)),
        );
        let mut prompted =
            LivePromptTerminal::new(&mut serial as &mut dyn InlineTerminal, "badger[alice]> ");
        let terminal = BannerTerminal::new(&mut prompted as &mut dyn Terminal, &UART_SHELL_BANNER);

        let _ = InteractiveShell::new(env, terminal).run_until_exit();

        let mut console = VirtConsole::new(self.uart);
        Scribe::new(TaggedConsole::new(&mut console, "[SHELL] "))
            .println("Session closed; returning to kernel idle loop (Ctrl+A then X to exit QEMU).");
    }
}

impl<L: LiveKernel> LiveKernel for ShellLive<L> {
    fn step(&mut self) {
        match self.phase {
            ShellPhase::Ready => {
                self.phase = ShellPhase::Idle;
                self.run_interactive_session();
            }
            ShellPhase::Idle => {
                self.origin.step();
            }
        }
    }
}
